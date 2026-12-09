//! OAuth 2.1 for HTTP MCP servers: the authorization code flow with PKCE
//! (S256), authorization server discovery (RFC 9728 protected resource
//! metadata, RFC 8414 / OpenID metadata), dynamic client registration
//! (RFC 7591), resource indicators (RFC 8707), and refresh.
//!
//! The operator signs in with [`start_login`] (the CLI opens the browser;
//! [`PendingLogin::finish_with_redirect`] takes a pasted redirect address
//! when the browser is on another machine) or, with no browser at all,
//! with the device flow of RFC 8628 ([`start_device_login`]);
//! the token set is kept in the [`McpSecretStore`]. When the kernel
//! connects, the bearer source sends the access token, refreshes it shortly
//! before it expires, and once more when the server answers 401.
//!
//! Every URL of a sign-in comes from the server's answers, so every request
//! (the metadata documents, registration, the token endpoint) goes through
//! the server's own egress policy: `https` only (plain `http` only to a
//! loopback IP literal the server lists), a host and port on its allow-list,
//! public addresses only unless an IP literal is listed, the deny list, and
//! the admitted addresses pinned, with no redirects or ambient proxy. A host
//! the server names that is not on its allow-list is reported as
//! [`LoginError::HostNotAllowed`] and not contacted.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::channel::BearerSource;
use super::secrets::{McpSecretStore, OAUTH_KEY};
use super::McpServerConfig;
use crate::netfilter::{EgressDenial, EgressPolicy};
use crate::process_sandbox::ProcessSandboxSettings;

/// How long a sign-in waits for the browser to come back.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// Tokens this close to expiry are refreshed before use.
const REFRESH_MARGIN_SECS: i64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_METADATA_BYTES: usize = 256 * 1024;

/// `[mcp.servers.oauth]`: sign in to an HTTP server with OAuth.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpOAuthConfig {
    /// A client registered by hand. Unset: the client registers itself
    /// (dynamic client registration) at every sign-in.
    #[serde(default)]
    pub client_id: Option<String>,
    /// Environment variable (or stored value) holding the secret of a
    /// confidential `client_id`.
    #[serde(default)]
    pub client_secret_env: Option<String>,
    /// Scopes to ask for. Empty: what the server advertises.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Fixed loopback port of the redirect URI (for a client registered
    /// with `http://127.0.0.1:<port>/callback`). Unset: any free port.
    #[serde(default)]
    pub callback_port: Option<u16>,
}

/// Tokens issued for one server, with what is needed to refresh them.
#[derive(Clone, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix seconds; unset when the server gave no lifetime.
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub scope: Option<String>,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    /// The MCP server URL the tokens were issued for.
    pub resource: String,
}

impl std::fmt::Debug for TokenSet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TokenSet")
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .field("token_endpoint", &self.token_endpoint)
            .field("resource", &self.resource)
            .finish_non_exhaustive()
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl TokenSet {
    fn expiring(&self) -> bool {
        self.expires_at
            .is_some_and(|at| at - REFRESH_MARGIN_SECS <= now())
    }

    /// Whether the access token can still be used without a refresh.
    pub fn fresh(&self) -> bool {
        !self.expiring()
    }

    /// The token set stored for `server`, if it was issued for `url`.
    pub fn load(
        store: &dyn McpSecretStore,
        server: &str,
        url: &str,
    ) -> Result<Option<Self>, String> {
        let Some(text) = store.load(server, OAUTH_KEY)? else {
            return Ok(None);
        };
        let tokens: Self = serde_json::from_str(&text)
            .map_err(|_| format!("the stored sign-in of MCP server '{server}' is damaged"))?;
        Ok((tokens.resource == url).then_some(tokens))
    }

    /// Keep this token set for `server`.
    pub fn save(&self, store: &dyn McpSecretStore, server: &str) -> Result<(), String> {
        let text = Zeroizing::new(serde_json::to_string(self).map_err(|e| e.to_string())?);
        store.store(server, OAUTH_KEY, &text)
    }
}

/// The URL a sign-in may talk to: `https`, or `http` to a loopback address.
pub(super) fn checked_url(text: &str, what: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(text).map_err(|_| format!("{what} is not a valid URL"))?;
    let loopback = url
        .host_str()
        .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
        .and_then(|host| host.parse::<std::net::IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback());
    match url.scheme() {
        "https" => Ok(url),
        "http" if loopback => Ok(url),
        _ => Err(format!(
            "{what} must use https (plain http only for a loopback address)"
        )),
    }
}

/// Why a sign-in could not proceed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginError {
    /// The server (or its authorization server) named this host, which is
    /// not on the server's allow-list. It is contacted only after the
    /// operator adds it to `allowed_hosts`.
    HostNotAllowed(String),
    /// Anything else, with the reason.
    Failed(String),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HostNotAllowed(host) => write!(
                formatter,
                "the sign-in needs {host}, which is not on the server's allowed_hosts"
            ),
            Self::Failed(reason) => formatter.write_str(reason),
        }
    }
}

