//! OpenID Connect sign-in to the web dashboard against a mock issuer
//! (discovery, keys and a token endpoint that checks the PKCE verifier and
//! the client secret) that signs ID tokens with test keys: a full sign-in
//! gives a session the API accepts, and each way a sign-in or a session
//! can be wrong is refused.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, KeyPair, RsaKeyPair};
use serde_json::{json, Value};
use starlings_cli::app::web::{serve, OidcOptions, WebOptions};
use starlings_cli::app::{App, Surface};
use starlings_cli::auth::oauth::{challenge, encode, parse_query};
use support::{Reply, Rig, PROVIDER};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const TOKEN: &str = "test-token-0123456789abcdef";
const CLIENT: &str = "dashboard-client";
const SECRET: &str = "client-secret-0123456789";
const CODE: &str = "the-code";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The token endpoint: the next sign-in's PKCE challenge and the ID token
/// to hand out for it.
struct TokenEndpoint {
    next: Arc<Mutex<Option<(String, String)>>>,
    redirect_uri: String,
}

impl Respond for TokenEndpoint {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let form = parse_query(&String::from_utf8_lossy(&request.body));
        let get = |name: &str| {
            form.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        let basic = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{CLIENT}:{SECRET}"))
        );
        let client_ok = request
            .headers
            .get("authorization")
            .is_some_and(|value| value.as_bytes() == basic.as_bytes());
        let Some((expected, id_token)) = self.next.lock().unwrap().clone() else {
            return ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"}));
        };
        if !client_ok
            || get("grant_type") != "authorization_code"
            || get("code") != CODE
            || get("redirect_uri") != self.redirect_uri
            || challenge(&get("code_verifier")) != expected
        {
            return ResponseTemplate::new(400).set_body_json(json!({"error": "invalid_grant"}));
        }
        ResponseTemplate::new(200).set_body_json(
            json!({"access_token": "at", "token_type": "Bearer", "id_token": id_token}),
        )
    }
}

enum Key {
    Ec,
    Rsa,
    /// A key the issuer never published, claiming the EC key's id.
    Stranger,
}

struct Dashboard {
    address: String,
    issuer: String,
    next: Arc<Mutex<Option<(String, String)>>>,
    ec: EcdsaKeyPair,
    rsa: RsaKeyPair,
    stranger: EcdsaKeyPair,
    rng: SystemRandom,
    _idp: MockServer,
    _rig: Rig,
}

struct Login {
    state: String,
    nonce: String,
    challenge: String,
    cookie: String,
}

/// The modulus and exponent of a DER `RSAPublicKey` (a SEQUENCE of two
/// INTEGERs), without leading zeros.
fn rsa_components(der: &[u8]) -> (&[u8], &[u8]) {
    fn element(der: &[u8]) -> (&[u8], &[u8]) {
        let (length, start) = match der[1] {
            short if short < 0x80 => (short as usize, 2),
            long => {
                let count = (long & 0x7f) as usize;
                let length = der[2..2 + count]
                    .iter()
                    .fold(0usize, |acc, byte| acc << 8 | *byte as usize);
                (length, 2 + count)
            }
        };
        (&der[start..start + length], &der[start + length..])
    }
    let (sequence, _) = element(der);
    let (n, rest) = element(sequence);
    let (e, _) = element(rest);
    let strip = |bytes: &[u8]| -> usize { bytes.iter().take_while(|byte| **byte == 0).count() };
    (&n[strip(n)..], &e[strip(e)..])
}

fn ec_key(rng: &SystemRandom) -> EcdsaKeyPair {
    let alg = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(alg, rng).unwrap();
    EcdsaKeyPair::from_pkcs8(alg, pkcs8.as_ref(), rng).unwrap()
}

