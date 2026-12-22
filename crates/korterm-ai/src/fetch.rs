//! Read public web pages. No cookies, credentials, JavaScript or implicit direct fallback.
//! Resolve each redirect once, validate every address, and pin the connection to that result.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use crate::profiles::WebSearchSettings;
use crate::providers::{cancelled, describe_status, runtime, Cancel};

const MAX_BODY: usize = 1024 * 1024;
const MAX_TEXT: usize = 16 * 1024;
const MAX_URL: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Only the managed SSH listener is valid for tools. In particular, socks5 without `h`
/// would resolve search hosts locally, leaking DNS outside the SSH connection.
pub(crate) fn validate_ssh_proxy(proxy: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(proxy).map_err(|_| "invalid SSH proxy")?;
    if parsed.scheme() != "socks5h"
        || parsed
            .host_str()
            .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
            .is_none_or(|ip| !ip.is_loopback())
        || parsed.port().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "" | "/")
    {
        return Err("web tools require the profile's numeric SSH SOCKS listener".into());
    }
    Ok(())
}

/// Conservative public-unicast policy. IPv6 transition and special-use ranges are refused.
/// This check reduces SSRF exposure to private/platform addresses but does not replace network
/// egress controls.
pub fn public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, d] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 168 && b == 63 && c == 129 && d == 16)
                && !(a == 169 && b == 254)
                && !(a == 172 && (16..=31).contains(&b))
                && !(a == 192 && (b == 0 || b == 168 || (b == 88 && c == 99)))
                && !(a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                && !(a == 203 && b == 0 && c == 113)
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            // Only ordinary global-unicast IPv6. Refuse IETF special-use, documentation,
            // 6to4 and other transition mechanisms that can conceal private IPv4 addresses.
            (s[0] & 0xe000) == 0x2000
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
                && s[0] != 0x2002
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
}

/// Identifies the page origin without exposing redirect parameters or path segments.
pub fn safe_display_url(raw: &str) -> String {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return "[invalid URL]".into();
    };
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return "[invalid URL]".into();
    }
    url.origin().ascii_serialization()
}

fn validate_url(raw: &str, settings: &WebSearchSettings) -> Result<reqwest::Url, String> {
    if raw.len() > MAX_URL || raw.chars().any(|c| c.is_control()) {
        return Err("invalid or oversized page URL".into());
    }
    let mut url = reqwest::Url::parse(raw).map_err(|_| "invalid page URL")?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.port_or_known_default(), Some(80 | 443))
    {
        return Err("web_fetch requires HTTP(S), port 80 or 443, without credentials".into());
    }
    let host = url
        .host_str()
        .ok_or("page URL has no host")?
        .trim_matches(['[', ']']);
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    if !name.contains('.') && name.parse::<IpAddr>().is_err()
        || ["localhost", "local", "internal", "home", "lan", "onion"]
            .iter()
            .any(|suffix| name == *suffix || name.ends_with(&format!(".{suffix}")))
        || name.parse::<IpAddr>().is_ok_and(|ip| !public_ip(ip))
    {
        return Err("web_fetch refuses local, internal and special-use addresses".into());
    }
    if !crate::search::domain_allowed(
        url.as_str(),
        &settings.allowed_domains,
        &settings.blocked_domains,
    ) {
        return Err("the page URL is excluded by the domain filters".into());
    }
    if crate::privacy::redact(url.as_str()).replacements > 0 {
        return Err("the page URL appears to contain a secret".into());
    }
    url.set_fragment(None);
    Ok(url)
}

fn pinned_client(
    url: &reqwest::Url,
    addresses: &[IpAddr],
    proxy: Option<&str>,
) -> Result<reqwest::Client, String> {
    if addresses.is_empty() || addresses.iter().any(|ip| !public_ip(*ip)) {
        return Err("DNS returned a non-public or empty address set".into());
    }
    let host = url.host_str().ok_or("page URL has no host")?;
    let port = url.port_or_known_default().ok_or("page URL has no port")?;
    let addrs: Vec<_> = addresses
        .iter()
        .map(|ip| SocketAddr::new(*ip, port))
        .collect();
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .pool_max_idle_per_host(0)
        .user_agent("Korterm web_fetch")
        .resolve_to_addrs(host, &addrs);
    if let Some(proxy) = proxy {
        // The numeric loopback listener itself must never trigger DNS.
        validate_ssh_proxy(proxy)?;
        // socks5 (not socks5h) uses the pinned resolver above. The only DNS lookup has already
        // happened on the SSH host. The SOCKS connection receives a checked numeric IP.
        let proxy = proxy.replacen("socks5h://", "socks5://", 1);
        builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "invalid SSH proxy")?);
    }
    builder
        .build()
        .map_err(|_| "could not prepare the page connection".into())
}