impl From<String> for LoginError {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

impl From<&str> for LoginError {
    fn from(reason: &str) -> Self {
        Self::Failed(reason.to_string())
    }
}

/// Makes every request of a sign-in under the server's egress policy.
struct Fetcher {
    policy: EgressPolicy,
}

impl Fetcher {
    /// `text` as a URL the policy admits (before any name resolution).
    fn admit(&self, text: &str, what: &str) -> Result<reqwest::Url, LoginError> {
        let url = checked_url(text, what)?;
        let host = url
            .host_str()
            .ok_or_else(|| format!("{what} has no host"))?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        let port = url
            .port_or_known_default()
            .ok_or_else(|| format!("{what} has no port"))?;
        match self.policy.check_target(&host, port) {
            Ok(_) => Ok(url),
            Err(EgressDenial::NotAllowed) => Err(LoginError::HostNotAllowed(host)),
            Err(denial) => Err(LoginError::Failed(format!(
                "{what} {url} is refused by the server's egress policy: {denial}"
            ))),
        }
    }

    /// A client for `url`, pinned to the addresses the policy admits.
    async fn client(&self, url: &reqwest::Url) -> Result<reqwest::Client, LoginError> {
        super::launch::pinned_client(url, &self.policy)
            .await
            .map_err(|error| LoginError::Failed(format!("{url}: {error}")))
    }

    /// GET a JSON document; `Ok(None)` on 404 and other client errors.
    async fn get_json(&self, url: &reqwest::Url) -> Result<Option<Value>, LoginError> {
        let response = self
            .client(url)
            .await?
            .get(url.clone())
            .timeout(HTTP_TIMEOUT)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|error| format!("{url}: {}", error.without_url()))?;
        if response.status().is_client_error() {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(format!("{url}: HTTP {}", response.status()).into());
        }
        json_body(response)
            .await
            .map(Some)
            .map_err(|error| format!("{url}: {error}").into())
    }
}