async fn dashboard(session_lifetime: Duration) -> Dashboard {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let config = kernel::config::Config {
        data_dir: rig.data_dir.clone(),
        llm_provider: PROVIDER.into(),
        default_model: "scripted-model".into(),
        setup_complete: true,
        ..kernel::config::Config::default()
    };
    let config_path = rig.data_dir.join("config.toml");
    let app: Arc<App> = App::start(
        Arc::clone(&rig.kernel),
        rig.hub.clone(),
        config,
        config_path,
        Surface::Web,
    )
    .await
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();

    let rng = SystemRandom::new();
    let (ec, stranger) = (ec_key(&rng), ec_key(&rng));
    let rsa = RsaKeyPair::from_pkcs8(include_bytes!("fixtures/oidc-test-rsa.pk8.der")).unwrap();
    let point = ec.public_key().as_ref();
    let (n, e) = rsa_components(rsa.public().as_ref());
    let jwks = json!({"keys": [
        {"kty": "EC", "crv": "P-256", "kid": "ec1", "use": "sig", "alg": "ES256",
         "x": b64(&point[1..33]), "y": b64(&point[33..])},
        {"kty": "RSA", "kid": "rsa1", "use": "sig", "alg": "RS256",
         "n": b64(n),
         "e": b64(e)},
    ]});
    let idp = MockServer::start().await;
    let issuer = idp.uri();
    Mock::given(method("GET"))
        .and(path("/.well-known/openid-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "jwks_uri": format!("{issuer}/jwks"),
        })))
        .mount(&idp)
        .await;
    Mock::given(method("GET"))
        .and(path("/jwks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(jwks))
        .mount(&idp)
        .await;
    let next = Arc::new(Mutex::new(None));
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(TokenEndpoint {
            next: Arc::clone(&next),
            redirect_uri: format!("http://{address}/auth/callback"),
        })
        .mount(&idp)
        .await;

    tokio::spawn(serve(
        listener,
        app,
        WebOptions {
            token: TOKEN.into(),
            public_url: Some(format!("http://{address}")),
            oidc: Some(OidcOptions {
                issuer: issuer.clone(),
                client_id: CLIENT.into(),
                client_secret: Some(SECRET.into()),
                allowed_emails: vec!["ada@example.com".into()],
                allowed_groups: vec!["staff".into()],
                session_lifetime,
                ..OidcOptions::default()
            }),
            ..WebOptions::default()
        },
    ));
    Dashboard {
        address,
        issuer,
        next,
        ec,
        rsa,
        stranger,
        rng,
        _idp: idp,
        _rig: rig,
    }
}

async fn http(address: &str, request: String) -> (String, String) {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut response))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8_lossy(&response).into_owned();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (head.to_string(), body.to_string())
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_string())
}

/// The `Set-Cookie` line for `name`, whole.
fn set_cookie(head: &str, name: &str) -> Option<String> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, value)| value.trim().to_string())
        .find(|value| value.starts_with(&format!("{name}=")))
}

/// The session cookie a response starts, as `name=value`.
fn session(head: &str) -> Option<String> {
    set_cookie(head, "starlings_session")
        .and_then(|line| line.split(';').next().map(str::to_string))
        .filter(|pair| pair != "starlings_session=")
}

fn status(head: &str) -> &str {
    head.lines().next().unwrap_or_default()
}

impl Dashboard {
    fn get(&self, target: &str, cookie: Option<&str>) -> String {
        format!(
            "GET {target} HTTP/1.1\r\nHost: {}\r\n{}\r\n",
            self.address,
            cookie
                .map(|cookie| format!("Cookie: {cookie}\r\n"))
                .unwrap_or_default()
        )
    }

    async fn call(&self, headers: &[(&str, &str)]) -> (String, String) {
        let body = json!({"command": "bootstrap", "args": {}}).to_string();
        let extra: String = headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect();
        http(
            &self.address,
            format!(
                "POST /api/call HTTP/1.1\r\nHost: {}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.address,
                body.len()
            ),
        )
        .await
    }

