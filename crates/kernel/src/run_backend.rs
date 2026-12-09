//! Run backends: where the commands of an agent with
//! [`IsolationLevel::Remote`](crate::IsolationLevel::Remote) run.
//!
//! Linux analogue: the hypervisor interface. One trait ([`RunBackend`]: run
//! a shell script with optional standard input) is implemented by every
//! place a command can run other than the native process sandbox: a host
//! over SSH, a kept Docker container, an Apptainer instance, a cloud sandbox
//! (Modal, Daytona, Vercel), another computer running `starlings device
//! serve`, or an operator-supplied driver program. Everything else is built
//! once on top of that trait in [`BackendSession`]: the command line and its
//! quoting, environment pass-through, background commands, pseudo-terminals,
//! `sudo` and file sync between the agent's workspace and the backend.
//!
//! Commands reach a backend only through the sandbox manager, so the syscall
//! gate decides every call as for local commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::process_sandbox::{DefaultIsolation, ProcessSandboxSettings};

pub mod apptainer;
pub mod cloud;
pub mod docker;
pub mod gateway;
pub mod plugin;
mod sync;

/// Bytes kept of each output stream of one command.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// Bytes of each stream a background listing shows; one job shows more.
const LISTED_TAIL_BYTES: usize = 2 * 1024;
const JOB_TAIL_BYTES: usize = 64 * 1024;

/// One shell script for a backend to run.
#[derive(Debug, Clone)]
pub struct RemoteCommand {
    /// POSIX `sh` script.
    pub script: String,
    /// Bytes for the script's standard input.
    pub stdin: Option<Vec<u8>>,
    pub timeout: Duration,
    /// Bytes kept of each output stream.
    pub max_output: usize,
}

/// What a script wrote and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
}

/// A place commands run.
#[async_trait::async_trait]
pub trait RunBackend: Send + Sync {
    /// Short name, shown in results (`ssh`, `docker`, `modal`, ...).
    fn name(&self) -> &str;
    /// The workspace directory on the backend, as a shell word.
    fn workspace(&self) -> String;
    /// Whether the backend sees the agent's local workspace directly (a
    /// bind mount), so nothing is synced.
    fn shares_workspace(&self) -> bool {
        false
    }
    /// Whether [`RemoteCommand::stdin`] is delivered by [`Self::run`]. When
    /// not, the session uploads it in pieces through scripts.
    fn native_stdin(&self) -> bool {
        true
    }
    /// Run one script to its end.
    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String>;
    /// Release what the backend holds (stop the container, end the sandbox).
    async fn close(&self) {}
}

/// POSIX shell single-quoting: the shell sees exactly `word`.
pub fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// `program` and `arguments`, every word quoted.
pub fn quoted_words(program: &str, arguments: &[String]) -> String {
    std::iter::once(program)
        .chain(arguments.iter().map(String::as_str))
        .map(shell_quote)
        .collect::<Vec<_>>()
        .join(" ")
}

/// `[sandbox.remote]`: what every run backend does around a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RemoteOptions {
    /// Copy changed workspace files to the backend before each command and
    /// changed backend files back after it, so the file tools and the
    /// commands see the same files.
    pub sync: bool,
    /// File and directory names never synced, at any depth.
    pub sync_exclude: Vec<String>,
    /// Most bytes one sync moves in one direction; the rest waits for the
    /// next command.
    pub sync_max_bytes: u64,
    /// Take the backend's executable bit for files fetched from it. Off:
    /// fetched files keep the local mode (new ones get the default).
    pub sync_modes: bool,
    /// Environment variables of this process passed to every command.
    pub env_passthrough: Vec<String>,
    /// Variables set for every command.
    pub env: BTreeMap<String, String>,
    /// Seconds one command may take; 0 means a day.
    pub timeout_secs: u64,
    /// Tell the agent when a background command ends.
    pub notify_on_exit: bool,
}

impl Default for RemoteOptions {
    fn default() -> Self {
        Self {
            sync: true,
            sync_exclude: [".git", "node_modules", "target", ".venv", "__pycache__"]
                .map(String::from)
                .to_vec(),
            sync_max_bytes: 256 * 1024 * 1024,
            sync_modes: false,
            env_passthrough: Vec::new(),
            env: BTreeMap::new(),
            timeout_secs: 600,
            notify_on_exit: true,
        }
    }
}

impl RemoteOptions {
    fn timeout(&self) -> Duration {
        match self.timeout_secs {
            0 => Duration::from_secs(24 * 60 * 60),
            seconds => Duration::from_secs(seconds),
        }
    }

    fn validate(&self) -> Result<(), String> {
        let name_ok = |name: &str| {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        for name in self.env_passthrough.iter().chain(self.env.keys()) {
            if !name_ok(name) {
                return Err(format!(
                    "[sandbox.remote] '{name}' is not a valid environment variable name"
                ));
            }
        }
        for name in &self.sync_exclude {
            if name.is_empty() || name.contains(['/', '\0', '\n', '\'']) {
                return Err(format!(
                    "[sandbox.remote] sync_exclude entry '{name}' must be a plain file name"
                ));
            }
        }
        Ok(())
    }
}

/// `[sandbox.sudo]`: how `sudo` gets its password on a run backend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SudoSettings {
    /// Environment variable of this process that holds the password. When
    /// set and present, a `sudo` command the agent runs gets it on standard
    /// input (`sudo -S`), written by Starlings and then closed: it is never
    /// put on a command line, in a file or in the environment of the backend.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_env: Option<String>,
}

