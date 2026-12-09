//! OAuth 2.0 for provider sign-in: the authorization-code flow with PKCE
//! over a loopback redirect (RFC 8252, RFC 7636), the device flow
//! (RFC 8628) and token refresh. Nothing here knows a provider: an
//! [`Endpoint`] says where to go.

use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Which flow a sign-in uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Flow {
    /// Authorization code with PKCE; the browser returns to a loopback
    /// address.
    Pkce,
    /// Device flow: a code typed on another device.
    Device,
    /// Authorization code with PKCE whose exchange returns an API key
    /// (`callback_url` and a JSON exchange instead of the standard form).
    KeyExchange,
    /// A code typed on another device, bound with PKCE, polled with the
    /// user code (`urn:ietf:params:oauth:grant-type:user_code`; MiniMax).
    UserCode,
}

impl std::str::FromStr for Flow {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pkce" => Ok(Self::Pkce),
            "device" => Ok(Self::Device),
            "key-exchange" | "key_exchange" => Ok(Self::KeyExchange),
            "user-code" | "user_code" => Ok(Self::UserCode),
            other => Err(format!(
                "unknown flow '{other}' (expected pkce, device, user_code or key_exchange)"
            )),
        }
    }
}

/// Where a provider's OAuth server is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub flow: Flow,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub authorize_url: String,
    pub token_url: String,
    pub device_url: String,
    pub scopes: Vec<String>,
    /// Fixed loopback port of the redirect; 0 picks a free one.
    pub redirect_port: u16,
    /// Path of the redirect address (`/callback`).
    pub redirect_path: String,
    /// Bind the device flow with PKCE: a challenge with the device request
    /// and the verifier with each poll (Qwen).
    pub device_pkce: bool,
}

/// What a sign-in yields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Unix seconds. `None` does not expire (an API key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl TokenSet {
    /// True when the access token is expired or will be within `margin`.
    pub fn expires_within(&self, margin: Duration) -> bool {
        self.expires_at.is_some_and(|at| {
            at <= chrono::Utc::now().timestamp() + i64::try_from(margin.as_secs()).unwrap_or(0)
        })
    }

    /// A claim of the id token's payload. The token is not verified: it
    /// came from the provider over TLS and is only read for an account id.
    pub fn id_claim(&self, pointer: &str) -> Option<String> {
        let payload = self.id_token.as_deref()?.split('.').nth(1)?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload.trim_end_matches('='))
            .ok()?;
        let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        claims.pointer(pointer)?.as_str().map(str::to_string)
    }
}

/// Percent-encode a query or form component.
pub fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let hex = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => match (hex(bytes[index + 1]), hex(bytes[index + 2]))
            {
                (Some(high), Some(low)) => {
                    out.push(high * 16 + low);
                    index += 2;
                }
                _ => out.push(b'%'),
            },
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The parameters of a query string.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

pub(crate) fn random_token(bytes: usize) -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut buffer = vec![0u8; bytes];
    ring::rand::SystemRandom::new()
        .fill(&mut buffer)
        .map_err(|_| "the system random source failed".to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buffer))
}

/// The S256 challenge of a PKCE verifier.
pub fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()).as_ref())
}

/// A fresh PKCE verifier and its challenge.
pub fn pkce_pair() -> Result<(String, String), String> {
    let verifier = random_token(48)?;
    let challenge = challenge(&verifier);
    Ok((verifier, challenge))
}

/// The address the browser is sent to.
pub fn authorize_url(endpoint: &Endpoint, redirect: &str, state: &str, challenge: &str) -> String {
    let separator = if endpoint.authorize_url.contains('?') {
        '&'
    } else {
        '?'
    };
    if endpoint.flow == Flow::KeyExchange {
        return format!(
            "{}{separator}callback_url={}&code_challenge={}&code_challenge_method=S256",
            endpoint.authorize_url,
            encode(redirect),
            encode(challenge)
        );
    }
    let mut url = format!(
        "{}{separator}response_type=code&client_id={}&redirect_uri={}&state={}&code_challenge={}&code_challenge_method=S256",
        endpoint.authorize_url,
        encode(&endpoint.client_id),
        encode(redirect),
        encode(state),
        encode(challenge)
    );
    if !endpoint.scopes.is_empty() {
        url.push_str(&format!("&scope={}", encode(&endpoint.scopes.join(" "))));
    }
    url
}

