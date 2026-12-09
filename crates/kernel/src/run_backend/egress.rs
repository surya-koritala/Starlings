//! `[sandbox.egress]`: an egress proxy that injects credentials, so
//! commands on a run backend (a container, a cloud sandbox, another host)
//! can call an API without the key ever entering the backend.
//!
//! Linux analogue: a netfilter NAT rule with a transparent proxy. Each
//! route names an upstream (`https://api.github.com`) and a header whose
//! value is read here, from this process's environment. A command calls
//! `$STARLINGS_EGRESS_<NAME>/path` (plain HTTP to the proxy); the proxy
//! forwards it to `upstream/path` over HTTPS with the header added and any
//! credential header the command sent removed. The route URL holds a random
//! key, so only the session's own commands can use it.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// One route of the proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EgressRoute {
    /// Upstream base address (`https://...`).
    pub upstream: String,
    /// Header added to every request (`Authorization`).
    pub header: String,
    /// Environment variable of this process that holds the credential.
    pub value_env: String,
    /// Text put before the credential (`Bearer `).
    pub prefix: String,
}

/// `[sandbox.egress]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EgressSettings {
    /// Address the proxy listens on. `127.0.0.1:0` (any free port) serves
    /// backends on this machine; a container reaches it through
    /// `advertise_host`.
    pub listen: String,
    /// Host name commands use to reach the proxy; the listen address when
    /// unset (`host.docker.internal` for Docker on another network).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advertise_host: Option<String>,
    /// Routes by name; `NAME` becomes `STARLINGS_EGRESS_NAME`.
    pub routes: BTreeMap<String, EgressRoute>,
}

impl Default for EgressSettings {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:0".into(),
            advertise_host: None,
            routes: BTreeMap::new(),
        }
    }
}

impl EgressSettings {
    pub fn validate(&self) -> Result<(), String> {
        for (name, route) in &self.routes {
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(format!(
                    "[sandbox.egress.routes] '{name}' must be letters, digits and _"
                ));
            }
            if !route.upstream.starts_with("https://")
                && !route.upstream.starts_with("http://127.0.0.1")
            {
                return Err(format!(
                    "[sandbox.egress.routes.{name}] upstream must be https"
                ));
            }
            if route.header.is_empty() || route.value_env.is_empty() {
                return Err(format!(
                    "[sandbox.egress.routes.{name}] needs header and value_env"
                ));
            }
        }
        Ok(())
    }
}

/// Headers a command may not pass upstream: the proxy owns credentials.
const DROPPED: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "x-api-key",
    "host",
    "content-length",
    "connection",
    "transfer-encoding",
];

/// A running proxy: its routes' URLs, by environment variable.
pub struct EgressProxy {
    pub urls: BTreeMap<String, String>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for EgressProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Start the proxy for `settings`; `None` without routes.
pub async fn start(settings: &EgressSettings) -> Result<Option<EgressProxy>, String> {
    if settings.routes.is_empty() {
        return Ok(None);
    }
    settings.validate()?;
    let listener = tokio::net::TcpListener::bind(&settings.listen)
        .await
        .map_err(|error| {
            format!(
                "the egress proxy cannot listen on {}: {error}",
                settings.listen
            )
        })?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    let host = settings
        .advertise_host
        .clone()
        .unwrap_or_else(|| address.ip().to_string());
    let key = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let urls = settings
        .routes
        .keys()
        .map(|name| {
            (
                format!("STARLINGS_EGRESS_{}", name.to_ascii_uppercase()),
                format!("http://{host}:{}/{key}/{name}", address.port()),
            )
        })
        .collect();
    let routes = Arc::new(settings.routes.clone());
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (routes, client, key) = (Arc::clone(&routes), client.clone(), key.clone());
            tokio::spawn(async move {
                let _ = serve(stream, &routes, &client, &key).await;
            });
        }
    });
    Ok(Some(EgressProxy { urls, task }))
}