    async fn login(&self) -> Login {
        let (head, _) = http(&self.address, self.get("/auth/login", None)).await;
        assert!(head.starts_with("HTTP/1.1 302"), "{head}");
        let location = header(&head, "location").unwrap();
        assert!(
            location.starts_with(&format!("{}/authorize?", self.issuer)),
            "{location}"
        );
        let params = parse_query(location.split_once('?').unwrap().1);
        let param = |name: &str| {
            params
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .unwrap_or_else(|| panic!("no {name} in {location}"))
        };
        assert_eq!(param("response_type"), "code");
        assert_eq!(param("client_id"), CLIENT);
        assert_eq!(
            param("redirect_uri"),
            format!("http://{}/auth/callback", self.address)
        );
        assert_eq!(param("code_challenge_method"), "S256");
        assert!(param("scope").split(' ').any(|scope| scope == "openid"));
        let cookie = set_cookie(&head, "starlings_oidc_state").unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
        Login {
            state: param("state"),
            nonce: param("nonce"),
            challenge: param("code_challenge"),
            cookie: cookie.split(';').next().unwrap().to_string(),
        }
    }

    fn claims(&self, login: &Login) -> Value {
        let now = chrono::Utc::now().timestamp();
        json!({
            "iss": self.issuer, "aud": CLIENT, "sub": "user-1",
            "email": "ada@example.com", "email_verified": true, "groups": ["staff"],
            "iat": now, "exp": now + 300, "nonce": login.nonce,
        })
    }

    fn sign(&self, key: Key, claims: &Value) -> String {
        let (alg, kid) = match key {
            Key::Rsa => ("RS256", "rsa1"),
            Key::Ec | Key::Stranger => ("ES256", "ec1"),
        };
        let header = json!({"alg": alg, "kid": kid, "typ": "JWT"});
        let message = format!(
            "{}.{}",
            b64(header.to_string().as_bytes()),
            b64(claims.to_string().as_bytes())
        );
        let signature = match key {
            Key::Ec => self
                .ec
                .sign(&self.rng, message.as_bytes())
                .unwrap()
                .as_ref()
                .to_vec(),
            Key::Stranger => self
                .stranger
                .sign(&self.rng, message.as_bytes())
                .unwrap()
                .as_ref()
                .to_vec(),
            Key::Rsa => {
                let mut signature = vec![0; self.rsa.public().modulus_len()];
                self.rsa
                    .sign(
                        &signature::RSA_PKCS1_SHA256,
                        &self.rng,
                        message.as_bytes(),
                        &mut signature,
                    )
                    .unwrap();
                signature
            }
        };
        format!("{message}.{}", b64(&signature))
    }

    /// The issuer's redirect back, with `state` and the state cookie of
    /// `login`, after the token endpoint was primed with `id_token`.
    async fn callback(&self, login: &Login, state: &str, id_token: String) -> String {
        *self.next.lock().unwrap() = Some((login.challenge.clone(), id_token));
        let target = format!("/auth/callback?code={CODE}&state={}", encode(state));
        http(&self.address, self.get(&target, Some(&login.cookie)))
            .await
            .0
    }

    /// A whole sign-in with `claims`, signed by `key`.
    async fn sign_in_with(&self, key: Key, edit: impl FnOnce(&mut Value)) -> String {
        let login = self.login().await;
        let mut claims = self.claims(&login);
        edit(&mut claims);
        let token = self.sign(key, &claims);
        self.callback(&login, &login.state.clone(), token).await
    }

    async fn refused(&self, edit: impl FnOnce(&mut Value), expected: &str) {
        let head = self.sign_in_with(Key::Ec, edit).await;
        assert!(head.starts_with(expected), "{}", status(&head));
        assert!(session(&head).is_none(), "no session: {head}");
    }
}

