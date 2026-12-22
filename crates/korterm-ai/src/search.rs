//! Web search through a user-chosen API: SearXNG, Brave or Tavily. Runs only when the agent calls
//! the `web_search` tool, which is off by default. The reply is untrusted data.

use serde_json::Value;

use crate::profiles::{SearchBackend, WebSearchSettings};
use crate::providers::{cancelled, describe_status, describe_transport, runtime, Cancel, OpenAi};

const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_SNIPPET_CHARS: usize = 500;
const MAX_OUTPUT_BYTES: usize = 12 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Whether `url` passes the allow and block lists. Patterns match the host and its subdomains.
pub fn domain_allowed(url: &str, allowed: &[String], blocked: &[String]) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
    else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    let matches = |pattern: &String| {
        let pattern = pattern.trim().to_ascii_lowercase();
        let pattern = pattern.trim_start_matches("*.").trim_matches('.');
        !pattern.is_empty() && (host == pattern || host.ends_with(&format!(".{pattern}")))
    };
    if blocked.iter().any(matches) {
        return false;
    }
    allowed.is_empty() || allowed.iter().any(matches)
}

fn text_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads the results out of a backend reply. Entries without a usable URL are dropped.
pub fn parse_results(backend: SearchBackend, body: &Value) -> Vec<SearchResult> {
    let (list, snippet_key) = match backend {
        SearchBackend::Searxng => (body.get("results"), "content"),
        SearchBackend::Brave => (body.pointer("/web/results"), "description"),
        SearchBackend::Tavily => (body.get("results"), "content"),
    };
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| SearchResult {
            title: text_field(item, "title"),
            url: text_field(item, "url"),
            snippet: text_field(item, snippet_key),
        })
        .filter(|result| !result.url.is_empty())
        .collect()
}

/// The numbered list the model sees, with a fixed size limit.
pub fn format_results(query: &str, results: &[SearchResult]) -> String {
    if results.is_empty() {
        return format!("No results for: {query}");
    }
    let mut out = format!("Search results for: {query}\n");
    for (index, result) in results.iter().enumerate() {
        let snippet: String = result.snippet.chars().take(MAX_SNIPPET_CHARS).collect();
        let entry = format!(
            "\n{}. {}\n   {}\n   {}\n",
            index + 1,
            result.title,
            result.url,
            snippet
        );
        if out.len() + entry.len() > MAX_OUTPUT_BYTES {
            out.push_str("\n[more results cut]");
            break;
        }
        out.push_str(&entry);
    }
    out
}

fn endpoint_of(settings: &WebSearchSettings) -> Result<String, String> {
    let configured = settings.endpoint.trim();
    let endpoint = if configured.is_empty() {
        settings.backend.default_endpoint()
    } else {
        configured
    };
    if endpoint.is_empty() {
        return Err("set the SearXNG address in the agent settings".to_string());
    }
    OpenAi::validate_endpoint(endpoint)?;
    Ok(endpoint.trim_end_matches('/').to_string())
}

