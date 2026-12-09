//! OpenID Connect sign-in for the web dashboard: the authorization-code
//! flow with PKCE, `state` and `nonce`. The ID token is checked against the
//! issuer's published keys (RS256/384/512, PS256, ES256/384), its issuer,
//! audience, times and nonce, then against the allow-list; a signed-in
//! browser holds a random session id in an HttpOnly cookie, and the server
//! keeps the session (by the id's digest) with its expiry.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};

use super::{loopback_host, origin_of, same_secret};
use crate::auth::oauth::{parse_query, pkce_pair, random_token};

/// The cookie that holds a signed-in browser's session id.
pub const SESSION_COOKIE: &str = "starlings_session";
/// The header the dashboard's own pages send with a cookie-signed call.
pub const CSRF_HEADER: &str = "x-starlings-csrf";
const STATE_COOKIE: &str = "starlings_oidc_state";
/// Clock skew allowed on `exp` and `iat`.
const SKEW: i64 = 60;
const LOGIN_TTL: Duration = Duration::from_secs(600);
const PROVIDER_TTL: Duration = Duration::from_secs(3600);
const MAX_PENDING: usize = 10_000;

/// `[dashboard.oidc]` as the server uses it.
#[derive(Clone)]
pub struct OidcOptions {
    /// The issuer; `<issuer>/.well-known/openid-configuration` describes it.
    pub issuer: String,
    pub client_id: String,
    /// Sent to the token endpoint (`client_secret_basic`, or
    /// `client_secret_post` when the issuer supports only that).
    pub client_secret: Option<String>,
    /// Scopes asked for; `openid` is always among them.
    pub scopes: Vec<String>,
    pub allowed_emails: Vec<String>,
    /// Email domains (`example.com`) whose verified addresses may sign in.
    pub allowed_domains: Vec<String>,
    /// `sub` claims that may sign in.
    pub allowed_subjects: Vec<String>,
    /// Match `email` even when the token does not say it is verified
    /// (`email_verified` missing or false). Off: an issuer that lets people
    /// register any address could otherwise sign in a stranger.
    pub trust_unverified_email: bool,
    /// The claim that lists a user's groups.
    pub groups_claim: String,
    /// When set, the user must also be in one of these groups.
    pub allowed_groups: Vec<String>,
    pub session_lifetime: Duration,
}

impl Default for OidcOptions {
    fn default() -> Self {
        Self {
            issuer: String::new(),
            client_id: String::new(),
            client_secret: None,
            scopes: vec!["openid".into(), "email".into(), "profile".into()],
            allowed_emails: Vec::new(),
            allowed_domains: Vec::new(),
            allowed_subjects: Vec::new(),
            trust_unverified_email: false,
            groups_claim: "groups".into(),
            allowed_groups: Vec::new(),
            session_lifetime: Duration::from_secs(12 * 3600),
        }
    }
}

fn https_or_loopback(url: &str) -> bool {
    url.starts_with("https://")
        || (url.starts_with("http://")
            && origin_of(url).is_some_and(|(_, host)| loopback_host(&host)))
}

/// Whether the options can serve: a `public_url` for the redirect (https
/// unless on a loopback host), an https issuer, a client id and an
/// allow-list, so that no configuration lets anyone with an account in.
pub fn check(options: &OidcOptions, public_url: Option<&str>) -> Result<(), String> {
    let public_url = public_url.ok_or("[dashboard.oidc] needs [dashboard] public_url: the redirect address is <public_url>/auth/callback")?;
    if !https_or_loopback(public_url) {
        return Err(
            "[dashboard.oidc] needs an https public_url (http only on a loopback host)".into(),
        );
    }
    if !https_or_loopback(&options.issuer) {
        return Err("[dashboard.oidc] issuer must be an https address".into());
    }
    if options.client_id.trim().is_empty() {
        return Err("[dashboard.oidc] needs client_id".into());
    }
    if options.allowed_emails.is_empty()
        && options.allowed_domains.is_empty()
        && options.allowed_subjects.is_empty()
        && options.allowed_groups.is_empty()
    {
        return Err("[dashboard.oidc] needs allowed_emails, allowed_domains, allowed_subjects or allowed_groups: without one anyone with an account at the issuer could sign in".into());
    }
    if options.session_lifetime.is_zero() {
        return Err("[dashboard.oidc] session_hours must be more than 0".into());
    }
    Ok(())
}