/// The run-backend tables of `[sandbox]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackendSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docker: Option<docker::DockerSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apptainer: Option<apptainer::ApptainerSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modal: Option<plugin::ModalSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daytona: Option<cloud::DaytonaSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vercel: Option<cloud::VercelSettings>,
    /// `[sandbox.device]`: a computer running `starlings device serve`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<gateway::GatewaySettings>,
    /// `[sandbox.gateway]`: any service that speaks the same protocol.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway: Option<gateway::GatewaySettings>,
    /// `[sandbox.plugin]`: an operator-supplied driver program.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<plugin::PluginSettings>,
    pub remote: RemoteOptions,
    pub sudo: SudoSettings,
}

/// Whether `isolation` names a run backend (commands leave the native
/// process sandbox).
pub fn is_run_backend(isolation: DefaultIsolation) -> bool {
    !matches!(
        isolation,
        DefaultIsolation::Auto | DefaultIsolation::Filesystem | DefaultIsolation::Process
    )
}

/// The `[sandbox] isolation` value of a backend name given on the command
/// line (`--backend`).
pub fn parse_isolation(name: &str) -> Result<DefaultIsolation, String> {
    serde_json::from_value(serde_json::Value::String(name.to_ascii_lowercase())).map_err(|_| {
        format!(
            "unknown backend '{name}': use auto, process, filesystem, ssh, docker, apptainer, singularity, modal, daytona, vercel, device, gateway or plugin"
        )
    })
}

fn missing(table: &str) -> String {
    format!("isolation = \"{table}\" needs [sandbox.{table}]")
}

/// Check the settings of the selected run backend without contacting it.
/// Returns one line that says where commands run.
pub fn check(settings: &ProcessSandboxSettings) -> Result<String, String> {
    let backends = &settings.backends;
    backends.remote.validate()?;
    match settings.isolation {
        DefaultIsolation::Ssh => {
            let ssh = settings.ssh.as_ref().ok_or_else(|| missing("ssh"))?;
            ssh.validate()?;
            Ok(format!("commands run on {} over SSH", ssh.host))
        }
        DefaultIsolation::Docker => {
            let docker = backends.docker.clone().unwrap_or_default();
            docker.validate()?;
            Ok(format!(
                "commands run in a Docker container of {}",
                docker.image
            ))
        }
        DefaultIsolation::Apptainer | DefaultIsolation::Singularity => {
            let apptainer = backends
                .apptainer
                .as_ref()
                .ok_or_else(|| missing("apptainer"))?;
            apptainer.validate()?;
            Ok(format!(
                "commands run in an Apptainer instance of {}",
                apptainer.image
            ))
        }
        DefaultIsolation::Modal => {
            let modal = backends.modal.clone().unwrap_or_default();
            modal.validate()?;
            Ok(format!(
                "commands run in a Modal sandbox of {}",
                modal.image
            ))
        }
        DefaultIsolation::Daytona => {
            let daytona = backends.daytona.clone().unwrap_or_default();
            daytona.validate()?;
            Ok(format!(
                "commands run in a Daytona sandbox at {}",
                daytona.api_url
            ))
        }
        DefaultIsolation::Vercel => {
            let vercel = backends.vercel.clone().unwrap_or_default();
            vercel.validate()?;
            Ok(format!(
                "commands run in a Vercel sandbox at {}",
                vercel.api_url
            ))
        }
        DefaultIsolation::Device => {
            let device = backends.device.as_ref().ok_or_else(|| missing("device"))?;
            device.validate("device")?;
            Ok(format!("commands run on the device at {}", device.url))
        }
        DefaultIsolation::Gateway => {
            let gateway = backends
                .gateway
                .as_ref()
                .ok_or_else(|| missing("gateway"))?;
            gateway.validate("gateway")?;
            Ok(format!("commands run through {}", gateway.url))
        }
        DefaultIsolation::Plugin => {
            let plugin = backends.plugin.as_ref().ok_or_else(|| missing("plugin"))?;
            plugin.validate()?;
            Ok(format!(
                "commands run through the '{}' backend driver",
                plugin.name
            ))
        }
        DefaultIsolation::Auto | DefaultIsolation::Filesystem | DefaultIsolation::Process => {
            Err("no run backend is selected".into())
        }
    }
}

/// Build the selected backend for one sandbox. `workspace` is the agent's
/// local workspace (bind-mounted by the container backends) and `key`
/// names the sandbox in container and directory names.
pub fn build(
    settings: &ProcessSandboxSettings,
    workspace: &Path,
    key: &str,
) -> Result<Arc<dyn RunBackend>, String> {
    check(settings)?;
    let backends = &settings.backends;
    Ok(match settings.isolation {
        DefaultIsolation::Ssh => Arc::new(crate::ssh_sandbox::SshBackend::new(
            settings.ssh.clone().unwrap_or_default(),
            key,
        )),
        DefaultIsolation::Docker => Arc::new(docker::DockerBackend::new(
            backends.docker.clone().unwrap_or_default(),
            workspace,
            key,
        )),
        DefaultIsolation::Apptainer | DefaultIsolation::Singularity => {
            Arc::new(apptainer::ApptainerBackend::new(
                backends.apptainer.clone().unwrap_or_default(),
                workspace,
                key,
            ))
        }
        DefaultIsolation::Modal => Arc::new(plugin::PluginBackend::modal(
            backends.modal.clone().unwrap_or_default(),
        )),
        DefaultIsolation::Daytona => Arc::new(cloud::DaytonaBackend::new(
            backends.daytona.clone().unwrap_or_default(),
        )),
        DefaultIsolation::Vercel => Arc::new(cloud::VercelBackend::new(
            backends.vercel.clone().unwrap_or_default(),
        )),
        DefaultIsolation::Device => Arc::new(gateway::GatewayBackend::new(
            "device",
            backends.device.clone().unwrap_or_default(),
        )),
        DefaultIsolation::Gateway => Arc::new(gateway::GatewayBackend::new(
            "gateway",
            backends.gateway.clone().unwrap_or_default(),
        )),
        DefaultIsolation::Plugin => Arc::new(plugin::PluginBackend::new(
            backends.plugin.clone().unwrap_or_default(),
        )),
        DefaultIsolation::Auto | DefaultIsolation::Filesystem | DefaultIsolation::Process => {
            return Err("no run backend is selected".into())
        }
    })
}