async fn reply(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\n",
        if status < 400 { "OK" } else { "Error" }
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

async fn serve(
    mut stream: tokio::net::TcpStream,
    routes: &BTreeMap<String, EgressRoute>,
    client: &reqwest::Client,
    key: &str,
) -> std::io::Result<()> {
    const MAX_HEAD: usize = 64 * 1024;
    const MAX_BODY: usize = 64 * 1024 * 1024;
    let mut buffer = Vec::new();
    let head_end = loop {
        let mut chunk = [0_u8; 8192];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        if buffer.len() > MAX_HEAD {
            return reply(&mut stream, 431, &[], b"request head too large").await;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (
        first.next().unwrap_or_default(),
        first.next().unwrap_or_default(),
    );
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    if length > MAX_BODY {
        return reply(&mut stream, 413, &[], b"request body too large").await;
    }
    let mut body = buffer[head_end..].to_vec();
    while body.len() < length {
        let mut chunk = vec![0_u8; 64 * 1024];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    // `/KEY/ROUTE/rest`
    let mut parts = target.trim_start_matches('/').splitn(3, '/');
    let (given, name, rest) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let known = given.len() == key.len()
        && given
            .bytes()
            .zip(key.bytes())
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    let Some(route) = routes.get(name).filter(|_| known) else {
        return reply(&mut stream, 404, &[], b"no such egress route").await;
    };
    let Some(credential) = std::env::var(&route.value_env)
        .ok()
        .filter(|value| !value.is_empty())
    else {
        return reply(&mut stream, 502, &[], b"the route's credential is not set").await;
    };
    let Ok(method) = reqwest::Method::from_bytes(method.as_bytes()) else {
        return reply(&mut stream, 400, &[], b"bad method").await;
    };
    let mut request = client.request(
        method,
        format!("{}/{rest}", route.upstream.trim_end_matches('/')),
    );
    for (name, value) in &headers {
        if !DROPPED.contains(&name.as_str()) && !name.eq_ignore_ascii_case(&route.header) {
            request = request.header(name, value);
        }
    }
    request = request
        .header(
            route.header.as_str(),
            format!("{}{credential}", route.prefix),
        )
        .body(body);
    match request.send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            let kept: Vec<(String, String)> = response
                .headers()
                .iter()
                .filter(|(name, _)| {
                    !matches!(
                        name.as_str(),
                        "content-length" | "connection" | "transfer-encoding" | "set-cookie"
                    )
                })
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_string()))
                })
                .collect();
            let body = response.bytes().await.unwrap_or_default();
            reply(&mut stream, status, &kept, &body).await
        }
        Err(error) => {
            reply(
                &mut stream,
                502,
                &[],
                format!("upstream: {}", error.without_url()).as_bytes(),
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn the_proxy_adds_the_credential_and_strips_the_callers() {
        let upstream = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/repos/x/issues"))
            .and(header("authorization", "Bearer real-secret"))
            .respond_with(ResponseTemplate::new(201).set_body_string("created"))
            .expect(1)
            .mount(&upstream)
            .await;
        let variable = format!("STARLINGS_TEST_EGRESS_{}", uuid::Uuid::new_v4().simple());
        std::env::set_var(&variable, "real-secret");
        let settings = EgressSettings {
            routes: BTreeMap::from([(
                "github".to_string(),
                EgressRoute {
                    upstream: upstream.uri(),
                    header: "Authorization".into(),
                    value_env: variable.clone(),
                    prefix: "Bearer ".into(),
                },
            )]),
            ..EgressSettings::default()
        };
        let proxy = start(&settings).await.unwrap().unwrap();
        let url = proxy.urls["STARLINGS_EGRESS_GITHUB"].clone();
        let client = reqwest::Client::new();
        let response = client
            .post(format!("{url}/repos/x/issues"))
            .header("authorization", "Bearer forged")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 201);
        assert_eq!(response.text().await.unwrap(), "created");
        // Without the session's key, or for another route: nothing.
        let wrong = url.replacen("/github", "/other", 1);
        assert_eq!(
            client.get(wrong).send().await.unwrap().status().as_u16(),
            404
        );
        let base = url.rsplit_once('/').unwrap().0.rsplit_once('/').unwrap().0;
        assert_eq!(
            client
                .get(format!("{base}/guess/github/x"))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16(),
            404
        );
        std::env::remove_var(&variable);
        assert!(EgressSettings {
            routes: BTreeMap::from([("bad name".to_string(), EgressRoute::default())]),
            ..EgressSettings::default()
        }
        .validate()
        .is_err());
    }
}
