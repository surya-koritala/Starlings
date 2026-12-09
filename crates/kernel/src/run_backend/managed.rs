//! Managed Modal (`[sandbox.modal] managed = true`): Modal sandboxes through
//! a hosted sandbox gateway that holds the Modal account, so this machine
//! needs neither Python, the `modal` package nor a Modal token. The
//! gateway's protocol:
//!
//! - `POST /v1/sandboxes` `{image, cwd, cpu, memoryMiB, timeoutMs,
//!   persistentFilesystem, logicalKey}` returns `{id}`
//! - `POST /v1/sandboxes/ID/execs` `{execId, command, cwd, timeoutMs}`
//!   returns `{execId, status}`, or the result at once
//! - `GET /v1/sandboxes/ID/execs/EXEC` returns `{status, output,
//!   returncode}`; `completed`, `failed`, `cancelled` and `timeout` are final
//! - `POST /v1/sandboxes/ID/execs/EXEC/cancel`
//! - `POST /v1/sandboxes/ID/terminate` `{snapshotBeforeTerminate}`
//!
//! Every request carries `Authorization: Bearer TOKEN`.

use std::time::Duration;

use serde_json::{json, Value};

use super::plugin::ModalSettings;
use super::{shell_quote, RemoteCommand, RemoteOutput, RunBackend};

const FINAL: &[&str] = &["completed", "failed", "cancelled", "timeout"];

pub struct ManagedModalBackend {
    settings: ModalSettings,
    client: reqwest::Client,
    sandbox: tokio::sync::OnceCell<String>,
    key: String,
}

impl ManagedModalBackend {
    pub fn new(settings: ModalSettings) -> Self {
        Self {
            settings,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            sandbox: tokio::sync::OnceCell::new(),
            key: uuid::Uuid::new_v4().simple().to_string(),
        }
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, String> {
        let token = std::env::var(&self.settings.gateway_token_env)
            .ok()
            .filter(|token| !token.is_empty())
            .ok_or_else(|| {
                format!(
                    "managed Modal needs its token in the {} environment variable",
                    self.settings.gateway_token_env
                )
            })?;
        let base = self.settings.gateway_url.as_deref().unwrap_or_default();
        let mut request = self
            .client
            .request(method, format!("{}{path}", base.trim_end_matches('/')))
            .bearer_auth(token)
            .timeout(timeout);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("managed Modal: {}", error.without_url()))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            let message = ["error", "message", "code"]
                .iter()
                .find_map(|key| body[key].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| text.chars().take(300).collect());
            return Err(format!("managed Modal: HTTP {} {message}", status.as_u16()));
        }
        Ok(body)
    }

    async fn create(&self) -> Result<String, String> {
        if let Some(id) = &self.settings.sandbox_id {
            return Ok(id.clone());
        }
        let settings = &self.settings;
        let created = self
            .call(
                reqwest::Method::POST,
                "/v1/sandboxes",
                Some(json!({
                    "image": settings.image,
                    "cwd": settings.workspace,
                    "cpu": settings.cpus.unwrap_or(1),
                    "memoryMiB": settings.memory_mb.unwrap_or(5120),
                    "timeoutMs": u64::from(settings.timeout_minutes) * 60_000,
                    "persistentFilesystem": settings.persistent,
                    "logicalKey": self.key,
                })),
                Duration::from_secs(120),
            )
            .await?;
        created["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .ok_or_else(|| "managed Modal: the create reply has no sandbox id".into())
    }

    fn final_output(body: &Value) -> Option<(String, Option<i32>)> {
        FINAL
            .contains(&body["status"].as_str().unwrap_or_default())
            .then(|| {
                (
                    body["output"].as_str().unwrap_or_default().to_string(),
                    body["returncode"]
                        .as_i64()
                        .and_then(|code| i32::try_from(code).ok()),
                )
            })
    }
}

#[async_trait::async_trait]
impl RunBackend for ManagedModalBackend {
    fn name(&self) -> &str {
        "modal"
    }

    fn workspace(&self) -> String {
        shell_quote(&self.settings.workspace)
    }

