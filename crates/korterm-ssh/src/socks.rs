//! A managed OpenSSH dynamic forward for AI HTTP requests. It is deliberately separate from the
//! terminal PTY: closing a chat can stop its proxy without touching the user's shell.

use std::io::Read;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::Host;

const START_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_millis(40);
const STDERR_LIMIT: usize = 4096;

/// A running `ssh -N -D` process. Dropping it closes the SOCKS listener and SSH connection.
pub struct SocksTunnel {
    child: Child,
    address: SocketAddrV4,
    stderr_reader: Option<thread::JoinHandle<()>>,
}

impl SocksTunnel {
    /// Starts a non-interactive tunnel. Authentication may use ssh-agent, config and key files;
    /// password prompts are intentionally refused because this process has no visible terminal.
    pub fn start(host: &Host) -> Result<Self, String> {
        host.validate().map_err(|err| err.to_string())?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .map_err(|err| format!("cannot reserve a local SOCKS port: {err}"))?;
        let address = match listener.local_addr() {
            Ok(std::net::SocketAddr::V4(address)) => address,
            Ok(_) => return Err("the reserved SOCKS address was not IPv4".to_string()),
            Err(err) => return Err(format!("cannot inspect the local SOCKS port: {err}")),
        };
        drop(listener);
        let (program, args) = command(host, address);
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("cannot start the SSH proxy: {err}"))?;
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let stderr_reader = if let Some(mut stream) = child.stderr.take() {
            let captured = Arc::clone(&stderr);
            Some(thread::spawn(move || {
                let mut buffer = [0u8; 1024];
                loop {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            let Ok(mut detail) = captured.lock() else {
                                break;
                            };
                            let remaining = STDERR_LIMIT.saturating_sub(detail.len());
                            detail.extend_from_slice(&buffer[..count.min(remaining)]);
                        }
                    }
                }
            }))
        } else {
            None
        };

        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|err| format!("cannot inspect the SSH proxy: {err}"))?
            {
                if let Some(reader) = stderr_reader {
                    let _ = reader.join();
                }
                let detail = stderr
                    .lock()
                    .map(|detail| String::from_utf8_lossy(&detail).trim().to_owned())
                    .unwrap_or_default();
                return Err(if detail.is_empty() {
                    format!("SSH proxy exited with {status}")
                } else {
                    format!("SSH proxy exited with {status}: {detail}")
                });
            }
            if TcpStream::connect_timeout(&address.into(), RETRY).is_ok() {
                match child.try_wait() {
                    Ok(None) => {
                        return Ok(Self {
                            child,
                            address,
                            stderr_reader,
                        });
                    }
                    Ok(Some(_)) => {}
                    Err(err) => return Err(format!("cannot inspect the SSH proxy: {err}")),
                }
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(reader) = stderr_reader {
                    let _ = reader.join();
                }
                return Err("SSH proxy did not become ready within 10 seconds".to_string());
            }
            thread::sleep(RETRY);
        }
    }

    /// URL for HTTP clients. The `h` keeps API DNS resolution on the SSH server.
    pub fn proxy_url(&self) -> String {
        format!("socks5h://{}", self.address)
    }

    pub fn local_port(&self) -> u16 {
        self.address.port()
    }

    /// Whether OpenSSH is still running. A dead tunnel must never be reused by another request.
    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for SocksTunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
    }
}

fn command(host: &Host, address: SocketAddrV4) -> (String, Vec<String>) {
    let (program, original) = host.command();
    let split = original
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(original.len());
    let mut args = original[..split].to_vec();
    args.extend([
        "-N".to_string(),
        "-T".to_string(),
        "-D".to_string(),
        address.to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "LogLevel=ERROR".to_string(),
    ]);
    args.extend_from_slice(&original[split..]);
    (program, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn dynamic_forward_keeps_validated_host_options_and_target_after_double_dash() {
        let host = Host {
            name: "production".to_string(),
            group: None,
            host: "app.internal".to_string(),
            user: Some("deploy".to_string()),
            port: Some(2222),
            identity_file: Some(PathBuf::from("/home/me/.ssh/id_ed25519")),
            jump: Some("bastion".to_string()),
        };
        let (_, args) = command(&host, "127.0.0.1:32100".parse().unwrap());
        let separator = args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(args[separator + 1], "app.internal");
        assert!(args[..separator].windows(2).any(|v| v == ["-J", "bastion"]));
        assert!(args[..separator]
            .windows(2)
            .any(|v| v == ["-D", "127.0.0.1:32100"]));
        assert!(args[..separator]
            .windows(2)
            .any(|v| v == ["-o", "BatchMode=yes"]));
    }

    #[test]
    fn proxy_url_resolves_names_remotely() {
        // Construction without spawning keeps this unit test independent of an SSH server.
        let address = "127.0.0.1:1080".parse().unwrap();
        let child = Command::new("true").spawn().unwrap();
        let tunnel = SocksTunnel {
            child,
            address,
            stderr_reader: None,
        };
        assert_eq!(tunnel.proxy_url(), "socks5h://127.0.0.1:1080");
        assert_eq!(tunnel.local_port(), 1080);
    }

    #[test]
    fn invalid_host_is_rejected_before_spawning() {
        let host = Host {
            name: "bad".to_string(),
            host: "-oProxyCommand=oops".to_string(),
            ..Host::default()
        };
        assert!(matches!(host.validate(), Err(crate::Error::Invalid(_))));
    }
}
