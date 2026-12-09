//! Browser backends: where the page the kernel drives actually runs.
//!
//! Linux analogue: bus glue under one device class (a keyboard is a keyboard
//! whether it sits on USB or Bluetooth). The `local` backend starts a private
//! headless Chromium behind the kernel's egress proxy. Every other backend
//! yields a browser that already runs somewhere — the user's own browser, a
//! cloud browser session, another engine — and hands the driver an address
//! to connect to. This module finds or creates that address and gives it
//! back (ends the cloud session, stops the engine) when the session closes.
//!
//! Only `local` and `lightpanda` (started with the proxy) send their traffic
//! through the kernel's egress proxy. For the others the domain policy is
//! applied to the URLs the browser tools open and land on, not to
//! subresources.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::BrowserSettings;

const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const ENGINE_READY_TIMEOUT: Duration = Duration::from_secs(10);
/// Address a Camofox server listens on unless configured otherwise.
pub const DEFAULT_CAMOFOX_ENDPOINT: &str = "http://127.0.0.1:9377";

/// Where the browser runs (`[browser] backend`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserBackend {
    /// A private headless Chromium started by the driver.
    #[default]
    Local,
    /// A browser that is already running, reached over its DevTools address.
    Attach,
    /// A Browserbase cloud session.
    Browserbase,
    /// A Browser Use cloud session.
    BrowserUse,
    /// A Firecrawl cloud browser session.
    Firecrawl,
    /// The Lightpanda engine (`lightpanda serve`).
    Lightpanda,
    /// A Camofox server (REST).
    Camofox,
}

impl BrowserBackend {
    /// The configuration value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Attach => "attach",
            Self::Browserbase => "browserbase",
            Self::BrowserUse => "browser_use",
            Self::Firecrawl => "firecrawl",
            Self::Lightpanda => "lightpanda",
            Self::Camofox => "camofox",
        }
    }

    fn cloud(self) -> Option<&'static Cloud> {
        CLOUDS.iter().find(|cloud| cloud.backend == self)
    }
}

/// How a driver reaches a browser that already runs.
#[derive(Clone, PartialEq, Eq)]
pub enum BrowserConnect {
    /// A DevTools protocol WebSocket (`ws://` or `wss://`).
    Cdp {
        /// The browser-level WebSocket address. Cloud addresses embed a
        /// session credential: never log it.
        ws_url: String,
    },
    /// A Camofox REST server.
    Rest {
        /// Base address of the server.
        endpoint: String,
        /// Bearer key, when the server wants one.
        api_key: Option<String>,
    },
}

impl std::fmt::Debug for BrowserConnect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Cdp { .. } => "BrowserConnect::Cdp(..)",
            Self::Rest { .. } => "BrowserConnect::Rest(..)",
        })
    }
}

struct Cloud {
    backend: BrowserBackend,
    key_env: &'static str,
    base: &'static str,
    create_path: &'static str,
}

const CLOUDS: [Cloud; 3] = [
    Cloud {
        backend: BrowserBackend::Browserbase,
        key_env: "BROWSERBASE_API_KEY",
        base: "https://api.browserbase.com",
        create_path: "/v1/sessions",
    },
    Cloud {
        backend: BrowserBackend::BrowserUse,
        key_env: "BROWSER_USE_API_KEY",
        base: "https://api.browser-use.com/api/v3",
        create_path: "/browsers",
    },
    Cloud {
        backend: BrowserBackend::Firecrawl,
        key_env: "FIRECRAWL_API_KEY",
        base: "https://api.firecrawl.dev",
        create_path: "/v2/browser",
    },
];

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn configured<'a>(value: &'a Option<String>, default: &'a str) -> &'a str {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default)
}

fn project_id(settings: &BrowserSettings) -> Option<String> {
    settings
        .project_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            env_value(configured(
                &settings.project_id_env,
                "BROWSERBASE_PROJECT_ID",
            ))
        })
}