#[derive(Clone)]
struct Provider {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    basic_auth: bool,
    keys: Vec<Value>,
    fetched: Instant,
    keys_fetched: Instant,
}

struct Pending {
    nonce: String,
    verifier: String,
    started: Instant,
}

struct Session {
    user: String,
    expires: Instant,
}

/// What a sign-in route answers.
pub(super) struct Answer {
    pub status: &'static str,
    pub content_type: &'static str,
    /// Whole header lines, each ending in CRLF.
    pub headers: String,
    pub body: String,
}

/// The sign-in state of one server.
pub(super) struct Oidc {
    options: OidcOptions,
    issuer: String,
    base: String,
    secure: bool,
    http: reqwest::Client,
    provider: tokio::sync::Mutex<Option<Provider>>,
    pending: Mutex<HashMap<Vec<u8>, Pending>>,
    sessions: Mutex<HashMap<Vec<u8>, Session>>,
}

/// Sessions and logins are kept by digest, so a lookup reveals nothing of
/// the secret through timing.
fn digest(secret: &str) -> Vec<u8> {
    ring::digest::digest(&ring::digest::SHA256, secret.as_bytes())
        .as_ref()
        .to_vec()
}

fn unb64(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .ok()
}

/// The value of cookie `name` in a `Cookie` header.
pub(super) fn cookie<'a>(header: Option<&'a str>, name: &str) -> Option<&'a str> {
    header?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.trim())
}

fn refuse(status: &'static str, message: &str) -> Answer {
    Answer {
        status,
        content_type: "application/json",
        headers: format!("Set-Cookie: {STATE_COOKIE}=; Path=/auth/callback; Max-Age=0; HttpOnly; SameSite=Lax\r\n"),
        body: json!({ "error": message }).to_string(),
    }
}