/// Called with one line when a background command ends.
pub type ExitNotifier = Arc<dyn Fn(String) + Send + Sync>;

/// Queue a line for the agent's turn (or its next one) when one of its
/// background commands ends by itself.
pub(crate) fn install_exit_notifier(kernel: &Arc<crate::AgentKernelImpl>) {
    let kernel_ref = Arc::downgrade(kernel);
    kernel
        .sandbox_manager
        .set_exit_notifier(Arc::new(move |agent, line| {
            let (Some(kernel), Ok(runtime)) =
                (kernel_ref.upgrade(), tokio::runtime::Handle::try_current())
            else {
                return;
            };
            runtime.spawn(async move {
                if let Ok(steering) = kernel.agent_steering_handle(agent).await {
                    let _ = steering.push(line);
                }
            });
        }));
}

/// What `sudo` printed when it could not ask for a password.
pub fn sudo_note(stderr: &str, password_configured: bool) -> Option<&'static str> {
    let asked = stderr.contains("sudo: a password is required")
        || stderr.contains("sudo: a terminal is required")
        || stderr.contains("sudo: no tty present")
        || stderr.contains("sudo: no askpass program");
    let refused = stderr.contains("\"no new privileges\" flag is set");
    match (asked, refused, password_configured) {
        (_, true, _) => Some(
            "sudo cannot work in the process sandbox: it never grants privileges. Use a run backend where the account may use sudo.",
        ),
        (true, _, false) => Some(
            "sudo needs a password and none is configured: on a run backend, set [sandbox.sudo] password_env to the name of an environment variable that holds it, or use an account with passwordless sudo.",
        ),
        (true, _, true) => Some("sudo did not accept the configured password."),
        _ => None,
    }
}

struct RemoteJob {
    id: String,
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    interactive: bool,
    started_at: chrono::DateTime<chrono::Utc>,
    /// `exited` or `killed` with the exit code, once known.
    ended: Option<(&'static str, Option<i32>)>,
}

/// One sandbox's use of a backend: its commands, background commands and
/// file sync.
pub struct BackendSession {
    backend: Arc<dyn RunBackend>,
    options: RemoteOptions,
    sudo_password: Option<String>,
    /// Remote directory for job files and the sync marker. Holds only `[a-z0-9/-]`, so it needs no quoting.
    state_dir: String,
    prepared: tokio::sync::OnceCell<()>,
    sync: tokio::sync::Mutex<sync::SyncState>,
    jobs: Mutex<Vec<RemoteJob>>,
    next_job: AtomicU64,
    notifier: Option<ExitNotifier>,
}

impl BackendSession {
    /// A session on `backend` for the sandbox named `key`.
    pub fn new(
        backend: Arc<dyn RunBackend>,
        backends: &BackendSettings,
        key: &str,
        notifier: Option<ExitNotifier>,
    ) -> Arc<Self> {
        let key: String = key
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(16)
            .collect::<String>()
            .to_ascii_lowercase();
        let sudo_password = backends
            .sudo
            .password_env
            .as_deref()
            .and_then(|name| std::env::var(name).ok())
            .filter(|password| !password.is_empty());
        Arc::new(Self {
            backend,
            options: backends.remote.clone(),
            sudo_password,
            state_dir: format!("/tmp/starlings-{key}"),
            prepared: tokio::sync::OnceCell::new(),
            sync: Default::default(),
            jobs: Mutex::new(Vec::new()),
            next_job: AtomicU64::new(0),
            notifier: notifier.filter(|_| backends.remote.notify_on_exit),
        })
    }

    /// The backend's name.
    pub fn backend_name(&self) -> &str {
        self.backend.name()
    }