/// What the configured backend still lacks, as text for the caller.
pub fn availability(settings: &BrowserSettings) -> Result<(), String> {
    let executable = || {
        match settings.resolved_executable() {
        None => Err("no browser executable is configured (set `[browser] executable` or STARLINGS_BROWSER_EXECUTABLE); a browser is never downloaded".to_string()),
        Some(path) if !path.is_file() => {
            Err("the configured browser executable was not found".to_string())
        }
        Some(_) => Ok(()),
    }
    };
    match settings.backend {
        BrowserBackend::Local => executable(),
        BrowserBackend::Attach => {
            if settings
                .cdp_url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty())
            {
                Ok(())
            } else if settings.attach_launch {
                executable()
            } else {
                Err("the attach backend needs `[browser] cdp_url` (run `starlings browser connect`)".into())
            }
        }
        BrowserBackend::Lightpanda => {
            if settings.endpoint.is_some() {
                Ok(())
            } else {
                executable()
            }
        }
        BrowserBackend::Camofox => Ok(()),
        backend => {
            let cloud = backend.cloud().ok_or("unknown browser backend")?;
            let key_env = configured(&settings.api_key_env, cloud.key_env);
            if env_value(key_env).is_none() {
                return Err(format!(
                    "the {} backend needs an API key in the environment variable {key_env}",
                    backend.as_str()
                ));
            }
            if backend == BrowserBackend::Browserbase && project_id(settings).is_none() {
                return Err("the browserbase backend needs `[browser] project_id` or BROWSERBASE_PROJECT_ID".into());
            }
            Ok(())
        }
    }
}

enum Release {
    Nothing,
    Cloud {
        backend: BrowserBackend,
        base: String,
        key: String,
        project: Option<String>,
        id: String,
    },
    Engine(tokio::process::Child),
}

/// One acquired browser: how to reach it and how to give it back.
pub(super) struct BackendSession {
    /// `None` for the local backend: the driver starts the browser.
    pub(super) connect: Option<BrowserConnect>,
    release: Release,
}

impl BackendSession {
    /// End the cloud session or stop the engine. A browser the kernel only
    /// attached to keeps running.
    pub(super) async fn release(self) {
        match self.release {
            Release::Nothing => {}
            Release::Engine(mut child) => {
                let _ = child.kill().await;
            }
            Release::Cloud {
                backend,
                base,
                key,
                project,
                id,
            } => {
                let client = http(false);
                let request = match backend {
                    BrowserBackend::Browserbase => client
                        .post(format!("{base}/v1/sessions/{id}"))
                        .header("X-BB-API-Key", key)
                        .json(&serde_json::json!({
                            "projectId": project,
                            "status": "REQUEST_RELEASE",
                        })),
                    BrowserBackend::BrowserUse => client
                        .patch(format!("{base}/browsers/{id}"))
                        .header("X-Browser-Use-API-Key", key)
                        .json(&serde_json::json!({"action": "stop"})),
                    _ => client
                        .delete(format!("{base}/v2/browser/{id}"))
                        .bearer_auth(key),
                };
                if !matches!(request.send().await, Ok(response) if response.status().is_success()) {
                    tracing::warn!(
                        backend = backend.as_str(),
                        "cloud browser session could not be released; it ends at the provider's timeout"
                    );
                }
            }
        }
    }
}

fn http(direct: bool) -> reqwest::Client {
    let mut builder = reqwest::Client::builder().timeout(HTTP_TIMEOUT);
    if direct {
        builder = builder.no_proxy();
    }
    builder.build().unwrap_or_default()
}