async fn json_body(response: reqwest::Response) -> Result<Value, String> {
    let bytes = response
        .bytes()
        .await
        .map_err(|error| error.without_url().to_string())?;
    if bytes.len() > MAX_METADATA_BYTES {
        return Err("the answer is too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "the answer is not JSON".into())
}

/// `{origin}/.well-known/{name}{path}` for each candidate the specifications
/// name, most specific first.
fn well_known(base: &reqwest::Url, name: &str, issuer_style: bool) -> Vec<reqwest::Url> {
    let path = base.path().trim_end_matches('/');
    let mut candidates = Vec::new();
    let mut push = |text: String| {
        if let Ok(url) = base.join(&text) {
            if !candidates.contains(&url) {
                candidates.push(url);
            }
        }
    };
    if !path.is_empty() {
        push(format!("/.well-known/{name}{path}"));
        if issuer_style {
            push(format!("{path}/.well-known/{name}"));
        }
    }
    push(format!("/.well-known/{name}"));
    candidates
}

/// Endpoints of the authorization server.
#[derive(Debug, Clone)]
struct AuthorizationServer {
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    /// Where a device sign-in (RFC 8628) starts, when the server has one.
    device_authorization_endpoint: Option<String>,
    scopes: Vec<String>,
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The `resource_metadata` URL of a 401 answer's `WWW-Authenticate`.
fn resource_metadata_hint(response: &reqwest::Response) -> Option<String> {
    let header = response
        .headers()
        .get(reqwest::header::WWW_AUTHENTICATE)?
        .to_str()
        .ok()?;
    let start = header.find("resource_metadata=\"")? + "resource_metadata=\"".len();
    let end = header[start..].find('"')? + start;
    Some(header[start..end].to_string())
}

/// Find the authorization server of the MCP server at `url`.
async fn discover(
    fetcher: &Fetcher,
    url: &reqwest::Url,
) -> Result<AuthorizationServer, LoginError> {
    // An unauthenticated request: a 401 may name the metadata document.
    let probe = fetcher
        .client(url)
        .await?
        .post(url.clone())
        .timeout(HTTP_TIMEOUT)
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": super::channel::PROTOCOL_VERSION,
                "capabilities": {}, "clientInfo": {"name": "starlings", "version": env!("CARGO_PKG_VERSION")}}}))
        .send()
        .await
        .map_err(|error| format!("the MCP server could not be reached: {}", error.without_url()))?;
    let mut candidates = Vec::new();
    if let Some(hint) = resource_metadata_hint(&probe) {
        candidates.push(fetcher.admit(&hint, "the resource metadata URL")?);
    }
    candidates.extend(well_known(url, "oauth-protected-resource", false));
    let mut resource_metadata = None;
    for candidate in &candidates {
        if let Some(document) = fetcher.get_json(candidate).await? {
            resource_metadata = Some(document);
            break;
        }
    }
    let (issuer, mut scopes) = match &resource_metadata {
        Some(document) => {
            let issuer = strings(document.get("authorization_servers"))
                .into_iter()
                .next()
                .ok_or("the protected resource metadata names no authorization server")?;
            (issuer, strings(document.get("scopes_supported")))
        }
        // Servers of the 2025-03-26 revision: the MCP server's origin is
        // the authorization server.
        None => (url.origin().ascii_serialization(), Vec::new()),
    };
    let issuer_url = fetcher.admit(&issuer, "the authorization server")?;
    let mut metadata = None;
    for candidate in well_known(&issuer_url, "oauth-authorization-server", false)
        .into_iter()
        .chain(well_known(&issuer_url, "openid-configuration", true))
    {
        if let Some(document) = fetcher.get_json(&candidate).await? {
            metadata = Some(document);
            break;
        }
    }
    let field = |document: &Value, key: &str| {
        document
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let server = match metadata {
        Some(document) => {
            if let Some(stated) = field(&document, "issuer") {
                if stated.trim_end_matches('/') != issuer.trim_end_matches('/') {
                    return Err(format!(
                        "the authorization server metadata names issuer {stated}, not {issuer}"
                    )
                    .into());
                }
            }
            let methods = strings(document.get("code_challenge_methods_supported"));
            if !methods.is_empty() && !methods.iter().any(|method| method == "S256") {
                return Err("the authorization server does not support PKCE with S256".into());
            }
            if scopes.is_empty() {
                scopes = strings(document.get("scopes_supported"));
            }
            AuthorizationServer {
                authorization_endpoint: field(&document, "authorization_endpoint")
                    .ok_or("the authorization server metadata has no authorization_endpoint")?,
                token_endpoint: field(&document, "token_endpoint")
                    .ok_or("the authorization server metadata has no token_endpoint")?,
                registration_endpoint: field(&document, "registration_endpoint"),
                device_authorization_endpoint: field(&document, "device_authorization_endpoint"),
                scopes: Vec::new(),
            }
        }
        None if resource_metadata.is_none() => {
            let at = |path: &str| {
                issuer_url
                    .join(path)
                    .map(|url| url.to_string())
                    .unwrap_or_default()
            };
            AuthorizationServer {
                authorization_endpoint: at("/authorize"),
                token_endpoint: at("/token"),
                registration_endpoint: Some(at("/register")),
                device_authorization_endpoint: None,
                scopes: Vec::new(),
            }
        }
        None => {
            return Err(format!("no authorization server metadata was found for {issuer}").into())
        }
    };
    // The endpoints are hosts the server chose: each must pass the same
    // policy before the browser is sent there or anything is posted.
    fetcher.admit(&server.authorization_endpoint, "the authorization endpoint")?;
    fetcher.admit(&server.token_endpoint, "the token endpoint")?;
    if let Some(endpoint) = &server.registration_endpoint {
        fetcher.admit(endpoint, "the registration endpoint")?;
    }
    if let Some(endpoint) = &server.device_authorization_endpoint {
        fetcher.admit(endpoint, "the device authorization endpoint")?;
    }
    Ok(AuthorizationServer { scopes, ..server })
}

fn random_text() -> Result<String, String> {
    use base64::Engine;
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "no secure random numbers".to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

fn challenge(verifier: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ring::digest::digest(
        &ring::digest::SHA256,
        verifier.as_bytes(),
    ))
}

/// Why a token endpoint refused, from its JSON error answer.
fn oauth_error(status: reqwest::StatusCode, body: &Value) -> String {
    let error = body.get("error").and_then(Value::as_str).unwrap_or("");
    let description = body
        .get("error_description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let text: String = super::printable(format!("{error} {description}").trim())
        .chars()
        .take(300)
        .collect();
    if text.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {text}")
    }
}

/// POST a token request; the token set it yields, keeping `previous`
/// refresh token when the server issues no new one.
async fn token_request(
    client: &reqwest::Client,
    endpoint: &str,
    form: &[(&str, &str)],
    template: &TokenSet,
) -> Result<TokenSet, String> {
    token_post(client, endpoint, form, template)
        .await
        .map_err(|(_, message)| message)
}

