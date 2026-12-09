//! A backend on another machine reached through SSH port forwarding: the
//! desktop app runs `ssh -N -L` to the `starlings-server` dashboard there and
//! then talks to it as to any other server.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use super::arg;

struct Tunnel {
    child: Child,
    host: String,
    local_port: u16,
    remote_port: u16,
}

fn tunnel() -> &'static Mutex<Option<Tunnel>> {
    static TUNNEL: OnceLock<Mutex<Option<Tunnel>>> = OnceLock::new();
    TUNNEL.get_or_init(|| Mutex::new(None))
}

/// `user@host` or `host`, optionally `host:port`-free SSH destinations
/// only: nothing `ssh` could read as an option.
fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@'))
}

fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|error| format!("no free local port: {error}"))
}

/// Start the tunnel (replacing one that runs) and wait until it forwards.
pub(super) async fn start(args: &Value) -> Result<Value, String> {
    let host: String = arg(args, "host")?;
    let host = host.trim().to_string();
    if !valid_host(&host) {
        return Err(format!("'{host}' is not an SSH destination (user@host)"));
    }
    let remote_port = arg::<Option<u16>>(args, "remote_port")?.unwrap_or(7780);
    let local_port = match arg::<Option<u16>>(args, "local_port")? {
        Some(port) => port,
        None => free_port()?,
    };
    let program = std::env::var("STARLINGS_SSH").unwrap_or_else(|_| "ssh".into());
    stop();
    let mut child = Command::new(program)
        .args([
            "-N",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "BatchMode=yes",
            "-o",
            "ServerAliveInterval=30",
            "-L",
            &format!("{local_port}:127.0.0.1:{remote_port}"),
            "--",
            &host,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("ssh could not start: {error}"))?;
    for _ in 0..150 {
        if let Ok(Some(status)) = child.try_wait() {
            let mut reason = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut reason).await;
            }
            return Err(format!(
                "ssh ended ({status}): {}",
                reason.trim().lines().last().unwrap_or("no message")
            ));
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", local_port))
            .await
            .is_ok()
        {
            *tunnel().lock().unwrap_or_else(|poison| poison.into_inner()) = Some(Tunnel {
                child,
                host: host.clone(),
                local_port,
                remote_port,
            });
            return Ok(json!({
                "host": host,
                "local_port": local_port,
                "remote_port": remote_port,
                "url": format!("http://127.0.0.1:{local_port}"),
            }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = child.start_kill();
    Err("the SSH tunnel did not open within 15 seconds".into())
}

/// Stop the tunnel; whether one ran.
pub(super) fn stop() -> bool {
    let running = tunnel()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take();
    running.is_some_and(|mut tunnel| tunnel.child.start_kill().is_ok())
}

/// The running tunnel, if any.
pub(super) fn status() -> Value {
    let mut guard = tunnel().lock().unwrap_or_else(|poison| poison.into_inner());
    if guard
        .as_mut()
        .is_some_and(|tunnel| !matches!(tunnel.child.try_wait(), Ok(None)))
    {
        *guard = None;
    }
    match guard.as_ref() {
        Some(tunnel) => json!({
            "host": tunnel.host, "local_port": tunnel.local_port, "remote_port": tunnel.remote_port,
            "url": format!("http://127.0.0.1:{}", tunnel.local_port),
        }),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::valid_host;

    #[test]
    fn only_plain_destinations_reach_ssh() {
        assert!(valid_host("ada@build.example.com"));
        assert!(valid_host("box-1"));
        for bad in ["", "-oProxyCommand=x", "a b", "host;rm", "a\nb", "h:22"] {
            assert!(!valid_host(bad), "{bad:?}");
        }
    }
}
