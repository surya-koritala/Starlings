//! The exec gateway protocol: a run backend over plain HTTP, and its server.
//!
//! `starlings device serve` runs the server on a person's own computer so
//! an agent hosted elsewhere can run commands there (`isolation =
//! "device"`); `isolation = "gateway"` talks to any service that speaks the
//! same protocol (a hosted sandbox pool, for example). The protocol:
//!
//! - `POST /v1/sandboxes` `{}` returns `{"id"}`
//! - `POST /v1/sandboxes/ID/execs` `{"script", "stdin_base64"?,
//!   "timeout_secs"}` runs the `sh` script, starting in the sandbox's
//!   workspace directory, and returns `{"stdout_base64", "stderr_base64",
//!   "exit_code"}` when it ends
//! - `POST /v1/sandboxes/ID/terminate`
//!
//! Every request carries `Authorization: Bearer TOKEN`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{run_local, shell_quote, RemoteCommand, RemoteOutput, RunBackend};

/// `[sandbox.device]` and `[sandbox.gateway]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GatewaySettings {
    /// Base address of the server (`https://...`; `http://` is accepted
    /// with `allow_http`, for a tunnel or a private network).
    pub url: String,
    /// Environment variable that holds the bearer token.
    pub token_env: String,
    /// Accept an `http://` address that is not this machine.
    pub allow_http: bool,
}

impl GatewaySettings {
    pub fn validate(&self, table: &str) -> Result<(), String> {
        let local = self.url.starts_with("http://127.0.0.1")
            || self.url.starts_with("http://localhost")
            || self.url.starts_with("http://[::1]");
        let plain = self.url.starts_with("http://") && (local || self.allow_http);
        if !(self.url.starts_with("https://") || plain) {
            return Err(format!(
                "[sandbox.{table}] url must be https (http for this machine, or with allow_http = true)"
            ));
        }
        if self.token_env.is_empty() {
            return Err(format!(
                "[sandbox.{table}] token_env must name the environment variable that holds the token"
            ));
        }
        Ok(())
    }
}

pub struct GatewayBackend {
    name: &'static str,
    settings: GatewaySettings,
    client: reqwest::Client,
    sandbox: tokio::sync::OnceCell<String>,
}

impl GatewayBackend {
    pub fn new(name: &'static str, settings: GatewaySettings) -> Self {
        Self {
            name,
            settings,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            sandbox: tokio::sync::OnceCell::new(),
        }
    }

    async fn post(&self, path: &str, body: Value, timeout: Duration) -> Result<Value, String> {
        let token = std::env::var(&self.settings.token_env)
            .ok()
            .filter(|token| !token.is_empty())
            .ok_or_else(|| {
                format!(
                    "[sandbox.{}] needs its token in the {} environment variable",
                    self.name, self.settings.token_env
                )
            })?;
        let response = self
            .client
            .post(format!("{}{path}", self.settings.url.trim_end_matches('/')))
            .bearer_auth(token)
            .timeout(timeout)
            .json(&body)
            .send()
            .await
            .map_err(|error| format!("{} backend: {}", self.name, error.without_url()))?;
        let status = response.status();
        let reply: Value = response.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            Ok(reply)
        } else {
            Err(format!(
                "{} backend: HTTP {} {}",
                self.name,
                status.as_u16(),
                reply["error"].as_str().unwrap_or_default()
            ))
        }
    }

    async fn open(&self) -> Result<String, String> {
        let reply = self
            .post("/v1/sandboxes", json!({}), Duration::from_secs(120))
            .await?;
        let id = reply["id"].as_str().ok_or("the reply has no sandbox id")?;
        Ok(id.to_string())
    }
}

#[async_trait::async_trait]
impl RunBackend for GatewayBackend {
    fn name(&self) -> &str {
        self.name
    }

    /// Every script starts in the sandbox's workspace.
    fn workspace(&self) -> String {
        "\"$PWD\"".into()
    }

    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
        let id = self.sandbox.get_or_try_init(|| self.open()).await?;
        let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        let reply = self
            .post(
                &format!("/v1/sandboxes/{id}/execs"),
                json!({
                    "script": command.script,
                    "stdin_base64": command.stdin.as_deref().map(encode),
                    "timeout_secs": command.timeout.as_secs(),
                }),
                command.timeout + Duration::from_secs(30),
            )
            .await?;
        let decode = |field: &str| {
            let mut bytes = base64::engine::general_purpose::STANDARD
                .decode(reply[field].as_str().unwrap_or_default())
                .unwrap_or_default();
            bytes.truncate(command.max_output);
            bytes
        };
        Ok(RemoteOutput {
            stdout: decode("stdout_base64"),
            stderr: decode("stderr_base64"),
            exit_code: reply["exit_code"]
                .as_i64()
                .and_then(|code| i32::try_from(code).ok()),
        })
    }

    async fn close(&self) {
        if let Some(id) = self.sandbox.get() {
            let _ = self
                .post(
                    &format!("/v1/sandboxes/{id}/terminate"),
                    json!({}),
                    Duration::from_secs(30),
                )
                .await;
        }
    }
}