#[tokio::test]
async fn a_full_sign_in_sets_a_session_the_api_accepts_until_sign_out() {
    let dash = dashboard(Duration::from_secs(3600)).await;

    // Unsigned, the page sends the browser to sign in; the API wants a token.
    let (head, _) = http(&dash.address, dash.get("/", None)).await;
    assert!(head.starts_with("HTTP/1.1 302"), "{head}");
    assert!(header(&head, "location").unwrap().ends_with("/auth/login"));
    let (head, _) = dash.call(&[("X-Starlings-CSRF", "1")]).await;
    assert!(head.starts_with("HTTP/1.1 401"), "{}", status(&head));

    let head = dash.sign_in_with(Key::Ec, |_| {}).await;
    assert!(head.starts_with("HTTP/1.1 302"), "{head}");
    assert_eq!(
        header(&head, "location").unwrap(),
        format!("http://{}/", dash.address)
    );
    let line = set_cookie(&head, "starlings_session").unwrap();
    for attribute in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=3600"] {
        assert!(line.contains(attribute), "{line}");
    }
    assert!(!line.contains("Secure"), "a loopback http address: {line}");
    let cookie = session(&head).unwrap();

    let (head, _) = http(&dash.address, dash.get("/", Some(&cookie))).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{}", status(&head));
    let (head, body) = dash
        .call(&[("Cookie", &cookie), ("X-Starlings-CSRF", "1")])
        .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{}", status(&head));
    assert!(body.contains("\"surface\":\"web\""), "{body}");
    let own = format!("http://{}", dash.address);
    let (head, _) = dash.call(&[("Cookie", &cookie), ("Origin", &own)]).await;
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "own origin: {}",
        status(&head)
    );

    // The token still works on its own.
    let (head, _) = dash
        .call(&[("Authorization", &format!("Bearer {TOKEN}"))])
        .await;
    assert!(head.starts_with("HTTP/1.1 200"), "token: {}", status(&head));

    let (head, _) = http(&dash.address, dash.get("/auth/logout", Some(&cookie))).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(set_cookie(&head, "starlings_session")
        .unwrap()
        .contains("Max-Age=0"));
    let (head, _) = dash
        .call(&[("Cookie", &cookie), ("X-Starlings-CSRF", "1")])
        .await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "after sign-out: {}",
        status(&head)
    );
}

#[tokio::test]
async fn an_rs256_id_token_signs_in_too() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    let head = dash.sign_in_with(Key::Rsa, |_| {}).await;
    assert!(head.starts_with("HTTP/1.1 302"), "{head}");
    let cookie = session(&head).unwrap();
    let (head, _) = dash
        .call(&[("Cookie", &cookie), ("X-Starlings-CSRF", "1")])
        .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{}", status(&head));
}

#[tokio::test]
async fn a_wrong_state_is_refused() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    let login = dash.login().await;
    let token = dash.sign(Key::Ec, &dash.claims(&login));

    let head = dash.callback(&login, "not-a-state", token.clone()).await;
    assert!(head.starts_with("HTTP/1.1 401"), "unknown state: {head}");
    assert!(session(&head).is_none());

    // Another browser's state (a login-CSRF attempt) fails the cookie check.
    let other = dash.login().await;
    let head = dash.callback(&login, &other.state, token.clone()).await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "another browser's state: {head}"
    );
    assert!(session(&head).is_none());

    // A state is used once.
    let first = dash.callback(&login, &login.state, token.clone()).await;
    assert!(first.starts_with("HTTP/1.1 302"), "{first}");
    let replay = dash.callback(&login, &login.state, token).await;
    assert!(
        replay.starts_with("HTTP/1.1 401"),
        "replayed state: {replay}"
    );
    assert!(session(&replay).is_none());
}

#[tokio::test]
async fn a_wrong_nonce_is_refused() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    dash.refused(
        |claims| claims["nonce"] = json!("another-nonce"),
        "HTTP/1.1 401",
    )
    .await;
    dash.refused(
        |claims| {
            claims.as_object_mut().unwrap().remove("nonce");
        },
        "HTTP/1.1 401",
    )
    .await;
}

#[tokio::test]
async fn an_expired_id_token_is_refused() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    let now = chrono::Utc::now().timestamp();
    dash.refused(
        |claims| {
            claims["iat"] = json!(now - 7200);
            claims["exp"] = json!(now - 3600);
        },
        "HTTP/1.1 401",
    )
    .await;
    dash.refused(|claims| claims["iat"] = json!(now + 3600), "HTTP/1.1 401")
        .await;
}

#[tokio::test]
async fn a_wrong_audience_is_refused() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    dash.refused(
        |claims| claims["aud"] = json!("another-client"),
        "HTTP/1.1 401",
    )
    .await;
    dash.refused(
        |claims| claims["aud"] = json!([CLIENT, "another-client"]),
        "HTTP/1.1 401",
    )
    .await;
}