/// When a token reply's access token expires: `expires_in` seconds, or
/// `expired_in` (an absolute time in milliseconds, or seconds from now).
fn expires_at(json: &serde_json::Value) -> Option<i64> {
    let now = chrono::Utc::now().timestamp();
    if let Some(seconds) = json["expires_in"].as_i64() {
        return Some(now + seconds);
    }
    let expired = json["expired_in"].as_i64()?;
    Some(if expired > now * 500 {
        expired / 1000
    } else {
        now + expired
    })
}

fn token_set(json: &serde_json::Value, previous_refresh: Option<&str>) -> Result<TokenSet, String> {
    if let Some(error) = json["error"].as_str() {
        let detail = json["error_description"].as_str().unwrap_or_default();
        return Err(format!("{error} {detail}").trim().to_string());
    }
    // A key exchange answers `{"key": ...}`.
    let access_token = json["access_token"]
        .as_str()
        .or_else(|| json["key"].as_str())
        .filter(|token| !token.is_empty())
        .ok_or("the token reply has no access token")?
        .to_string();
    Ok(TokenSet {
        access_token,
        refresh_token: json["refresh_token"]
            .as_str()
            .or(previous_refresh)
            .map(str::to_string),
        expires_at: expires_at(json),
        id_token: json["id_token"].as_str().map(str::to_string),
        scope: json["scope"].as_str().map(str::to_string),
    })
}

async fn post_form(
    client: &reqwest::Client,
    url: &str,
    form: &[(&str, &str)],
) -> Result<serde_json::Value, String> {
    let body = form
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let response = client
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("accept", "application/json")
        .body(body)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|error| format!("cannot reach {url}: {}", error.without_url()))?;
    let status = response.status();
    let text = response.text().await.map_err(|error| error.to_string())?;
    // An OAuth error is a JSON body with a 400: the caller reads `error`.
    serde_json::from_str(&text).map_err(|_| format!("{url} answered HTTP {status} without JSON"))
}

fn with_client<'a>(endpoint: &'a Endpoint, form: &mut Vec<(&'a str, &'a str)>) {
    form.push(("client_id", &endpoint.client_id));
    if let Some(secret) = &endpoint.client_secret {
        form.push(("client_secret", secret));
    }
}

/// Exchange an authorization code for tokens.
pub async fn exchange_code(
    endpoint: &Endpoint,
    code: &str,
    verifier: &str,
    redirect: &str,
) -> Result<TokenSet, String> {
    let client = reqwest::Client::new();
    if endpoint.flow == Flow::KeyExchange {
        let response = client
            .post(&endpoint.token_url)
            .json(&serde_json::json!({
                "code": code, "code_verifier": verifier, "code_challenge_method": "S256"
            }))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|error| format!("cannot reach the provider: {}", error.without_url()))?;
        let status = response.status();
        let json: serde_json::Value = response
            .json()
            .await
            .map_err(|_| format!("the provider answered HTTP {status} without JSON"))?;
        if !status.is_success() {
            return Err(format!("the provider refused the code (HTTP {status})"));
        }
        return token_set(&json, None);
    }
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect),
        ("code_verifier", verifier),
    ];
    with_client(endpoint, &mut form);
    token_set(&post_form(&client, &endpoint.token_url, &form).await?, None)
}

/// A new access token from a refresh token. A provider that does not
/// rotate the refresh token keeps the old one.
pub async fn refresh(endpoint: &Endpoint, refresh_token: &str) -> Result<TokenSet, String> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    with_client(endpoint, &mut form);
    let client = reqwest::Client::new();
    token_set(
        &post_form(&client, &endpoint.token_url, &form).await?,
        Some(refresh_token),
    )
}

