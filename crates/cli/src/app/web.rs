//! The web dashboard: the desktop's Svelte UI served by `starlings-server`
//! on a loopback port, with its commands on `POST /api/call`.
//!
//! Every API request carries `Authorization: Bearer TOKEN`; the token is
//! printed once in the dashboard's URL fragment (never sent in a request
//! line). Requests must name a loopback host (no DNS rebinding) and, when a
//! browser sends an `Origin`, come from the dashboard's own origin. A
//! response to `/api/call` is newline-delimited JSON: `{"event": ...}` for
//! each turn item as it happens, then `{"result": ...}` or `{"error": ...}`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::App;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));
}

const MAX_HEAD: usize = 16 * 1024;
/// Four 5 MiB images in base64 and the rest of the request.
const MAX_BODY: usize = 32 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How the dashboard is served.
#[derive(Clone)]
pub struct WebOptions {
    /// The bearer token every API request must carry.
    pub token: String,
    /// Accept a non-loopback `Host` (only behind a trusted boundary).
    pub allow_remote: bool,
    /// Serve the UI from this directory instead of the embedded build.
    pub ui_dir: Option<PathBuf>,
}

/// Whether the binary carries a built UI.
pub fn ui_embedded() -> bool {
    !assets::ASSETS.is_empty()
}

/// A fresh random token.
pub fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Serve until the listener fails.
pub async fn serve(listener: TcpListener, app: Arc<App>, options: WebOptions) {
    // Keep slow plugin catalogs fresh in the background while the
    // dashboard runs.
    tokio::spawn(async {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            ticker.tick().await;
            crate::plugin_cmd::warm_catalogs();
        }
    });
    let options = Arc::new(options);
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let (app, options) = (Arc::clone(&app), Arc::clone(&options));
        tokio::spawn(async move {
            if let Err(error) = handle(stream, app, &options).await {
                tracing::debug!(%error, "web request ended");
            }
        });
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

async fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Request>> {
    let mut buffer = Vec::with_capacity(2048);
    let head_end = loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
        if buffer.len() > MAX_HEAD {
            return Ok(None);
        }
        let mut chunk = [0u8; 4096];
        let read = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut chunk)).await??;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let (method, target) = (
        first.next().unwrap_or_default().to_string(),
        first.next().unwrap_or_default().to_string(),
    );
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let length = headers
        .iter()
        .find(|(key, _)| key == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    if length > MAX_BODY {
        return Ok(None);
    }
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let mut chunk = vec![0u8; (length - body.len()).min(64 * 1024)];
        let read = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut chunk)).await??;
        if read == 0 {
            return Ok(None);
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    let path = target.split(['?', '#']).next().unwrap_or("/").to_string();
    Ok(Some(Request {
        method,
        path,
        headers,
        body,
    }))
}

const SECURITY_HEADERS: &str = "X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n";

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    cache: &str,
    body: &[u8],
) -> std::io::Result<()> {
    respond_with(stream, status, content_type, cache, "", body).await
}

/// A plugin page runs in a sandbox: an opaque origin with no access to the
/// dashboard's storage or token, and no network.
const PLUGIN_PAGE_HEADERS: &str = "Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:\r\n";

async fn respond_with(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    cache: &str,
    extra: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n{SECURITY_HEADERS}{extra}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn error(stream: &mut TcpStream, status: &str, message: &str) -> std::io::Result<()> {
    let body = json!({ "error": message }).to_string();
    respond(
        stream,
        status,
        "application/json",
        "no-store",
        body.as_bytes(),
    )
    .await
}

pub(crate) fn loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    matches!(name, "127.0.0.1" | "localhost" | "::1")
}

