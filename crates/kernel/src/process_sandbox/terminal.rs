//! Terminal options of a command call: a shell command line (`shell`), a
//! pseudo-terminal (`pty`), an open standard input for a background command
//! (`stdin`), and `sudo` handling.
//!
//! A configured sudo password reaches only the system's own `sudo`: the
//! command is rewritten to run that binary (setuid root, outside every
//! workspace) with `-A`, and its askpass helper reads the password once from
//! a private FIFO the kernel serves. The password is never written to a
//! command's standard input, never put in arguments or the environment, and
//! is redacted from the command's output.
//!
//! Linux analogue: the tty layer and a login shell in front of `execve`.
//! None of this widens what a command may do: the options are resolved to a
//! plain program and argument vector before the sandbox backend is chosen,
//! and that backend confines the result exactly like any other command.

use serde::{Deserialize, Serialize};

/// `[terminal]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalSettings {
    /// Program that runs a `run_shell` command line (`<shell> -c <line>`).
    /// Unset: `sh` (`cmd /C` on Windows).
    pub shell: Option<String>,
    /// Name of the environment variable that holds the password the system
    /// `sudo` reads through its askpass helper (`sudo -A`). Unset: `sudo`
    /// runs with `-n` and never asks.
    pub sudo_password_env: Option<String>,
    /// Most background commands one agent runs at once. 0: no limit.
    pub max_background_processes: u32,
    /// Seconds after which a background command still running is stopped.
    /// 0: it runs until it exits, is stopped, or its agent ends.
    pub background_lifetime_secs: u64,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            shell: None,
            sudo_password_env: None,
            max_background_processes: 16,
            background_lifetime_secs: 0,
        }
    }
}

impl TerminalSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// How long a background command may run.
    pub fn background_lifetime(&self) -> std::time::Duration {
        match self.background_lifetime_secs {
            // Far enough away to never fire, small enough to add to a clock.
            0 => std::time::Duration::from_secs(10 * 365 * 24 * 3600),
            seconds => std::time::Duration::from_secs(seconds),
        }
    }

    fn sudo_password(&self) -> Option<String> {
        let name = self.sudo_password_env.as_deref()?;
        std::env::var(name)
            .ok()
            .filter(|password| !password.is_empty())
    }
}

/// What a command call asked of the terminal layer, after its options were
/// resolved into a plain command.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TerminalRequest {
    /// Give the command a pseudo-terminal as standard input, output and error.
    pub pty: bool,
    /// Keep the standard input of a background command open (`process_write`).
    pub keep_stdin: bool,
    /// Bytes written to the command's standard input first. Never a secret:
    /// the sudo password goes through the askpass helper only.
    pub input: Option<Vec<u8>>,
    /// The command starts with `sudo`.
    pub sudo: bool,
    /// The sudo password, kept only to redact it from the output.
    secret: Option<String>,
}

impl std::fmt::Debug for TerminalRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalRequest")
            .field("pty", &self.pty)
            .field("keep_stdin", &self.keep_stdin)
            .field("input", &self.input.as_ref().map(|_| "[redacted]"))
            .field("sudo", &self.sudo)
            .field("secret", &self.secret.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

impl TerminalRequest {
    /// Whether the call needs something only the Linux process sandbox has.
    pub fn needs_native_terminal(&self) -> bool {
        self.pty || self.keep_stdin
    }

    /// Add a plain explanation to the result of a failed `sudo` command and
    /// remove the sudo password from everything the command printed.
    pub fn annotate(&self, mut result: serde_json::Value) -> serde_json::Value {
        if let Some(secret) = self.secret.as_deref() {
            redact(&mut result, secret);
        }
        let failed = result
            .get("exit_code")
            .is_some_and(|code| code.as_i64() != Some(0));
        if self.sudo && failed {
            let hint = if self.secret.is_some() {
                "sudo failed with the configured password ([terminal] sudo_password_env). The password reaches only the system sudo through its askpass helper, which a sandboxed or remote command cannot use; inside the process sandbox sudo cannot raise privileges at all."
            } else {
                "sudo needs a password and none is configured (or no system sudo was found): set [terminal] sudo_password_env to the name of an environment variable that holds it, or allow the command with NOPASSWD. Starlings never prompts for it. Inside the process sandbox sudo cannot raise privileges at all."
            };
            if let Some(object) = result.as_object_mut() {
                object.insert("hint".into(), hint.into());
            }
        }
        result
    }
}

fn flag(
    object: &mut serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Result<bool, String> {
    match object.remove(name) {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(value)) => Ok(value),
        Some(_) => Err(format!("{name} must be true or false")),
    }
}

/// Install paths of a system `sudo`.
const SYSTEM_SUDO: &[&str] = &[
    "/usr/bin/sudo",
    "/bin/sudo",
    "/usr/sbin/sudo",
    "/usr/local/bin/sudo",
    "/run/wrappers/bin/sudo",
];
/// Sets `SUDO_ASKPASS` for the system sudo alone (sudo resets the
/// environment of the command it runs).
const ENV_PROGRAM: &str = "/usr/bin/env";
/// Longest the askpass FIFO waits for sudo to read the password.
const ASKPASS_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The system's own sudo: a root-owned setuid file at a system path.
#[cfg(unix)]
fn system_sudo() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if !std::path::Path::new(ENV_PROGRAM).is_file() {
        return None;
    }
    SYSTEM_SUDO.iter().find_map(|path| {
        let meta = std::fs::metadata(path).ok()?;
        (meta.is_file() && meta.uid() == 0 && meta.mode() & 0o4000 != 0)
            .then(|| (*path).to_string())
    })
}

