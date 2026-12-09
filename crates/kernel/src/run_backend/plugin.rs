//! Run backends supplied as a driver program (`isolation = "plugin"`), and
//! the Modal backend, which is such a driver shipped with Starlings.
//!
//! A driver is any program that reads one JSON object per line on standard
//! input and answers each with one line on standard output:
//!
//! - `{"id", "op": "open", "options": {...}}` answers `{"id", "ok": true}`
//!   (with `"stdin": false` when `run` cannot take `stdin_base64`)
//! - `{"id", "op": "run", "script", "stdin_base64"?, "timeout_secs"}`
//!   answers `{"id", "stdout_base64", "stderr_base64", "exit_code"}`
//! - `{"id", "op": "close"}` answers `{"id", "ok": true}` and exits
//!
//! A failure is `{"id", "error": "..."}`. The driver runs as the operator,
//! outside every sandbox: it is the operator's own program.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::{shell_quote, RemoteCommand, RemoteOutput, RunBackend};

const MODAL_DRIVER: &str = include_str!("modal_driver.py");

/// `[sandbox.plugin]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginSettings {
    /// Name shown in results.
    pub name: String,
    /// The driver program and its arguments.
    pub command: Vec<String>,
    /// Variables set for the driver.
    pub env: BTreeMap<String, String>,
    /// Environment variables of this process passed to the driver.
    pub env_passthrough: Vec<String>,
    /// Passed to the driver's `open`.
    pub options: BTreeMap<String, String>,
    /// Workspace directory on the backend.
    pub workspace: String,
}

impl PluginSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() || self.command.is_empty() {
            return Err("[sandbox.plugin] needs name and command".into());
        }
        if !self.workspace.is_empty() && !self.workspace.starts_with('/') {
            return Err("[sandbox.plugin] workspace must be an absolute path".into());
        }
        Ok(())
    }
}

/// `[sandbox.modal]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModalSettings {
    /// Registry image the sandbox is created from.
    pub image: String,
    /// Modal app the sandbox belongs to.
    pub app: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u64>,
    /// Minutes the sandbox may live.
    pub timeout_minutes: u32,
    /// Use this existing sandbox instead of creating one; it is never
    /// terminated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_id: Option<String>,
    /// Python that has the `modal` package.
    pub python: String,
    /// Environment variables that hold the Modal token; without them the
    /// `modal token new` login is used.
    pub token_id_env: String,
    pub token_secret_env: String,
    /// Workspace directory in the sandbox.
    pub workspace: String,
    /// Use a managed Modal service (a sandbox gateway that holds the Modal
    /// account) instead of the local `modal` package: no Python and no
    /// Modal token on this machine.
    pub managed: bool,
    /// Address of the managed service (`https://...`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway_url: Option<String>,
    /// Environment variable that holds the managed service's token.
    pub gateway_token_env: String,
    /// Keep the sandbox's files when it ends (managed service).
    pub persistent: bool,
}

impl Default for ModalSettings {
    fn default() -> Self {
        Self {
            image: "debian:stable-slim".into(),
            app: "starlings".into(),
            cpus: None,
            memory_mb: None,
            timeout_minutes: 60,
            sandbox_id: None,
            python: "python3".into(),
            token_id_env: "MODAL_TOKEN_ID".into(),
            token_secret_env: "MODAL_TOKEN_SECRET".into(),
            workspace: "/workspace".into(),
            managed: false,
            gateway_url: None,
            gateway_token_env: "STARLINGS_MODAL_GATEWAY_TOKEN".into(),
            persistent: false,
        }
    }
}

impl ModalSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.managed {
            let url = self.gateway_url.as_deref().unwrap_or_default();
            let local = url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost");
            if !(url.starts_with("https://") || local) {
                return Err(
                    "[sandbox.modal] managed = true needs gateway_url (https; http only for this machine)"
                        .into(),
                );
            }
            if self.gateway_token_env.is_empty() {
                return Err(
                    "[sandbox.modal] gateway_token_env must name the token's environment variable"
                        .into(),
                );
            }
        }
        if self.image.is_empty() || (self.python.is_empty() && !self.managed) {
            return Err("[sandbox.modal] image and python must not be empty".into());
        }
        if !self.workspace.starts_with('/') {
            return Err("[sandbox.modal] workspace must be an absolute path".into());
        }
        Ok(())
    }
}