pub(crate) fn same_secret(given: &str, expected: &str) -> bool {
    let (given, expected) = (given.as_bytes(), expected.as_bytes());
    given.len() == expected.len()
        && given
            .iter()
            .zip(expected)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn asset(options: &WebOptions, name: &str) -> Option<Vec<u8>> {
    if name.contains(['\\', ':'])
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
    {
        return None;
    }
    match &options.ui_dir {
        Some(dir) => std::fs::read(dir.join(name)).ok(),
        None => assets::ASSETS
            .iter()
            .find(|(path, _)| *path == name)
            .map(|(_, bytes)| bytes.to_vec()),
    }
}

const NOT_BUILT: &str = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Starlings</title></head><body><h1>Starlings</h1><p>This build has no web UI. Build it with <code>npm ci &amp;&amp; npm run build</code> in <code>crates/tauri-app/ui</code> and rebuild <code>starlings-server</code>, or point <code>STARLINGS_WEB_UI_DIR</code> at the built <code>dist</code> directory.</p></body></html>";

async fn handle(mut stream: TcpStream, app: Arc<App>, options: &WebOptions) -> std::io::Result<()> {
    let Some(request) = read_request(&mut stream).await? else {
        return error(
            &mut stream,
            "400 Bad Request",
            "malformed or oversized request",
        )
        .await;
    };
    let host = request.header("host").unwrap_or_default().to_string();
    if !options.allow_remote && !loopback_host(&host) {
        return error(
            &mut stream,
            "421 Misdirected Request",
            "use the loopback address",
        )
        .await;
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/health") => {
            respond(
                &mut stream,
                "200 OK",
                "application/json",
                "no-store",
                b"{\"ok\":true}",
            )
            .await
        }
        ("POST", "/api/call") => {
            let authorized = request
                .header("authorization")
                .and_then(|value| value.strip_prefix("Bearer "))
                .is_some_and(|token| same_secret(token.trim(), &options.token));
            if !authorized {
                return error(&mut stream, "401 Unauthorized", "a valid token is required").await;
            }
            if let Some(origin) = request.header("origin") {
                if origin != format!("http://{host}") {
                    return error(&mut stream, "403 Forbidden", "cross-origin request").await;
                }
            }
            let Ok(call) = serde_json::from_slice::<Value>(&request.body) else {
                return error(&mut stream, "400 Bad Request", "the body is not JSON").await;
            };
            let command = call
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
            stream_call(stream, app, command, args).await
        }
        ("GET", path) if path == "/plugins" || path.starts_with("/plugins/") => {
            let page = match path.trim_start_matches("/plugins").trim_matches('/') {
                "" => Some(crate::extensions::plugin_pages_index().into_bytes()),
                rest => rest
                    .split_once('/')
                    .and_then(|(plugin, page)| crate::extensions::plugin_page(plugin, page)),
            };
            match page {
                Some(body) => {
                    respond_with(
                        &mut stream,
                        "200 OK",
                        "text/html; charset=utf-8",
                        "no-store",
                        PLUGIN_PAGE_HEADERS,
                        &body,
                    )
                    .await
                }
                None => error(&mut stream, "404 Not Found", "no such plugin page").await,
            }
        }
        ("GET", path) => {
            let name = path.trim_start_matches('/');
            let name = if name.is_empty() { "index.html" } else { name };
            match asset(options, name) {
                Some(bytes) => {
                    let cache = if name.starts_with("assets/") {
                        "public, max-age=31536000, immutable"
                    } else {
                        "no-cache"
                    };
                    respond(&mut stream, "200 OK", content_type(name), cache, &bytes).await
                }
                None if name == "index.html" => {
                    respond(
                        &mut stream,
                        "200 OK",
                        "text/html; charset=utf-8",
                        "no-cache",
                        NOT_BUILT.as_bytes(),
                    )
                    .await
                }
                None => error(&mut stream, "404 Not Found", "not found").await,
            }
        }
        _ => error(&mut stream, "405 Method Not Allowed", "method not allowed").await,
    }
}

async fn chunk(stream: &mut TcpStream, data: &[u8]) -> std::io::Result<()> {
    stream
        .write_all(format!("{:x}\r\n", data.len()).as_bytes())
        .await?;
    stream.write_all(data).await?;
    stream.write_all(b"\r\n").await
}

/// Run the command and stream its events, batching what is ready into one
/// write. A client that goes away does not stop the command: a turn keeps
/// running and can be opened again.
async fn stream_call(
    mut stream: TcpStream,
    app: Arc<App>,
    command: String,
    args: Value,
) -> std::io::Result<()> {
    let (sender, mut events) = mpsc::unbounded_channel::<Value>();
    let task = tokio::spawn(async move {
        let send = move |event: Value| {
            let _ = sender.send(event);
        };
        app.call(&command, args, &send).await
    });
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nCache-Control: no-store\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n{SECURITY_HEADERS}\r\n"
    );
    let mut open = stream.write_all(head.as_bytes()).await.is_ok();
    let mut batch = Vec::new();
    while let Some(event) = events.recv().await {
        batch.clear();
        let mut push = |event: Value| {
            batch.extend_from_slice(json!({ "event": event }).to_string().as_bytes());
            batch.push(b'\n');
        };
        push(event);
        while let Ok(event) = events.try_recv() {
            push(event);
        }
        if open {
            open = chunk(&mut stream, &batch).await.is_ok() && stream.flush().await.is_ok();
        }
    }
    let last = match task.await {
        Ok(Ok(result)) => json!({ "result": result }),
        Ok(Err(message)) => json!({ "error": message }),
        Err(join) => json!({ "error": join.to_string() }),
    };
    if !open {
        return Ok(());
    }
    let mut line = last.to_string().into_bytes();
    line.push(b'\n');
    chunk(&mut stream, &line).await?;
    stream.write_all(b"0\r\n\r\n").await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_hosts_pass() {
        for host in [
            "127.0.0.1:7780",
            "localhost:7780",
            "[::1]:7780",
            "localhost",
        ] {
            assert!(loopback_host(host), "{host}");
        }
        for host in [
            "evil.example:7780",
            "127.0.0.1.evil.example",
            "",
            "10.0.0.2:7780",
        ] {
            assert!(!loopback_host(host), "{host}");
        }
    }

    #[test]
    fn secrets_compare_whole() {
        assert!(same_secret("abc", "abc"));
        assert!(!same_secret("abd", "abc"));
        assert!(!same_secret("ab", "abc"));
    }

    #[test]
    fn asset_names_cannot_climb() {
        let options = WebOptions {
            token: "t".into(),
            allow_remote: false,
            ui_dir: Some(std::env::temp_dir()),
        };
        assert!(asset(&options, "../etc/passwd").is_none());
        assert!(asset(&options, ".hidden").is_none());
        assert!(asset(&options, "a//b").is_none());
    }
}