impl Oidc {
    pub fn new(options: &OidcOptions, public_url: Option<&str>) -> Result<Self, String> {
        check(options, public_url)?;
        let base = public_url
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_string();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            options: options.clone(),
            issuer: options.issuer.trim_end_matches('/').to_string(),
            secure: base.starts_with("https://"),
            base,
            http,
            provider: tokio::sync::Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
        })
    }

    fn set_cookie(&self, name: &str, value: &str, path: &str, max_age: u64) -> String {
        let secure = if self.secure { "; Secure" } else { "" };
        format!("Set-Cookie: {name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}\r\n")
    }

    /// A redirect to the start of the sign-in.
    pub fn to_login(&self) -> String {
        format!("Location: {}/auth/login\r\n", self.base)
    }

    /// `GET /auth/login`: send the browser to the issuer.
    pub async fn login(&self) -> Answer {
        let provider = match self.provider(false).await {
            Ok(provider) => provider,
            Err(error) => return refuse("502 Bad Gateway", &error),
        };
        let (Ok(state), Ok(nonce), Ok((verifier, challenge))) =
            (random_token(32), random_token(32), pkce_pair())
        else {
            return refuse(
                "500 Internal Server Error",
                "the system random source failed",
            );
        };
        {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending.retain(|_, login| login.started.elapsed() < LOGIN_TTL);
            if pending.len() >= MAX_PENDING {
                return refuse("503 Service Unavailable", "too many sign-ins in progress");
            }
            pending.insert(
                digest(&state),
                Pending {
                    nonce: nonce.clone(),
                    verifier,
                    started: Instant::now(),
                },
            );
        }
        let Ok(mut url) = reqwest::Url::parse(&provider.authorization_endpoint) else {
            return refuse(
                "502 Bad Gateway",
                "the issuer's authorization endpoint is not an address",
            );
        };
        let mut scopes = self.options.scopes.clone();
        if !scopes.iter().any(|scope| scope == "openid") {
            scopes.insert(0, "openid".into());
        }
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.options.client_id)
            .append_pair("redirect_uri", &format!("{}/auth/callback", self.base))
            .append_pair("scope", &scopes.join(" "))
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        Answer {
            status: "302 Found",
            content_type: "text/plain",
            headers: format!(
                "Location: {url}\r\n{}",
                self.set_cookie(STATE_COOKIE, &state, "/auth/callback", LOGIN_TTL.as_secs())
            ),
            body: String::new(),
        }
    }

    /// `GET /auth/callback`: exchange the code, check the ID token and the
    /// allow-list, and start a session.
    pub async fn callback(&self, query: &str, cookies: Option<&str>) -> Answer {
        let params = parse_query(query);
        let param = |name: &str| {
            params
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        if let Some(error) = param("error") {
            return refuse(
                "401 Unauthorized",
                &format!("the issuer refused the sign-in: {error}"),
            );
        }
        let (Some(code), Some(state)) = (param("code"), param("state")) else {
            return refuse("400 Bad Request", "the callback needs code and state");
        };
        // A state is used once, whatever comes of it.
        let login = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&digest(state))
            .filter(|login| login.started.elapsed() < LOGIN_TTL);
        let Some(login) = login else {
            return refuse("401 Unauthorized", "unknown or expired sign-in state");
        };
        // The state must also be the one this browser was given.
        if !cookie(cookies, STATE_COOKIE).is_some_and(|given| same_secret(given, state)) {
            return refuse(
                "401 Unauthorized",
                "the sign-in state is not this browser's",
            );
        }
        let claims = match self.exchange(code, &login).await {
            Ok(claims) => claims,
            Err(error) => return refuse("401 Unauthorized", &error),
        };
        let Some(user) = self.allowed(&claims) else {
            return refuse("403 Forbidden", "this account may not use the dashboard");
        };
        let Ok(id) = random_token(32) else {
            return refuse(
                "500 Internal Server Error",
                "the system random source failed",
            );
        };
        {
            let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            sessions.retain(|_, session| session.expires > now);
            sessions.insert(
                digest(&id),
                Session {
                    user: user.clone(),
                    expires: now + self.options.session_lifetime,
                },
            );
        }
        tracing::info!(%user, "dashboard sign-in");
        Answer {
            status: "302 Found",
            content_type: "text/plain",
            headers: format!(
                "Location: {}/\r\n{}Set-Cookie: {STATE_COOKIE}=; Path=/auth/callback; Max-Age=0; HttpOnly; SameSite=Lax\r\n",
                self.base,
                self.set_cookie(SESSION_COOKIE, &id, "/", self.options.session_lifetime.as_secs()),
            ),
            body: String::new(),
        }
    }

    /// `/auth/logout`: end the session and clear its cookie.
    pub fn logout(&self, cookies: Option<&str>) -> Answer {
        if let Some(id) = cookie(cookies, SESSION_COOKIE) {
            self.sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&digest(id));
        }
        Answer {
            status: "200 OK",
            content_type: "text/html; charset=utf-8",
            headers: self.set_cookie(SESSION_COOKIE, "", "/", 0),
            body: "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Starlings</title></head><body><p>Signed out. <a href=\"/auth/login\">Sign in again</a></p></body></html>".into(),
        }
    }

    /// The signed-in user of a live session named by the request's cookie.
    pub fn session_user(&self, cookies: Option<&str>) -> Option<String> {
        let key = digest(cookie(cookies, SESSION_COOKIE)?);
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        match sessions.get(&key) {
            Some(session) if session.expires > Instant::now() => Some(session.user.clone()),
            Some(_) => {
                sessions.remove(&key);
                None
            }
            None => None,
        }
    }

    async fn get_json(&self, url: &str) -> Result<Value, String> {
        self.http
            .get(url)
            .header("accept", "application/json")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| format!("{url}: {error}"))?
            .json()
            .await
            .map_err(|error| format!("{url}: {error}"))
    }

    async fn keys(&self, jwks_uri: &str) -> Result<Vec<Value>, String> {
        match self
            .get_json(jwks_uri)
            .await?
            .get_mut("keys")
            .map(Value::take)
        {
            Some(Value::Array(keys)) => Ok(keys),
            _ => Err(format!("{jwks_uri} lists no keys")),
        }
    }

    async fn discover(&self) -> Result<Provider, String> {
        let document = self
            .get_json(&format!("{}/.well-known/openid-configuration", self.issuer))
            .await?;
        let field = |name: &str| {
            document
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("the issuer's discovery document has no {name}"))
        };
        let issuer = field("issuer")?;
        if issuer.trim_end_matches('/') != self.issuer {
            return Err(format!(
                "the discovery document names another issuer ({issuer})"
            ));
        }
        let (authorization_endpoint, token_endpoint, jwks_uri) = (
            field("authorization_endpoint")?,
            field("token_endpoint")?,
            field("jwks_uri")?,
        );
        for endpoint in [&authorization_endpoint, &token_endpoint, &jwks_uri] {
            if !https_or_loopback(endpoint) {
                return Err(format!("the issuer's endpoint {endpoint} is not https"));
            }
        }
        let basic_auth = document
            .get("token_endpoint_auth_methods_supported")
            .and_then(Value::as_array)
            .is_none_or(|methods| methods.iter().any(|method| method == "client_secret_basic"));
        let keys = self.keys(&jwks_uri).await?;
        Ok(Provider {
            issuer,
            authorization_endpoint,
            token_endpoint,
            jwks_uri,
            basic_auth,
            keys,
            fetched: Instant::now(),
            keys_fetched: Instant::now(),
        })
    }

    /// The issuer's endpoints and keys, cached for an hour; `refresh_keys`
    /// fetches the keys again (a rotation) at most every ten seconds.
    async fn provider(&self, refresh_keys: bool) -> Result<Provider, String> {
        let mut cached = self.provider.lock().await;
        match cached.as_mut() {
            Some(provider) if provider.fetched.elapsed() < PROVIDER_TTL => {
                if refresh_keys && provider.keys_fetched.elapsed() > Duration::from_secs(10) {
                    provider.keys = self.keys(&provider.jwks_uri).await?;
                    provider.keys_fetched = Instant::now();
                }
                Ok(provider.clone())
            }
            _ => {
                let provider = self.discover().await?;
                *cached = Some(provider.clone());
                Ok(provider)
            }
        }
    }

    async fn exchange(&self, code: &str, login: &Pending) -> Result<Value, String> {
        let mut provider = self.provider(false).await?;
        let redirect_uri = format!("{}/auth/callback", self.base);
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri.as_str()),
            ("code_verifier", login.verifier.as_str()),
        ];
        let mut request = self
            .http
            .post(&provider.token_endpoint)
            .header("accept", "application/json");
        match self.options.client_secret.as_deref() {
            Some(secret) if provider.basic_auth => {
                use crate::auth::oauth::encode;
                request = request.basic_auth(encode(&self.options.client_id), Some(encode(secret)));
            }
            Some(secret) => {
                form.push(("client_id", self.options.client_id.as_str()));
                form.push(("client_secret", secret));
            }
            None => form.push(("client_id", self.options.client_id.as_str())),
        }
        let response = request
            .form(&form)
            .send()
            .await
            .map_err(|error| format!("the token endpoint: {error}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "the token endpoint refused the code ({})",
                response.status()
            ));
        }
        let tokens: Value = response
            .json()
            .await
            .map_err(|error| format!("the token endpoint: {error}"))?;
        let id_token = tokens
            .get("id_token")
            .and_then(Value::as_str)
            .ok_or("the token endpoint returned no id_token")?;
        // A key id the cached set lacks may be a rotation.
        let kid = id_token
            .split('.')
            .next()
            .and_then(unb64)
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|header| {
                header
                    .get("kid")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        if kid.is_some_and(|kid| {
            !provider
                .keys
                .iter()
                .any(|key| key.get("kid").and_then(Value::as_str) == Some(kid.as_str()))
        }) {
            provider = self.provider(true).await?;
        }
        verify_id_token(
            id_token,
            &provider.keys,
            &provider.issuer,
            &self.options.client_id,
            &login.nonce,
            chrono::Utc::now().timestamp(),
        )
    }

    /// The user to name in logs when the claims pass the allow-list.
    fn allowed(&self, claims: &Value) -> Option<String> {
        let options = &self.options;
        let subject = claims
            .get("sub")
            .and_then(Value::as_str)
            .filter(|sub| !sub.is_empty())?;
        // Only an address the issuer says it verified counts; issuers
        // without the claim are matched by `allowed_subjects`.
        let verified = options.trust_unverified_email
            || matches!(claims.get("email_verified"), Some(Value::Bool(true)))
            || claims.get("email_verified").and_then(Value::as_str) == Some("true");
        let email = claims
            .get("email")
            .and_then(Value::as_str)
            .filter(|_| verified);
        let listed = !(options.allowed_emails.is_empty()
            && options.allowed_domains.is_empty()
            && options.allowed_subjects.is_empty());
        let identity = options
            .allowed_subjects
            .iter()
            .any(|allowed| allowed == subject)
            || email.is_some_and(|email| {
                options
                    .allowed_emails
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(email))
                    || email.rsplit_once('@').is_some_and(|(_, domain)| {
                        options.allowed_domains.iter().any(|allowed| {
                            allowed.trim_start_matches('@').eq_ignore_ascii_case(domain)
                        })
                    })
            });
        let groups: Vec<&str> = match claims.get(&options.groups_claim) {
            Some(Value::Array(groups)) => groups.iter().filter_map(Value::as_str).collect(),
            Some(Value::String(group)) => vec![group.as_str()],
            _ => Vec::new(),
        };
        let in_group = options.allowed_groups.is_empty()
            || groups.iter().any(|group| {
                options
                    .allowed_groups
                    .iter()
                    .any(|allowed| allowed == group)
            });
        ((!listed || identity) && in_group).then(|| email.unwrap_or(subject).to_string())
    }
}

