//! Launching the desktop helper process.
//!
//! [`HelperLauncher`] is the [`DesktopDriver`] the kernel uses in
//! production. It starts one `starlings-desktop-helper` process per kernel,
//! hands it a per-launch token through its environment, and talks to it over
//! its standard input and output with [`super::protocol`]. Stopping the
//! launcher kills the process: with the helper gone nothing can reach the
//! accessibility bus or synthesise input.
//!
//! With [`DesktopSessionMode::Isolated`] the helper is not started in the
//! user's session. The launcher starts a private X server (`Xvfb`), a
//! private session bus (`dbus-daemon`) and a private runtime directory
//! (`XDG_RUNTIME_DIR`), and the helper finds its own accessibility bus on
//! that bus. Every variable that would lead a process to the user's session
//! is replaced or removed ([`isolate`]). Applications the run needs are
//! started inside that session with [`HelperLauncher::isolated_environment`];
//! nothing in it can see or drive the user's windows. This is
//! process- and display-level separation, not a virtual machine: the helper
//! and the applications still run as the same operating-system user and
//! share its files and network. [`HelperLauncher::isolated`] builds a
//! launcher that refuses to start anything else (computer use).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, Command};

use super::protocol::{new_token, HelperClient, HelperInfo, SESSION_ENV, TOKEN_ENV};
use super::{
    AppWindow, DesktopDriver, DesktopSessionMode, DisplayInput, RawInput, Rect, TreeLimits,
    UiAction, UiNode, UiOutline,
};

/// Programs the isolated session needs on `PATH`.
pub const ISOLATED_SESSION_PROGRAMS: &[&str] = &["Xvfb", "dbus-daemon"];

/// Variables that would lead a process to the user's own session. The
/// session's own `DISPLAY`, `DBUS_SESSION_BUS_ADDRESS` and `XDG_RUNTIME_DIR`
/// replace the user's.
pub const ISOLATED_ENVIRONMENT_REMOVED: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "AT_SPI_BUS_ADDRESS",
    "XAUTHORITY",
    "XDG_SESSION_ID",
    "XDG_RUNTIME_DIR",
];

/// Name prefix of an isolated session's private runtime directory, under the
/// system temporary directory.
pub const RUNTIME_DIR_PREFIX: &str = "starlings-session-";

/// Point `command` at an isolated session only: every variable that would
/// lead it to the user's session is removed, then the session's own values
/// in `session` are set.
pub fn isolate(command: &mut Command, session: &[(String, String)]) {
    for variable in ISOLATED_ENVIRONMENT_REMOVED {
        command.env_remove(variable);
    }
    command.envs(session.iter().cloned());
}

/// The private runtime directory of an isolated session, removed on drop.
struct RuntimeDir(PathBuf);

impl RuntimeDir {
    fn create() -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!(
            "{RUNTIME_DIR_PREFIX}{}",
            uuid::Uuid::new_v4().simple()
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&path)
            .map_err(|_| "the isolated session directory could not be created".to_string())?;
        Ok(Self(path))
    }
}

impl Drop for RuntimeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Running {
    client: Arc<HelperClient>,
    child: Child,
    display: Option<Child>,
    bus: Option<Child>,
    runtime: Option<RuntimeDir>,
    mode: DesktopSessionMode,
    environment: Option<Vec<(String, String)>>,
}

/// Starts, supervises and kills the helper process.
pub struct HelperLauncher {
    executable: Option<PathBuf>,
    isolated_only: bool,
    running: tokio::sync::Mutex<Option<Running>>,
}

fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
}

impl HelperLauncher {
    /// A launcher for the helper at `executable`. `None` makes the launcher
    /// report that no helper is installed.
    pub fn new(executable: Option<PathBuf>) -> Self {
        Self {
            executable,
            isolated_only: false,
            running: tokio::sync::Mutex::new(None),
        }
    }

    /// A launcher that starts the helper only in a fresh isolated session:
    /// asked for any other session it refuses before starting anything.
    pub fn isolated(executable: Option<PathBuf>) -> Self {
        Self {
            isolated_only: true,
            ..Self::new(executable)
        }
    }