#[cfg(not(unix))]
fn system_sudo() -> Option<String> {
    None
}

/// Whether `program` names the system sudo: bare `sudo` (found on the
/// search path) or a path that resolves to `system`. A workspace `./sudo`
/// is an ordinary program.
fn names_sudo(program: &str, system: Option<&str>) -> bool {
    if program == "sudo" {
        return true;
    }
    let Some(system) = system else {
        return false;
    };
    let canonical = |path: &str| std::fs::canonicalize(path).ok();
    program == system || (canonical(program).is_some() && canonical(program) == canonical(system))
}

/// `sudo ...` as a command line that cannot prompt: `-n` fails at once when
/// a password is needed. `None` when the line does not start with sudo.
fn sudo_rest(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("sudo")?;
    rest.starts_with(char::is_whitespace).then_some(rest)
}

/// Replace every occurrence of `secret` in the strings of `value`.
fn redact(value: &mut serde_json::Value, secret: &str) {
    if secret.is_empty() {
        return;
    }
    match value {
        serde_json::Value::String(text) if text.contains(secret) => {
            *text = text.replace(secret, "[redacted]");
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|item| redact(item, secret)),
        serde_json::Value::Object(map) => map.values_mut().for_each(|item| redact(item, secret)),
        _ => {}
    }
}

/// An askpass helper that hands the password to the first reader of a
/// private FIFO, once. The directory (mode 0700, random name, outside every
/// workspace) is removed after the read or after [`ASKPASS_WAIT`].
#[cfg(unix)]
struct Askpass {
    helper: std::path::PathBuf,
}

#[cfg(unix)]
impl Askpass {
    fn serve(password: String) -> Result<Self, String> {
        use std::io::Write;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let dir = std::env::temp_dir().join(format!(
            "starlings-askpass-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|error| format!("cannot create the askpass directory: {error}"))?;
        let cleanup = |error: String| {
            let _ = std::fs::remove_dir_all(&dir);
            error
        };
        let fifo = dir.join("pw");
        if fifo.to_string_lossy().contains('\'') {
            return Err(cleanup(
                "the temporary directory path cannot be quoted".into(),
            ));
        }
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes())
            .map_err(|_| cleanup("invalid askpass path".into()))?;
        // SAFETY: `name` is a valid NUL-terminated path.
        if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
            return Err(cleanup(format!(
                "cannot create the askpass channel: {}",
                std::io::Error::last_os_error()
            )));
        }
        let helper = dir.join("askpass");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&helper)
            .and_then(|mut file| {
                file.write_all(
                    format!("#!/bin/sh\nexec /bin/cat '{}'\n", fifo.display()).as_bytes(),
                )
            })
            .map_err(|error| cleanup(format!("cannot write the askpass helper: {error}")))?;
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + ASKPASS_WAIT;
            // Opening a FIFO for writing without a reader fails (ENXIO) in
            // non-blocking mode; poll until sudo's helper opens it.
            while std::time::Instant::now() < deadline {
                match std::fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&fifo)
                {
                    Ok(mut writer) => {
                        let _ = writer.write_all(format!("{password}\n").as_bytes());
                        break;
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
        });
        Ok(Self { helper })
    }
}