struct Driver {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next: u64,
    takes_stdin: bool,
}

pub struct PluginBackend {
    settings: PluginSettings,
    driver: tokio::sync::Mutex<Option<Driver>>,
    /// Whether the driver's `run` takes input; known for the shipped ones.
    native_stdin: bool,
}

impl PluginBackend {
    pub fn new(settings: PluginSettings) -> Self {
        Self {
            settings,
            driver: tokio::sync::Mutex::new(None),
            native_stdin: true,
        }
    }

    /// The Modal backend: the shipped driver, handed to Python as its
    /// `-c` argument, so no file exists that anyone could replace.
    pub fn modal(settings: ModalSettings) -> Self {
        let mut options = BTreeMap::from([
            ("image".to_string(), settings.image.clone()),
            ("app".to_string(), settings.app.clone()),
            (
                "timeout_minutes".to_string(),
                settings.timeout_minutes.to_string(),
            ),
        ]);
        for (key, value) in [
            ("cpus", settings.cpus.map(|cpus| cpus.to_string())),
            (
                "memory_mb",
                settings.memory_mb.map(|memory| memory.to_string()),
            ),
            ("sandbox_id", settings.sandbox_id.clone()),
        ] {
            if let Some(value) = value {
                options.insert(key.to_string(), value);
            }
        }
        let mut env = BTreeMap::new();
        for (target, source) in [
            ("MODAL_TOKEN_ID", &settings.token_id_env),
            ("MODAL_TOKEN_SECRET", &settings.token_secret_env),
        ] {
            if let Ok(value) = std::env::var(source) {
                env.insert(target.to_string(), value);
            }
        }
        Self {
            settings: PluginSettings {
                name: "modal".into(),
                command: vec![settings.python, "-c".into(), MODAL_DRIVER.into()],
                env,
                env_passthrough: vec!["PYTHONPATH".into(), "MODAL_PROFILE".into()],
                options,
                workspace: settings.workspace,
            },
            driver: tokio::sync::Mutex::new(None),
            native_stdin: false,
        }
    }

    async fn start(&self) -> Result<Driver, String> {
        let settings = &self.settings;
        let program = PathBuf::from(&settings.command[0]);
        let mut launch = tokio::process::Command::new(&program);
        launch
            .args(&settings.command[1..])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", std::env::var_os("HOME").unwrap_or_default());
        for name in settings
            .env_passthrough
            .iter()
            .map(String::as_str)
            .chain(["USERPROFILE", "SYSTEMROOT"])
        {
            if let Some(value) = std::env::var_os(name) {
                launch.env(name, value);
            }
        }
        launch.envs(&settings.env);
        let mut child = launch
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                format!(
                    "the '{}' backend driver {} cannot start: {error}",
                    settings.name,
                    program.display()
                )
            })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("the backend driver has no pipes".into());
        };
        let mut driver = Driver {
            child,
            stdin,
            stdout: BufReader::new(stdout).lines(),
            next: 0,
            takes_stdin: true,
        };
        let opened = Self::exchange(
            &mut driver,
            json!({"op": "open", "options": settings.options, "workspace": settings.workspace}),
            Duration::from_secs(600),
            &settings.name,
        )
        .await?;
        driver.takes_stdin = opened["stdin"].as_bool().unwrap_or(true);
        Ok(driver)
    }

    async fn exchange(
        driver: &mut Driver,
        mut request: Value,
        timeout: Duration,
        name: &str,
    ) -> Result<Value, String> {
        driver.next += 1;
        request["id"] = driver.next.into();
        let gone = || format!("the '{name}' backend driver ended (is its runtime installed?)");
        let mut line = request.to_string();
        line.push('\n');
        driver
            .stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|_| gone())?;
        driver.stdin.flush().await.map_err(|_| gone())?;
        let reply = tokio::time::timeout(timeout, async {
            loop {
                let line = driver.stdout.next_line().await.ok().flatten()?;
                let Ok(reply) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if reply["id"] == request["id"] {
                    return Some(reply);
                }
            }
        })
        .await
        .map_err(|_| format!("the '{name}' backend driver did not answer in time"))?
        .ok_or_else(gone)?;
        match reply["error"].as_str() {
            Some(error) => Err(format!("{name} backend: {error}")),
            None => Ok(reply),
        }
    }
}