    /// What the running helper said about itself in the handshake.
    pub async fn helper_info(&self) -> Option<HelperInfo> {
        self.running
            .lock()
            .await
            .as_ref()
            .map(|running| running.client.info().clone())
    }

    /// Environment of the running isolated session (`DISPLAY`,
    /// `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS`), for starting
    /// applications inside it with [`isolate`].
    /// `None` when no isolated session is running.
    pub async fn isolated_environment(&self) -> Option<Vec<(String, String)>> {
        self.running
            .lock()
            .await
            .as_ref()
            .and_then(|running| running.environment.clone())
    }

    /// Process id of the running helper.
    pub async fn helper_pid(&self) -> Option<u32> {
        self.running
            .lock()
            .await
            .as_ref()
            .and_then(|running| running.child.id())
    }

    fn executable(&self) -> Result<&Path, String> {
        let executable = self.executable.as_deref().ok_or_else(|| {
            "no desktop helper executable was found (set `[desktop] helper` or STARLINGS_DESKTOP_HELPER)"
                .to_string()
        })?;
        if !executable.is_file() {
            return Err("the configured desktop helper executable was not found".into());
        }
        Ok(executable)
    }

    async fn first_line(child: &mut Child) -> Option<String> {
        let stdout = child.stdout.take()?;
        let mut line = String::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::io::BufReader::new(stdout).read_line(&mut line),
        )
        .await;
        let line = line.trim();
        (matches!(read, Ok(Ok(_))) && !line.is_empty()).then(|| line.to_string())
    }

    async fn start_display() -> Result<(Child, String), String> {
        let mut display = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                "1280x800x24",
                "-nolisten",
                "tcp",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "the isolated display (Xvfb) could not be started".to_string())?;
        match Self::first_line(&mut display).await {
            Some(number) if number.chars().all(|digit| digit.is_ascii_digit()) => {
                Ok((display, format!(":{number}")))
            }
            _ => {
                let _ = display.start_kill();
                Err("the isolated display (Xvfb) did not report a display number".into())
            }
        }
    }

    /// A private session bus. Services it activates (the accessibility bus
    /// and registry) see only the private display and runtime directory.
    async fn start_bus(session: &[(String, String)]) -> Result<(Child, String), String> {
        let mut command = Command::new("dbus-daemon");
        command.args(["--session", "--nofork", "--print-address=1"]);
        isolate(&mut command, session);
        // Its own process group: the kill switch takes the bus and
        // everything the bus started with it.
        #[cfg(unix)]
        command.process_group(0);
        let mut bus = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| {
                "the isolated session bus (dbus-daemon) could not be started".to_string()
            })?;
        match Self::first_line(&mut bus).await {
            Some(address) => Ok((bus, address)),
            None => {
                let _ = bus.start_kill();
                Err("the isolated session bus did not report its address".into())
            }
        }
    }

    async fn launch(&self, mode: DesktopSessionMode) -> Result<Running, String> {
        let executable = self.executable()?;
        let token = new_token();
        let (mut command, display, bus, runtime, environment) = match mode {
            DesktopSessionMode::Current => (Command::new(executable), None, None, None, None),
            DesktopSessionMode::Isolated => {
                let runtime = RuntimeDir::create()?;
                let (mut display, name) = Self::start_display().await?;
                let mut environment = vec![
                    ("DISPLAY".to_string(), name),
                    (
                        "XDG_RUNTIME_DIR".to_string(),
                        runtime.0.to_string_lossy().into_owned(),
                    ),
                ];
                let (bus, address) = match Self::start_bus(&environment).await {
                    Ok(started) => started,
                    Err(error) => {
                        let _ = display.start_kill();
                        return Err(error);
                    }
                };
                environment.push(("DBUS_SESSION_BUS_ADDRESS".to_string(), address));
                // The helper must not find the user's session: only the
                // private display, bus and runtime directory.
                let mut command = Command::new(executable);
                isolate(&mut command, &environment);
                command.env(SESSION_ENV, "isolated");
                (
                    command,
                    Some(display),
                    Some(bus),
                    Some(runtime),
                    Some(environment),
                )
            }
        };
        // The helper and everything it starts form one process group, so
        // the kill switch reaches all of it at once.
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .env(TOKEN_ENV, &token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "the desktop helper could not be started".to_string())?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.start_kill();
            return Err("the desktop helper has no standard streams".into());
        };
        let client = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            HelperClient::connect(stdout, stdin, &token),
        )
        .await
        .unwrap_or_else(|_| Err("the desktop helper did not answer the handshake".into()));
        match client {
            Ok(client) => Ok(Running {
                client: Arc::new(client),
                child,
                display,
                bus,
                runtime,
                mode,
                environment,
            }),
            Err(error) => {
                let _ = child.start_kill();
                Err(error)
            }
        }
    }

    async fn kill(running: Running) {
        let Running {
            client,
            mut child,
            display,
            bus,
            runtime,
            ..
        } = running;
        client.close();
        // SIGKILL: the helper gets no chance to finish what it was doing.
        #[cfg(unix)]
        for process in [Some(&child), bus.as_ref()].into_iter().flatten() {
            if let Some(group) = process.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) {
                // SAFETY: `killpg` has no memory-safety preconditions; the
                // group id is the process's own, created by
                // `process_group(0)` at spawn and still reserved because
                // the child has not been reaped.
                unsafe {
                    libc::killpg(group, libc::SIGKILL);
                }
            }
        }
        let _ = child.start_kill();
        let wait = std::time::Duration::from_secs(3);
        let _ = tokio::time::timeout(wait, child.wait()).await;
        if let Some(mut bus) = bus {
            let _ = bus.start_kill();
            let _ = tokio::time::timeout(wait, bus.wait()).await;
        }
        if let Some(mut display) = display {
            // Nothing drives the display any more. SIGTERM lets Xvfb remove
            // its socket and lock file; SIGKILL if it does not exit.
            #[cfg(unix)]
            if let Some(pid) = display.id().and_then(|pid| libc::pid_t::try_from(pid).ok()) {
                // SAFETY: `kill` has no memory-safety preconditions; the pid
                // is the unreaped child's own.
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            if tokio::time::timeout(wait, display.wait()).await.is_err() {
                let _ = display.start_kill();
                let _ = tokio::time::timeout(wait, display.wait()).await;
            }
        }
        drop(runtime);
    }

    async fn client(&self) -> Result<Arc<HelperClient>, String> {
        self.running
            .lock()
            .await
            .as_ref()
            .filter(|running| !running.client.is_closed())
            .map(|running| Arc::clone(&running.client))
            .ok_or_else(|| "the desktop helper is not running".to_string())
    }
}