fn verify_signature(alg: &str, key: &Value, message: &[u8], signature: &[u8]) -> bool {
    use ring::signature;
    let text = |name: &str| key.get(name).and_then(Value::as_str);
    let bytes = |name: &str| text(name).and_then(unb64);
    if text("use").is_some_and(|usage| usage != "sig")
        || text("alg").is_some_and(|named| named != alg)
    {
        return false;
    }
    let rsa: Option<&signature::RsaParameters> = match alg {
        "RS256" => Some(&signature::RSA_PKCS1_2048_8192_SHA256),
        "RS384" => Some(&signature::RSA_PKCS1_2048_8192_SHA384),
        "RS512" => Some(&signature::RSA_PKCS1_2048_8192_SHA512),
        "PS256" => Some(&signature::RSA_PSS_2048_8192_SHA256),
        _ => None,
    };
    if let Some(parameters) = rsa {
        return text("kty") == Some("RSA")
            && match (bytes("n"), bytes("e")) {
                (Some(n), Some(e)) => signature::RsaPublicKeyComponents { n, e }
                    .verify(parameters, message, signature)
                    .is_ok(),
                _ => false,
            };
    }
    let (curve, size, algorithm): (_, _, &signature::EcdsaVerificationAlgorithm) = match alg {
        "ES256" => ("P-256", 32, &signature::ECDSA_P256_SHA256_FIXED),
        "ES384" => ("P-384", 48, &signature::ECDSA_P384_SHA384_FIXED),
        _ => return false,
    };
    match (text("kty"), text("crv"), bytes("x"), bytes("y")) {
        (Some("EC"), Some(crv), Some(x), Some(y))
            if crv == curve && x.len() == size && y.len() == size =>
        {
            let point = [&[4u8][..], &x, &y].concat();
            signature::UnparsedPublicKey::new(algorithm, point)
                .verify(message, signature)
                .is_ok()
        }
        _ => false,
    }
}