/// The system sudo with the askpass helper, or `None` when the password
/// cannot be handed over safely (no system sudo, no FIFO).
fn askpass_prefix(system: Option<&str>, password: &str) -> Option<Vec<serde_json::Value>> {
    let system = system?;
    #[cfg(unix)]
    {
        let askpass = Askpass::serve(password.to_string()).ok()?;
        Some(vec![
            format!("SUDO_ASKPASS={}", askpass.helper.display()).into(),
            system.into(),
            "-A".into(),
        ])
    }
    #[cfg(not(unix))]
    {
        let _ = (system, password);
        None
    }
}

/// Resolve the terminal options of a command call. Returns the parameters
/// every backend understands (`command`, `args`, `cwd`, `background`,
/// `escalation`) and what is left for the launcher to do.
pub fn resolve(
    parameters: &serde_json::Value,
    settings: &TerminalSettings,
) -> Result<(serde_json::Value, TerminalRequest), String> {
    resolve_with(parameters, settings, system_sudo().as_deref())
}

fn resolve_with(
    parameters: &serde_json::Value,
    settings: &TerminalSettings,
    system: Option<&str>,
) -> Result<(serde_json::Value, TerminalRequest), String> {
    let mut object = parameters
        .as_object()
        .cloned()
        .ok_or_else(|| "process parameters must be an object".to_string())?;
    let shell = flag(&mut object, "shell")?;
    let mut request = TerminalRequest {
        pty: flag(&mut object, "pty")?,
        keep_stdin: flag(&mut object, "stdin")?,
        ..TerminalRequest::default()
    };
    let background = object
        .get("background")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if request.keep_stdin && !background {
        return Err("stdin needs background: true (see process_write)".into());
    }
    let Some(command) = object
        .get("command")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
    else {
        // The backend reports the missing command.
        return Ok((serde_json::Value::Object(object), request));
    };
    let password = settings.sudo_password();
    if shell {
        if object
            .get("args")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|args| !args.is_empty())
        {
            return Err("a shell command line takes no args: put them in command".into());
        }
        if command.trim().is_empty() {
            return Err("the shell command line is empty".into());
        }
        let (program, option) = match settings.shell.as_deref().filter(|shell| !shell.is_empty()) {
            Some(shell) => (shell, "-c"),
            None if cfg!(windows) => ("cmd", "/C"),
            None => ("sh", "-c"),
        };
        let rest = sudo_rest(&command);
        let askpass = rest
            .zip(password.as_deref())
            .and_then(|(_, password)| askpass_prefix(system, password));
        match (rest, askpass) {
            // `env SUDO_ASKPASS=… /usr/bin/sudo -A -- sh -c '<rest>'`.
            (Some(rest), Some(mut args)) => {
                request.sudo = true;
                request.secret = password;
                args.extend([
                    "--".into(),
                    program.into(),
                    option.into(),
                    rest.trim().into(),
                ]);
                object.insert("command".into(), ENV_PROGRAM.into());
                object.insert("args".into(), serde_json::Value::Array(args));
            }
            (Some(rest), None) => {
                request.sudo = true;
                object.insert("command".into(), program.into());
                object.insert(
                    "args".into(),
                    serde_json::json!([option, format!("sudo -n{rest}")]),
                );
            }
            (None, _) => {
                object.insert("command".into(), program.into());
                object.insert("args".into(), serde_json::json!([option, command]));
            }
        }
    } else if names_sudo(&command, system) {
        request.sudo = true;
        let given: Vec<serde_json::Value> = object
            .get("args")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let askpass = password
            .as_deref()
            .and_then(|password| askpass_prefix(system, password));
        let args = match askpass {
            Some(mut args) => {
                request.secret = password;
                object.insert("command".into(), ENV_PROGRAM.into());
                args.extend(given);
                args
            }
            None => std::iter::once("-n".into()).chain(given).collect(),
        };
        object.insert("args".into(), serde_json::Value::Array(args));
    }
    Ok((serde_json::Value::Object(object), request))
}