/// How `starlings device serve` runs.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// The bearer token every request must carry.
    pub token: String,
    /// Directory commands run in (the workspace the agent syncs with).
    pub directory: PathBuf,
    /// Shell that runs the scripts.
    pub shell: PathBuf,
}

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 512 * 1024 * 1024;

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &Value) {
    let body = body.to_string();
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle(mut stream: tokio::net::TcpStream, options: Arc<ServeOptions>) {
    let mut buffer = Vec::new();
    let head_end = loop {
        let mut chunk = [0_u8; 8192];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        if buffer.len() > MAX_HEAD {
            return respond(
                &mut stream,
                "431 Request Header Fields Too Large",
                &json!({}),
            )
            .await;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (
        request_line.next().unwrap_or_default(),
        request_line.next().unwrap_or_default(),
    );
    let header = |name: &str| {
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
    };
    let authorized = header("authorization")
        .and_then(|value| value.strip_prefix("Bearer ").map(str::to_string))
        .is_some_and(|token| constant_time_eq(token.as_bytes(), options.token.as_bytes()));
    if !authorized {
        return respond(
            &mut stream,
            "401 Unauthorized",
            &json!({"error": "bad token"}),
        )
        .await;
    }
    let length: usize = header("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    if length > MAX_BODY {
        return respond(&mut stream, "413 Payload Too Large", &json!({})).await;
    }
    let mut body = buffer[head_end..].to_vec();
    while body.len() < length {
        let mut chunk = vec![0_u8; 64 * 1024];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
        }
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (method, parts.as_slice()) {
        ("POST", ["v1", "sandboxes"]) => {
            let reply = json!({"id": "device"});
            respond(&mut stream, "200 OK", &reply).await
        }
        ("POST", ["v1", "sandboxes", _, "execs"]) => {
            let Some(script) = body["script"].as_str() else {
                return respond(
                    &mut stream,
                    "400 Bad Request",
                    &json!({"error": "script is missing"}),
                )
                .await;
            };
            let stdin = body["stdin_base64"]
                .as_str()
                .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok());
            let command = RemoteCommand {
                script: format!(
                    "cd {} || exit 127\n{script}",
                    shell_quote(&options.directory.to_string_lossy())
                ),
                stdin,
                timeout: Duration::from_secs(body["timeout_secs"].as_u64().unwrap_or(600).max(1)),
                max_output: 256 * 1024 * 1024,
            };
            let ran = run_local(
                &options.shell,
                &["-c".into(), command.script.clone()],
                &command,
                &[],
            )
            .await;
            let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
            match ran {
                Ok(output) => {
                    let reply = json!({
                        "stdout_base64": encode(&output.stdout),
                        "stderr_base64": encode(&output.stderr),
                        "exit_code": output.exit_code,
                    });
                    respond(&mut stream, "200 OK", &reply).await
                }
                Err(error) => {
                    respond(
                        &mut stream,
                        "500 Internal Server Error",
                        &json!({"error": error}),
                    )
                    .await
                }
            }
        }
        ("POST", ["v1", "sandboxes", _, "terminate"]) => {
            respond(&mut stream, "200 OK", &json!({})).await
        }
        _ => {
            respond(
                &mut stream,
                "404 Not Found",
                &json!({"error": "unknown path"}),
            )
            .await
        }
    }
}

/// Serve the protocol until the listener fails: every script runs with
/// `options.shell`, as the user who started the server.
pub async fn serve(listener: tokio::net::TcpListener, options: ServeOptions) {
    let options = Arc::new(options);
    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(handle(stream, Arc::clone(&options)));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{BackendSession, BackendSettings};
    use super::*;

    #[tokio::test]
    async fn a_device_runs_commands_and_syncs_files_for_a_remote_agent() {
        let device_dir = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("note.txt"), "hello device").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve(
            listener,
            ServeOptions {
                token: "device-token".into(),
                directory: device_dir.path().to_path_buf(),
                shell: "sh".into(),
            },
        ));
        let variable = format!("STARLINGS_TEST_DEVICE_{}", uuid::Uuid::new_v4().simple());
        std::env::set_var(&variable, "device-token");
        let settings = GatewaySettings {
            url: format!("http://{address}"),
            token_env: variable.clone(),
            allow_http: false,
        };
        settings.validate("device").unwrap();
        let session = BackendSession::new(
            Arc::new(GatewayBackend::new("device", settings.clone())),
            &BackendSettings::default(),
            &uuid::Uuid::new_v4().simple().to_string(),
            None,
        );
        let result = session
            .execute(
                workspace.path(),
                None,
                "sh",
                &["-c".into(), "cat note.txt; echo reply > reply.txt".into()],
                false,
            )
            .await
            .unwrap();
        assert_eq!(result["stdout"], "hello device", "{result}");
        assert_eq!(result["backend"], "device");
        assert_eq!(
            std::fs::read_to_string(device_dir.path().join("note.txt")).unwrap(),
            "hello device"
        );
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("reply.txt")).unwrap(),
            "reply\n"
        );
        session.close().await;

        std::env::set_var(&variable, "wrong");
        let refused = GatewayBackend::new("device", settings)
            .run(RemoteCommand {
                script: "true".into(),
                stdin: None,
                timeout: Duration::from_secs(5),
                max_output: 16,
            })
            .await
            .unwrap_err();
        assert!(refused.contains("401"), "{refused}");
    }

    #[test]
    fn plain_http_to_another_machine_needs_the_operator_to_say_so() {
        let mut settings = GatewaySettings {
            url: "http://10.0.0.5:7811".into(),
            token_env: "TOKEN".into(),
            allow_http: false,
        };
        assert!(settings.validate("device").is_err());
        settings.allow_http = true;
        assert!(settings.validate("device").is_ok());
        settings.token_env.clear();
        assert!(settings.validate("device").is_err());
    }
}