/// [`token_request`], with the OAuth `error` code next to the message.
async fn token_post(
    client: &reqwest::Client,
    endpoint: &str,
    form: &[(&str, &str)],
    template: &TokenSet,
) -> Result<TokenSet, (String, String)> {
    let plain = |message: String| (String::new(), message);
    let response = client
        .post(endpoint)
        .timeout(HTTP_TIMEOUT)
        .header(reqwest::header::ACCEPT, "application/json")
        .form(form)
        .send()
        .await
        .map_err(|error| {
            plain(format!(
                "the token endpoint could not be reached: {}",
                error.without_url()
            ))
        })?;
    let status = response.status();
    let body = json_body(response).await.unwrap_or(Value::Null);
    if !status.is_success() {
        let code = body.get("error").and_then(Value::as_str).unwrap_or("");
        return Err((code.to_string(), oauth_error(status, &body)));
    }
    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| plain("the token answer has no access_token".into()))?;
    if let Some(kind) = body.get("token_type").and_then(Value::as_str) {
        if !kind.eq_ignore_ascii_case("bearer") {
            return Err(plain(format!("the token type {kind} is not supported")));
        }
    }
    Ok(TokenSet {
        access_token: access_token.to_string(),
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| template.refresh_token.clone()),
        expires_at: body
            .get("expires_in")
            .and_then(Value::as_i64)
            .map(|seconds| now() + seconds),
        scope: body
            .get("scope")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| template.scope.clone()),
        token_endpoint: template.token_endpoint.clone(),
        client_id: template.client_id.clone(),
        client_secret: template.client_secret.clone(),
        resource: template.resource.clone(),
    })
}

/// Register a public client (RFC 7591): its id and, if the server issued
/// one, its secret.
async fn register(
    fetcher: &Fetcher,
    authorization: &AuthorizationServer,
    redirect_uris: &[&str],
    grant_types: &[&str],
    scopes: &[String],
) -> Result<(String, Option<String>), LoginError> {
    let endpoint = authorization.registration_endpoint.as_deref().ok_or(
        "the authorization server offers no dynamic client registration; register a client and set oauth.client_id",
    )?;
    let mut request = serde_json::json!({
        "client_name": "Starlings",
        "redirect_uris": redirect_uris,
        "grant_types": grant_types,
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    if !scopes.is_empty() {
        request["scope"] = Value::String(scopes.join(" "));
    }
    let endpoint = fetcher.admit(endpoint, "the registration endpoint")?;
    let response = fetcher
        .client(&endpoint)
        .await?
        .post(endpoint)
        .timeout(HTTP_TIMEOUT)
        .json(&request)
        .send()
        .await
        .map_err(|error| format!("client registration failed: {}", error.without_url()))?;
    let status = response.status();
    let body = json_body(response).await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!(
            "client registration was refused: {}",
            oauth_error(status, &body)
        )
        .into());
    }
    let id = body
        .get("client_id")
        .and_then(Value::as_str)
        .ok_or("the client registration answer has no client_id")?;
    let secret = body
        .get("client_secret")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((id.to_string(), secret))
}

/// A sign-in waiting for the browser: open [`PendingLogin::url`], then
/// await [`PendingLogin::finish`].
pub struct PendingLogin {
    fetcher: Fetcher,
    listener: tokio::net::TcpListener,
    url: String,
    state: String,
    verifier: Zeroizing<String>,
    redirect_uri: String,
    template: TokenSet,
}

