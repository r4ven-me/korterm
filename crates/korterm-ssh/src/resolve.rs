//! Resolve a DNS name on the SSH host, without a local DNS lookup or a remote shell payload.
//! Only the fixed `getent ahosts` command and a validated DNS name reach the remote shell.

use std::io::Read;
use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::Host;

const LIMIT: usize = 16 * 1024;

fn command(host: &Host, name: &str) -> Result<(String, Vec<String>), String> {
    host.validate().map_err(|_| "invalid SSH profile")?;
    if name.len() > 253
        || name.is_empty()
        || name.starts_with('-')
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
    {
        return Err("invalid DNS name".into());
    }
    let (program, original) = host.command();
    let split = original
        .iter()
        .position(|arg| arg == "--")
        .ok_or("invalid SSH command")?;
    let mut args = original[..split].to_vec();
    args.extend(
        [
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ConnectionAttempts=1",
            "-o",
            "RemoteCommand=none",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ForwardX11=no",
        ]
        .map(str::to_string),
    );
    args.extend_from_slice(&original[split..]);
    args.push(format!("getent ahosts -- {name}"));
    Ok((program, args))
}

/// Linux SSH hosts need `getent`. Failure never falls back to local resolution.
pub fn resolve(
    host: &Host,
    name: &str,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<IpAddr>, String> {
    let (program, args) = command(host, name)?;
    if cancelled() {
        return Err("DNS lookup cancelled".into());
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "could not start SSH DNS lookup")?;
    let stdout = child.stdout.take().ok_or("SSH DNS output is unavailable")?;
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.take((LIMIT + 1) as u64).read_to_end(&mut bytes);
        let _ = tx.send(result.map(|_| bytes));
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    let result = loop {
        if cancelled() || Instant::now() >= deadline {
            break Err("SSH DNS lookup cancelled or timed out".to_string());
        }
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Ok(bytes)) if bytes.len() <= LIMIT => break parse(&bytes),
            Ok(_) => break Err("invalid or oversized SSH DNS reply".into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err("SSH DNS lookup failed".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    // Addresses count only after SSH itself exits with status 0, within the same deadline.
    let mut status = None;
    if result.is_ok() {
        loop {
            if cancelled() || Instant::now() >= deadline {
                break;
            }
            match child.try_wait() {
                Ok(Some(exited)) => {
                    status = Some(exited);
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
    }
    // Close the process and its pipes on success, error, timeout and cancellation.
    let status = match status {
        Some(status) => Some(status),
        None => {
            let _ = child.kill();
            child.wait().ok()
        }
    };
    let _ = reader.join();
    if status.is_none_or(|status| !status.success()) {
        return Err("SSH DNS lookup failed or timed out".into());
    }
    result
}

fn parse(bytes: &[u8]) -> Result<Vec<IpAddr>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "invalid SSH DNS reply")?;
    let mut addresses = Vec::new();
    for line in text.lines() {
        let ip = line
            .split_whitespace()
            .next()
            .ok_or("invalid SSH DNS reply")?
            .parse::<IpAddr>()
            .map_err(|_| "invalid SSH DNS address")?;
        if !addresses.contains(&ip) {
            addresses.push(ip);
        }
    }
    if addresses.is_empty() {
        return Err("SSH DNS lookup returned no addresses".into());
    }
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_dns_command_cannot_contain_shell_input() {
        let host = Host {
            name: "jump".into(),
            host: "jump.example".into(),
            ..Host::default()
        };
        for name in ["-x", "x;id", "$(id)", "a b", "a\nb", "'x'", "x/evil", ""] {
            assert!(command(&host, name).is_err(), "{name:?}");
        }
        let (_, args) = command(&host, "docs.example.org").unwrap();
        assert_eq!(args.last().unwrap(), "getent ahosts -- docs.example.org");
        assert!(args.contains(&"BatchMode=yes".to_string()));
        assert!(args.contains(&"ForwardAgent=no".to_string()));
        assert!(args.contains(&"ForwardX11=no".to_string()));
    }

    #[test]
    fn addresses_are_strict_and_deduplicated() {
        assert_eq!(
            parse(b"1.2.3.4 STREAM a\n1.2.3.4 DGRAM a\n").unwrap(),
            vec!["1.2.3.4".parse::<IpAddr>().unwrap()]
        );
        assert!(parse(b"").is_err());
        assert!(parse(b"not_an_ip STREAM a").is_err());
    }
}