async fn read_limited(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(describe_transport)? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Err("the search reply is too large".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// A loopback address means another machine once the SSH proxy resolves names remotely: the
/// request would reach the SSH server's own `127.0.0.1`, not the user's.
fn refuse_loopback_through_proxy(endpoint: &str) -> Result<(), String> {
    let loopback = reqwest::Url::parse(endpoint)
        .ok()
        .and_then(|url| {
            url.host_str()
                .map(|host| host.trim_matches(['[', ']']).to_string())
        })
        .is_some_and(|host| {
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost"
                || name.ends_with(".localhost")
                || name.parse::<std::net::IpAddr>().is_ok_and(|ip| {
                    let ip = ip.to_canonical();
                    ip.is_loopback() || ip.is_unspecified()
                })
        });
    if loopback {
        return Err(
            "the search address is a loopback address, which the SSH proxy would resolve on the \
             SSH server. Use an address that server can reach, or turn the SSH proxy off"
                .to_string(),
        );
    }
    Ok(())
}

async fn request(
    settings: &WebSearchSettings,
    api_key: Option<&str>,
    query: &str,
    proxy: Option<&str>,
) -> Result<Vec<SearchResult>, String> {
    let endpoint = endpoint_of(settings)?;
    if proxy.is_some() {
        crate::fetch::validate_ssh_proxy(proxy.unwrap_or_default())?;
        refuse_loopback_through_proxy(&endpoint)?;
    }
    let client = OpenAi::agent(proxy, false)?;
    let count = settings.max_results.to_string();
    let builder = match settings.backend {
        SearchBackend::Searxng => {
            let url = if endpoint.ends_with("/search") {
                endpoint
            } else {
                format!("{endpoint}/search")
            };
            // The one key in Secret Service belongs to Brave or Tavily. It never goes to a
            // self-hosted SearXNG address.
            client.get(url).query(&[("q", query), ("format", "json")])
        }
        SearchBackend::Brave => client
            .get(endpoint)
            .query(&[("q", query), ("count", count.as_str())])
            .header("Accept", "application/json")
            .header("X-Subscription-Token", {
                let mut token = reqwest::header::HeaderValue::from_str(
                    api_key.ok_or("the search API key is not set")?,
                )
                .map_err(|_| "the search API key has invalid characters".to_string())?;
                token.set_sensitive(true);
                token
            }),
        SearchBackend::Tavily => client
            .post(endpoint)
            .bearer_auth(api_key.ok_or("the search API key is not set")?)
            .json(&serde_json::json!({ "query": query, "max_results": settings.max_results })),
    };
    let response = builder.send().await.map_err(describe_transport)?;
    if !response.status().is_success() {
        // Never read or forward search error bodies to the model; they may reflect keys or queries.
        return Err(describe_status(response.status().as_u16()));
    }
    let body = read_limited(response).await?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|_| "the search reply is not valid JSON".to_string())?;
    Ok(parse_results(settings.backend, &value))
}

/// Runs one search and returns the text for the model. Blocks; call it from a worker thread.
/// `proxy` is the SSH proxy of the active AI profile. With it, the search goes through the
/// tunnel and never falls back to a direct connection.
pub fn search(
    settings: &WebSearchSettings,
    api_key: Option<&str>,
    query: &str,
    proxy: Option<&str>,
    cancel: &Cancel,
) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("the search query is empty".to_string());
    }
    if query.chars().count() > crate::agent::MAX_QUERY_CHARS {
        return Err("the search query is too long".to_string());
    }
    let results = runtime()?.block_on(async {
        tokio::select! {
            biased;
            _ = cancelled(cancel) => Err("search cancelled".to_string()),
            result = request(settings, api_key, query, proxy) => result,
        }
    })?;
    let mut kept: Vec<SearchResult> = results
        .into_iter()
        .filter(|result| {
            domain_allowed(
                &result.url,
                &settings.allowed_domains,
                &settings.blocked_domains,
            )
        })
        .collect();
    kept.truncate(settings.max_results as usize);
    Ok(format_results(query, &kept))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn domains_match_the_host_and_subdomains_only() {
        let none: Vec<String> = Vec::new();
        assert!(domain_allowed("https://docs.rs/x", &none, &none));
        assert!(domain_allowed(
            "https://docs.rs/x",
            &list(&["docs.rs"]),
            &none
        ));
        assert!(domain_allowed(
            "https://a.docs.rs/x",
            &list(&["*.docs.rs"]),
            &none
        ));
        assert!(!domain_allowed(
            "https://notdocs.rs/x",
            &list(&["docs.rs"]),
            &none
        ));
        assert!(!domain_allowed(
            "https://docs.rs.evil.example/",
            &list(&["docs.rs"]),
            &none
        ));
        assert!(!domain_allowed(
            "https://docs.rs/x",
            &none,
            &list(&["docs.rs"])
        ));
        assert!(!domain_allowed(
            "https://x.reddit.com/",
            &none,
            &list(&["reddit.com"])
        ));
        assert!(!domain_allowed(
            "https://docs.rs/",
            &list(&["other.org"]),
            &none
        ));
        // A trailing dot refers to the same DNS host and must not bypass blocklists.
        assert!(!domain_allowed(
            "https://docs.rs./x",
            &none,
            &list(&["docs.rs"])
        ));
        assert!(!domain_allowed(
            "https://sub.docs.rs./x",
            &none,
            &list(&["docs.rs."])
        ));
        assert!(domain_allowed(
            "https://docs.rs./x",
            &list(&["docs.rs"]),
            &none
        ));
    }

    #[test]
    fn only_web_urls_pass() {
        let none: Vec<String> = Vec::new();
        assert!(!domain_allowed("file:///etc/passwd", &none, &none));
        assert!(!domain_allowed("javascript:alert(1)", &none, &none));
        assert!(!domain_allowed("not a url", &none, &none));
    }

    #[test]
    fn each_backend_shape_is_parsed() {
        let searx = json!({"results":[{"title":"A","url":"https://a.test","content":"one  two"}]});
        let brave =
            json!({"web":{"results":[{"title":"B","url":"https://b.test","description":"d"}]}});
        let tavily = json!({"results":[{"title":"C","url":"https://c.test","content":"e"}]});
        assert_eq!(
            parse_results(SearchBackend::Searxng, &searx)[0].snippet,
            "one two"
        );
        assert_eq!(
            parse_results(SearchBackend::Brave, &brave)[0].url,
            "https://b.test"
        );
        assert_eq!(parse_results(SearchBackend::Tavily, &tavily)[0].title, "C");
        assert!(parse_results(SearchBackend::Brave, &searx).is_empty());
        assert!(
            parse_results(SearchBackend::Tavily, &json!({"results":[{"title":"x"}]})).is_empty()
        );
    }

    #[test]
    fn formatting_is_bounded() {
        let many: Vec<SearchResult> = (0..200)
            .map(|i| SearchResult {
                title: format!("t{i}"),
                url: format!("https://e{i}.test"),
                snippet: "s".repeat(900),
            })
            .collect();
        let text = format_results("q", &many);
        assert!(text.len() <= MAX_OUTPUT_BYTES + 64);
        assert!(text.contains("more results cut"));
        assert_eq!(format_results("q", &[]), "No results for: q");
    }

    #[test]
    fn searxng_needs_an_address_and_https_or_loopback() {
        let mut settings = WebSearchSettings::default();
        assert!(endpoint_of(&settings).is_err());
        settings.endpoint = "http://search.example.com".into();
        assert!(endpoint_of(&settings).is_err());
        settings.endpoint = "http://127.0.0.1:8080/".into();
        assert_eq!(endpoint_of(&settings).unwrap(), "http://127.0.0.1:8080");
        settings.backend = SearchBackend::Brave;
        settings.endpoint.clear();
        assert!(endpoint_of(&settings)
            .unwrap()
            .starts_with("https://api.search.brave.com"));
    }

    #[test]
    fn empty_and_long_queries_are_refused_before_any_request() {
        let settings = WebSearchSettings::default();
        let cancel = Cancel::default();
        assert!(search(&settings, None, "  ", None, &cancel).is_err());
        let long = "q".repeat(crate::agent::MAX_QUERY_CHARS + 1);
        assert!(search(&settings, None, &long, None, &cancel).is_err());
    }

    #[test]
    fn loopback_addresses_are_refused_through_the_proxy() {
        for endpoint in [
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "http://LOCALHOST",
            "http://[::1]:8080",
            "http://127.1.2.3",
            "https://localhost.:8443",
            "https://foo.localhost",
            "https://[::ffff:127.0.0.1]",
            "https://0.0.0.0",
            "https://[::]",
        ] {
            assert!(
                refuse_loopback_through_proxy(endpoint).is_err(),
                "{endpoint}"
            );
        }
        assert!(refuse_loopback_through_proxy("https://search.example.com").is_ok());
        assert!(refuse_loopback_through_proxy("https://api.tavily.com/search").is_ok());
    }

    #[test]
    fn a_loopback_search_with_a_proxy_fails_before_any_connection() {
        let settings = WebSearchSettings {
            endpoint: "http://127.0.0.1:1".into(),
            ..WebSearchSettings::default()
        };
        let err = search(
            &settings,
            None,
            "x",
            Some("socks5h://127.0.0.1:9"),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(err.contains("loopback"), "{err}");
    }

    #[test]
    fn ssh_search_resolves_destination_names_only_through_the_tunnel() {
        let (proxy, destination, server) = crate::socks_fixture::reject();
        let settings = WebSearchSettings {
            endpoint: "https://search_fixture.invalid".into(),
            ..WebSearchSettings::default()
        };
        assert!(search(&settings, None, "test", Some(&proxy), &Cancel::default()).is_err());
        assert_eq!(
            destination
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
            ("search_fixture.invalid".to_string(), 443)
        );
        server.join().unwrap();
    }

    #[test]
    fn a_local_dns_proxy_is_not_accepted_for_search() {
        let settings = WebSearchSettings {
            endpoint: "https://search_fixture.invalid".into(),
            ..WebSearchSettings::default()
        };
        let error = search(
            &settings,
            None,
            "test",
            Some("socks5://127.0.0.1:9"),
            &Cancel::default(),
        )
        .unwrap_err();
        assert!(error.contains("SSH SOCKS"), "{error}");
    }
}
