//! The web dashboard: the desktop's Svelte UI served by `starlings-server`
//! on a loopback port, with its commands on `POST /api/call`.
//!
//! Every API request carries `Authorization: Bearer TOKEN`; the token is
//! printed once in the dashboard's URL fragment (never sent in a request
//! line). Requests must name a loopback host (no DNS rebinding) and, when a
//! browser sends an `Origin`, come from the dashboard's own origin. A
//! response to `/api/call` is newline-delimited JSON: `{"event": ...}` for
//! each turn item as it happens, then `{"result": ...}` or `{"error": ...}`.
//!
//! `[dashboard]` opens it further for a deployment that wants that: a public
//! address behind a proxy or tunnel, other origins that may call the API,
//! HTTP basic sign-in on every request, reverse proxies whose forwarded
//! user stands in for the token, and OpenID Connect sign-in ([`oidc`](crate::app::web::oidc)) whose
//! session cookie stands in for it.
//!
//! One sign-in model, checked in this order:
//! 1. the dashboard's token, or the session token of an account signed in
//!    at `/login` (`starlings dashboard register`); with `require_login`
//!    the bare dashboard token is refused;
//! 2. HTTP basic (`basic_auth_user`), a layer every request but the health
//!    check must pass first, never a credential on its own;
//! 3. a trusted proxy: its address and its secret together, then the user
//!    it names, only for the `public_url` host;
//! 4. an OpenID Connect session cookie, with the CSRF proof.
//!
//! The dashboard's plugin pages sit behind the same layers.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use starlings_i18n::t;

use super::App;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));
}

pub mod oidc;
pub use oidc::OidcOptions;

const MAX_HEAD: usize = 16 * 1024;
/// Four 5 MiB images in base64 and the rest of the request.
const MAX_BODY: usize = 32 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// How the dashboard is served.
#[derive(Clone, Default)]
pub struct WebOptions {
    /// The bearer token every API request must carry.
    pub token: String,
    /// Accept a non-loopback `Host` (only behind a trusted boundary).
    pub allow_remote: bool,
    /// Serve the UI from this directory instead of the embedded build.
    pub ui_dir: Option<PathBuf>,
    /// The address people open (`https://agent.example.com`); its host and
    /// origin are accepted.
    pub public_url: Option<String>,
    /// Other origins whose pages may call the API.
    pub allowed_origins: Vec<String>,
    /// User name and password every request must carry (HTTP basic).
    pub basic: Option<(String, String)>,
    /// Addresses of reverse proxies. An address alone proves nothing (any
    /// local process shares a loopback proxy's address): a request counts
    /// as the proxy's only when it also carries `proxy_secret`.
    pub trusted_proxies: Vec<IpAddr>,
    /// The secret a trusted proxy sends in [`PROXY_SECRET_HEADER`].
    pub proxy_secret: Option<String>,
    /// The header a trusted proxy sets to the signed-in user; with the
    /// secret and the public host, such a request needs no token.
    pub proxy_user_header: Option<String>,
    /// The users that header may name; empty accepts any.
    pub proxy_users: Vec<String>,
    /// OpenID Connect sign-in (needs `public_url`).
    pub oidc: Option<OidcOptions>,
    /// Accounts that may sign in at `/login`; `None` serves no sign-in.
    pub login: Option<Arc<Login>>,
}

