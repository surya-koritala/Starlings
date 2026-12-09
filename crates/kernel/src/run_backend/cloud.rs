//! Cloud sandboxes as run backends: Daytona (`isolation = "daytona"`) and
//! Vercel Sandbox (`isolation = "vercel"`), over their HTTP APIs. A sandbox
//! is created with the first command and deleted (or, with `persistent`,
//! stopped and kept) when the session ends. Neither API takes standard
//! input, so the session sends it in pieces.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{shell_quote, RemoteCommand, RemoteOutput, RunBackend};

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default()
}

fn token(variable: &str, table: &str) -> Result<String, String> {
    std::env::var(variable)
        .ok()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| {
            format!("[sandbox.{table}] needs its API token in the {variable} environment variable")
        })
}

fn valid_url(url: &str, table: &str) -> Result<(), String> {
    let local = url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost");
    if url.starts_with("https://") || local {
        Ok(())
    } else {
        Err(format!(
            "[sandbox.{table}] api_url must be https (http only for this machine)"
        ))
    }
}

/// Send a request and read its JSON body; a failure status is an error
/// that names the service's own message.
async fn call(request: reqwest::RequestBuilder, what: &str) -> Result<Value, String> {
    let response = request
        .send()
        .await
        .map_err(|error| format!("{what}: {}", error.without_url()))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("{what}: {}", error.without_url()))?;
    if !status.is_success() {
        let brief: String = text.chars().take(300).collect();
        return Err(format!("{what}: HTTP {} {brief}", status.as_u16()));
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Limit `bytes` to `max`.
fn bounded(text: &str, max: usize) -> Vec<u8> {
    text.as_bytes()[..text.len().min(max)].to_vec()
}

/// `[sandbox.daytona]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DaytonaSettings {
    pub api_url: String,
    /// Environment variable that holds the API key.
    pub api_key_env: String,
    /// Image the sandbox is created from; the service's default when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Snapshot to create from, instead of an image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// Region or target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_gb: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_gb: Option<u32>,
    /// Minutes of idleness after which the service stops the sandbox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_stop_minutes: Option<u32>,
    /// Use this existing sandbox instead of creating one; it is never
    /// deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_id: Option<String>,
    /// Stop the sandbox at the end instead of deleting it.
    pub persistent: bool,
    /// Workspace directory in the sandbox.
    pub workspace: String,
}

impl Default for DaytonaSettings {
    fn default() -> Self {
        Self {
            api_url: "https://app.daytona.io/api".into(),
            api_key_env: "DAYTONA_API_KEY".into(),
            image: None,
            snapshot: None,
            target: None,
            cpus: None,
            memory_gb: None,
            disk_gb: None,
            auto_stop_minutes: None,
            sandbox_id: None,
            persistent: false,
            workspace: "/home/daytona/workspace".into(),
        }
    }
}

impl DaytonaSettings {
    pub fn validate(&self) -> Result<(), String> {
        valid_url(&self.api_url, "daytona")?;
        if !self.workspace.starts_with('/') {
            return Err("[sandbox.daytona] workspace must be an absolute path".into());
        }
        Ok(())
    }
}

pub struct DaytonaBackend {
    settings: DaytonaSettings,
    client: reqwest::Client,
    sandbox: tokio::sync::OnceCell<String>,
}