/// Discover the server's authorization server, register a client when none
/// is configured, and listen on the loopback redirect URI. Every request
/// goes through the server's egress policy (`settings` supplies the deny
/// list). `client_secret` is the value of `oauth.client_secret_env`, if any.
pub async fn start_login(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    client_secret: Option<&str>,
) -> Result<PendingLogin, LoginError> {
    let options = server.oauth.clone().unwrap_or_default();
    let text = server
        .url
        .as_deref()
        .ok_or("OAuth sign-in needs an HTTP server with a url")?;
    let fetcher = Fetcher {
        policy: super::launch::egress_policy(server, settings),
    };
    let url = fetcher.admit(text, "the MCP server url")?;
    let authorization = discover(&fetcher, &url).await?;
    let listener = tokio::net::TcpListener::bind((
        std::net::Ipv4Addr::LOCALHOST,
        options.callback_port.unwrap_or(0),
    ))
    .await
    .map_err(|error| {
        format!("the sign-in callback could not listen on the loopback address: {error}")
    })?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let scopes = if options.scopes.is_empty() {
        authorization.scopes.clone()
    } else {
        options.scopes.clone()
    };
    let (client_id, client_secret) = match &options.client_id {
        Some(id) => (id.clone(), client_secret.map(str::to_string)),
        None => {
            register(
                &fetcher,
                &authorization,
                &[redirect_uri.as_str()],
                &["authorization_code", "refresh_token"],
                &scopes,
            )
            .await?
        }
    };
    let state = random_text()?;
    let verifier = Zeroizing::new(random_text()?);
    let mut authorize = checked_url(
        &authorization.authorization_endpoint,
        "the authorization endpoint",
    )?;
    {
        let mut query = authorize.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("code_challenge", &challenge(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &state)
            .append_pair("resource", text);
        if !scopes.is_empty() {
            query.append_pair("scope", &scopes.join(" "));
        }
    }
    Ok(PendingLogin {
        fetcher,
        listener,
        url: authorize.to_string(),
        state,
        verifier,
        redirect_uri,
        template: TokenSet {
            access_token: String::new(),
            refresh_token: None,
            expires_at: None,
            scope: (!scopes.is_empty()).then(|| scopes.join(" ")),
            token_endpoint: authorization.token_endpoint,
            client_id,
            client_secret,
            resource: text.to_string(),
        },
    })
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>Starlings</title><body style=\"font-family:sans-serif\"><p>";

async fn answer(stream: &mut tokio::net::TcpStream, status: &str, message: &str) {
    let body = format!("{PAGE}{message}</p></body>");
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The query of a `GET /callback?...` request line, if that is what came.
async fn callback_query(stream: &mut tokio::net::TcpStream) -> Option<Vec<(String, String)>> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") && head.len() < 8192 {
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
            .await
            .ok()?
            .ok()?;
        if read == 0 {
            break;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let line = String::from_utf8_lossy(&head);
    let target = line
        .lines()
        .next()?
        .strip_prefix("GET ")?
        .split(' ')
        .next()?;
    let url = reqwest::Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    (url.path() == "/callback").then(|| url.query_pairs().into_owned().collect())
}

impl PendingLogin {
    /// The page to open in a browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The loopback redirect URI the browser comes back to.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Wait (at most `timeout`) for the browser to bring the authorization
    /// code back, then exchange it for tokens.
    pub async fn finish(self, timeout: Duration) -> Result<TokenSet, String> {
        let code = tokio::time::timeout(timeout, async {
            loop {
                let Ok((mut stream, peer)) = self.listener.accept().await else {
                    continue;
                };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let Some(query) = callback_query(&mut stream).await else {
                    answer(&mut stream, "404 Not Found", "Not found.").await;
                    continue;
                };
                let value = |key: &str| {
                    query
                        .iter()
                        .find(|(name, _)| name == key)
                        .map(|(_, value)| value.clone())
                };
                if value("state").as_deref() != Some(self.state.as_str()) {
                    // Not our request; it does not end the wait.
                    answer(&mut stream, "400 Bad Request", "This sign-in link is not the one Starlings is waiting for.").await;
                    continue;
                }
                if let Some(error) = value("error") {
                    answer(&mut stream, "200 OK", "Sign-in was not completed. You can close this window.").await;
                    let description = value("error_description").unwrap_or_default();
                    let text: String = super::printable(format!("{error} {description}").trim()).chars().take(300).collect();
                    return Err(format!("the authorization server refused the sign-in: {text}"));
                }
                if let Some(code) = value("code") {
                    answer(&mut stream, "200 OK", "Signed in to the MCP server. You can close this window and return to Starlings.").await;
                    return Ok(Zeroizing::new(code));
                }
                answer(&mut stream, "400 Bad Request", "The answer carried no authorization code.").await;
            }
        })
        .await
        .map_err(|_| format!("no sign-in arrived within {} seconds", timeout.as_secs()))??;
        self.exchange(code).await
    }

    /// Finish with what the operator pasted: the whole address the browser
    /// was sent back to (`http://127.0.0.1:<port>/callback?code=...`), or
    /// the authorization code alone. For a browser on another machine,
    /// where the loopback redirect cannot arrive.
    pub async fn finish_with_redirect(self, pasted: &str) -> Result<TokenSet, String> {
        let code = pasted_code(pasted, &self.state)?;
        self.exchange(code).await
    }

    async fn exchange(self, code: Zeroizing<String>) -> Result<TokenSet, String> {
        let endpoint = self
            .fetcher
            .admit(&self.template.token_endpoint, "the token endpoint")
            .map_err(|error| error.to_string())?;
        let client = self
            .fetcher
            .client(&endpoint)
            .await
            .map_err(|error| error.to_string())?;
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("client_id", self.template.client_id.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("resource", self.template.resource.as_str()),
        ];
        if let Some(secret) = &self.template.client_secret {
            form.push(("client_secret", secret));
        }
        token_request(
            &client,
            &self.template.token_endpoint,
            &form,
            &self.template,
        )
        .await
        .map_err(|error| format!("the authorization code could not be exchanged: {error}"))
    }
}

/// The authorization code in what the operator pasted: a redirect address
/// whose `state` must be `state`, or a bare code.
fn pasted_code(pasted: &str, state: &str) -> Result<Zeroizing<String>, String> {
    let pasted = pasted.trim();
    if pasted.is_empty() {
        return Err("nothing was pasted".into());
    }
    let address = pasted.starts_with("http://") || pasted.starts_with("https://");
    let query = match reqwest::Url::parse(pasted) {
        Ok(url) if address => url.query().unwrap_or_default().to_string(),
        _ if address => return Err("the pasted address is not a valid URL".into()),
        _ if pasted.contains("code=") => pasted.trim_start_matches('?').to_string(),
        // A bare code: its state cannot be checked, PKCE still binds it.
        _ => return Ok(Zeroizing::new(pasted.to_string())),
    };
    let value = |key: &str| {
        reqwest::Url::parse(&format!("http://127.0.0.1/?{query}"))
            .ok()?
            .query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
    };
    if let Some(error) = value("error") {
        let description = value("error_description").unwrap_or_default();
        let text: String = super::printable(format!("{error} {description}").trim())
            .chars()
            .take(300)
            .collect();
        return Err(format!(
            "the authorization server refused the sign-in: {text}"
        ));
    }
    if value("state").as_deref() != Some(state) {
        return Err(
            "the pasted address belongs to another sign-in (its state does not match)".into(),
        );
    }
    value("code")
        .filter(|code| !code.is_empty())
        .map(Zeroizing::new)
        .ok_or_else(|| "the pasted address carries no authorization code".to_string())
}

/// The grant type of a device sign-in (RFC 8628).
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// A device sign-in waiting for the operator: show
/// [`verification_uri`](Self::verification_uri) and
/// [`user_code`](Self::user_code), then await [`finish`](Self::finish).
pub struct PendingDeviceLogin {
    fetcher: Fetcher,
    device_code: Zeroizing<String>,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    interval: Duration,
    expires_in: Duration,
    template: TokenSet,
}

/// Start a device sign-in (RFC 8628): no browser on this machine and no
/// redirect are needed; the operator opens a page on any device and types a
/// short code. The authorization server must offer a device authorization
/// endpoint. Requests go through the server's egress policy, as in
/// [`start_login`].
pub async fn start_device_login(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    client_secret: Option<&str>,
) -> Result<PendingDeviceLogin, LoginError> {
    let options = server.oauth.clone().unwrap_or_default();
    let text = server
        .url
        .as_deref()
        .ok_or("OAuth sign-in needs an HTTP server with a url")?;
    let fetcher = Fetcher {
        policy: super::launch::egress_policy(server, settings),
    };
    let url = fetcher.admit(text, "the MCP server url")?;
    let authorization = discover(&fetcher, &url).await?;
    let endpoint = authorization.device_authorization_endpoint.clone().ok_or(
        "the authorization server offers no device sign-in; use `starlings mcp login` with a browser, or --paste",
    )?;
    let scopes = if options.scopes.is_empty() {
        authorization.scopes.clone()
    } else {
        options.scopes.clone()
    };
    let (client_id, client_secret) = match &options.client_id {
        Some(id) => (id.clone(), client_secret.map(str::to_string)),
        None => {
            register(
                &fetcher,
                &authorization,
                &[],
                &[DEVICE_GRANT, "refresh_token"],
                &scopes,
            )
            .await?
        }
    };
    let endpoint = fetcher.admit(&endpoint, "the device authorization endpoint")?;
    let scope = scopes.join(" ");
    let mut form = vec![("client_id", client_id.as_str()), ("resource", text)];
    if !scope.is_empty() {
        form.push(("scope", scope.as_str()));
    }
    if let Some(secret) = &client_secret {
        form.push(("client_secret", secret));
    }
    let response = fetcher
        .client(&endpoint)
        .await?
        .post(endpoint)
        .timeout(HTTP_TIMEOUT)
        .header(reqwest::header::ACCEPT, "application/json")
        .form(&form)
        .send()
        .await
        .map_err(|error| {
            format!(
                "the device sign-in could not start: {}",
                error.without_url()
            )
        })?;
    let status = response.status();
    let body = json_body(response).await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!(
            "the device sign-in was refused: {}",
            oauth_error(status, &body)
        )
        .into());
    }
    let field = |key: &str| body.get(key).and_then(Value::as_str).map(str::to_string);
    let shown = |text: String| {
        super::printable(&text)
            .chars()
            .take(500)
            .collect::<String>()
    };
    let verification_uri = field("verification_uri")
        .or_else(|| field("verification_url"))
        .ok_or("the device sign-in answer has no verification_uri")?;
    // Shown to the operator and opened by hand: it must be a web address.
    checked_url(&verification_uri, "the verification address")?;
    Ok(PendingDeviceLogin {
        fetcher,
        device_code: Zeroizing::new(
            field("device_code").ok_or("the device sign-in answer has no device_code")?,
        ),
        user_code: shown(field("user_code").ok_or("the device sign-in answer has no user_code")?),
        verification_uri: shown(verification_uri),
        verification_uri_complete: field("verification_uri_complete")
            .filter(|uri| checked_url(uri, "the verification address").is_ok())
            .map(shown),
        interval: Duration::from_secs(
            body.get("interval")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 60),
        ),
        expires_in: Duration::from_secs(
            body.get("expires_in")
                .and_then(Value::as_u64)
                .unwrap_or(600)
                .clamp(1, 3600),
        ),
        template: TokenSet {
            access_token: String::new(),
            refresh_token: None,
            expires_at: None,
            scope: (!scope.is_empty()).then_some(scope),
            token_endpoint: authorization.token_endpoint,
            client_id,
            client_secret,
            resource: text.to_string(),
        },
    })
}