#[async_trait::async_trait]
impl DesktopDriver for HelperLauncher {
    fn availability(&self, session: DesktopSessionMode) -> Result<(), String> {
        self.executable()?;
        if session == DesktopSessionMode::Isolated {
            for program in ISOLATED_SESSION_PROGRAMS {
                if find_program(program).is_none() {
                    return Err(format!(
                        "an isolated desktop session needs `{program}` on PATH"
                    ));
                }
            }
        }
        Ok(())
    }

    async fn start(&self, session: DesktopSessionMode) -> Result<(), String> {
        if self.isolated_only && session != DesktopSessionMode::Isolated {
            return Err(
                "this launcher starts the desktop helper in an isolated session only".into(),
            );
        }
        let mut running = self.running.lock().await;
        let reusable = match running.as_mut() {
            Some(current) => {
                current.mode == session
                    && !current.client.is_closed()
                    && matches!(current.child.try_wait(), Ok(None))
            }
            None => false,
        };
        if reusable {
            return Ok(());
        }
        if let Some(stale) = running.take() {
            Self::kill(stale).await;
        }
        *running = Some(self.launch(session).await?);
        Ok(())
    }

    async fn apps(&self) -> Result<Vec<AppWindow>, String> {
        self.client().await?.apps().await
    }

    async fn tree(&self, window: &str, limits: TreeLimits) -> Result<UiOutline, String> {
        self.client().await?.tree(window, limits).await
    }