impl WebOptions {
    /// Apply `[dashboard]`. The basic password is the stored credential
    /// `dashboard.basic` or `STARLINGS_DASHBOARD_PASSWORD`; a user name with
    /// no password is an error, never an open door.
    pub fn with_settings(
        mut self,
        settings: &super::settings::DashboardSettings,
    ) -> Result<Self, String> {
        self.public_url = settings
            .public_url
            .clone()
            .filter(|url| !url.trim().is_empty());
        self.allowed_origins = settings
            .allowed_origins
            .iter()
            .map(|origin| origin.trim_end_matches('/').to_string())
            .collect();
        self.trusted_proxies = settings
            .trusted_proxies
            .iter()
            .map(|address| {
                let parsed: IpAddr = address.parse().map_err(|_| {
                    format!("[dashboard] trusted_proxies: '{address}' is not an IP address")
                })?;
                if parsed.is_unspecified() {
                    return Err(format!(
                        "[dashboard] trusted_proxies: '{address}' names no machine"
                    ));
                }
                Ok(parsed)
            })
            .collect::<Result<_, String>>()?;
        self.proxy_user_header = settings
            .trusted_proxy_user_header
            .as_ref()
            .map(|header| header.trim().to_ascii_lowercase())
            .filter(|header| !header.is_empty());
        self.proxy_users = settings.trusted_proxy_users.clone();
        if !self.trusted_proxies.is_empty() || self.proxy_user_header.is_some() {
            let secret = std::env::var("STARLINGS_DASHBOARD_PROXY_SECRET")
                .ok()
                .filter(|secret| !secret.is_empty())
                .or_else(|| crate::credentials::load("dashboard.proxy_secret").map(|(secret, _)| secret))
                .ok_or("[dashboard] trusted_proxies needs a secret the proxy sends in X-Starlings-Proxy-Secret: set STARLINGS_DASHBOARD_PROXY_SECRET or store the credential dashboard.proxy_secret")?;
            if secret.len() < MIN_PROXY_SECRET {
                return Err(format!(
                    "the dashboard proxy secret must be at least {MIN_PROXY_SECRET} characters"
                ));
            }
            if self.proxy_user_header.is_some() && self.public_url.is_none() {
                return Err("[dashboard] trusted_proxy_user_header needs public_url: a proxied sign-in is accepted only for that host".into());
            }
            if self.trusted_proxies.is_empty() {
                return Err("[dashboard] trusted_proxy_user_header needs trusted_proxies".into());
            }
            self.proxy_secret = Some(secret);
        }
        if let Some(user) = settings
            .basic_auth_user
            .clone()
            .filter(|user| !user.is_empty())
        {
            let password = std::env::var("STARLINGS_DASHBOARD_PASSWORD")
                .ok()
                .filter(|password| !password.is_empty())
                .or_else(|| crate::credentials::load("dashboard.basic").map(|(password, _)| password))
                .ok_or("[dashboard] basic_auth_user is set but there is no password: set STARLINGS_DASHBOARD_PASSWORD or store the credential dashboard.basic")?;
            self.basic = Some((user, password));
        }
        let oidc = &settings.oidc;
        if let Some(issuer) = oidc
            .issuer
            .as_deref()
            .map(str::trim)
            .filter(|issuer| !issuer.is_empty())
        {
            let mut options = OidcOptions {
                issuer: issuer.to_string(),
                client_id: oidc.client_id.clone().unwrap_or_default(),
                client_secret: None,
                scopes: oidc.scopes.clone(),
                allowed_emails: oidc.allowed_emails.clone(),
                allowed_domains: oidc.allowed_domains.clone(),
                allowed_subjects: oidc.allowed_subjects.clone(),
                trust_unverified_email: oidc.trust_unverified_email,
                groups_claim: oidc.groups_claim.clone(),
                allowed_groups: oidc.allowed_groups.clone(),
                session_lifetime: Duration::from_secs(oidc.session_hours.saturating_mul(3600)),
            };
            oidc::check(&options, self.public_url.as_deref())?;
            options.client_secret = Some(
                std::env::var("STARLINGS_DASHBOARD_OIDC_SECRET")
                    .ok()
                    .filter(|secret| !secret.is_empty())
                    .or_else(|| crate::credentials::load("dashboard.oidc_client_secret").map(|(secret, _)| secret))
                    .ok_or("[dashboard.oidc] needs the client secret: set STARLINGS_DASHBOARD_OIDC_SECRET or store the credential dashboard.oidc_client_secret")?,
            );
            self.oidc = Some(options);
        }
        Ok(self)
    }
}

/// The header in which a trusted proxy proves itself.
pub const PROXY_SECRET_HEADER: &str = "x-starlings-proxy-secret";
/// Shortest proxy secret accepted.
pub const MIN_PROXY_SECRET: usize = 24;