/// Acquire the browser `settings` names. `proxy` is the session's egress
/// proxy, given to an engine that can use one.
pub(super) async fn open(
    settings: &BrowserSettings,
    proxy: SocketAddr,
) -> Result<BackendSession, String> {
    let attached = |ws_url| BackendSession {
        connect: Some(BrowserConnect::Cdp { ws_url }),
        release: Release::Nothing,
    };
    match settings.backend {
        BrowserBackend::Local => Ok(BackendSession {
            connect: None,
            release: Release::Nothing,
        }),
        BrowserBackend::Attach => {
            let address = match settings.cdp_url.as_deref().map(str::trim) {
                Some(url) if !url.is_empty() => url.to_string(),
                _ => format!("http://127.0.0.1:{}", settings.attach_port),
            };
            match discover_websocket(&address).await {
                Ok(ws_url) => Ok(attached(ws_url)),
                Err(error) if !settings.attach_launch => Err(error),
                Err(_) => {
                    let executable = settings
                        .resolved_executable()
                        .ok_or("attach_launch needs `[browser] executable`")?;
                    launch_attachable(
                        &executable,
                        settings.attach_port,
                        settings.profile_dir.as_deref(),
                    )?;
                    let address = format!("http://127.0.0.1:{}", settings.attach_port);
                    wait_for_websocket(&address).await.map(attached)
                }
            }
        }
        BrowserBackend::Lightpanda => {
            if let Some(endpoint) = &settings.endpoint {
                return discover_websocket(endpoint).await.map(attached);
            }
            let executable = settings
                .resolved_executable()
                .ok_or("the lightpanda backend needs `[browser] executable`")?;
            let port = free_port()?;
            let mut command = tokio::process::Command::new(&executable);
            command.args(["serve", "--host", "127.0.0.1", "--port", &port.to_string()]);
            if settings.engine_proxy {
                command.args(["--http_proxy", &format!("http://{proxy}")]);
            }
            let child = command
                .args(&settings.engine_args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|error| format!("lightpanda could not be started: {error}"))?;
            // Dropping `child` on an error below stops the engine.
            let ws_url = wait_for_websocket(&format!("http://127.0.0.1:{port}")).await?;
            Ok(BackendSession {
                connect: Some(BrowserConnect::Cdp { ws_url }),
                release: Release::Engine(child),
            })
        }
        BrowserBackend::Camofox => Ok(BackendSession {
            connect: Some(BrowserConnect::Rest {
                endpoint: configured(&settings.endpoint, DEFAULT_CAMOFOX_ENDPOINT)
                    .trim_end_matches('/')
                    .to_string(),
                api_key: env_value(configured(&settings.endpoint_key_env, "CAMOFOX_API_KEY")),
            }),
            release: Release::Nothing,
        }),
        backend => open_cloud(settings, backend).await,
    }
}

async fn open_cloud(
    settings: &BrowserSettings,
    backend: BrowserBackend,
) -> Result<BackendSession, String> {
    let cloud = backend.cloud().ok_or("unknown browser backend")?;
    let name = backend.as_str();
    let key = env_value(configured(&settings.api_key_env, cloud.key_env))
        .ok_or_else(|| format!("the {name} backend has no API key"))?;
    let base = configured(&settings.api_url, cloud.base)
        .trim_end_matches('/')
        .to_string();
    let project = project_id(settings);
    let mut body = match &settings.session_options {
        serde_json::Value::Object(options) => options.clone(),
        _ => serde_json::Map::new(),
    };
    let timeout = settings.session_timeout_secs;
    let client = http(false);
    let request = client.post(format!("{base}{}", cloud.create_path));
    let request = match backend {
        BrowserBackend::Browserbase => {
            body.insert("projectId".into(), project.clone().into());
            if timeout > 0 {
                body.insert("timeout".into(), timeout.into());
            }
            request.header("X-BB-API-Key", &key)
        }
        BrowserBackend::BrowserUse => {
            if timeout > 0 {
                // Minutes, rounded up.
                body.insert("timeout".into(), timeout.div_ceil(60).into());
            }
            request.header("X-Browser-Use-API-Key", &key)
        }
        _ => {
            if timeout > 0 {
                body.insert("ttl".into(), timeout.into());
            }
            request.bearer_auth(&key)
        }
    };
    let response = request
        .json(&body)
        .send()
        .await
        .map_err(|_| format!("the {name} API could not be reached"))?;
    let status = response.status();
    if !status.is_success() {
        // The body may echo the request; only the status is reported.
        return Err(format!(
            "the {name} session could not be created (HTTP {})",
            status.as_u16()
        ));
    }
    let created: serde_json::Value = response
        .json()
        .await
        .map_err(|_| format!("the {name} API answered with something that is not JSON"))?;
    let text = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| created[*name].as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let id = text(&["id"]).ok_or_else(|| format!("the {name} API returned no session id"))?;
    let session = BackendSession {
        connect: None,
        release: Release::Cloud {
            backend,
            base,
            key,
            project,
            id,
        },
    };
    let ws_url = match text(&["connectUrl", "cdpUrl"]) {
        Some(address) if address.starts_with("http") => discover_websocket(&address).await,
        Some(address) => Ok(address),
        None => Err(format!("the {name} API returned no DevTools address")),
    };
    match ws_url {
        Ok(ws_url) => Ok(BackendSession {
            connect: Some(BrowserConnect::Cdp { ws_url }),
            ..session
        }),
        Err(error) => {
            session.release().await;
            Err(error)
        }
    }
}

fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|_| "no free loopback port".to_string())
}

async fn wait_for_websocket(address: &str) -> Result<String, String> {
    let started = std::time::Instant::now();
    loop {
        match discover_websocket(address).await {
            Ok(ws_url) => return Ok(ws_url),
            Err(error) if started.elapsed() >= ENGINE_READY_TIMEOUT => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// The browser-level DevTools WebSocket behind `address`: a `ws://` or
/// `wss://` address as it is, or the `webSocketDebuggerUrl` an `http(s)://`
/// DevTools address reports at `/json/version`. The WebSocket keeps the host
/// and port of `address`, so a forwarded port works.
pub async fn discover_websocket(address: &str) -> Result<String, String> {
    let address = address.trim();
    if address.starts_with("ws://") || address.starts_with("wss://") {
        return Ok(address.to_string());
    }
    let base = reqwest::Url::parse(address)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .ok_or("the DevTools address must be an http(s):// or ws(s):// address")?;
    let unreachable = || {
        format!(
            "no browser answers at {} (is it running with remote debugging on?)",
            super::host_label(address)
        )
    };
    let version = base
        .join("/json/version")
        .map_err(|_| "the DevTools address is not valid".to_string())?;
    let response = http(true)
        .get(version)
        .send()
        .await
        .map_err(|_| unreachable())?;
    if !response.status().is_success() {
        return Err(unreachable());
    }
    let described: serde_json::Value = response.json().await.map_err(|_| unreachable())?;
    let mut ws_url = described["webSocketDebuggerUrl"]
        .as_str()
        .and_then(|url| reqwest::Url::parse(url).ok())
        .ok_or("the DevTools address reported no WebSocket")?;
    let scheme = if base.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    let rewritten = ws_url.set_scheme(scheme).is_ok()
        && ws_url.set_host(base.host_str()).is_ok()
        && ws_url.set_port(base.port()).is_ok();
    if !rewritten {
        return Err("the DevTools address reported an unusable WebSocket".into());
    }
    Ok(ws_url.into())
}

/// Start `executable` (a Chromium-family browser) with remote debugging on
/// loopback `port`, on `profile_dir` when given (the user's own profile keeps
/// their sign-ins). The browser is the user's: it is left running.
pub fn launch_attachable(
    executable: &Path,
    port: u16,
    profile_dir: Option<&Path>,
) -> Result<(), String> {
    let mut command = std::process::Command::new(executable);
    command
        .arg(format!("--remote-debugging-port={port}"))
        .arg("--remote-debugging-address=127.0.0.1");
    if let Some(profile) = profile_dir {
        command.arg(format!("--user-data-dir={}", profile.display()));
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|error| format!("{} could not be started: {error}", executable.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn proxy() -> SocketAddr {
        "127.0.0.1:1".parse().unwrap()
    }

    fn cloud(backend: BrowserBackend, server: &MockServer, key_env: &str) -> BrowserSettings {
        std::env::set_var(key_env, "secret-key");
        BrowserSettings {
            enabled: true,
            backend,
            api_key_env: Some(key_env.into()),
            api_url: Some(server.uri()),
            ..BrowserSettings::default()
        }
    }

    fn ws_of(session: &BackendSession) -> &str {
        match session.connect.as_ref().expect("connect") {
            BrowserConnect::Cdp { ws_url } => ws_url,
            BrowserConnect::Rest { .. } => panic!("not a DevTools address"),
        }
    }

    #[test]
    fn backend_names_parse_and_local_is_the_default() {
        assert_eq!(BrowserSettings::default().backend, BrowserBackend::Local);
        for name in [
            "local",
            "attach",
            "browserbase",
            "browser_use",
            "firecrawl",
            "lightpanda",
            "camofox",
        ] {
            let settings: BrowserSettings =
                toml::from_str(&format!("backend = \"{name}\"")).unwrap();
            assert_eq!(settings.backend.as_str(), name);
        }
        assert!(toml::from_str::<BrowserSettings>("backend = \"netscape\"").is_err());
    }

    #[test]
    fn each_backend_says_what_it_lacks() {
        let with = |backend| BrowserSettings {
            backend,
            api_key_env: Some("STARLINGS_TEST_ABSENT_KEY".into()),
            project_id_env: Some("STARLINGS_TEST_ABSENT_PROJECT".into()),
            ..BrowserSettings::default()
        };
        let lacks = |backend| availability(&with(backend)).unwrap_err();
        assert!(lacks(BrowserBackend::Attach).contains("cdp_url"));
        assert!(lacks(BrowserBackend::Browserbase).contains("STARLINGS_TEST_ABSENT_KEY"));
        assert!(lacks(BrowserBackend::BrowserUse).contains("API key"));
        assert!(lacks(BrowserBackend::Firecrawl).contains("API key"));
        assert!(lacks(BrowserBackend::Lightpanda).contains("executable"));
        assert!(availability(&with(BrowserBackend::Camofox)).is_ok());
        let attach = BrowserSettings {
            cdp_url: Some("http://127.0.0.1:9222".into()),
            ..with(BrowserBackend::Attach)
        };
        assert!(availability(&attach).is_ok());
        std::env::set_var("STARLINGS_TEST_BB_KEY_ONLY", "k");
        let keyed = BrowserSettings {
            api_key_env: Some("STARLINGS_TEST_BB_KEY_ONLY".into()),
            ..with(BrowserBackend::Browserbase)
        };
        assert!(availability(&keyed).unwrap_err().contains("project_id"));
        let complete = BrowserSettings {
            project_id: Some("p1".into()),
            ..keyed
        };
        assert!(availability(&complete).is_ok());
    }

    #[tokio::test]
    async fn a_devtools_address_is_resolved_to_its_websocket() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/json/version"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Browser": "Chrome/151",
                "webSocketDebuggerUrl": "ws://localhost:9222/devtools/browser/abc",
            })))
            .mount(&server)
            .await;
        let found = discover_websocket(&server.uri()).await.unwrap();
        // The reported host and port are replaced by the ones we reached.
        assert_eq!(
            found,
            format!("ws://{}/devtools/browser/abc", server.address())
        );
        assert_eq!(
            discover_websocket("wss://cloud.example/session?token=t")
                .await
                .unwrap(),
            "wss://cloud.example/session?token=t"
        );
        assert!(discover_websocket("file:///tmp/x").await.is_err());
        let nothing = MockServer::start().await;
        let error = discover_websocket(&nothing.uri()).await.unwrap_err();
        assert!(error.contains("no browser answers"), "{error}");

        let settings = BrowserSettings {
            backend: BrowserBackend::Attach,
            cdp_url: Some(server.uri()),
            ..BrowserSettings::default()
        };
        let session = open(&settings, proxy()).await.unwrap();
        assert!(ws_of(&session).ends_with("/devtools/browser/abc"));
        // Releasing an attached browser does nothing to it.
        session.release().await;
    }

    #[tokio::test]
    async fn browserbase_sessions_are_created_and_released() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions"))
            .and(header("X-BB-API-Key", "secret-key"))
            .and(body_partial_json(serde_json::json!({
                "projectId": "proj-1", "timeout": 600, "proxies": true
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": "sess-1", "connectUrl": "wss://connect.example/?sessionId=sess-1"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions/sess-1"))
            .and(header("X-BB-API-Key", "secret-key"))
            .and(body_partial_json(serde_json::json!({
                "projectId": "proj-1", "status": "REQUEST_RELEASE"
            })))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let settings = BrowserSettings {
            project_id: Some("proj-1".into()),
            session_timeout_secs: 600,
            session_options: serde_json::json!({"proxies": true}),
            ..cloud(
                BrowserBackend::Browserbase,
                &server,
                "STARLINGS_TEST_BROWSERBASE_KEY",
            )
        };
        assert!(availability(&settings).is_ok());
        let session = open(&settings, proxy()).await.unwrap();
        assert_eq!(ws_of(&session), "wss://connect.example/?sessionId=sess-1");
        assert!(!format!("{:?}", session.connect).contains("sess-1"));
        session.release().await;
    }

    #[tokio::test]
    async fn browser_use_sessions_are_created_and_stopped() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/browsers"))
            .and(header("X-Browser-Use-API-Key", "secret-key"))
            .and(body_partial_json(serde_json::json!({"timeout": 2})))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "id": "b-7", "cdpUrl": "wss://cdp.example/b-7"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/browsers/b-7"))
            .and(body_partial_json(serde_json::json!({"action": "stop"})))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let settings = BrowserSettings {
            session_timeout_secs: 90,
            ..cloud(
                BrowserBackend::BrowserUse,
                &server,
                "STARLINGS_TEST_BROWSER_USE_KEY",
            )
        };
        let session = open(&settings, proxy()).await.unwrap();
        assert_eq!(ws_of(&session), "wss://cdp.example/b-7");
        session.release().await;
    }

    #[tokio::test]
    async fn firecrawl_sessions_are_created_and_deleted() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v2/browser"))
            .and(header("Authorization", "Bearer secret-key"))
            .and(body_partial_json(serde_json::json!({"ttl": 300})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "fc-3", "cdpUrl": "wss://fc.example/fc-3"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/v2/browser/fc-3"))
            .and(header("Authorization", "Bearer secret-key"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let settings = BrowserSettings {
            session_timeout_secs: 300,
            ..cloud(
                BrowserBackend::Firecrawl,
                &server,
                "STARLINGS_TEST_FIRECRAWL_KEY",
            )
        };
        let session = open(&settings, proxy()).await.unwrap();
        assert_eq!(ws_of(&session), "wss://fc.example/fc-3");
        session.release().await;
    }

    #[tokio::test]
    async fn a_refused_cloud_session_reports_the_status_and_never_the_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key secret-key"))
            .mount(&server)
            .await;
        let settings = cloud(
            BrowserBackend::Firecrawl,
            &server,
            "STARLINGS_TEST_FIRECRAWL_REFUSED_KEY",
        );
        let error = open(&settings, proxy()).await.err().unwrap();
        assert!(error.contains("HTTP 401"), "{error}");
        assert!(!error.contains("secret-key"), "{error}");
    }

    #[tokio::test]
    async fn a_session_without_an_address_is_released_again() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v2/browser"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "fc-9"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/v2/browser/fc-9"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let settings = cloud(
            BrowserBackend::Firecrawl,
            &server,
            "STARLINGS_TEST_FIRECRAWL_NOADDR_KEY",
        );
        let error = open(&settings, proxy()).await.err().unwrap();
        assert!(error.contains("no DevTools address"), "{error}");
    }

    #[tokio::test]
    async fn camofox_is_reached_at_its_endpoint() {
        let settings = BrowserSettings {
            backend: BrowserBackend::Camofox,
            endpoint_key_env: Some("STARLINGS_TEST_ABSENT_KEY".into()),
            ..BrowserSettings::default()
        };
        let session = open(&settings, proxy()).await.unwrap();
        assert_eq!(
            session.connect,
            Some(BrowserConnect::Rest {
                endpoint: DEFAULT_CAMOFOX_ENDPOINT.into(),
                api_key: None
            })
        );
    }

    /// A stand-in engine: a script that takes `serve --host H --port P …`,
    /// records its arguments and answers `/json/version` like a DevTools
    /// endpoint.
    #[cfg(unix)]
    #[tokio::test]
    async fn lightpanda_is_started_with_the_proxy_and_stopped_on_release() {
        use std::os::unix::fs::PermissionsExt;
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("skipped: python3 is not installed");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let arguments = directory.path().join("arguments");
        let engine = directory.path().join("lightpanda");
        std::fs::write(
            &engine,
            format!(
                r#"#!/bin/sh
echo "$@" > {arguments}
exec python3 -c '
import http.server, json, sys
port = int(sys.argv[sys.argv.index("--port") + 1])
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({{"webSocketDebuggerUrl": "ws://127.0.0.1:%d/" % port}}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", port), H).serve_forever()
' "$@"
"#,
                arguments = arguments.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
        let settings = BrowserSettings {
            backend: BrowserBackend::Lightpanda,
            executable: Some(engine),
            engine_args: vec!["--obey_robots".into()],
            ..BrowserSettings::default()
        };
        let session = open(&settings, proxy()).await.unwrap();
        let ws_url = ws_of(&session).to_string();
        let port: u16 = ws_url
            .trim_start_matches("ws://127.0.0.1:")
            .trim_end_matches('/')
            .parse()
            .unwrap();
        let recorded = std::fs::read_to_string(&arguments).unwrap();
        assert_eq!(
            recorded.trim(),
            format!("serve --host 127.0.0.1 --port {port} --http_proxy http://127.0.0.1:1 --obey_robots")
        );
        session.release().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
            "the engine is stopped with the session"
        );
    }
}