impl PendingDeviceLogin {
    /// The code the operator types.
    pub fn user_code(&self) -> &str {
        &self.user_code
    }

    /// The page the operator opens, on any device.
    pub fn verification_uri(&self) -> &str {
        &self.verification_uri
    }

    /// The same page with the code filled in, when the server gives one.
    pub fn verification_uri_complete(&self) -> Option<&str> {
        self.verification_uri_complete.as_deref()
    }

    /// Ask the token endpoint, at the server's interval, until the operator
    /// has approved, refused, or the code (or `timeout`) ran out.
    pub async fn finish(self, timeout: Duration) -> Result<TokenSet, String> {
        let endpoint = self
            .fetcher
            .admit(&self.template.token_endpoint, "the token endpoint")
            .map_err(|error| error.to_string())?;
        let client = self
            .fetcher
            .client(&endpoint)
            .await
            .map_err(|error| error.to_string())?;
        let mut form = vec![
            ("grant_type", DEVICE_GRANT),
            ("device_code", self.device_code.as_str()),
            ("client_id", self.template.client_id.as_str()),
            ("resource", self.template.resource.as_str()),
        ];
        if let Some(secret) = &self.template.client_secret {
            form.push(("client_secret", secret));
        }
        let limit = timeout.min(self.expires_in);
        let mut interval = self.interval;
        tokio::time::timeout(limit, async {
            loop {
                tokio::time::sleep(interval).await;
                match token_post(
                    &client,
                    &self.template.token_endpoint,
                    &form,
                    &self.template,
                )
                .await
                {
                    Ok(tokens) => return Ok(tokens),
                    Err((code, _)) if code == "authorization_pending" => {}
                    Err((code, _)) if code == "slow_down" => {
                        interval += Duration::from_secs(5);
                    }
                    Err((code, _)) if code == "access_denied" => {
                        return Err("the sign-in was refused".to_string())
                    }
                    Err((code, _)) if code == "expired_token" => {
                        return Err("the code expired before the sign-in was approved".to_string())
                    }
                    Err((_, message)) => {
                        return Err(format!("the device sign-in failed: {message}"))
                    }
                }
            }
        })
        .await
        .map_err(|_| {
            format!(
                "the sign-in was not approved within {} seconds",
                limit.as_secs()
            )
        })?
    }
}

