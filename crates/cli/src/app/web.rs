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
    /// Accounts that may sign in at `/login`; `None` serves no sign-in.
    pub login: Option<Arc<Login>>,
}

/// Sign-in to the dashboard with an account (`starlings dashboard
/// register`).
pub struct Login {
    pub accounts: super::accounts::Accounts,
    /// Accept only account sessions, not the dashboard's own token.
    pub require: bool,
    /// How long a session lasts.
    pub session_hours: u64,
}

impl WebOptions {
    /// Whether `token` may call the API: the dashboard's token (unless
    /// sign-in is required) or an account session.
    pub fn authorized(&self, token: &str) -> bool {
        let login = self.login.as_deref();
        (!login.is_some_and(|login| login.require) && same_secret(token, &self.token))
            || login.is_some_and(|login| login.accounts.session_user(token).is_some())
    }
}

const LOGIN_PAGE: &str = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Sign in - Starlings</title><style>body{font-family:system-ui,sans-serif;max-width:22rem;margin:5rem auto;padding:0 1rem;color:#1c1c1e}label{display:block;margin:.8rem 0 .2rem}input{width:100%;padding:.5rem;box-sizing:border-box}button{margin-top:1rem;padding:.5rem 1rem}p.e{color:#b00020}</style></head><body><h1>Starlings</h1>MESSAGE<form method=\"post\" action=\"/login\"><label for=\"u\">User</label><input id=\"u\" name=\"user\" autocomplete=\"username\" required><label for=\"p\">Password</label><input id=\"p\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required><button type=\"submit\">Sign in</button></form></body></html>";

const LOGIN_HEADERS: &str = "X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'\r\n";

/// One `application/x-www-form-urlencoded` field.
fn form_field(body: &[u8], name: &str) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?;
    text.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| percent_decode(value))
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                match std::str::from_utf8(&bytes[index + 1..index + 3])
                    .ok()
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                {
                    Some(byte) => {
                        out.push(byte);
                        index += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn login_page(stream: &mut TcpStream, status: &str, message: &str) -> std::io::Result<()> {
    let body = LOGIN_PAGE.replace(
        "MESSAGE",
        &if message.is_empty() {
            String::new()
        } else {
            format!("<p class=\"e\" role=\"alert\">{message}</p>")
        },
    );
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{LOGIN_HEADERS}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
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
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n{SECURITY_HEADERS}\r\n",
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
        ("GET", "/login") if options.login.is_some() => login_page(&mut stream, "200 OK", "").await,
        ("POST", "/login") if options.login.is_some() => {
            let login = Arc::clone(options.login.as_ref().expect("checked"));
            if let Some(origin) = request.header("origin") {
                if origin != format!("http://{host}") && origin != "null" {
                    return error(&mut stream, "403 Forbidden", "cross-origin request").await;
                }
            }
            let user = form_field(&request.body, "user").unwrap_or_default();
            let password = form_field(&request.body, "password").unwrap_or_default();
            // The password check is deliberately slow: off the reactor.
            let signed = tokio::task::spawn_blocking(move || {
                login
                    .accounts
                    .sign_in(user.trim(), &password, login.session_hours)
            })
            .await
            .unwrap_or_else(|_| Err("sign-in failed".into()));
            match signed {
                Ok(token) => {
                    let head = format!(
                        "HTTP/1.1 303 See Other\r\nLocation: /#token={token}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n{SECURITY_HEADERS}\r\n"
                    );
                    stream.write_all(head.as_bytes()).await?;
                    stream.flush().await
                }
                Err(_) => {
                    login_page(
                        &mut stream,
                        "401 Unauthorized",
                        "Wrong user name or password.",
                    )
                    .await
                }
            }
        }
        ("POST", "/api/logout") => {
            let token = request
                .header("authorization")
                .and_then(|value| value.strip_prefix("Bearer "))
                .unwrap_or_default()
                .trim()
                .to_string();
            let ended = options
                .login
                .as_deref()
                .is_some_and(|login| login.accounts.end_session(&token).unwrap_or(false));
            respond(
                &mut stream,
                "200 OK",
                "application/json",
                "no-store",
                json!({ "signed_out": ended }).to_string().as_bytes(),
            )
            .await
        }
        ("POST", "/api/call") => {
            let authorized = request
                .header("authorization")
                .and_then(|value| value.strip_prefix("Bearer "))
                .is_some_and(|token| options.authorized(token.trim()));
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
            login: None,
        };
        assert!(asset(&options, "../etc/passwd").is_none());
        assert!(asset(&options, ".hidden").is_none());
        assert!(asset(&options, "a//b").is_none());
    }
}