    fn native_stdin(&self) -> bool {
        false
    }

    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
        let id = self.sandbox.get_or_try_init(|| self.create()).await?;
        // One output stream: standard error goes to a file read back after
        // a marker.
        let marker = format!("@@starlings-stderr-{}", uuid::Uuid::new_v4().simple());
        let script = format!(
            "e=$(mktemp); ( {} ) 2>\"$e\"; s=$?; echo; echo {marker}; cat \"$e\"; rm -f \"$e\"; exit $s",
            command.script
        );
        let exec = uuid::Uuid::new_v4().to_string();
        let timeout_ms = u64::try_from(command.timeout.as_millis()).unwrap_or(u64::MAX);
        let started = self
            .call(
                reqwest::Method::POST,
                &format!("/v1/sandboxes/{id}/execs"),
                Some(json!({
                    "execId": exec,
                    "command": format!("sh -c {}", shell_quote(&script)),
                    "cwd": self.settings.workspace,
                    "timeoutMs": timeout_ms,
                })),
                Duration::from_secs(30),
            )
            .await?;
        let deadline = tokio::time::Instant::now() + command.timeout + Duration::from_secs(10);
        let (output, code) = match Self::final_output(&started) {
            Some(done) => done,
            None => loop {
                if tokio::time::Instant::now() >= deadline {
                    let _ = self
                        .call(
                            reqwest::Method::POST,
                            &format!("/v1/sandboxes/{id}/execs/{exec}/cancel"),
                            None,
                            Duration::from_secs(10),
                        )
                        .await;
                    return Err(format!(
                        "the command did not finish within {} s",
                        command.timeout.as_secs()
                    ));
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                let polled = self
                    .call(
                        reqwest::Method::GET,
                        &format!("/v1/sandboxes/{id}/execs/{exec}"),
                        None,
                        Duration::from_secs(15),
                    )
                    .await?;
                if let Some(done) = Self::final_output(&polled) {
                    break done;
                }
            },
        };
        let (stdout, stderr) = match output.rsplit_once(&format!("\n{marker}\n")) {
            Some((stdout, stderr)) => (stdout.to_string(), stderr.to_string()),
            None => (
                output
                    .trim_end()
                    .strip_suffix(&format!("\n{marker}"))
                    .unwrap_or(&output)
                    .to_string(),
                String::new(),
            ),
        };
        let bounded = |text: String| text.as_bytes()[..text.len().min(command.max_output)].to_vec();
        Ok(RemoteOutput {
            stdout: bounded(stdout),
            stderr: bounded(stderr),
            exit_code: code,
        })
    }

    async fn close(&self) {
        let (Some(id), None) = (self.sandbox.get(), &self.settings.sandbox_id) else {
            return;
        };
        let _ = self
            .call(
                reqwest::Method::POST,
                &format!("/v1/sandboxes/{id}/terminate"),
                Some(json!({"snapshotBeforeTerminate": self.settings.persistent})),
                Duration::from_secs(60),
            )
            .await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{BackendSession, BackendSettings};
    use super::*;
    use std::sync::{Arc, Mutex};
    use wiremock::matchers::{header, method, path, path_regex};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    /// A managed gateway that runs each exec with the local shell and
    /// answers it on the first poll.
    struct Gateway {
        results: Arc<Mutex<std::collections::HashMap<String, Value>>>,
    }

    impl Respond for Gateway {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let path = request.url.path().to_string();
            if request.method.as_str() == "POST" && path.ends_with("/execs") {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                let command = body["command"].as_str().unwrap().to_string();
                let cwd = body["cwd"].as_str().unwrap().to_string();
                std::fs::create_dir_all(&cwd).unwrap();
                let output = std::process::Command::new("sh")
                    .args(["-c", &command])
                    .current_dir(&cwd)
                    .output()
                    .unwrap();
                let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&output.stderr));
                let id = body["execId"].as_str().unwrap().to_string();
                self.results.lock().unwrap().insert(
                    id.clone(),
                    json!({"status": "completed", "output": text, "returncode": output.status.code()}),
                );
                return ResponseTemplate::new(202)
                    .set_body_json(json!({"execId": id, "status": "running"}));
            }
            let id = path.rsplit('/').next().unwrap();
            match self.results.lock().unwrap().get(id) {
                Some(result) => ResponseTemplate::new(200).set_body_json(result),
                None => ResponseTemplate::new(404).set_body_json(json!({"error": "no such exec"})),
            }
        }
    }

    #[tokio::test]
    async fn managed_modal_creates_runs_polls_syncs_and_terminates() {
        let server = MockServer::start().await;
        let remote = tempfile::tempdir().unwrap();
        let workspace = remote.path().join("ws").to_string_lossy().into_owned();
        Mock::given(method("POST"))
            .and(path("/v1/sandboxes"))
            .and(header("authorization", "Bearer secret-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "sb-1"})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path_regex("^/v1/sandboxes/sb-1/execs.*"))
            .respond_with(Gateway {
                results: Default::default(),
            })
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/sandboxes/sb-1/terminate"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        let variable = format!("STARLINGS_TEST_MODAL_{}", uuid::Uuid::new_v4().simple());
        std::env::set_var(&variable, "secret-token");
        let settings = ModalSettings {
            managed: true,
            gateway_url: Some(server.uri()),
            gateway_token_env: variable.clone(),
            workspace,
            python: String::new(),
            ..ModalSettings::default()
        };
        settings.validate().unwrap();
        let local = tempfile::tempdir().unwrap();
        std::fs::write(local.path().join("in.txt"), "to modal").unwrap();
        let session = BackendSession::new(
            Arc::new(ManagedModalBackend::new(settings)),
            &BackendSettings::default(),
            &uuid::Uuid::new_v4().simple().to_string(),
            None,
        );
        let result = session
            .execute(
                local.path(),
                None,
                "sh",
                &[
                    "-c".into(),
                    "cat in.txt; echo oops >&2; echo back > out.txt; exit 4".into(),
                ],
                false,
            )
            .await
            .unwrap();
        assert_eq!(result["stdout"], "to modal", "{result}");
        assert_eq!(result["stderr"], "oops\n", "{result}");
        assert_eq!(result["exit_code"], 4);
        assert_eq!(
            std::fs::read_to_string(local.path().join("out.txt")).unwrap(),
            "back\n"
        );
        session.close().await;
        std::env::remove_var(&variable);
        assert!(ModalSettings {
            managed: true,
            gateway_url: Some("http://example.com".into()),
            ..ModalSettings::default()
        }
        .validate()
        .is_err());
    }
}