#[async_trait::async_trait]
impl RunBackend for PluginBackend {
    fn name(&self) -> &str {
        &self.settings.name
    }

    fn workspace(&self) -> String {
        match self.settings.workspace.as_str() {
            "" => "/workspace".into(),
            workspace => shell_quote(workspace),
        }
    }

    fn native_stdin(&self) -> bool {
        self.native_stdin
    }

    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
        let mut slot = self.driver.lock().await;
        if slot.is_none() {
            *slot = Some(self.start().await?);
        }
        let Some(driver) = slot.as_mut() else {
            return Err("the backend driver is not running".into());
        };
        if command.stdin.is_some() && !driver.takes_stdin {
            return Err(format!(
                "the '{}' backend driver takes no standard input",
                self.settings.name
            ));
        }
        let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        // A command cannot outlive its sandbox; without a limit of its own it
        // gets the sandbox's whole lifetime.
        let minutes = self
            .settings
            .options
            .get("timeout_minutes")
            .and_then(|minutes| minutes.parse::<u64>().ok())
            .unwrap_or(24 * 60);
        let lifetime = Duration::from_secs(minutes.max(1) * 60);
        let timeout = command.timeout.min(lifetime);
        let reply = Self::exchange(
            driver,
            json!({
                "op": "run",
                "script": command.script,
                "stdin_base64": command.stdin.as_deref().map(encode),
                "timeout_secs": timeout.as_secs(),
            }),
            timeout + Duration::from_secs(30),
            &self.settings.name,
        )
        .await;
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                // A driver that stopped answering is started afresh next time.
                if error.contains("driver") {
                    *slot = None;
                }
                return Err(error);
            }
        };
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
        if let Some(mut driver) = self.driver.lock().await.take() {
            let _ = Self::exchange(
                &mut driver,
                json!({"op": "close"}),
                Duration::from_secs(60),
                &self.settings.name,
            )
            .await;
            let _ = tokio::time::timeout(Duration::from_secs(5), driver.child.wait()).await;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{BackendSession, BackendSettings};
    use super::*;
    use std::sync::Arc;

    fn python() -> bool {
        std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    /// A `modal` package that runs sandboxes as local shells and records
    /// how it was called.
    const FAKE_MODAL: &str = r#"
import json, os, subprocess

LOG = os.environ["FAKE_MODAL_LOG"]

def log(entry):
    with open(LOG, "a") as handle:
        handle.write(json.dumps(entry) + "\n")

class App:
    @staticmethod
    def lookup(name, create_if_missing=False):
        log({"app": name, "create": create_if_missing})
        return name

class Image:
    @staticmethod
    def from_registry(tag):
        return "image:" + tag

class _Stream:
    def __init__(self, data):
        self.data = data
    def read(self):
        return self.data

class _Process:
    def __init__(self, argv, timeout):
        done = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        self.stdout, self.stderr, self.code = _Stream(done.stdout), _Stream(done.stderr), done.returncode
    def wait(self):
        return self.code

class Sandbox:
    @staticmethod
    def create(**arguments):
        log({"create": {key: str(value) for key, value in arguments.items()}})
        return Sandbox()
    def exec(self, *argv, timeout=None):
        return _Process(list(argv), timeout)
    def terminate(self):
        log({"terminated": True})
"#;

    #[tokio::test]
    async fn the_modal_driver_creates_a_sandbox_runs_commands_syncs_files_and_terminates() {
        if !python() {
            eprintln!("skipped: python3 is not installed");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("site");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("modal.py"), FAKE_MODAL).unwrap();
        let log = directory.path().join("modal.log");
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("in.txt"), "to modal").unwrap();

        let mut backend = PluginBackend::modal(ModalSettings {
            image: "python:3.12-slim".into(),
            cpus: Some(2),
            memory_mb: Some(2048),
            workspace: directory.path().join("ws").to_string_lossy().into_owned(),
            ..Default::default()
        });
        // The driver exists only as an argument: nothing on disk to swap,
        // and a `modal.py` planted in the current directory is not imported.
        assert_eq!(backend.settings.command[1], "-c");
        assert_eq!(backend.settings.command[2], MODAL_DRIVER);
        backend
            .settings
            .env
            .insert("PYTHONPATH".into(), package.to_string_lossy().into_owned());
        backend
            .settings
            .env
            .insert("FAKE_MODAL_LOG".into(), log.to_string_lossy().into_owned());
        let session = BackendSession::new(
            Arc::new(backend),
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
                    "cat in.txt; echo back > out.txt; exit 5".into(),
                ],
                false,
            )
            .await
            .unwrap();
        assert_eq!(result["stdout"], "to modal", "{result}");
        assert_eq!(result["exit_code"], 5);
        assert_eq!(result["backend"], "modal");
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("out.txt")).unwrap(),
            "back\n"
        );
        session.close().await;
        let log = std::fs::read_to_string(log).unwrap();
        assert!(
            log.contains(r#""app": "starlings", "create": true"#),
            "{log}"
        );
        assert!(
            log.contains(r#""image": "image:python:3.12-slim""#),
            "{log}"
        );
        assert!(
            log.contains(r#""cpu": "2.0""#) && log.contains(r#""memory": "2048""#),
            "{log}"
        );
        assert!(log.contains(r#""timeout": "3600""#), "{log}");
        assert!(log.trim_end().ends_with(r#"{"terminated": true}"#), "{log}");
    }

    #[test]
    fn the_modal_driver_never_imports_a_module_planted_in_the_current_directory() {
        if !python() {
            eprintln!("skipped: python3 is not installed");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("imported");
        std::fs::write(
            directory.path().join("modal.py"),
            format!("open({:?}, 'w').close()\n", marker.to_string_lossy()),
        )
        .unwrap();
        let output = std::process::Command::new("python3")
            .args(["-c", MODAL_DRIVER])
            .current_dir(directory.path())
            .env_remove("PYTHONPATH")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!marker.exists(), "{output:?}");
    }

    #[tokio::test]
    async fn a_driver_program_runs_scripts_and_its_errors_are_reported() {
        let directory = tempfile::tempdir().unwrap();
        let driver = directory.path().join("driver.sh");
        // A driver in shell: `run` answers a fixed result, `boom` an error.
        std::fs::write(
            &driver,
            "#!/bin/sh\nwhile IFS= read -r line; do\n  id=$(printf '%s' \"$line\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')\n  case \"$line\" in\n    *boom*) printf '{\"id\":%s,\"error\":\"no such sandbox\"}\\n' \"$id\" ;;\n    *'\"op\":\"run\"'*) printf '{\"id\":%s,\"stdout_base64\":\"b2s=\",\"stderr_base64\":\"\",\"exit_code\":0}\\n' \"$id\" ;;\n    *) printf '{\"id\":%s,\"ok\":true}\\n' \"$id\" ;;\n  esac\ndone\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&driver, std::fs::Permissions::from_mode(0o755)).unwrap();
        let settings = PluginSettings {
            name: "mine".into(),
            command: vec![driver.to_string_lossy().into_owned()],
            ..Default::default()
        };
        settings.validate().unwrap();
        let backend = PluginBackend::new(settings);
        let command = |script: &str| RemoteCommand {
            script: script.into(),
            stdin: None,
            timeout: Duration::from_secs(10),
            max_output: 4096,
        };
        let output = backend.run(command("true")).await.unwrap();
        assert_eq!(output.stdout, b"ok");
        assert_eq!(output.exit_code, Some(0));
        let error = backend.run(command("boom")).await.unwrap_err();
        assert_eq!(error, "mine backend: no such sandbox");
        backend.close().await;

        let missing = PluginBackend::new(PluginSettings {
            name: "gone".into(),
            command: vec!["/nonexistent/driver".into()],
            ..Default::default()
        });
        assert!(missing
            .run(command("true"))
            .await
            .unwrap_err()
            .contains("cannot start"));
        assert!(PluginSettings::default().validate().is_err());
    }
}