impl DaytonaBackend {
    pub fn new(settings: DaytonaSettings) -> Self {
        Self {
            settings,
            client: client(),
            sandbox: tokio::sync::OnceCell::new(),
        }
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, String> {
        Ok(self
            .client
            .request(
                method,
                format!("{}{path}", self.settings.api_url.trim_end_matches('/')),
            )
            .bearer_auth(token(&self.settings.api_key_env, "daytona")?))
    }

    async fn create(&self) -> Result<String, String> {
        let settings = &self.settings;
        let id = match &settings.sandbox_id {
            Some(id) => {
                let _ = call(
                    self.request(reqwest::Method::POST, &format!("/sandbox/{id}/start"))?,
                    "Daytona start",
                )
                .await;
                id.clone()
            }
            None => {
                let mut body = json!({"labels": {"starlings": "run-backend"}});
                for (key, value) in [
                    ("image", settings.image.clone().map(Value::from)),
                    ("snapshot", settings.snapshot.clone().map(Value::from)),
                    ("target", settings.target.clone().map(Value::from)),
                    ("cpu", settings.cpus.map(Value::from)),
                    ("memory", settings.memory_gb.map(Value::from)),
                    ("disk", settings.disk_gb.map(Value::from)),
                    (
                        "autoStopInterval",
                        settings.auto_stop_minutes.map(Value::from),
                    ),
                ] {
                    if let Some(value) = value {
                        body[key] = value;
                    }
                }
                let created = call(
                    self.request(reqwest::Method::POST, "/sandbox")?.json(&body),
                    "Daytona create",
                )
                .await?;
                created["id"]
                    .as_str()
                    .ok_or("Daytona create: the reply has no sandbox id")?
                    .to_string()
            }
        };
        for _ in 0..120 {
            let state = call(
                self.request(reqwest::Method::GET, &format!("/sandbox/{id}"))?,
                "Daytona state",
            )
            .await?;
            match state["state"].as_str().unwrap_or_default() {
                "started" => return Ok(id),
                "error" | "build_failed" | "destroyed" => {
                    return Err(format!(
                        "the Daytona sandbox failed to start: {}",
                        state["errorReason"].as_str().unwrap_or("no reason given")
                    ))
                }
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        Err("the Daytona sandbox did not start within a minute".into())
    }
}

#[async_trait::async_trait]
impl RunBackend for DaytonaBackend {
    fn name(&self) -> &str {
        "daytona"
    }

    fn workspace(&self) -> String {
        shell_quote(&self.settings.workspace)
    }

    fn native_stdin(&self) -> bool {
        false
    }

    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
        let id = self.sandbox.get_or_try_init(|| self.create()).await?;
        // The API returns one stream; standard error goes to a file that is
        // read back after a marker.
        let marker = format!("@@starlings-stderr-{}", uuid::Uuid::new_v4().simple());
        let script = format!(
            "e=$(mktemp); ( {} ) 2>\"$e\"; s=$?; echo; echo {marker}; cat \"$e\"; rm -f \"$e\"; exit $s",
            command.script
        );
        let reply = call(
            self.request(
                reqwest::Method::POST,
                &format!("/toolbox/{id}/toolbox/process/execute"),
            )?
            .timeout(command.timeout + Duration::from_secs(30))
            .json(&{
                let mut body = json!({"command": format!("sh -c {}", shell_quote(&script))});
                // No limit set: the field is left out, so Daytona sets none.
                if command.timeout < super::NO_TIME_LIMIT {
                    body["timeout"] = command.timeout.as_secs().into();
                }
                body
            }),
            "Daytona execute",
        )
        .await?;
        let result = reply["result"].as_str().unwrap_or_default();
        let (stdout, stderr) = match result.rsplit_once(&format!("\n{marker}\n")) {
            Some((stdout, stderr)) => (stdout, stderr),
            None => (
                result
                    .trim_end()
                    .strip_suffix(&format!("\n{marker}"))
                    .unwrap_or(result),
                "",
            ),
        };
        Ok(RemoteOutput {
            stdout: bounded(stdout, command.max_output),
            stderr: bounded(stderr, command.max_output),
            exit_code: reply["exitCode"]
                .as_i64()
                .and_then(|code| i32::try_from(code).ok()),
        })
    }

    async fn close(&self) {
        let Some(id) = self.sandbox.get() else {
            return;
        };
        let request = match (&self.settings.sandbox_id, self.settings.persistent) {
            (Some(_), _) => return,
            (None, true) => self.request(reqwest::Method::POST, &format!("/sandbox/{id}/stop")),
            (None, false) => self.request(reqwest::Method::DELETE, &format!("/sandbox/{id}")),
        };
        if let Ok(request) = request {
            let _ = call(request, "Daytona end").await;
        }
    }
}

/// `[sandbox.vercel]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VercelSettings {
    pub api_url: String,
    /// Environment variable that holds the access token.
    pub token_env: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Sandbox runtime (`node22`, `python3.13`).
    pub runtime: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vcpus: Option<u32>,
    /// Minutes the sandbox may live.
    pub timeout_minutes: u32,
    /// Use this existing sandbox instead of creating one; it is never
    /// stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_id: Option<String>,
    /// Workspace directory in the sandbox.
    pub workspace: String,
}

impl Default for VercelSettings {
    fn default() -> Self {
        Self {
            api_url: "https://api.vercel.com".into(),
            token_env: "VERCEL_TOKEN".into(),
            team_id: None,
            project_id: None,
            runtime: "node22".into(),
            vcpus: None,
            timeout_minutes: 45,
            sandbox_id: None,
            workspace: "/vercel/sandbox".into(),
        }
    }
}

impl VercelSettings {
    pub fn validate(&self) -> Result<(), String> {
        valid_url(&self.api_url, "vercel")?;
        if !self.workspace.starts_with('/') {
            return Err("[sandbox.vercel] workspace must be an absolute path".into());
        }
        Ok(())
    }
}

pub struct VercelBackend {
    settings: VercelSettings,
    client: reqwest::Client,
    sandbox: tokio::sync::OnceCell<String>,
}

impl VercelBackend {
    pub fn new(settings: VercelSettings) -> Self {
        Self {
            settings,
            client: client(),
            sandbox: tokio::sync::OnceCell::new(),
        }
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, String> {
        let mut request = self
            .client
            .request(
                method,
                format!("{}{path}", self.settings.api_url.trim_end_matches('/')),
            )
            .bearer_auth(token(&self.settings.token_env, "vercel")?);
        if let Some(team) = &self.settings.team_id {
            request = request.query(&[("teamId", team)]);
        }
        Ok(request)
    }

    async fn create(&self) -> Result<String, String> {
        let settings = &self.settings;
        if let Some(id) = &settings.sandbox_id {
            return Ok(id.clone());
        }
        let mut body = json!({
            "runtime": settings.runtime,
            "timeout": u64::from(settings.timeout_minutes) * 60_000,
        });
        if let Some(project) = &settings.project_id {
            body["projectId"] = project.as_str().into();
        }
        if let Some(vcpus) = settings.vcpus {
            body["resources"] = json!({"vcpus": vcpus});
        }
        let created = call(
            self.request(reqwest::Method::POST, "/v1/sandboxes")?
                .json(&body),
            "Vercel create",
        )
        .await?;
        let id = created["sandbox"]["id"]
            .as_str()
            .ok_or("Vercel create: the reply has no sandbox id")?
            .to_string();
        for _ in 0..120 {
            let state = call(
                self.request(reqwest::Method::GET, &format!("/v1/sandboxes/{id}"))?,
                "Vercel state",
            )
            .await?;
            match state["sandbox"]["status"].as_str().unwrap_or_default() {
                "running" => return Ok(id),
                "failed" | "stopped" => return Err("the Vercel sandbox failed to start".into()),
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        Err("the Vercel sandbox did not start within a minute".into())
    }
}

#[async_trait::async_trait]
impl RunBackend for VercelBackend {
    fn name(&self) -> &str {
        "vercel"
    }

    fn workspace(&self) -> String {
        shell_quote(&self.settings.workspace)
    }

    fn native_stdin(&self) -> bool {
        false
    }

    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
        let id = self.sandbox.get_or_try_init(|| self.create()).await?;
        let started = call(
            self.request(reqwest::Method::POST, &format!("/v1/sandboxes/{id}/cmd"))?
                .json(&json!({"command": "sh", "args": ["-c", command.script], "env": {}})),
            "Vercel command",
        )
        .await?;
        let command_id = started["command"]["id"]
            .as_str()
            .ok_or("Vercel command: the reply has no command id")?;
        let path = format!("/v1/sandboxes/{id}/cmd/{command_id}");
        let finished = call(
            self.request(reqwest::Method::GET, &path)?
                .query(&[("wait", "true")])
                .timeout(command.timeout + Duration::from_secs(30)),
            "Vercel command",
        )
        .await;
        let finished = match finished {
            Ok(finished) => finished,
            Err(error) => {
                if let Ok(kill) = self.request(reqwest::Method::POST, &format!("{path}/kill")) {
                    let _ = call(kill.json(&json!({"signal": 9})), "Vercel kill").await;
                }
                return Err(error);
            }
        };
        // Output is a stream of JSON lines, one per chunk.
        let logs = self
            .request(reqwest::Method::GET, &format!("{path}/logs"))?
            .send()
            .await
            .map_err(|error| format!("Vercel logs: {}", error.without_url()))?
            .text()
            .await
            .map_err(|error| format!("Vercel logs: {}", error.without_url()))?;
        let mut output = RemoteOutput {
            exit_code: finished["command"]["exitCode"]
                .as_i64()
                .and_then(|code| i32::try_from(code).ok()),
            ..Default::default()
        };
        for line in logs.lines() {
            let Ok(chunk) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let stream = match chunk["stream"].as_str() {
                Some("stdout") => &mut output.stdout,
                Some("stderr") => &mut output.stderr,
                _ => continue,
            };
            let data = chunk["data"].as_str().unwrap_or_default().as_bytes();
            let room = command.max_output.saturating_sub(stream.len());
            stream.extend_from_slice(&data[..data.len().min(room)]);
        }
        Ok(output)
    }

    async fn close(&self) {
        if self.settings.sandbox_id.is_some() {
            return;
        }
        if let Some(id) = self.sandbox.get() {
            if let Ok(request) =
                self.request(reqwest::Method::POST, &format!("/v1/sandboxes/{id}/stop"))
            {
                let _ = call(request, "Vercel stop").await;
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{BackendSession, BackendSettings};
    use super::*;
    use std::sync::Arc;
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// Run the `sh -c` script a mock received with the local shell.
    fn local(script: &str) -> std::process::Output {
        std::process::Command::new("sh")
            .args(["-c", script])
            .output()
            .unwrap()
    }

    fn unique_env(value: &str) -> String {
        let name = format!("STARLINGS_TEST_TOKEN_{}", uuid::Uuid::new_v4().simple());
        std::env::set_var(&name, value);
        name
    }

    #[tokio::test]
    async fn daytona_creates_runs_syncs_files_and_deletes_the_sandbox() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sandbox"))
            .and(header("authorization", "Bearer day-key"))
            .and(body_partial_json(json!({"image": "debian:12", "cpu": 2})))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"id": "sb1", "state": "creating"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/sandbox/sb1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "started"})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/toolbox/sb1/toolbox/process/execute"))
            .respond_with(|request: &Request| {
                let body: Value = request.body_json().unwrap();
                // `sh -c '<script>'`: let the local shell undo the quoting.
                let output = local(body["command"].as_str().unwrap());
                ResponseTemplate::new(200).set_body_json(json!({
                    "exitCode": output.status.code(),
                    "result": String::from_utf8_lossy(&output.stdout),
                }))
            })
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/sandbox/sb1"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let remote = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("input.txt"), "from the workspace").unwrap();
        let backend = Arc::new(DaytonaBackend::new(DaytonaSettings {
            api_url: server.uri(),
            api_key_env: unique_env("day-key"),
            image: Some("debian:12".into()),
            cpus: Some(2),
            workspace: remote.path().join("ws").to_string_lossy().into_owned(),
            ..Default::default()
        }));
        let session = BackendSession::new(
            backend,
            &BackendSettings::default(),
            &uuid::Uuid::new_v4().simple().to_string(),
            None,
        );
        let result = session
            .execute(
                workspace.path(),
                None,
                "sh",
                &[
                    "-c".into(),
                    "cat input.txt; echo oops >&2; echo out > made.txt; exit 4".into(),
                ],
                false,
            )
            .await
            .unwrap();
        assert_eq!(result["stdout"], "from the workspace", "{result}");
        assert_eq!(result["stderr"], "oops\n");
        assert_eq!(result["exit_code"], 4);
        assert_eq!(result["backend"], "daytona");
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("made.txt")).unwrap(),
            "out\n"
        );
        session.close().await;
    }