/// What the person is told during a sign-in.
pub trait Prompt: Send {
    /// Show `url`, to be opened in a browser.
    fn open(&mut self, url: &str);
    /// Show the device code to type at `url`.
    fn device(&mut self, url: &str, code: &str);
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Starlings</title>\
<body style=\"font-family:sans-serif;margin:3em\"><h2>Signed in</h2>\
<p>You can close this tab and return to the terminal.</p>";
const FAILED_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Starlings</title>\
<body style=\"font-family:sans-serif;margin:3em\"><h2>Sign-in failed</h2>\
<p>Return to the terminal for details.</p>";

/// Wait for the browser to return to the loopback listener with `state`
/// and give the query of that request. Any other request (another path, a
/// missing or wrong state) is answered 404 and the wait goes on, so no
/// other local page or process can end the sign-in or supply its own code.
async fn await_redirect(
    listener: &tokio::net::TcpListener,
    redirect_path: &str,
    state: &str,
) -> Result<Vec<(String, String)>, String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|error| error.to_string())?;
        let mut buffer = vec![0u8; 8192];
        let mut read = 0;
        while read < buffer.len() {
            match stream.read(&mut buffer[read..]).await {
                Ok(0) | Err(_) => break,
                Ok(count) => read += count,
            }
            if buffer[..read].windows(2).any(|pair| pair == b"\r\n") {
                break;
            }
        }
        let request = String::from_utf8_lossy(&buffer[..read]);
        let target = request.split_whitespace().nth(1).unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let query = parse_query(query);
        let relevant = path == redirect_path
            && query
                .iter()
                .any(|(name, value)| name == "state" && value == state)
            && query
                .iter()
                .any(|(name, _)| name == "code" || name == "error");
        let (status, page) = match relevant {
            false => ("404 Not Found", ""),
            true if query.iter().any(|(name, _)| name == "error") => ("200 OK", FAILED_PAGE),
            true => ("200 OK", DONE_PAGE),
        };
        let _ = stream
            .write_all(
                format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{page}",
                    page.len()
                )
                .as_bytes(),
            )
            .await;
        let _ = stream.shutdown().await;
        if relevant {
            return Ok(query);
        }
    }
}

async fn limited<T>(
    timeout: Duration,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if timeout.is_zero() {
        return work.await;
    }
    tokio::time::timeout(timeout, work)
        .await
        .unwrap_or_else(|_| Err("the sign-in was not finished in time".into()))
}

/// Run the authorization-code flow: listen on loopback, send the person to
/// the provider, check the state that comes back and exchange the code.
/// `timeout` zero waits without limit.
pub async fn authorization_code(
    endpoint: &Endpoint,
    prompt: &mut dyn Prompt,
    timeout: Duration,
) -> Result<TokenSet, String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", endpoint.redirect_port))
        .await
        .map_err(|error| {
            format!(
                "cannot listen on 127.0.0.1:{} for the sign-in redirect: {error}",
                endpoint.redirect_port
            )
        })?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let (verifier, challenge) = pkce_pair()?;
    let state = random_token(24)?;
    let mut redirect = format!("http://localhost:{port}{}", endpoint.redirect_path);
    if endpoint.flow == Flow::KeyExchange {
        // This flow has no state parameter: the nonce rides in the
        // callback address, whose query the provider keeps.
        redirect = format!("{redirect}?state={}", encode(&state));
    }
    prompt.open(&authorize_url(endpoint, &redirect, &state, &challenge));
    let query = limited(
        timeout,
        await_redirect(&listener, &endpoint.redirect_path, &state),
    )
    .await?;
    let get = |name: &str| {
        query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    if let Some(error) = get("error") {
        return Err(format!(
            "the provider refused the sign-in: {error} {}",
            get("error_description").unwrap_or_default()
        )
        .trim()
        .to_string());
    }
    let code = get("code").ok_or("the sign-in reply has no code")?;
    exchange_code(endpoint, code, &verifier, &redirect).await
}