#[tokio::test]
async fn a_wrong_issuer_is_refused() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    dash.refused(
        |claims| claims["iss"] = json!("https://evil.example"),
        "HTTP/1.1 401",
    )
    .await;
}

#[tokio::test]
async fn a_bad_signature_is_refused() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    let head = dash.sign_in_with(Key::Stranger, |_| {}).await;
    assert!(head.starts_with("HTTP/1.1 401"), "unknown key: {head}");
    assert!(session(&head).is_none());

    // A good token with its claims changed after signing, and one with no
    // signature at all.
    let login = dash.login().await;
    let token = dash.sign(Key::Ec, &dash.claims(&login));
    let mut parts: Vec<String> = token.split('.').map(str::to_string).collect();
    let mut claims = dash.claims(&login);
    claims["email"] = json!("mallory@example.com");
    parts[1] = b64(claims.to_string().as_bytes());
    let head = dash.callback(&login, &login.state, parts.join(".")).await;
    assert!(head.starts_with("HTTP/1.1 401"), "tampered: {head}");

    let login = dash.login().await;
    let unsigned = format!(
        "{}.{}.",
        b64(json!({"alg": "none"}).to_string().as_bytes()),
        b64(dash.claims(&login).to_string().as_bytes())
    );
    let head = dash.callback(&login, &login.state, unsigned).await;
    assert!(head.starts_with("HTTP/1.1 401"), "alg none: {head}");
    assert!(session(&head).is_none());
}

#[tokio::test]
async fn a_user_off_the_allow_list_is_refused() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    dash.refused(
        |claims| claims["email"] = json!("mallory@example.com"),
        "HTTP/1.1 403",
    )
    .await;
    dash.refused(
        |claims| claims["groups"] = json!(["guests"]),
        "HTTP/1.1 403",
    )
    .await;
    dash.refused(
        |claims| claims["email_verified"] = json!(false),
        "HTTP/1.1 403",
    )
    .await;
}

#[tokio::test]
async fn a_forged_or_expired_session_cookie_is_refused() {
    let dash = dashboard(Duration::from_secs(1)).await;
    let csrf = ("X-Starlings-CSRF", "1");
    let forged = "starlings_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let (head, _) = dash.call(&[("Cookie", forged), csrf]).await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "forged: {}",
        status(&head)
    );

    let head = dash.sign_in_with(Key::Ec, |_| {}).await;
    let cookie = session(&head).unwrap();
    let (head, _) = dash.call(&[("Cookie", &cookie), csrf]).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{}", status(&head));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (head, _) = dash.call(&[("Cookie", &cookie), csrf]).await;
    assert!(
        head.starts_with("HTTP/1.1 401"),
        "expired: {}",
        status(&head)
    );
    let (head, _) = http(&dash.address, dash.get("/", Some(&cookie))).await;
    assert!(
        head.starts_with("HTTP/1.1 302"),
        "expired page: {}",
        status(&head)
    );
}

#[tokio::test]
async fn a_cross_site_post_with_the_cookie_needs_the_csrf_proof() {
    let dash = dashboard(Duration::from_secs(3600)).await;
    let head = dash.sign_in_with(Key::Ec, |_| {}).await;
    let cookie = session(&head).unwrap();
    let evil = ("Origin", "https://evil.example");

    let (head, _) = dash.call(&[("Cookie", &cookie), evil]).await;
    assert!(
        head.starts_with("HTTP/1.1 403"),
        "foreign origin: {}",
        status(&head)
    );
    let (head, _) = dash
        .call(&[("Cookie", &cookie), evil, ("X-Starlings-CSRF", "1")])
        .await;
    assert!(
        head.starts_with("HTTP/1.1 403"),
        "foreign origin with the header: {}",
        status(&head)
    );
    let (head, _) = dash.call(&[("Cookie", &cookie)]).await;
    assert!(
        head.starts_with("HTTP/1.1 403"),
        "no origin, no header: {}",
        status(&head)
    );
    let (head, _) = dash
        .call(&[("Cookie", &cookie), ("X-Starlings-CSRF", "1")])
        .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{}", status(&head));
}