    /// Run a script, delivering standard input in pieces where the backend
    /// has no channel for it.
    pub(crate) async fn run(
        &self,
        script: String,
        stdin: Option<Vec<u8>>,
        max_output: usize,
    ) -> Result<RemoteOutput, String> {
        let timeout = self.options.timeout();
        let bytes = match stdin {
            Some(bytes) if !self.backend.native_stdin() => bytes,
            stdin => {
                return self
                    .backend
                    .run(RemoteCommand {
                        script,
                        stdin,
                        timeout,
                        max_output,
                    })
                    .await
            }
        };
        // 48 KiB of input is 64 KiB of base64: under every argument limit.
        let upload = format!(
            "{}/in-{}",
            self.state_dir,
            self.next_job.fetch_add(1, Ordering::Relaxed)
        );
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        for (index, piece) in encoded.as_bytes().chunks(64 * 1024).enumerate() {
            let piece = std::str::from_utf8(piece).unwrap_or_default();
            let output = self
                .backend
                .run(RemoteCommand {
                    script: format!(
                        "mkdir -p {} && printf %s '{piece}' {} {upload}.b64",
                        self.state_dir,
                        if index == 0 { ">" } else { ">>" }
                    ),
                    stdin: None,
                    timeout,
                    max_output: 4096,
                })
                .await?;
            if output.exit_code != Some(0) {
                return Err(format!(
                    "input could not be sent to the {} backend: {}",
                    self.backend.name(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
        }
        self.backend
            .run(RemoteCommand {
                script: format!(
                    "base64 -d < {upload}.b64 > {upload} && rm -f {upload}.b64 || exit 125\n{{\n{script}\n}} < {upload}\ns=$?; rm -f {upload}; exit $s"
                ),
                stdin: None,
                timeout,
                max_output,
            })
            .await
    }

    async fn prepare(&self) -> Result<(), String> {
        self.prepared
            .get_or_try_init(|| async {
                let workspace = self.backend.workspace();
                let script = format!(
                    "umask 077; mkdir -p {state}/jobs && mkdir -p {workspace}",
                    state = self.state_dir
                );
                let output = self.run(script, None, 4096).await?;
                if output.exit_code == Some(0) {
                    Ok(())
                } else {
                    Err(format!(
                        "the {} backend could not prepare its workspace: {}",
                        self.backend.name(),
                        String::from_utf8_lossy(&output.stderr).trim()
                    ))
                }
            })
            .await
            .copied()
    }

    /// The lines before a command: the directory and the environment.
    fn preamble(&self, cwd: Option<&Path>) -> String {
        let mut directory = self.backend.workspace();
        if let Some(cwd) = cwd.filter(|cwd| !cwd.as_os_str().is_empty()) {
            directory.push('/');
            directory.push_str(&shell_quote(&cwd.to_string_lossy().replace('\\', "/")));
        }
        let mut script = format!("cd {directory} || exit 127\n");
        for name in &self.options.env_passthrough {
            if let Ok(value) = std::env::var(name) {
                script.push_str(&format!("export {name}={}\n", shell_quote(&value)));
            }
        }
        for (name, value) in &self.options.env {
            script.push_str(&format!("export {name}={}\n", shell_quote(value)));
        }
        script
    }

    /// The command as shell words, and the password for its standard input
    /// when it is `sudo` and one is configured: `sudo -S -p ''` reads that one
    /// line, then the pipe ends. Only a command run to its end without a
    /// terminal, on a backend that takes standard input directly (input is
    /// otherwise staged in a file), gets it.
    fn words(&self, program: &str, arguments: &[String], plain: bool) -> (String, Option<Vec<u8>>) {
        let password = self.sudo_password.as_ref().filter(|_| {
            plain
                && self.backend.native_stdin()
                && program == "sudo"
                && !arguments
                    .iter()
                    .any(|arg| matches!(arg.as_str(), "-A" | "-S" | "--askpass" | "--stdin"))
        });
        match password {
            Some(password) => {
                let mut with_flags = vec!["-S".to_string(), "-p".into(), String::new()];
                with_flags.extend_from_slice(arguments);
                (
                    quoted_words(program, &with_flags),
                    Some(format!("{password}\n").into_bytes()),
                )
            }
            None => (quoted_words(program, arguments), None),
        }
    }

    /// Run the words under a pseudo-terminal (`script`, util-linux or BSD).
    fn in_terminal(words: &str) -> String {
        let quoted = shell_quote(words);
        format!(
            "if script --version >/dev/null 2>&1; then script -qec {quoted} /dev/null; else script -q /dev/null sh -c {quoted}; fi"
        )
    }

    /// Run one command to its end, syncing files around it.
    pub async fn execute(
        &self,
        local_workspace: &Path,
        cwd: Option<&Path>,
        program: &str,
        arguments: &[String],
        pty: bool,
    ) -> Result<serde_json::Value, String> {
        self.prepare().await?;
        let pushed = self.push(local_workspace).await?;
        let (words, stdin) = self.words(program, arguments, !pty);
        let script = format!(
            "{}{}",
            self.preamble(cwd),
            if pty {
                Self::in_terminal(&words)
            } else {
                format!("exec {words}")
            }
        );
        let sent = stdin.is_some();
        let output = self.run(script, stdin, MAX_OUTPUT_BYTES).await?;
        let pulled = self.pull(local_workspace).await;
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let mut result = serde_json::json!({
            "stdout": String::from_utf8_lossy(&output.stdout),
            "stderr": stderr,
            "exit_code": output.exit_code,
            "backend": self.backend.name(),
        });
        if let Some(note) = sudo_note(&stderr, sent) {
            result["note"] = if !sent && self.sudo_password.is_some() {
                "sudo needs its password, which Starlings gives only to a sudo command run without pty on a backend that takes standard input directly (SSH, Docker, Apptainer, a device or gateway); it is never staged in a file.".into()
            } else {
                note.into()
            };
        }
        if !self.backend.shares_workspace() && self.options.sync {
            result["sync"] = match pulled {
                Ok(pulled) => serde_json::json!({
                    "sent": pushed.files,
                    "received": pulled.files,
                    "deferred": pushed.deferred + pulled.deferred,
                }),
                Err(error) => serde_json::json!({"sent": pushed.files, "error": error}),
            };
        }
        Ok(result)
    }

    async fn push(&self, local_workspace: &Path) -> Result<sync::Moved, String> {
        if self.backend.shares_workspace() || !self.options.sync {
            return Ok(sync::Moved::default());
        }
        let mut state = self.sync.lock().await;
        state.push(self, local_workspace).await
    }

    async fn pull(&self, local_workspace: &Path) -> Result<sync::Moved, String> {
        if self.backend.shares_workspace() || !self.options.sync {
            return Ok(sync::Moved::default());
        }
        let mut state = self.sync.lock().await;
        state.pull(self, local_workspace).await
    }

    fn jobs(&self) -> std::sync::MutexGuard<'_, Vec<RemoteJob>> {
        self.jobs.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Start a background command. With `interactive`, it runs under a
    /// pseudo-terminal and [`Self::input`] writes to it.
    pub async fn spawn(
        self: &Arc<Self>,
        local_workspace: &Path,
        cwd: Option<&Path>,
        program: &str,
        arguments: &[String],
        interactive: bool,
    ) -> Result<serde_json::Value, String> {
        self.prepare().await?;
        self.push(local_workspace).await?;
        let id = format!("p{}", self.next_job.fetch_add(1, Ordering::Relaxed) + 1);
        let job = format!("{}/jobs/{id}", self.state_dir);
        let (words, _) = self.words(program, arguments, false);
        let inner = if interactive {
            format!(
                "tail -f {job}/in | {{ {}; echo $? > {job}/exit; pkill -f 'tail -f {job}/in'; }}",
                Self::in_terminal(&words)
            )
        } else {
            format!("{words}; echo $? > {job}/exit")
        };
        let script = format!(
            "mkdir -p {job} && : > {job}/in || exit 126\n{}nohup sh -c {} > {job}/out 2> {job}/err < /dev/null &\necho $! > {job}/pid",
            self.preamble(cwd),
            shell_quote(&inner)
        );
        let output = self.run(script, None, 4096).await?;
        if output.exit_code != Some(0) {
            return Err(format!(
                "the background command could not start: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        self.jobs().push(RemoteJob {
            id: id.clone(),
            command: program.to_string(),
            args: arguments.to_vec(),
            cwd: cwd.map(|cwd| cwd.to_string_lossy().into_owned()),
            interactive,
            started_at: chrono::Utc::now(),
            ended: None,
        });
        if self.notifier.is_some() {
            tokio::spawn(Self::watch(Arc::downgrade(self), id.clone()));
        }
        Ok(serde_json::json!({
            "process_id": id,
            "background": true,
            "backend": self.backend.name(),
        }))
    }

    /// Tell the agent once when job `id` ends by itself.
    async fn watch(session: Weak<Self>, id: String) {
        let mut wait = Duration::from_secs(1);
        loop {
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(15));
            let Some(session) = session.upgrade() else {
                return;
            };
            if session
                .refresh(std::slice::from_ref(&id), 512)
                .await
                .is_err()
            {
                continue;
            }
            let jobs = session.jobs();
            let Some(job) = jobs.iter().find(|job| job.id == id) else {
                return;
            };
            match job.ended {
                Some(("exited", code)) => {
                    let line = format!(
                        "[background command {id} ({}) ended with exit code {}; process_list {{\"process_id\": \"{id}\"}} shows its output]",
                        job.command,
                        code.map_or("unknown".to_string(), |code| code.to_string())
                    );
                    drop(jobs);
                    if let Some(notify) = &session.notifier {
                        notify(line);
                    }
                    return;
                }
                Some(_) => return,
                None => {}
            }
        }
    }

    /// Ask the backend how the jobs `ids` stand; returns each job's output
    /// tails and records the ones that ended.
    async fn refresh(
        &self,
        ids: &[String],
        tail: usize,
    ) -> Result<BTreeMap<String, (String, String)>, String> {
        let running: Vec<&String> = ids.iter().collect();
        if running.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut script = String::new();
        for id in &running {
            let job = format!("{}/jobs/{id}", self.state_dir);
            script.push_str(&format!(
                "printf '@@%s %s\\n' {id} \"$(cat {job}/exit 2>/dev/null || echo running)\"; tail -c {tail} {job}/out 2>/dev/null | base64 | tr -d '\\n'; echo; tail -c {tail} {job}/err 2>/dev/null | base64 | tr -d '\\n'; echo\n"
            ));
        }
        let output = self.run(script, None, 4 * MAX_OUTPUT_BYTES).await?;
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        let mut tails = BTreeMap::new();
        let decode = |line: Option<&str>| {
            base64::engine::general_purpose::STANDARD
                .decode(line.unwrap_or_default().trim())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default()
        };
        while let Some(head) = lines.next() {
            let Some((id, status)) = head
                .strip_prefix("@@")
                .and_then(|rest| rest.split_once(' '))
            else {
                continue;
            };
            let stdout = decode(lines.next());
            let stderr = decode(lines.next());
            tails.insert(id.to_string(), (stdout, stderr));
            let ended = match status.trim() {
                "running" => None,
                "killed" => Some(("killed", None)),
                code => Some(("exited", code.parse().ok())),
            };
            if let Some(job) = self.jobs().iter_mut().find(|job| job.id == id) {
                if job.ended.is_none() {
                    job.ended = ended;
                }
            }
        }
        Ok(tails)
    }

    /// `{processes: [...]}` like the local process table.
    pub async fn list(&self, id: Option<&str>) -> Result<serde_json::Value, String> {
        let ids: Vec<String> = self
            .jobs()
            .iter()
            .filter(|job| id.is_none_or(|id| job.id == id))
            .map(|job| job.id.clone())
            .collect();
        if let (Some(id), true) = (id, ids.is_empty()) {
            return Err(format!("no background process '{id}'"));
        }
        let tail = if id.is_some() {
            JOB_TAIL_BYTES
        } else {
            LISTED_TAIL_BYTES
        };
        let tails = self.refresh(&ids, tail).await?;
        let processes: Vec<_> = self
            .jobs()
            .iter()
            .filter(|job| ids.contains(&job.id))
            .map(|job| {
                let (stdout, stderr) = tails.get(&job.id).cloned().unwrap_or_default();
                serde_json::json!({
                    "process_id": job.id,
                    "command": job.command,
                    "args": job.args,
                    "cwd": job.cwd,
                    "status": job.ended.map_or("running", |(status, _)| status),
                    "exit_code": job.ended.and_then(|(_, code)| code),
                    "started_at": job.started_at.to_rfc3339(),
                    "interactive": job.interactive,
                    "stdout": stdout,
                    "stderr": stderr,
                })
            })
            .collect();
        Ok(serde_json::json!({"processes": processes}))
    }

    fn known(&self, id: &str) -> Result<bool, String> {
        self.jobs()
            .iter()
            .find(|job| job.id == id)
            .map(|job| job.interactive)
            .ok_or_else(|| format!("no background process '{id}'"))
    }

    /// Stop job `id` and everything it started.
    pub async fn kill(&self, id: &str) -> Result<serde_json::Value, String> {
        self.known(id)?;
        let job = format!("{}/jobs/{id}", self.state_dir);
        let script = format!(
            "kt() {{ for c in $(pgrep -P \"$1\" 2>/dev/null); do kt \"$c\"; done; kill -9 \"$1\" 2>/dev/null; }}\n[ -f {job}/exit ] || {{ kt \"$(cat {job}/pid)\"; echo killed > {job}/exit; }}\ncat {job}/exit"
        );
        let output = self.run(script, None, 4096).await?;
        let status = match String::from_utf8_lossy(&output.stdout).trim() {
            "killed" => ("killed", None),
            code => ("exited", code.parse().ok()),
        };
        if let Some(job) = self.jobs().iter_mut().find(|job| job.id == id) {
            job.ended = Some(status);
        }
        Ok(serde_json::json!({"process_id": id, "status": status.0}))
    }

    /// Write `text` to the standard input of interactive job `id`.
    pub async fn input(&self, id: &str, text: &str) -> Result<serde_json::Value, String> {
        if !self.known(id)? {
            return Err(format!(
                "background process '{id}' takes no input: start it with pty"
            ));
        }
        let job = format!("{}/jobs/{id}", self.state_dir);
        let output = self
            .run(
                format!("cat >> {job}/in"),
                Some(text.as_bytes().to_vec()),
                4096,
            )
            .await?;
        if output.exit_code != Some(0) {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        Ok(serde_json::json!({"process_id": id, "bytes": text.len()}))
    }

    /// Stop the jobs and release the backend.
    pub async fn close(&self) {
        let running: Vec<String> = self
            .jobs()
            .iter()
            .filter(|job| job.ended.is_none())
            .map(|job| job.id.clone())
            .collect();
        for id in running {
            let _ = self.kill(&id).await;
        }
        if self.prepared.initialized() {
            let _ = self
                .run(format!("rm -rf {}", self.state_dir), None, 4096)
                .await;
        }
        self.backend.close().await;
    }
}

/// A local program run as a backend's transport (`ssh`, `docker exec`,
/// `apptainer exec`): standard input is written, both outputs are read up
/// to `max_output` and the rest drained, and the program is killed at the
/// timeout.
pub(crate) async fn run_local(
    program: &Path,
    arguments: &[String],
    command: &RemoteCommand,
    env: &[(&str, std::ffi::OsString)],
) -> Result<RemoteOutput, String> {
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut launch = tokio::process::Command::new(program);
    launch
        .args(arguments)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", std::env::var_os("HOME").unwrap_or_default());
    for name in [
        "USERPROFILE",
        "SYSTEMROOT",
        "DOCKER_HOST",
        "XDG_RUNTIME_DIR",
    ] {
        if let Some(value) = std::env::var_os(name) {
            launch.env(name, value);
        }
    }
    for (name, value) in env {
        launch.env(name, value);
    }
    let mut child = launch
        .stdin(if command.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", program.display()))?;
    let max = command.max_output;
    let read = move |stream: Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>>| async move {
        let mut kept = Vec::new();
        let Some(mut stream) = stream else {
            return kept;
        };
        let mut chunk = [0_u8; 8192];
        while let Ok(read) = stream.read(&mut chunk).await {
            if read == 0 {
                break;
            }
            let room = max.saturating_sub(kept.len());
            kept.extend_from_slice(&chunk[..read.min(room)]);
        }
        kept
    };
    let stdout = tokio::spawn(read(
        child.stdout.take().map(|stream| Box::new(stream) as _),
    ));
    let stderr = tokio::spawn(read(
        child.stderr.take().map(|stream| Box::new(stream) as _),
    ));
    if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), command.stdin.clone()) {
        tokio::spawn(async move {
            let _ = pipe.write_all(&bytes).await;
            let _ = pipe.shutdown().await;
        });
    }
    let status = match tokio::time::timeout(command.timeout, child.wait()).await {
        Ok(status) => status.map_err(|error| format!("{} failed: {error}", program.display()))?,
        Err(_) => {
            let _ = child.kill().await;
            return Err(format!(
                "the command did not finish within {} s",
                command.timeout.as_secs()
            ));
        }
    };
    Ok(RemoteOutput {
        stdout: stdout.await.map_err(|_| "output task failed")?,
        stderr: stderr.await.map_err(|_| "output task failed")?,
        exit_code: status.code(),
    })
}

/// The protected workspace entries ([`crate::process_sandbox::PROTECTED_WORKSPACE_PATHS`])
/// that exist as a real file or directory: a container that binds the
/// workspace binds each of these read-only over it, as the local process
/// sandbox does. A link with one of these names is never followed.
pub(crate) fn protected_entries(workspace: &Path) -> Vec<&'static str> {
    crate::process_sandbox::PROTECTED_WORKSPACE_PATHS
        .iter()
        .copied()
        .filter(|name| {
            std::fs::symlink_metadata(workspace.join(name)).is_ok_and(|metadata| {
                metadata.file_type().is_dir() || metadata.file_type().is_file()
            })
        })
        .collect()
}

/// A program on `PATH`, or the configured absolute path.
pub(crate) fn program_path(configured: Option<&PathBuf>, name: &str) -> PathBuf {
    configured.cloned().unwrap_or_else(|| PathBuf::from(name))
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// A backend that runs scripts with the local `sh`, in a directory of
    /// its own: what a remote host does, without the network.
    pub struct LocalShell {
        pub root: PathBuf,
        pub native_stdin: bool,
        pub scripts: Mutex<Vec<String>>,
    }

    impl LocalShell {
        pub fn new(root: &Path, native_stdin: bool) -> Arc<Self> {
            std::fs::create_dir_all(root.join("ws")).unwrap();
            Arc::new(Self {
                root: root.to_path_buf(),
                native_stdin,
                scripts: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait::async_trait]
    impl RunBackend for LocalShell {
        fn name(&self) -> &str {
            "local-shell"
        }
        fn workspace(&self) -> String {
            shell_quote(&self.root.join("ws").to_string_lossy())
        }
        fn native_stdin(&self) -> bool {
            self.native_stdin
        }
        async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
            assert!(self.native_stdin || command.stdin.is_none());
            self.scripts.lock().unwrap().push(command.script.clone());
            run_local(
                Path::new("sh"),
                &["-c".into(), command.script.clone()],
                &command,
                &[],
            )
            .await
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::test_support::LocalShell;
    use super::*;

    fn session(
        backend: Arc<LocalShell>,
        settings: BackendSettings,
        notifier: Option<ExitNotifier>,
    ) -> Arc<BackendSession> {
        let key = uuid::Uuid::new_v4().simple().to_string();
        BackendSession::new(backend, &settings, &key, notifier)
    }

    #[tokio::test]
    async fn a_command_runs_in_the_workspace_with_its_words_and_environment_intact() {
        let remote = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(remote.path().join("ws/sub dir")).unwrap();
        let mut settings = BackendSettings::default();
        settings.remote.sync = false;
        settings.remote.env.insert("GREETING".into(), "it's".into());
        let session = session(LocalShell::new(remote.path(), true), settings, None);
        let result = session
            .execute(
                local.path(),
                Some(Path::new("sub dir")),
                "sh",
                &[
                    "-c".into(),
                    "printf '%s|%s|%s' \"$GREETING\" \"$1\" \"$(basename \"$PWD\")\"".into(),
                    "sh".into(),
                    "a'b; $(id)".into(),
                ],
                false,
            )
            .await
            .unwrap();
        assert_eq!(result["stdout"], "it's|a'b; $(id)|sub dir");
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["backend"], "local-shell");
        session.close().await;
    }

    #[tokio::test]
    async fn input_reaches_a_backend_without_a_channel_for_it_in_pieces() {
        let remote = tempfile::tempdir().unwrap();
        let backend = LocalShell::new(remote.path(), false);
        let session = session(backend.clone(), BackendSettings::default(), None);
        session.prepare().await.unwrap();
        let bytes: Vec<u8> = (0..200_000_u32).map(|n| (n % 251) as u8).collect();
        let output = session
            .run("cksum".into(), Some(bytes.clone()), 4096)
            .await
            .unwrap();
        let expected = std::process::Command::new("sh")
            .args(["-c", "cksum"])
            .stdin(
                std::fs::File::open({
                    let path = remote.path().join("expected");
                    std::fs::write(&path, &bytes).unwrap();
                    path
                })
                .unwrap(),
            )
            .output()
            .unwrap();
        assert_eq!(output.stdout, expected.stdout);
        assert!(backend.scripts.lock().unwrap().len() >= 5, "sent in pieces");
    }

    #[tokio::test]
    async fn a_background_command_is_listed_takes_input_notifies_and_is_killed() {
        let remote = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let (sent, mut notes) = tokio::sync::mpsc::unbounded_channel();
        let notifier: ExitNotifier = Arc::new(move |line| {
            let _ = sent.send(line);
        });
        let mut settings = BackendSettings::default();
        settings.remote.sync = false;
        let session = session(
            LocalShell::new(remote.path(), true),
            settings,
            Some(notifier),
        );

        let started = session
            .spawn(
                local.path(),
                None,
                "sh",
                &["-c".into(), "echo started; exit 3".into()],
                false,
            )
            .await
            .unwrap();
        let id = started["process_id"].as_str().unwrap().to_string();
        let note = tokio::time::timeout(Duration::from_secs(20), notes.recv())
            .await
            .expect("the exit is announced")
            .unwrap();
        assert!(note.contains(&id) && note.contains("exit code 3"), "{note}");
        let listed = session.list(Some(&id)).await.unwrap();
        assert_eq!(listed["processes"][0]["status"], "exited");
        assert_eq!(listed["processes"][0]["exit_code"], 3);
        assert_eq!(listed["processes"][0]["stdout"], "started\n");
        assert!(session.input(&id, "x").await.is_err(), "not interactive");

        let sleeper = session
            .spawn(local.path(), None, "sleep", &["300".into()], false)
            .await
            .unwrap();
        let sleeper = sleeper["process_id"].as_str().unwrap().to_string();
        let listed = session.list(None).await.unwrap();
        assert_eq!(listed["processes"].as_array().unwrap().len(), 2);
        assert_eq!(listed["processes"][1]["status"], "running");
        let killed = session.kill(&sleeper).await.unwrap();
        assert_eq!(killed["status"], "killed");
        assert!(session.kill("p99").await.is_err());
        session.close().await;
    }

    #[tokio::test]
    async fn sudo_gets_its_password_on_stdin_and_no_other_command_can_read_it() {
        let remote = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        // A stand-in `sudo` that prints the password line it reads with -S.
        let bin = remote.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            bin.join("sudo"),
            "#!/bin/sh\n[ \"$1\" = -S ] || { echo 'sudo: a password is required' >&2; exit 1; }\nIFS= read -r pw; shift 3; printf 'pw=%s run=%s' \"$pw\" \"$*\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("sudo"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let variable = format!("STARLINGS_TEST_SUDO_{}", uuid::Uuid::new_v4().simple());
        std::env::set_var(&variable, "s3cr'et");
        let mut settings = BackendSettings::default();
        settings.remote.sync = false;
        settings.remote.env.insert(
            "PATH".into(),
            format!("{}:/usr/bin:/bin", bin.to_string_lossy()),
        );
        settings.sudo.password_env = Some(variable.clone());
        let backend = LocalShell::new(remote.path(), true);
        let session = session(backend.clone(), settings.clone(), None);
        let result = session
            .execute(local.path(), None, "sudo", &["true".into()], false)
            .await
            .unwrap();
        assert_eq!(result["stdout"], "pw=s3cr'et run=true");
        // Any other command: nothing in its environment, the session's
        // state directory or the scripts holds the password.
        let snoop = session
            .execute(
                local.path(),
                None,
                "sh",
                &[
                    "-c".into(),
                    format!(
                        "env; ls -la {state} {state}/*; cat {state}/* {state}/*/* 2>/dev/null; true",
                        state = session.state_dir
                    ),
                ],
                false,
            )
            .await
            .unwrap();
        let seen = format!("{}{}", snoop["stdout"], snoop["stderr"]);
        assert!(!seen.contains("s3cr"), "{seen}");
        assert!(!seen.contains("SUDO_ASKPASS"), "{seen}");
        assert!(
            backend
                .scripts
                .lock()
                .unwrap()
                .iter()
                .all(|script| !script.contains("s3cr")),
            "the password travels on standard input only"
        );
        // A backend without a channel for input never gets it staged.
        let staged = self::session(
            LocalShell::new(remote.path(), false),
            settings.clone(),
            None,
        );
        let result = staged
            .execute(local.path(), None, "sudo", &["true".into()], false)
            .await
            .unwrap();
        assert!(
            result["note"].as_str().unwrap().contains("password"),
            "{result}"
        );
        std::env::remove_var(&variable);

        settings.sudo.password_env = None;
        let session = self::session(LocalShell::new(remote.path(), true), settings, None);
        let result = session
            .execute(local.path(), None, "sudo", &["true".into()], false)
            .await
            .unwrap();
        assert!(result["note"]
            .as_str()
            .unwrap()
            .contains("[sandbox.sudo] password_env"));
    }

    #[test]
    fn backend_names_parse_and_unknown_ones_are_refused() {
        assert_eq!(parse_isolation("Modal").unwrap(), DefaultIsolation::Modal);
        assert_eq!(
            parse_isolation("singularity").unwrap(),
            DefaultIsolation::Singularity
        );
        assert!(parse_isolation("teleport").is_err());
        assert!(is_run_backend(DefaultIsolation::Docker));
        assert!(!is_run_backend(DefaultIsolation::Auto));
    }

    #[test]
    fn a_selected_backend_without_its_table_is_refused_with_the_table_named() {
        let settings = ProcessSandboxSettings {
            isolation: DefaultIsolation::Device,
            ..Default::default()
        };
        assert!(check(&settings).unwrap_err().contains("[sandbox.device]"));
        let settings: ProcessSandboxSettings = toml::from_str(
            "isolation = \"docker\"\n[docker]\nimage = \"alpine:3\"\n[remote]\nsync = false\n",
        )
        .unwrap();
        assert!(check(&settings).unwrap().contains("alpine:3"));
        assert!(!settings.backends.remote.sync);
    }
}