    #[tokio::test]
    async fn vercel_runs_a_command_reads_its_streams_and_stops_the_sandbox() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/sandboxes"))
            .and(query_param("teamId", "team_1"))
            .and(header("authorization", "Bearer v-token"))
            .and(body_partial_json(
                json!({"runtime": "node22", "projectId": "prj"}),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"sandbox": {"id": "sbx", "status": "pending"}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/sandboxes/sbx"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"sandbox": {"status": "running"}})),
            )
            .mount(&server)
            .await;
        let outputs: Arc<std::sync::Mutex<Option<std::process::Output>>> = Default::default();
        let ran = Arc::clone(&outputs);
        Mock::given(method("POST"))
            .and(path("/v1/sandboxes/sbx/cmd"))
            .respond_with(move |request: &Request| {
                let body: Value = request.body_json().unwrap();
                assert_eq!(body["command"], "sh");
                *ran.lock().unwrap() = Some(local(body["args"][1].as_str().unwrap()));
                ResponseTemplate::new(200).set_body_json(json!({"command": {"id": "c1"}}))
            })
            .mount(&server)
            .await;
        let done = Arc::clone(&outputs);
        Mock::given(method("GET"))
            .and(path("/v1/sandboxes/sbx/cmd/c1"))
            .and(query_param("wait", "true"))
            .respond_with(move |_: &Request| {
                let code = done.lock().unwrap().as_ref().unwrap().status.code();
                ResponseTemplate::new(200).set_body_json(json!({"command": {"exitCode": code}}))
            })
            .mount(&server)
            .await;
        let logged = Arc::clone(&outputs);
        Mock::given(method("GET"))
            .and(path("/v1/sandboxes/sbx/cmd/c1/logs"))
            .respond_with(move |_: &Request| {
                let output = logged.lock().unwrap().clone().unwrap();
                let lines = format!(
                    "{}\n{}\n",
                    json!({"stream": "stdout", "data": String::from_utf8_lossy(&output.stdout)}),
                    json!({"stream": "stderr", "data": String::from_utf8_lossy(&output.stderr)}),
                );
                ResponseTemplate::new(200).set_body_string(lines)
            })
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/sandboxes/sbx/stop"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;

        let backend = VercelBackend::new(VercelSettings {
            api_url: server.uri(),
            token_env: unique_env("v-token"),
            team_id: Some("team_1".into()),
            project_id: Some("prj".into()),
            ..Default::default()
        });
        let output = backend
            .run(RemoteCommand {
                script: "echo hello; echo warn >&2; exit 2".into(),
                stdin: None,
                timeout: Duration::from_secs(20),
                max_output: 4096,
            })
            .await
            .unwrap();
        assert_eq!(output.stdout, b"hello\n");
        assert_eq!(output.stderr, b"warn\n");
        assert_eq!(output.exit_code, Some(2));
        backend.close().await;
    }

    #[tokio::test]
    async fn a_missing_token_or_a_plain_http_address_is_refused_before_any_request() {
        let backend = DaytonaBackend::new(DaytonaSettings {
            api_url: "http://127.0.0.1:9".into(),
            api_key_env: "STARLINGS_TEST_TOKEN_UNSET".into(),
            ..Default::default()
        });
        let error = backend
            .run(RemoteCommand {
                script: "true".into(),
                stdin: None,
                timeout: Duration::from_secs(1),
                max_output: 1,
            })
            .await
            .unwrap_err();
        assert!(error.contains("STARLINGS_TEST_TOKEN_UNSET"), "{error}");
        assert!(VercelSettings {
            api_url: "http://api.example.com".into(),
            ..Default::default()
        }
        .validate()
        .is_err());
    }
}