/// The claims of `token` once its signature is one of `keys`' and its
/// issuer, audience, times and nonce are right.
fn verify_id_token(
    token: &str,
    keys: &[Value],
    issuer: &str,
    client_id: &str,
    nonce: &str,
    now: i64,
) -> Result<Value, String> {
    let parts: Vec<&str> = token.split('.').collect();
    let [header, payload, signature] = parts[..] else {
        return Err("the ID token is not a signed JWT".into());
    };
    let decode =
        |part: &str| unb64(part).and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let header = decode(header).ok_or("the ID token's header does not parse")?;
    let alg = header
        .get("alg")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let kid = header.get("kid").and_then(Value::as_str);
    let signature = unb64(signature).ok_or("the ID token's signature does not parse")?;
    let message = &token.as_bytes()[..token.rfind('.').unwrap_or_default()];
    let signed = keys
        .iter()
        .filter(|key| kid.is_none_or(|kid| key.get("kid").and_then(Value::as_str) == Some(kid)))
        .any(|key| verify_signature(alg, key, message, &signature));
    if !signed {
        return Err("the ID token's signature does not verify with the issuer's keys".into());
    }
    let claims = decode(payload).ok_or("the ID token's claims do not parse")?;
    check_claims(&claims, issuer, client_id, nonce, now)?;
    Ok(claims)
}

