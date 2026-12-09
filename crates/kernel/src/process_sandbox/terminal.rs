//! Terminal options of a command call: a shell command line (`shell`), a
//! pseudo-terminal (`pty`) and an open standard input for a background
//! command (`stdin`). `sudo` gets its password only on a run backend
//! (`[sandbox.sudo]`, see [`crate::run_backend`]).

use serde::{Deserialize, Serialize};

/// `[terminal]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalSettings {
    /// Program that runs a `shell` command line (`<shell> -c <line>`).
    /// Unset: `sh` (`cmd /C` on Windows).
    pub shell: Option<String>,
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
}

/// What a command call asked of the terminal layer, after its options were
/// resolved into a plain command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalRequest {
    /// Give the command a pseudo-terminal as standard input, output and error.
    pub pty: bool,
    /// Keep the standard input of a background command open (`process_input`).
    pub keep_stdin: bool,
}

impl TerminalRequest {
    /// Whether the call needs something only the Linux process sandbox has.
    pub fn needs_native_terminal(&self) -> bool {
        self.pty || self.keep_stdin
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
    let request = TerminalRequest {
        pty: flag(&mut object, "pty")?,
        keep_stdin: flag(&mut object, "stdin")?,
    };
    let background = object
        .get("background")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if request.keep_stdin && !background {
        return Err("stdin needs background: true (see process_input)".into());
    }
    if !shell {
        return Ok((serde_json::Value::Object(object), request));
    }
    let Some(command) = object
        .get("command")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
    else {
        // The backend reports the missing command.
        return Ok((serde_json::Value::Object(object), request));
    };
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
    object.insert("command".into(), program.into());
    object.insert("args".into(), serde_json::json!([option, command]));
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
        assert!(request.pty && request.keep_stdin);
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
            toml::from_str("shell = \"bash\"\nmax_background_processes = 0\n").unwrap();
        assert_eq!(settings.shell.as_deref(), Some("bash"));
        assert_eq!(settings.max_background_processes, 0);
        assert!(!settings.is_default() && TerminalSettings::default().is_default());
        assert!(toml::from_str::<TerminalSettings>("sudo_password_env = \"X\"").is_err());
    }
}