/// A new pseudo-terminal: `(master, slave)`, both close-on-exec.
#[cfg(unix)]
pub(crate) fn open_pty() -> std::io::Result<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let mut master: libc::c_int = -1;
    let mut slave: libc::c_int = -1;
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: both descriptor pointers and the window size are valid for the
    // call; the name and terminal attributes are optional and left out.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut size as _,
        )
    };
    if opened != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openpty returned two fresh descriptors nothing else owns.
    let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    for descriptor in [&pair.0, &pair.1] {
        // SAFETY: the descriptor is open and owned by `pair`.
        if unsafe { libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(pair)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resolved(parameters: serde_json::Value) -> (serde_json::Value, TerminalRequest) {
        resolve(&parameters, &TerminalSettings::default()).unwrap()
    }

    #[test]
    fn a_plain_command_is_unchanged() {
        let call = json!({"command": "ls", "args": ["-l"], "cwd": "src"});
        let (parameters, request) = resolved(call.clone());
        assert_eq!(parameters, call);
        assert_eq!(request, TerminalRequest::default());
    }

    #[test]
    fn a_shell_line_becomes_the_shell_with_one_argument() {
        let (parameters, request) = resolved(json!({
            "command": "ls | wc -l > out.txt", "shell": true, "pty": true, "background": true, "stdin": true
        }));
        assert_eq!(
            parameters,
            json!({"command": "sh", "args": ["-c", "ls | wc -l > out.txt"], "background": true})
        );
        assert!(request.pty && request.keep_stdin && !request.sudo);
        let settings = TerminalSettings {
            shell: Some("bash".into()),
            ..TerminalSettings::default()
        };
        let (parameters, _) =
            resolve(&json!({"command": "echo hi", "shell": true}), &settings).unwrap();
        assert_eq!(parameters["command"], "bash");
    }

    #[test]
    fn bad_options_are_refused() {
        let settings = TerminalSettings::default();
        for call in [
            json!({"command": "ls", "shell": "yes"}),
            json!({"command": "ls", "pty": 1}),
            json!({"command": "cat", "stdin": true}),
            json!({"command": "ls", "shell": true, "args": ["-l"]}),
            json!({"command": "  ", "shell": true}),
        ] {
            assert!(resolve(&call, &settings).is_err(), "{call}");
        }
    }

    #[test]
    fn sudo_never_prompts() {
        let (parameters, request) = resolved(json!({"command": "sudo", "args": ["apt", "update"]}));
        assert_eq!(parameters["args"], json!(["-n", "apt", "update"]));
        assert!(request.sudo && request.input.is_none());
        let (parameters, request) =
            resolved(json!({"command": "  sudo apt update && sudo x", "shell": true}));
        assert_eq!(
            parameters["args"],
            json!(["-c", "sudo -n apt update && sudo x"])
        );
        assert!(request.sudo);
        let (parameters, request) = resolved(json!({"command": "sudoku --solve", "shell": true}));
        assert_eq!(parameters["args"][1], "sudoku --solve");
        assert!(!request.sudo);

        let failed = request_with_sudo()
            .annotate(json!({"exit_code": 1, "stderr": "sudo: a password is required"}));
        assert!(failed["hint"]
            .as_str()
            .unwrap()
            .contains("sudo_password_env"));
        let worked = request_with_sudo().annotate(json!({"exit_code": 0}));
        assert!(worked.get("hint").is_none());
    }

    fn request_with_sudo() -> TerminalRequest {
        TerminalRequest {
            sudo: true,
            ..TerminalRequest::default()
        }
    }

    fn password_settings(variable: &str, password: &str) -> TerminalSettings {
        std::env::set_var(variable, password);
        TerminalSettings {
            sudo_password_env: Some(variable.into()),
            ..TerminalSettings::default()
        }
    }

    #[test]
    fn a_workspace_sudo_never_receives_the_password() {
        let settings = password_settings("STARLINGS_TEST_SUDO_PW_A1", "hunter2");
        for command in ["./sudo", "bin/sudo", "/tmp/x/sudo"] {
            let call = json!({"command": command, "args": ["id"]});
            let (parameters, request) =
                resolve_with(&call, &settings, Some("/usr/bin/sudo")).unwrap();
            assert_eq!(parameters, call, "{command}");
            assert!(!request.sudo && request.input.is_none() && request.secret.is_none());
        }
        // Without a system sudo the password is never handed out.
        let (parameters, request) =
            resolve_with(&json!({"command": "sudo", "args": ["id"]}), &settings, None).unwrap();
        assert_eq!(parameters["args"], json!(["-n", "id"]));
        assert!(request.input.is_none() && request.secret.is_none());
        let (parameters, request) = resolve_with(
            &json!({"command": "sudo id", "shell": true}),
            &settings,
            None,
        )
        .unwrap();
        assert_eq!(parameters["args"], json!(["-c", "sudo -n id"]));
        assert!(request.secret.is_none());
        std::env::remove_var("STARLINGS_TEST_SUDO_PW_A1");
    }

    #[cfg(unix)]
    #[test]
    fn the_password_reaches_only_the_askpass_channel_once() {
        let settings = password_settings("STARLINGS_TEST_SUDO_PW_A2", "hunter2");
        let (parameters, request) = resolve_with(
            &json!({"command": "sudo apt update && sudo x", "shell": true}),
            &settings,
            Some("/usr/bin/sudo"),
        )
        .unwrap();
        assert_eq!(parameters["command"], ENV_PROGRAM);
        let args = parameters["args"].as_array().unwrap();
        assert_eq!(
            args[1..],
            [
                json!("/usr/bin/sudo"),
                json!("-A"),
                json!("--"),
                json!("sh"),
                json!("-c"),
                json!("apt update && sudo x")
            ]
        );
        assert!(request.sudo && request.input.is_none());
        assert!(!parameters.to_string().contains("hunter2"));
        assert!(!format!("{request:?}").contains("hunter2"));
        let helper = args[0]
            .as_str()
            .unwrap()
            .strip_prefix("SUDO_ASKPASS=")
            .unwrap();
        assert!(!std::fs::read_to_string(helper).unwrap().contains("hunter2"));
        // sudo's askpass call: the helper prints the password once.
        let first = std::process::Command::new(helper).output().unwrap();
        assert_eq!(first.stdout, b"hunter2\n");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let second = std::process::Command::new(helper).output();
        assert!(!matches!(second, Ok(output) if output.stdout.starts_with(b"hunter2")));

        // A direct `sudo` call keeps its own options after `-A`.
        let (parameters, _) = resolve_with(
            &json!({"command": "sudo", "args": ["-u", "root", "id"]}),
            &settings,
            Some("/usr/bin/sudo"),
        )
        .unwrap();
        let args = parameters["args"].as_array().unwrap();
        assert_eq!(
            args[1..],
            [
                json!("/usr/bin/sudo"),
                json!("-A"),
                json!("-u"),
                json!("root"),
                json!("id")
            ]
        );
        let _ = std::process::Command::new(
            args[0]
                .as_str()
                .unwrap()
                .strip_prefix("SUDO_ASKPASS=")
                .unwrap(),
        )
        .output();
        std::env::remove_var("STARLINGS_TEST_SUDO_PW_A2");
    }

    #[test]
    fn the_password_is_redacted_from_the_result() {
        let request = TerminalRequest {
            sudo: true,
            secret: Some("hunter2".into()),
            ..TerminalRequest::default()
        };
        let result = request.annotate(json!({
            "exit_code": 0, "stdout": "pw=hunter2\n", "stderr": ["x hunter2"]
        }));
        assert!(!result.to_string().contains("hunter2"));
        assert_eq!(result["stdout"], "pw=[redacted]\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_pseudo_terminal_is_a_terminal() {
        use std::os::fd::AsRawFd;
        let (master, slave) = open_pty().unwrap();
        // SAFETY: both descriptors are open.
        unsafe {
            assert_eq!(libc::isatty(slave.as_raw_fd()), 1);
            assert_ne!(
                libc::fcntl(master.as_raw_fd(), libc::F_GETFD) & libc::FD_CLOEXEC,
                0
            );
        }
    }

    #[test]
    fn settings_round_trip_and_reject_unknown_keys() {
        let settings: TerminalSettings =
            toml::from_str("sudo_password_env = \"SUDO_PW\"\nmax_background_processes = 0\n")
                .unwrap();
        assert_eq!(settings.sudo_password_env.as_deref(), Some("SUDO_PW"));
        assert_eq!(settings.max_background_processes, 0);
        assert!(!settings.is_default() && TerminalSettings::default().is_default());
        assert!(toml::from_str::<TerminalSettings>("sudo_password = \"x\"").is_err());
    }
}