fn check_claims(
    claims: &Value,
    issuer: &str,
    client_id: &str,
    nonce: &str,
    now: i64,
) -> Result<(), String> {
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    let time = |name: &str| claims.get(name).and_then(Value::as_f64).map(|at| at as i64);
    if text("iss") != Some(issuer) {
        return Err("the ID token is from another issuer".into());
    }
    let audience = match claims.get("aud") {
        Some(Value::String(audience)) => audience == client_id,
        Some(Value::Array(audiences)) => {
            audiences.iter().any(|audience| audience == client_id)
                && (audiences.len() == 1 || text("azp") == Some(client_id))
        }
        _ => false,
    };
    if !audience || text("azp").is_some_and(|azp| azp != client_id) {
        return Err("the ID token is for another client".into());
    }
    match time("exp") {
        Some(exp) if exp + SKEW >= now => {}
        _ => return Err("the ID token has expired".into()),
    }
    match time("iat") {
        Some(iat) if iat <= now + SKEW => {}
        _ => return Err("the ID token has no valid issue time".into()),
    }
    if !text("nonce").is_some_and(|given| same_secret(given, nonce)) {
        return Err("the ID token's nonce is not this sign-in's".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims() -> Value {
        json!({"iss": "https://id.example", "aud": "dash", "exp": 1000, "iat": 900, "nonce": "n", "sub": "u1", "email": "ada@example.com"})
    }

    #[test]
    fn claims_are_checked_one_by_one() {
        let check =
            |claims: &Value, now| check_claims(claims, "https://id.example", "dash", "n", now);
        assert!(check(&claims(), 950).is_ok());
        assert!(check(&claims(), 1000 + SKEW + 1)
            .unwrap_err()
            .contains("expired"));
        assert!(check(&claims(), 900 - SKEW - 1)
            .unwrap_err()
            .contains("issue time"));
        for (name, value, error) in [
            ("iss", json!("https://evil.example"), "issuer"),
            ("aud", json!("other"), "client"),
            ("aud", json!(["dash", "other"]), "client"),
            ("azp", json!("other"), "client"),
            ("nonce", json!("m"), "nonce"),
        ] {
            let mut changed = claims();
            changed[name] = value;
            assert!(check(&changed, 950).unwrap_err().contains(error), "{name}");
        }
        let mut both = claims();
        both["aud"] = json!(["dash", "other"]);
        both["azp"] = json!("dash");
        assert!(check(&both, 950).is_ok());
    }

    #[test]
    fn an_allow_list_is_required_and_matched() {
        let base = OidcOptions {
            issuer: "https://id.example".into(),
            client_id: "dash".into(),
            ..OidcOptions::default()
        };
        assert!(check(&base, Some("https://agent.example"))
            .unwrap_err()
            .contains("allowed_"));
        let options = OidcOptions {
            allowed_domains: vec!["example.com".into()],
            allowed_groups: vec!["staff".into()],
            ..base
        };
        assert!(check(&options, None).unwrap_err().contains("public_url"));
        assert!(check(&options, Some("http://agent.example"))
            .unwrap_err()
            .contains("https"));
        let oidc = Oidc::new(&options, Some("https://agent.example")).unwrap();
        let mut member = claims();
        member["groups"] = json!(["staff"]);
        assert!(oidc.allowed(&member).is_none(), "email_verified missing");
        member["email_verified"] = json!(true);
        assert_eq!(oidc.allowed(&member).as_deref(), Some("ada@example.com"));
        assert!(oidc.allowed(&claims()).is_none(), "not in the group");
        member["email_verified"] = json!(false);
        assert!(oidc.allowed(&member).is_none(), "unverified email");
        member["email_verified"] = json!("true");
        assert_eq!(oidc.allowed(&member).as_deref(), Some("ada@example.com"));
        member["email_verified"] = json!(true);
        assert_eq!(oidc.allowed(&member).as_deref(), Some("ada@example.com"));
        let trusting = Oidc::new(
            &OidcOptions {
                trust_unverified_email: true,
                ..options.clone()
            },
            Some("https://agent.example"),
        )
        .unwrap();
        let mut unverified = claims();
        unverified["groups"] = json!(["staff"]);
        assert_eq!(
            trusting.allowed(&unverified).as_deref(),
            Some("ada@example.com"),
            "trust_unverified_email opts in"
        );
        let mut subject_only = claims();
        subject_only["groups"] = json!(["staff"]);
        let by_subject = Oidc::new(
            &OidcOptions {
                allowed_domains: Vec::new(),
                allowed_subjects: vec!["u1".into()],
                ..options.clone()
            },
            Some("https://agent.example"),
        )
        .unwrap();
        assert!(
            by_subject.allowed(&subject_only).is_some(),
            "subject without the claim"
        );
        member["email_verified"] = json!(true);
        member["email"] = json!("ada@evil.example");
        assert!(oidc.allowed(&member).is_none(), "other domain");
    }

    #[test]
    fn cookies_are_found_by_name() {
        let header = Some("a=1; starlings_session=abc ; b=2");
        assert_eq!(cookie(header, SESSION_COOKIE), Some("abc"));
        assert_eq!(cookie(header, "c"), None);
        assert_eq!(cookie(None, "a"), None);
    }

    #[test]
    fn an_unsigned_or_foreign_token_is_refused() {
        let b64 = |value: Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string())
        };
        let unsigned = format!("{}.{}.", b64(json!({"alg": "none"})), b64(claims()));
        let keys = [json!({"kty": "EC", "crv": "P-256", "x": "AA", "y": "AA"})];
        let error =
            verify_id_token(&unsigned, &keys, "https://id.example", "dash", "n", 950).unwrap_err();
        assert!(error.contains("signature"), "{error}");
        assert!(verify_id_token("a.b", &keys, "i", "c", "n", 0).is_err());
    }
}