fn origin_of(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split('/').next()?.to_string();
    Some((format!("{scheme}://{host}"), host))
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

const LOGIN_PAGE: &str = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>SIGN_IN - Starlings</title><style>body{font-family:system-ui,sans-serif;max-width:22rem;margin:5rem auto;padding:0 1rem;color:#1c1c1e}label{display:block;margin:.8rem 0 .2rem}input{width:100%;padding:.5rem;box-sizing:border-box}button{margin-top:1rem;padding:.5rem 1rem}p.e{color:#b00020}</style></head><body><h1>Starlings</h1>MESSAGE<form method=\"post\" action=\"/login\"><label for=\"u\">USER_LABEL</label><input id=\"u\" name=\"user\" autocomplete=\"username\" required><label for=\"p\">PASSWORD_LABEL</label><input id=\"p\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required><button type=\"submit\">SIGN_IN</button></form></body></html>";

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
    let body = LOGIN_PAGE
        .replace("SIGN_IN", t!("Sign in"))
        .replace("USER_LABEL", t!("User"))
        .replace("PASSWORD_LABEL", t!("Password"))
        .replace(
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
    // A configuration that does not check signs nobody in.
    let oidc = options.oidc.as_ref().and_then(|oidc| {
        oidc::Oidc::new(oidc, options.public_url.as_deref())
            .map_err(|error| tracing::error!(%error, "dashboard sign-in is off"))
            .ok()
            .map(Arc::new)
    });
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let (app, options, oidc) = (Arc::clone(&app), Arc::clone(&options), oidc.clone());
        tokio::spawn(async move {
            if let Err(error) = handle(stream, peer.ip(), app, &options, oidc.as_deref()).await {
                tracing::debug!(%error, "web request ended");
            }
        });
    }
}

struct Request {
    method: String,
    path: String,
    query: String,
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
    let target = target.split('#').next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Ok(Some(Request {
        method,
        path: path.to_string(),
        query: query.to_string(),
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

fn is_plugin_page(path: &str) -> bool {
    path == "/plugins" || path.starts_with("/plugins/")
}

/// `extra` is whole header lines, each ending in CRLF.
async fn respond_with(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    cache: &str,
    extra: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n{extra}{SECURITY_HEADERS}\r\n",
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

/// Whether the request carries the configured basic credentials.
fn basic_ok(request: &Request, user: &str, password: &str) -> bool {
    request
        .header("authorization")
        .and_then(|value| value.strip_prefix("Basic "))
        .and_then(|encoded| super::pages::unbase64(encoded.trim()).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|pair| same_secret(&pair, &format!("{user}:{password}")))
}

/// The CORS lines for `origin` when it is another origin that may call.
fn cors(options: &WebOptions, origin: Option<&str>) -> String {
    match origin {
        Some(origin) if options.allowed_origins.iter().any(|allowed| allowed == origin) => format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Headers: authorization, content-type, x-starlings-token\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Max-Age: 600\r\n"
        ),
        _ => String::new(),
    }
}

async fn handle(
    mut stream: TcpStream,
    peer: IpAddr,
    app: Arc<App>,
    options: &WebOptions,
    oidc: Option<&oidc::Oidc>,
) -> std::io::Result<()> {
    let Some(request) = read_request(&mut stream).await? else {
        return error(
            &mut stream,
            "400 Bad Request",
            "malformed or oversized request",
        )
        .await;
    };
    let host = request.header("host").unwrap_or_default().to_string();
    // The proxy is its address and its secret together; never one alone.
    let from_proxy = options.trusted_proxies.contains(&peer)
        && options.proxy_secret.as_deref().is_some_and(|secret| {
            request
                .header(PROXY_SECRET_HEADER)
                .is_some_and(|given| same_secret(given.trim(), secret))
        });
    let public = options.public_url.as_deref().and_then(origin_of);
    let public_host = public.as_ref().is_some_and(|(_, public)| *public == host);
    // The host allow-list holds for proxied requests too.
    if !options.allow_remote && !public_host && !loopback_host(&host) {
        return error(
            &mut stream,
            "421 Misdirected Request",
            "use the loopback address",
        )
        .await;
    }
    let origin = request.header("origin").map(str::to_string);
    let cors = cors(options, origin.as_deref());
    if request.method == "OPTIONS" {
        return if cors.is_empty() {
            error(&mut stream, "403 Forbidden", "cross-origin request").await
        } else {
            respond_with(
                &mut stream,
                "204 No Content",
                "text/plain",
                "no-store",
                &cors,
                b"",
            )
            .await
        };
    }
    if let Some((user, password)) = &options.basic {
        if request.path != "/api/health" && !basic_ok(&request, user, password) {
            return respond_with(
                &mut stream,
                "401 Unauthorized",
                "application/json",
                "no-store",
                "WWW-Authenticate: Basic realm=\"Starlings\", charset=\"UTF-8\"\r\n",
                b"{\"error\":\"sign in\"}",
            )
            .await;
        }
    }
    if let Some(oidc) = oidc.filter(|_| request.path.starts_with("/auth/")) {
        // The cookies are the public host's; sign in there.
        if !public_host {
            return error(
                &mut stream,
                "421 Misdirected Request",
                "sign in at the public address",
            )
            .await;
        }
        let cookies = request.header("cookie");
        let answer = match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/auth/login") => oidc.login().await,
            ("GET", "/auth/callback") => oidc.callback(&request.query, cookies).await,
            ("GET" | "POST", "/auth/logout") => oidc.logout(cookies),
            _ => return error(&mut stream, "404 Not Found", "not found").await,
        };
        return respond_with(
            &mut stream,
            answer.status,
            answer.content_type,
            "no-store",
            &answer.headers,
            answer.body.as_bytes(),
        )
        .await;
    }
    let signed_in = || {
        public_host
            && oidc.is_some_and(|oidc| oidc.session_user(request.header("cookie")).is_some())
    };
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
                let own = origin == format!("http://{host}")
                    || (public_host && public.as_ref().is_some_and(|(public, _)| public == origin));
                if !own && origin != "null" {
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
                        t!("Wrong user name or password."),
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
            let by_token = request
                .header("x-starlings-token")
                .or_else(|| {
                    request
                        .header("authorization")
                        .and_then(|value| value.strip_prefix("Bearer "))
                })
                .is_some_and(|token| options.authorized(token.trim()));
            // A trusted proxy that signed the person in names them.
            let by_proxy = from_proxy
                && public_host
                && options
                    .proxy_user_header
                    .as_deref()
                    .and_then(|header| request.header(header))
                    .map(str::trim)
                    .is_some_and(|user| {
                        !user.is_empty()
                            && (options.proxy_users.is_empty()
                                || options.proxy_users.iter().any(|allowed| allowed == user))
                    });
            let by_session = !by_token && !by_proxy && signed_in();
            if !by_token && !by_proxy && !by_session {
                return error(&mut stream, "401 Unauthorized", "a valid token is required").await;
            }
            // A browser sends the cookie on its own: the call must also show
            // it comes from the dashboard's own page (its origin, or with no
            // Origin the header no form or cross-site page can send).
            if by_session {
                let proof = match origin.as_deref() {
                    Some(origin) => public.as_ref().is_some_and(|(public, _)| public == origin),
                    None => request.header(oidc::CSRF_HEADER).is_some(),
                };
                if !proof {
                    return error(&mut stream, "403 Forbidden", "cross-site request").await;
                }
            }
            if let Some(origin) = origin.as_deref() {
                let own = origin == format!("http://{host}")
                    || (public_host && public.as_ref().is_some_and(|(public, _)| public == origin));
                if !own && cors.is_empty() {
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
            stream_call(stream, app, command, args, &cors).await
        }
        // The dashboard and its plugin pages sit behind the same sign-in.
        ("GET", path)
            if (path == "/" || path == "/index.html" || is_plugin_page(path))
                && oidc.is_some()
                && public_host
                && !signed_in() =>
        {
            let location = oidc.map(oidc::Oidc::to_login).unwrap_or_default();
            respond_with(
                &mut stream,
                "302 Found",
                "text/plain",
                "no-store",
                &location,
                b"",
            )
            .await
        }
        ("GET", path) if is_plugin_page(path) => {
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
    cors: &str,
) -> std::io::Result<()> {
    let (sender, mut events) = mpsc::unbounded_channel::<Value>();
    let task = tokio::spawn(async move {
        let send = move |event: Value| {
            let _ = sender.send(event);
        };
        app.call(&command, args, &send).await
    });
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nCache-Control: no-store\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n{cors}{SECURITY_HEADERS}\r\n"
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
    fn dashboard_settings_shape_the_options() {
        let settings = crate::app::settings::DashboardSettings {
            public_url: Some("https://agent.example.com/".into()),
            allowed_origins: vec!["tauri://localhost/".into()],
            ..Default::default()
        };
        let options = WebOptions::default().with_settings(&settings).unwrap();
        // Proxy trust without a secret is a configuration error.
        let proxied = crate::app::settings::DashboardSettings {
            trusted_proxies: vec!["10.0.0.5".into()],
            trusted_proxy_user_header: Some("X-Forwarded-User".into()),
            ..settings.clone()
        };
        if std::env::var_os("STARLINGS_DASHBOARD_PROXY_SECRET").is_none() {
            let error = WebOptions::default().with_settings(&proxied).err().unwrap();
            assert!(error.contains("secret"), "{error}");
        }
        let unspecified = crate::app::settings::DashboardSettings {
            trusted_proxies: vec!["0.0.0.0".into()],
            ..Default::default()
        };
        assert!(WebOptions::default().with_settings(&unspecified).is_err());
        assert_eq!(
            origin_of(options.public_url.as_deref().unwrap()).unwrap(),
            (
                "https://agent.example.com".to_string(),
                "agent.example.com".to_string()
            )
        );
        assert!(cors(&options, Some("tauri://localhost"))
            .contains("Access-Control-Allow-Origin: tauri://localhost"));
        assert!(cors(&options, Some("https://evil.example")).is_empty());
        let bad = crate::app::settings::DashboardSettings {
            trusted_proxies: vec!["proxy.internal".into()],
            ..Default::default()
        };
        assert!(WebOptions::default().with_settings(&bad).is_err());
    }

    #[test]
    fn oidc_settings_never_open_the_door() {
        use crate::app::settings::{DashboardSettings, OidcSettings};
        let oidc = OidcSettings {
            issuer: Some("https://id.example.com".into()),
            client_id: Some("dashboard".into()),
            ..OidcSettings::default()
        };
        let with = |public_url: Option<&str>, oidc: OidcSettings| {
            WebOptions::default()
                .with_settings(&DashboardSettings {
                    public_url: public_url.map(str::to_string),
                    oidc,
                    ..DashboardSettings::default()
                })
                .err()
                .unwrap_or_default()
        };
        let public = Some("https://agent.example.com");
        assert!(with(public, oidc.clone()).contains("allowed_"));
        let listed = OidcSettings {
            allowed_emails: vec!["ada@example.com".into()],
            ..oidc
        };
        assert!(with(None, listed.clone()).contains("public_url"));
        assert!(with(Some("http://agent.example.com"), listed.clone()).contains("https"));
        let plain_issuer = OidcSettings {
            issuer: Some("http://id.example.com".into()),
            ..listed.clone()
        };
        assert!(with(public, plain_issuer).contains("issuer"));
        if std::env::var_os("STARLINGS_DASHBOARD_OIDC_SECRET").is_none()
            && crate::credentials::load("dashboard.oidc_client_secret").is_none()
        {
            assert!(with(public, listed).contains("secret"));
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
            ui_dir: Some(std::env::temp_dir()),
            ..WebOptions::default()
        };
        assert!(asset(&options, "../etc/passwd").is_none());
        assert!(asset(&options, ".hidden").is_none());
        assert!(asset(&options, "a//b").is_none());
    }
}