    async fn node(&self, window: &str, node: u64) -> Result<UiNode, String> {
        self.client().await?.node(window, node).await
    }

    async fn act(&self, window: &str, node: u64, action: &UiAction) -> Result<(), String> {
        self.client().await?.act(window, node, action).await
    }

    async fn read(&self, window: &str, node: u64, max_chars: usize) -> Result<String, String> {
        self.client().await?.read(window, node, max_chars).await
    }

    async fn screenshot(&self, window: &str, region: Option<Rect>) -> Result<Vec<u8>, String> {
        self.client().await?.screenshot(window, region).await
    }

    async fn focus_window(&self, window: &str) -> Result<(), String> {
        self.client().await?.focus_window(window).await
    }

    async fn raw_input(&self, window: &str, input: &RawInput) -> Result<(), String> {
        self.client().await?.raw_input(window, input).await
    }

    async fn stop(&self) {
        if let Some(running) = self.running.lock().await.take() {
            Self::kill(running).await;
        }
    }

    async fn display_size(&self) -> Result<(u32, u32), String> {
        self.client().await?.display_size().await
    }

    async fn display_capture(&self) -> Result<Vec<u8>, String> {
        self.client().await?.display_capture().await
    }

    async fn display_input(&self, input: &DisplayInput) -> Result<(), String> {
        self.client().await?.display_input(input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_missing_helper_is_reported_not_started() {
        let launcher = HelperLauncher::new(None);
        assert!(launcher
            .availability(DesktopSessionMode::Current)
            .unwrap_err()
            .contains("no desktop helper executable"));
        let launcher = HelperLauncher::new(Some("/nonexistent/starlings-desktop-helper".into()));
        assert!(launcher
            .availability(DesktopSessionMode::Current)
            .unwrap_err()
            .contains("was not found"));
        assert!(launcher.start(DesktopSessionMode::Current).await.is_err());
        assert!(launcher.apps().await.unwrap_err().contains("not running"));
    }

    #[tokio::test]
    async fn an_isolated_launcher_never_starts_the_current_session() {
        // The executable exists, so only the session rule can refuse.
        let launcher = HelperLauncher::isolated(std::env::current_exe().ok());
        let error = launcher
            .start(DesktopSessionMode::Current)
            .await
            .unwrap_err();
        assert!(error.contains("isolated session only"), "{error}");
        assert!(launcher.helper_pid().await.is_none());
    }

    #[test]
    fn an_isolated_command_carries_no_variable_of_the_user_session() {
        let session = [
            ("DISPLAY".to_string(), ":77".to_string()),
            ("XDG_RUNTIME_DIR".to_string(), "/tmp/private".to_string()),
            (
                "DBUS_SESSION_BUS_ADDRESS".to_string(),
                "unix:path=/tmp/private/bus".to_string(),
            ),
        ];
        let mut command = Command::new("true");
        isolate(&mut command, &session);
        let explicit: std::collections::HashMap<_, _> = command
            .as_std()
            .get_envs()
            .map(|(name, value)| {
                (
                    name.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        // Every variable that leads to a display server, a session bus or
        // the user's runtime directory is set by the launcher or removed:
        // none is inherited from the kernel's own environment.
        for variable in [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "DBUS_SESSION_BUS_ADDRESS",
            "AT_SPI_BUS_ADDRESS",
            "XAUTHORITY",
            "XDG_SESSION_ID",
            "XDG_RUNTIME_DIR",
        ] {
            let value = explicit
                .get(variable)
                .unwrap_or_else(|| panic!("{variable} would be inherited"));
            let private = session
                .iter()
                .find(|(name, _)| name == variable)
                .map(|(_, value)| value.clone());
            assert_eq!(value, &private, "{variable}");
        }
    }
}