/// The bearer token of an OAuth server, refreshed when it is about to expire
/// or the server refuses it.
pub(crate) struct OAuthBearer {
    server: String,
    store: Arc<dyn McpSecretStore>,
    policy: EgressPolicy,
    tokens: tokio::sync::Mutex<TokenSet>,
}

impl OAuthBearer {
    /// The stored sign-in of `server`, or why there is none.
    pub(crate) fn load(
        server: &McpServerConfig,
        store: Arc<dyn McpSecretStore>,
        settings: &ProcessSandboxSettings,
    ) -> Result<Self, String> {
        let url = server.url.as_deref().unwrap_or_default();
        let tokens = TokenSet::load(store.as_ref(), &server.name, url)?.ok_or_else(|| {
            format!(
                "MCP server '{}' needs a sign-in: run `starlings mcp login {}`",
                server.name, server.name
            )
        })?;
        Ok(Self {
            server: server.name.clone(),
            store,
            policy: super::launch::egress_policy(server, settings),
            tokens: tokio::sync::Mutex::new(tokens),
        })
    }

    /// Refresh `tokens` in place and store the result.
    async fn refresh_locked(&self, tokens: &mut TokenSet) -> Result<(), String> {
        let login_again = |reason: String| {
            format!(
                "{reason}; sign in again with `starlings mcp login {}`",
                self.server
            )
        };
        // Another process may have refreshed already (refresh tokens are
        // often single-use).
        if let Some(stored) = TokenSet::load(self.store.as_ref(), &self.server, &tokens.resource)? {
            if stored.access_token != tokens.access_token && stored.fresh() {
                *tokens = stored;
                return Ok(());
            }
        }
        let refresh = tokens
            .refresh_token
            .clone()
            .map(Zeroizing::new)
            .ok_or_else(|| {
                login_again("the access token expired and there is no refresh token".into())
            })?;
        let fetcher = Fetcher {
            policy: self.policy.clone(),
        };
        let endpoint = fetcher
            .admit(&tokens.token_endpoint, "the token endpoint")
            .map_err(|error| login_again(error.to_string()))?;
        let client = fetcher
            .client(&endpoint)
            .await
            .map_err(|error| login_again(error.to_string()))?;
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
            ("client_id", tokens.client_id.as_str()),
            ("resource", tokens.resource.as_str()),
        ];
        if let Some(secret) = &tokens.client_secret {
            form.push(("client_secret", secret.as_str()));
        }
        let refreshed = match token_request(&client, &tokens.token_endpoint, &form, tokens).await {
            Ok(refreshed) => refreshed,
            Err(error) => {
                // A concurrent refresh by another process wins the race.
                if let Some(stored) =
                    TokenSet::load(self.store.as_ref(), &self.server, &tokens.resource)?
                {
                    if stored.refresh_token != tokens.refresh_token {
                        *tokens = stored;
                        return Ok(());
                    }
                }
                return Err(login_again(format!("the token refresh failed ({error})")));
            }
        };
        // The old refresh token may be spent: keep the new tokens in memory
        // even when they cannot be stored.
        *tokens = refreshed;
        if let Err(error) = tokens.save(self.store.as_ref(), &self.server) {
            tracing::warn!(server = %self.server, "the refreshed MCP sign-in could not be stored: {error}");
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl BearerSource for OAuthBearer {
    async fn token(&self) -> Result<Zeroizing<String>, String> {
        let mut tokens = self.tokens.lock().await;
        if tokens.expiring() {
            self.refresh_locked(&mut tokens).await?;
        }
        Ok(Zeroizing::new(tokens.access_token.clone()))
    }

    async fn refresh(&self, rejected: &str) -> Result<Option<Zeroizing<String>>, String> {
        let mut tokens = self.tokens.lock().await;
        if tokens.access_token == rejected {
            if tokens.refresh_token.is_none() {
                return Ok(None);
            }
            self.refresh_locked(&mut tokens).await?;
        }
        Ok(Some(Zeroizing::new(tokens.access_token.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_the_base64url_sha256_of_the_verifier() {
        // Checked against Python's hashlib and base64.urlsafe_b64encode.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r7wW1gFWFOEjXk"),
            "bwWFMyPfdG9qreDhH2lmftFx_dFeLDalzcT1gb_j68g"
        );
        let a = random_text().unwrap();
        assert_eq!(a.len(), 43);
        assert_ne!(a, random_text().unwrap());
    }

    #[test]
    fn well_known_urls_follow_the_path_insertion_rules() {
        let base = reqwest::Url::parse("https://auth.example.com/tenant/one").unwrap();
        let urls: Vec<String> = well_known(&base, "openid-configuration", true)
            .iter()
            .map(|url| url.to_string())
            .collect();
        assert_eq!(
            urls,
            [
                "https://auth.example.com/.well-known/openid-configuration/tenant/one",
                "https://auth.example.com/tenant/one/.well-known/openid-configuration",
                "https://auth.example.com/.well-known/openid-configuration",
            ]
        );
        let root = reqwest::Url::parse("https://mcp.example.com/").unwrap();
        assert_eq!(
            well_known(&root, "oauth-protected-resource", false)[0].as_str(),
            "https://mcp.example.com/.well-known/oauth-protected-resource"
        );
        assert!(checked_url("http://auth.example.com/x", "u").is_err());
        assert!(checked_url("http://127.0.0.1:9/x", "u").is_ok());
    }

    #[test]
    fn a_pasted_redirect_yields_its_code_only_for_this_sign_in() {
        let code = |pasted: &str| pasted_code(pasted, "st4te").map(|code| code.to_string());
        assert_eq!(
            code(" http://127.0.0.1:7/callback?code=abc%2F1&state=st4te ").unwrap(),
            "abc/1"
        );
        assert_eq!(code("?state=st4te&code=xyz").unwrap(), "xyz");
        assert_eq!(code("barecode").unwrap(), "barecode");
        assert!(code("http://127.0.0.1:7/callback?code=abc&state=other")
            .unwrap_err()
            .contains("another sign-in"));
        assert!(code("http://127.0.0.1:7/callback?state=st4te")
            .unwrap_err()
            .contains("no authorization code"));
        assert!(
            code("http://127.0.0.1:7/callback?error=access_denied&state=st4te")
                .unwrap_err()
                .contains("access_denied")
        );
        assert!(code("  ").is_err());
    }

    #[test]
    fn token_sets_hide_their_secrets_and_know_when_to_refresh() {
        let tokens = TokenSet {
            access_token: "secret-access".into(),
            refresh_token: Some("secret-refresh".into()),
            expires_at: Some(now() + 30),
            scope: None,
            token_endpoint: "https://auth.example.com/token".into(),
            client_id: "c".into(),
            client_secret: None,
            resource: "https://mcp.example.com/mcp".into(),
        };
        let shown = format!("{tokens:?}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(tokens.expiring());
        let mut later = tokens.clone();
        later.expires_at = Some(now() + 3600);
        assert!(later.fresh());
    }
}