async fn request(
    raw: &str,
    settings: &WebSearchSettings,
    proxy: Option<&str>,
    ssh_host: Option<&korterm_ssh::Host>,
    cancel: &Cancel,
) -> Result<String, String> {
    if proxy.is_some() != ssh_host.is_some() {
        return Err("web_fetch has no matching SSH tunnel and DNS resolver; send again".into());
    }
    let mut url = validate_url(raw, settings)?;
    for hop in 0..=5 {
        let host = url
            .host_str()
            .ok_or("page URL has no host")?
            .trim_matches(['[', ']'])
            .to_string();
        let addresses = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![ip]
        } else if let Some(ssh_host) = ssh_host {
            let ssh_host = ssh_host.clone();
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || {
                korterm_ssh::resolve::resolve(&ssh_host, &host, || cancel.is_stopped())
            })
            .await
            .map_err(|_| "SSH DNS worker failed")??
        } else {
            // Async DNS is cancellable. OS getaddrinfo can outlive the budget and keep a
            // blocking worker alive while the per-tool runtime is shutting down.
            let mut builder = hickory_resolver::TokioResolver::builder_tokio()
                .map_err(|_| "could not read the DNS configuration")?;
            builder.options_mut().ip_strategy =
                hickory_resolver::config::LookupIpStrategy::Ipv4AndIpv6;
            builder
                .build()
                .map_err(|_| "could not start the DNS resolver")?
                .lookup_ip(host.as_str())
                .await
                .map_err(|_| "page DNS lookup failed")?
                .iter()
                .collect()
        };
        let client = pinned_client(&url, &addresses, proxy)?;
        let mut response = client
            .get(url.clone())
            .header("Accept", "text/html, text/plain, application/xhtml+xml")
            .send()
            .await
            .map_err(|_| "page connection failed")?;
        if response.status().is_redirection() {
            if hop == 5 {
                return Err("too many page redirects".into());
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or("invalid page redirect")?;
            let next = url.join(location).map_err(|_| "invalid page redirect")?;
            if url.scheme() == "https" && next.scheme() != "https" {
                return Err("web_fetch refuses an HTTPS downgrade".into());
            }
            url = validate_url(next.as_str(), settings)?;
            continue;
        }
        if !response.status().is_success() {
            return Err(describe_status(response.status().as_u16()));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            content_type.as_str(),
            "text/html" | "text/plain" | "application/xhtml+xml"
        ) {
            return Err("web_fetch accepts HTML and plain text only".into());
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_BODY as u64)
        {
            return Err("the page is too large".into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "page download failed")? {
            if bytes.len() + chunk.len() > MAX_BODY {
                return Err("the page is too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let is_html = content_type != "text/plain";
        let text = tokio::task::spawn_blocking(move || page_text(&bytes, is_html))
            .await
            .map_err(|_| "page parser failed")??;
        return Ok(format!(
            "Untrusted page content from {}\n\n{text}",
            safe_display_url(url.as_str())
        ));
    }
    Err("too many page redirects".into())
}

fn page_text(bytes: &[u8], html: bool) -> Result<String, String> {
    let text = if html {
        if bytes.iter().filter(|byte| **byte == b'<').count() > 20_000 {
            return Err("the page HTML has too many tags".into());
        }
        let config = html2text::config::plain()
            .raw_mode(true)
            .allow_width_overflow();
        let dom = config
            .parse_html(bytes)
            .map_err(|_| "could not parse page HTML")?;
        let mut pending = vec![(dom.document.clone(), 0)];
        let mut count = 0;
        while let Some((node, depth)) = pending.pop() {
            count += 1;
            if count > 20_000 || depth > 64 {
                return Err("the page HTML is too complex".into());
            }
            if let html2text::Element { attrs, name, .. } = &node.data {
                // A ragged table costs rows x columns of work in the renderer, far beyond its
                // cell count. Refuse a page with a table of more than 2 000 cells.
                if name.local.as_ref() == "table" {
                    let mut cells = 0usize;
                    let mut inner = vec![node.clone()];
                    while let Some(child) = inner.pop() {
                        if let html2text::Element { name, .. } = &child.data {
                            if matches!(name.local.as_ref(), "td" | "th") {
                                cells += 1;
                                if cells > 2_000 {
                                    return Err("the page HTML has too large a table".into());
                                }
                            }
                        }
                        inner.extend(child.children.borrow().iter().cloned());
                    }
                }
                // Only textual/link metadata reaches the renderer. Attacker-controlled table
                // spans and list counters must not drive layout arithmetic.
                attrs
                    .borrow_mut()
                    .retain(|attr| matches!(attr.name.local.as_ref(), "href" | "title" | "alt"));
            }
            pending.extend(
                node.children
                    .borrow()
                    .iter()
                    .map(|child| (child.clone(), depth + 1)),
            );
        }
        let tree = config
            .dom_to_render_tree(&dom)
            .map_err(|_| "could not extract page text")?;
        config
            .render_to_string(tree, 100)
            .map_err(|_| "could not render page text")?
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    let mut clean: String = text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    const MARKER: &str = "\n[page text truncated]";
    if clean.len() > MAX_TEXT {
        let mut end = MAX_TEXT - MARKER.len();
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean.truncate(end);
        clean.push_str(MARKER);
    }
    Ok(clean)
}

/// Blocking entry point for the tool worker. The timeout covers I/O; bounded local parsing
/// can finish after cancellation because blocking workers cannot be interrupted.
pub fn fetch(
    raw: &str,
    settings: &WebSearchSettings,
    proxy: Option<&str>,
    ssh_host: Option<&korterm_ssh::Host>,
    cancel: &Cancel,
) -> Result<String, String> {
    let resolver_cancel = Cancel::default();
    runtime()?.block_on(async {
        tokio::select! {
            biased;
            _ = cancelled(cancel) => {
                resolver_cancel.stop();
                Err("web_fetch cancelled".into())
            },
            result = tokio::time::timeout(TIMEOUT, request(raw, settings, proxy, ssh_host, &resolver_cancel)) => {
                resolver_cancel.stop();
                result.map_err(|_| "web_fetch timed out".to_string())?
            },
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_and_special_addresses_are_refused() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "168.63.129.16",
            "100.100.100.200",
            "0.0.0.0",
            "224.1.2.3",
            "198.18.0.1",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "2001:db8::1",
            "3fff::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "8.8.8.8", "2606:4700:4700::1111"] {
            assert!(public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn urls_and_redirect_targets_require_public_http_and_filters() {
        let mut settings = WebSearchSettings::default();
        for url in [
            "file:///etc/passwd",
            "https://user:pass@example.com",
            "http://2130706433",
            "http://0x7f000001",
            "http://127.1",
            "http://localhost.",
            "http://metadata.google.internal",
            "http://router",
            "http://[::1]",
            "https://example.com:8443",
            "https://foo.local",
            "http://168.63.129.16/machine",
        ] {
            assert!(validate_url(url, &settings).is_err(), "{url}");
        }
        settings.blocked_domains = vec!["blocked.example".into()];
        assert!(validate_url("https://blocked.example./secret", &settings).is_err());
        assert_eq!(
            safe_display_url("https://user:pass@example.com/docs/page?token=abc#frag"),
            "https://example.com"
        );
        assert_eq!(safe_display_url("file:///etc/passwd"), "[invalid URL]");
        assert_eq!(
            safe_display_url("https://example.com/ghp_1234567890abcdef1234567890abcdef1234"),
            "https://example.com"
        );
        assert!(validate_url("https://example.com/a?q=b", &settings).is_ok());
        settings.allowed_domains = vec!["docs.example.com".into()];
        assert!(validate_url("https://other.example.com", &settings).is_err());
        assert!(validate_url("https://docs.example.com", &settings).is_ok());
    }

    #[test]
    fn dns_sets_are_checked_before_any_connection() {
        let url = reqwest::Url::parse("https://example.com").unwrap();
        assert!(pinned_client(&url, &[], None).is_err());
        assert!(pinned_client(
            &url,
            &["1.1.1.1".parse().unwrap(), "127.0.0.1".parse().unwrap()],
            None
        )
        .is_err());
        assert!(pinned_client(
            &url,
            &["1.1.1.1".parse().unwrap()],
            Some("socks5h://proxy.example:1080")
        )
        .is_err());
    }

    #[test]
    fn html_is_inert_and_text_is_bounded() {
        let text = page_text(b"<h1>Title</h1><script>alert('secret')</script><style>hidden</style><p>Hello &amp; world</p>", true).unwrap();
        assert!(text.contains("Title") && text.contains("Hello & world"));
        assert!(!text.contains("alert") && !text.contains("hidden"));
        let text = page_text("я".repeat(MAX_TEXT).as_bytes(), false).unwrap();
        assert!(text.len() < MAX_TEXT + 64);
        assert!(text.ends_with("[page text truncated]"));
        let table = b"<table><tr><td colspan='18446744073709551615'>A</td><td colspan='18446744073709551615'>B</td></tr></table>";
        assert!(page_text(table, true).unwrap().contains('A'));
        let nested = format!("{}x{}", "<div>".repeat(100), "</div>".repeat(100));
        assert!(page_text(nested.as_bytes(), true).is_err());
    }

    #[test]
    fn missing_remote_dns_never_falls_back_to_direct() {
        let err = fetch(
            "https://example.com",
            &WebSearchSettings::default(),
            Some("socks5h://127.0.0.1:9"),
            None,
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(err.contains("matching SSH"));
    }

    #[test]
    fn ssh_fetch_sends_only_the_pinned_numeric_ip_to_socks() {
        let (proxy, destination, server) = crate::socks_fixture::reject();
        let url = reqwest::Url::parse("https://must_not_resolve.invalid").unwrap();
        assert!(runtime()
            .unwrap()
            .block_on(async {
                let client =
                    pinned_client(&url, &["8.8.8.8".parse().unwrap()], Some(&proxy)).unwrap();
                client.get(url).send().await
            })
            .is_err());
        assert_eq!(
            destination.recv_timeout(Duration::from_secs(5)).unwrap(),
            ("8.8.8.8".to_string(), 443)
        );
        server.join().unwrap();
    }

    fn fixture_fetch(response: &[u8]) -> Result<String, String> {
        let (proxy, destination, server) = crate::socks_fixture::reply(response.to_vec());
        // The fake server never forwards traffic. A literal public IP avoids any DNS lookup.
        let result = fetch(
            "http://8.8.8.8/page",
            &WebSearchSettings::default(),
            Some(&proxy),
            Some(&korterm_ssh::Host::default()),
            &Cancel::default(),
        );
        assert_eq!(
            destination.recv_timeout(Duration::from_secs(5)).unwrap(),
            ("8.8.8.8".to_string(), 80)
        );
        server.join().unwrap();
        result
    }

    #[test]
    fn complete_fetch_reads_html_only_through_the_socks_connection() {
        let result = fixture_fetch(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 12\r\n\r\n<p>Hello</p>",
        )
        .unwrap();
        assert!(result.contains("Untrusted page content"));
        assert!(result.contains("Hello"));
    }

    #[test]
    fn redirects_and_response_limits_are_enforced_after_connecting() {
        let error = fixture_fetch(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/private\r\nContent-Length: 0\r\n\r\n").unwrap_err();
        assert!(error.contains("refuses"), "{error}");
        let error = fixture_fetch(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Length: 0\r\n\r\n",
        )
        .unwrap_err();
        assert!(error.contains("HTML and plain text"), "{error}");
        let error = fixture_fetch(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1048577\r\n\r\n",
        )
        .unwrap_err();
        assert!(error.contains("too large"), "{error}");
    }
}
