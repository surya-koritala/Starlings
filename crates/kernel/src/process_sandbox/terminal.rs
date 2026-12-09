//! Terminal options of a command call: a shell command line (`shell`), a
//! pseudo-terminal (`pty`), an open standard input for a background command
//! (`stdin`), and `sudo` handling.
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
    /// Name of the environment variable that holds the password given to
    /// `sudo -S`. Unset: `sudo` runs with `-n` and never asks.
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
    /// Bytes written to the command's standard input first (the `sudo`
    /// password and a newline).
    pub input: Option<Vec<u8>>,
    /// The command starts with `sudo`.
    pub sudo: bool,
}

impl std::fmt::Debug for TerminalRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalRequest")
            .field("pty", &self.pty)
            .field("keep_stdin", &self.keep_stdin)
            .field("input", &self.input.as_ref().map(|_| "[redacted]"))
            .field("sudo", &self.sudo)
            .finish()
    }
}

impl TerminalRequest {
    /// Whether the call needs something only the Linux process sandbox has.
    pub fn needs_native_terminal(&self) -> bool {
        self.pty || self.keep_stdin
    }

    /// Add a plain explanation to the result of a failed `sudo` command.
    pub fn annotate(&self, mut result: serde_json::Value) -> serde_json::Value {
        let failed = result
            .get("exit_code")
            .is_some_and(|code| code.as_i64() != Some(0));
        if self.sudo && failed {
            let hint = if self.input.is_some() {
                "sudo failed with the configured password ([terminal] sudo_password_env). Inside the process sandbox sudo cannot raise privileges at all."
            } else {
                "sudo needs a password and none is configured: set [terminal] sudo_password_env to the name of an environment variable that holds it, or allow the command with NOPASSWD. Starlings never prompts for it. Inside the process sandbox sudo cannot raise privileges at all."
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

fn is_sudo(program: &str) -> bool {
    std::path::Path::new(program)
        .file_name()
        .is_some_and(|name| name == "sudo")
}

/// `sudo ...` as a command line that cannot prompt: `-S` reads the password
/// from standard input, `-n` fails at once when one is needed.
fn sudo_line(line: &str, with_password: bool) -> Option<String> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix("sudo")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(if with_password {
        format!("sudo -S -p ''{rest}")
    } else {
        format!("sudo -n{rest}")
    })
}

/// Resolve the terminal options of a command call. Returns the parameters
/// every backend understands (`command`, `args`, `cwd`, `background`,
/// `escalation`) and what is left for the launcher to do.
pub fn resolve(
    parameters: &serde_json::Value,
    settings: &TerminalSettings,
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
        let line = match sudo_line(&command, password.is_some()) {
            Some(line) => {
                request.sudo = true;
                line
            }
            None => command,
        };
        let (program, option) = match settings.shell.as_deref().filter(|shell| !shell.is_empty()) {
            Some(shell) => (shell, "-c"),
            None if cfg!(windows) => ("cmd", "/C"),
            None => ("sh", "-c"),
        };
        object.insert("command".into(), program.into());
        object.insert("args".into(), serde_json::json!([option, line]));
    } else if is_sudo(&command) {
        request.sudo = true;
        let mut args: Vec<serde_json::Value> = if password.is_some() {
            vec!["-S".into(), "-p".into(), "".into()]
        } else {
            vec!["-n".into()]
        };
        if let Some(given) = object.get("args").and_then(serde_json::Value::as_array) {
            args.extend(given.iter().cloned());
        }
        object.insert("args".into(), serde_json::Value::Array(args));
    }
    if request.sudo {
        request.input = password.map(|password| format!("{password}\n").into_bytes());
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
            std::ptr::addr_of_mut!(size),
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

    #[test]
    fn a_configured_password_goes_to_standard_input_only() {
        let variable = "STARLINGS_TEST_SUDO_PASSWORD_7c1e";
        std::env::set_var(variable, "hunter2");
        let settings = TerminalSettings {
            sudo_password_env: Some(variable.into()),
            ..TerminalSettings::default()
        };
        let (parameters, request) =
            resolve(&json!({"command": "sudo id", "shell": true}), &settings).unwrap();
        assert_eq!(parameters["args"], json!(["-c", "sudo -S -p '' id"]));
        assert_eq!(request.input.as_deref(), Some(b"hunter2\n".as_slice()));
        assert!(!parameters.to_string().contains("hunter2"));
        assert!(!format!("{request:?}").contains("hunter2"));
        let (parameters, _) = resolve(
            &json!({"command": "/usr/bin/sudo", "args": ["id"]}),
            &settings,
        )
        .unwrap();
        assert_eq!(parameters["args"], json!(["-S", "-p", "", "id"]));
        std::env::remove_var(variable);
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