/// Run the device flow: ask for a code, show it, and poll until the person
/// has approved it, refused it or it expired. [`Flow::UserCode`] is the same
/// with PKCE, a state and the user code as the polling identity.
pub async fn device_flow(
    endpoint: &Endpoint,
    prompt: &mut dyn Prompt,
    timeout: Duration,
) -> Result<TokenSet, String> {
    let client = reqwest::Client::new();
    let user_code_flow = endpoint.flow == Flow::UserCode;
    let pkce = (endpoint.device_pkce || user_code_flow)
        .then(pkce_pair)
        .transpose()?;
    let state = random_token(16)?;
    let scope = endpoint.scopes.join(" ");
    let mut form = vec![("scope", scope.as_str())];
    if let Some((_, challenge)) = &pkce {
        form.extend([
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ]);
    }
    if user_code_flow {
        form.extend([("response_type", "code"), ("state", state.as_str())]);
    }
    with_client(endpoint, &mut form);
    let started = post_form(&client, &endpoint.device_url, &form).await?;
    if let Some(error) = started["error"].as_str() {
        return Err(format!("the provider refused the device request: {error}"));
    }
    if user_code_flow && started["state"].as_str() != Some(state.as_str()) {
        return Err("the device reply does not belong to this request (state mismatch)".into());
    }
    let user_code = started["user_code"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let device_code = match started["device_code"].as_str() {
        Some(code) => code.to_string(),
        None if user_code_flow && !user_code.is_empty() => user_code.clone(),
        None => return Err("the device reply has no device_code".into()),
    };
    let url = started["verification_uri_complete"]
        .as_str()
        .or_else(|| started["verification_uri"].as_str())
        .or_else(|| started["verification_url"].as_str())
        .ok_or("the device reply has no verification address")?;
    prompt.device(url, &user_code);
    // The user-code flow gives its interval in milliseconds.
    let interval = started["interval"].as_u64().unwrap_or(5);
    let mut interval = if user_code_flow {
        Duration::from_millis(interval.max(2000))
    } else {
        Duration::from_secs(interval.max(1))
    };
    let poll = async {
        loop {
            tokio::time::sleep(interval).await;
            let mut form = if user_code_flow {
                vec![
                    ("grant_type", "urn:ietf:params:oauth:grant-type:user_code"),
                    ("user_code", device_code.as_str()),
                ]
            } else {
                vec![
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", device_code.as_str()),
                ]
            };
            if let Some((verifier, _)) = &pkce {
                form.push(("code_verifier", verifier.as_str()));
            }
            with_client(endpoint, &mut form);
            let reply = post_form(&client, &endpoint.token_url, &form).await?;
            match (reply["error"].as_str(), reply["status"].as_str()) {
                (Some("authorization_pending"), _) | (None, Some("pending")) => {}
                (Some("slow_down"), _) => interval += Duration::from_secs(5),
                (Some("expired_token"), _) => {
                    return Err("the device code expired before it was approved".into())
                }
                (Some("access_denied"), _) | (None, Some("error")) => {
                    return Err("the sign-in was refused".into())
                }
                _ => return token_set(&reply, None),
            }
        }
    };
    let expires = started["expires_in"]
        .as_u64()
        .map(Duration::from_secs)
        .or_else(|| {
            let at = expires_at(&serde_json::json!({"expired_in": started["expired_in"]}))?;
            u64::try_from(at - chrono::Utc::now().timestamp())
                .ok()
                .map(Duration::from_secs)
        });
    let limit = match (timeout.is_zero(), expires) {
        (true, Some(expires)) => expires,
        (true, None) => Duration::ZERO,
        (false, Some(expires)) => timeout.min(expires),
        (false, None) => timeout,
    };
    limited(limit, poll).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[derive(Default)]
    struct Recorder {
        opened: Option<tokio::sync::oneshot::Sender<String>>,
        device: Vec<(String, String)>,
    }

    impl Prompt for Recorder {
        fn open(&mut self, url: &str) {
            if let Some(sender) = self.opened.take() {
                let _ = sender.send(url.to_string());
            }
        }
        fn device(&mut self, url: &str, code: &str) {
            self.device.push((url.to_string(), code.to_string()));
        }
    }

    fn endpoint(server: &str, flow: Flow) -> Endpoint {
        Endpoint {
            flow,
            client_id: "client-1".into(),
            client_secret: None,
            authorize_url: format!("{server}/authorize"),
            token_url: format!("{server}/token"),
            device_url: format!("{server}/device"),
            scopes: vec!["openid".into(), "inference".into()],
            redirect_port: 0,
            redirect_path: "/callback".into(),
            device_pkce: false,
        }
    }

    /// Answers the user-code request with the state it was sent, as the
    /// server does.
    struct EchoState;

    impl wiremock::Respond for EchoState {
        fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
            let body = String::from_utf8_lossy(&request.body).into_owned();
            let state = parse_query(&body)
                .into_iter()
                .find(|(name, _)| name == "state")
                .map(|(_, value)| value)
                .unwrap_or_default();
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "user_code": "MM-42", "verification_uri": "https://provider.example/verify",
                "expired_in": 600, "interval": 2000, "state": state
            }))
        }
    }

    #[tokio::test]
    async fn the_user_code_flow_binds_pkce_and_polls_until_success() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device"))
            .and(body_string_contains("code_challenge_method=S256"))
            .and(body_string_contains("response_type=code"))
            .respond_with(EchoState)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("user_code=MM-42"))
            .and(body_string_contains("code_verifier="))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": "pending"})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let in_an_hour_ms = (chrono::Utc::now().timestamp() + 3600) * 1000;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains(
                "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Auser_code",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": "success", "access_token": "mm-access", "refresh_token": "mm-refresh",
                "expired_in": in_an_hour_ms
            })))
            .mount(&server)
            .await;
        let mut prompt = Recorder::default();
        let tokens = device_flow(
            &endpoint(&server.uri(), Flow::UserCode),
            &mut prompt,
            Duration::from_secs(30),
        )
        .await
        .unwrap();
        assert_eq!(
            prompt.device,
            [(
                "https://provider.example/verify".to_string(),
                "MM-42".to_string()
            )]
        );
        assert_eq!(tokens.access_token, "mm-access");
        assert_eq!(tokens.refresh_token.as_deref(), Some("mm-refresh"));
        assert!(!tokens.expires_within(Duration::from_secs(3000)));
        assert!(tokens.expires_within(Duration::from_secs(4000)));
    }

    #[tokio::test]
    async fn a_device_flow_with_pkce_sends_the_challenge_then_the_verifier() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device"))
            .and(body_string_contains("code_challenge="))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "device_code": "dev-q", "user_code": "Q-1",
                "verification_uri_complete": "https://provider.example/q?code=Q-1",
                "interval": 1, "expires_in": 60
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("device_code=dev-q"))
            .and(body_string_contains("code_verifier="))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "q-access", "expires_in": 3600
            })))
            .expect(1)
            .mount(&server)
            .await;
        let endpoint = Endpoint {
            device_pkce: true,
            ..endpoint(&server.uri(), Flow::Device)
        };
        let tokens = device_flow(&endpoint, &mut Recorder::default(), Duration::from_secs(30))
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "q-access");
    }

    #[test]
    fn the_challenge_is_the_rfc_7636_example() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let (verifier, expected) = pkce_pair().unwrap();
        assert_eq!(challenge(&verifier), expected);
        assert!(verifier.len() >= 43);
        assert_eq!(
            parse_query("code=a%2Fb&state=x+y"),
            vec![
                ("code".into(), "a/b".into()),
                ("state".into(), "x y".into())
            ]
        );
    }

    /// The whole browser flow against a mock provider: the authorize
    /// address carries the challenge, the redirect is checked against the
    /// state, and the exchange sends the verifier.
    #[tokio::test]
    async fn the_code_flow_checks_state_and_exchanges_the_code_with_its_verifier() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=authorization_code"))
            .and(body_string_contains("code=the-code"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "access-1", "refresh_token": "refresh-1", "expires_in": 3600
            })))
            .mount(&server)
            .await;
        let endpoint = endpoint(&server.uri(), Flow::Pkce);
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let browser = tokio::spawn(async move {
            let url: String = receiver.await.unwrap();
            let query = parse_query(url.split_once('?').unwrap().1);
            let get = |name: &str| {
                query
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.clone())
                    .unwrap()
            };
            assert_eq!(get("client_id"), "client-1");
            assert_eq!(get("code_challenge_method"), "S256");
            assert_eq!(get("scope"), "openid inference");
            let redirect = get("redirect_uri");
            // Requests without the state, with another one or on another
            // path are ignored; the wait goes on to the right one.
            for stray in [
                format!("{redirect}?code=stolen&state=other"),
                format!("{redirect}?code=stolen"),
                format!("{redirect}?error=access_denied"),
                redirect.replace("/callback", "/other") + "?code=stolen",
            ] {
                let status = reqwest::get(stray).await.unwrap().status();
                assert_eq!(status, 404);
            }
            reqwest::get(format!("{redirect}?code=the-code&state={}", get("state")))
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        });
        let mut prompt = Recorder {
            opened: Some(sender),
            ..Recorder::default()
        };
        let tokens = authorization_code(&endpoint, &mut prompt, Duration::from_secs(20))
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "access-1");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh-1"));
        assert!(!tokens.expires_within(Duration::from_secs(300)));
        assert!(tokens.expires_within(Duration::from_secs(4000)));
        assert!(browser.await.unwrap().contains("Signed in"));
        let exchange = &server.received_requests().await.unwrap()[0];
        let body = String::from_utf8_lossy(&exchange.body).into_owned();
        let verifier = parse_query(&body)
            .into_iter()
            .find(|(name, _)| name == "code_verifier")
            .unwrap()
            .1;
        assert!(verifier.len() >= 43);
    }

    #[tokio::test]
    async fn a_reply_with_another_state_never_ends_the_wait() {
        let endpoint = endpoint("http://127.0.0.1:9", Flow::Pkce);
        let (sender, receiver) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let url: String = receiver.await.unwrap();
            let query = parse_query(url.split_once('?').unwrap().1);
            let redirect = &query
                .iter()
                .find(|(key, _)| key == "redirect_uri")
                .unwrap()
                .1;
            let _ = reqwest::get(format!("{redirect}?code=stolen&state=other")).await;
        });
        let mut prompt = Recorder {
            opened: Some(sender),
            ..Recorder::default()
        };
        let error = authorization_code(&endpoint, &mut prompt, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(error.contains("not finished in time"), "{error}");
    }

    /// The key exchange carries a nonce in its callback address: a callback
    /// without it is ignored, and only the provider's return with it is
    /// exchanged.
    #[tokio::test]
    async fn the_key_exchange_requires_the_nonce_in_its_callback() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("\"code\":\"the-code\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "sk-or-key"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let endpoint = endpoint(&server.uri(), Flow::KeyExchange);
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let browser = tokio::spawn(async move {
            let url: String = receiver.await.unwrap();
            let query = parse_query(url.split_once('?').unwrap().1);
            let callback = query
                .iter()
                .find(|(key, _)| key == "callback_url")
                .unwrap()
                .1
                .clone();
            let (base, nonce) = callback.split_once("?state=").expect("a nonce");
            assert!(nonce.len() >= 24);
            for stray in [
                format!("{base}?code=stolen"),
                format!("{base}?state=guess&code=stolen"),
            ] {
                assert_eq!(reqwest::get(stray).await.unwrap().status(), 404);
            }
            reqwest::get(format!("{callback}&code=the-code"))
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        });
        let mut prompt = Recorder {
            opened: Some(sender),
            ..Recorder::default()
        };
        let tokens = authorization_code(&endpoint, &mut prompt, Duration::from_secs(20))
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "sk-or-key");
        assert!(browser.await.unwrap().contains("Signed in"));
    }

    #[tokio::test]
    async fn the_device_flow_polls_until_approved_and_refresh_keeps_the_refresh_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "device_code": "dev-1", "user_code": "WXYZ-1234",
                "verification_uri": "https://provider.example/activate",
                "interval": 1, "expires_in": 60
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("device_code=dev-1"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(serde_json::json!({"error": "authorization_pending"})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("device_code=dev-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "access-d", "refresh_token": "refresh-d", "expires_in": 10
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains("grant_type=refresh_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "access-2", "expires_in": 3600
            })))
            .mount(&server)
            .await;
        let endpoint = endpoint(&server.uri(), Flow::Device);
        let mut prompt = Recorder::default();
        let tokens = device_flow(&endpoint, &mut prompt, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(
            prompt.device,
            vec![(
                "https://provider.example/activate".into(),
                "WXYZ-1234".into()
            )]
        );
        assert_eq!(tokens.access_token, "access-d");
        assert!(tokens.expires_within(Duration::from_secs(300)));
        let renewed = refresh(&endpoint, tokens.refresh_token.as_deref().unwrap())
            .await
            .unwrap();
        assert_eq!(renewed.access_token, "access-2");
        assert_eq!(renewed.refresh_token.as_deref(), Some("refresh-d"));
    }

    #[tokio::test]
    async fn a_key_exchange_sends_json_and_returns_a_key_that_does_not_expire() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"key": "sk-or-1"})),
            )
            .mount(&server)
            .await;
        let endpoint = endpoint(&server.uri(), Flow::KeyExchange);
        let url = authorize_url(&endpoint, "http://localhost:1/callback", "s", "c");
        assert!(url.contains("callback_url=http%3A%2F%2Flocalhost%3A1%2Fcallback"));
        assert!(!url.contains("client_id"));
        let tokens = exchange_code(&endpoint, "code-1", "verifier-1", "unused")
            .await
            .unwrap();
        assert_eq!(tokens.access_token, "sk-or-1");
        assert_eq!(tokens.expires_at, None);
        let body: serde_json::Value =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        assert_eq!(body["code_verifier"], "verifier-1");
    }

    #[test]
    fn an_id_token_claim_is_read() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"https://api.example/auth":{"account_id":"acct-7"}}"#);
        let tokens = TokenSet {
            id_token: Some(format!("e30.{payload}.sig")),
            ..TokenSet::default()
        };
        assert_eq!(
            tokens
                .id_claim("/https:~1~1api.example~1auth/account_id")
                .as_deref(),
            Some("acct-7")
        );
    }
}
