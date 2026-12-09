//! Terminal options of a command call: a shell command line (`shell`), a
//! pseudo-terminal (`pty`), an open standard input for a background command
//! (`stdin`), and `sudo` handling.
//!
//! A configured sudo password reaches only the system's own `sudo`, and
//! only for a plain `sudo <command> [args...]` call (argv form, never a
//! shell line) on a backend that runs that binary directly on the host. It
//! goes in two steps: `sudo -S -v` reads it from an anonymous
//! pipe whose write end only the kernel holds and closes at once, then
//! `sudo -n` runs the command with `/dev/null` as its input, so the command
//! never reads that pipe, cached credentials or not. There is
//! no file, path, argument or environment variable holding the password, and
//! it is redacted from the command's output. With open security the agent
//! runs with the user's own permissions; a supplied password gives it root
//! for that command. `[terminal] sudo_password = "never"` turns this off.

use serde::{Deserialize, Serialize};

/// `[terminal]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalSettings {
    /// Program that runs a `run_shell` command line (`<shell> -c <line>`).
    /// Unset: `sh` (`cmd /C` on Windows).
    pub shell: Option<String>,
    /// Name of the environment variable that holds the password given to
    /// the system `sudo` (see the module documentation). Unset: `sudo` runs
    /// with `-n` and never asks.
    pub sudo_password_env: Option<String>,
    /// `supply` (default): give the password of `sudo_password_env` to a
    /// plain `sudo <command>` call; `never`: always run sudo with `-n`.
    pub sudo_password: SudoPassword,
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
            sudo_password: SudoPassword::Supply,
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
        if self.sudo_password == SudoPassword::Never {
            return None;
        }
        let name = self.sudo_password_env.as_deref()?;
        std::env::var(name)
            .ok()
            .filter(|password| !password.is_empty())
    }
}

/// Whether the sudo password is ever supplied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SudoPassword {
    /// Supply it to a plain `sudo <command>` call.
    #[default]
    Supply,
    /// Never supply it.
    Never,
}

/// What a command call asked of the terminal layer, after its options were
/// resolved into a plain command.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TerminalRequest {
    /// Give the command a pseudo-terminal as standard input, output and error.
    pub pty: bool,
    /// Keep the standard input of a background command open (`process_write`).
    pub keep_stdin: bool,
    /// Bytes written to the command's standard input, which is then closed:
    /// only ever the sudo password, for the system sudo itself.
    pub input: Option<Vec<u8>>,
    /// The command starts with `sudo`.
    pub sudo: bool,
    /// The sudo password, kept only to redact it from the output.
    secret: Option<String>,
    /// Why a configured password was not supplied.
    withheld: Option<&'static str>,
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
        if self.sudo && (failed || self.withheld.is_some()) {
            let hint = if self.secret.is_some() {
                "sudo failed with the configured password ([terminal] sudo_password_env)."
            } else {
                self.withheld.unwrap_or("sudo needs a password and none is configured: set [terminal] sudo_password_env to the name of an environment variable that holds it, or allow the command with NOPASSWD. Starlings never prompts for it. Inside the process sandbox sudo cannot raise privileges at all.")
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
/// Runs the command with standard input from /dev/null, so it never reads
/// the pipe sudo took its password from.
/// The shell that runs the two steps of a call given the password.
const SYSTEM_SHELL: &str = "/bin/sh";
/// The two steps of a call that is given the password, run by `/bin/sh`
/// with the password pipe as its standard input and the system sudo as
/// `$0`: `sudo -S -v` takes the password from the pipe (and leaves it unread
/// when credentials are cached), then `sudo -n` runs the command with
/// `/dev/null` as its input, so the command can never read the pipe.
const TWO_STEP: &str = "\"$0\" -S -v -p '' || exit 1; exec \"$0\" -n -- \"$@\" </dev/null";
/// Sudo options that choose where the password comes from, or drop or
/// skip the credential check; refused in a call's own sudo options.
const CREDENTIAL_OPTIONS: [&str; 4] = [
    "--stdin",
    "--askpass",
    "--reset-timestamp",
    "--remove-timestamp",
];
/// The system's own sudo: a root-owned setuid file at a system path.
#[cfg(unix)]
fn system_sudo() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if !std::path::Path::new(SYSTEM_SHELL).is_file() {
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

/// The first sudo option before the command that would change where the
/// password comes from or skip the credential check, if any.
fn credential_option(args: &[serde_json::Value]) -> Option<String> {
    for arg in args.iter().map_while(serde_json::Value::as_str) {
        if arg == "--" || !arg.starts_with('-') {
            return None;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or_default();
            if CREDENTIAL_OPTIONS.contains(&format!("--{name}").as_str())
                || name == "non-interactive"
            {
                return Some(arg.to_string());
            }
        } else if arg[1..]
            .chars()
            .any(|flag| matches!(flag, 'S' | 'A' | 'k' | 'K' | 'n'))
        {
            return Some(arg.to_string());
        }
    }
    None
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

/// Why a configured password is withheld from this call, if it is.
fn withhold(
    shell: bool,
    request: &TerminalRequest,
    background: bool,
    args: &[serde_json::Value],
    system: Option<&str>,
    host: bool,
) -> Option<&'static str> {
    if shell {
        Some("the sudo password is never given to a shell command line; run `sudo` as the command with its arguments instead (sudo ran with -n)")
    } else if !host {
        Some("the sudo password is supplied only where the system sudo runs directly on this host; this sandbox cannot raise privileges with it (sudo ran with -n)")
    } else if system.is_none() {
        Some("no system sudo (root-owned, setuid, at a system path) was found, so the password was not supplied (sudo ran with -n)")
    } else if request.pty || request.keep_stdin || background {
        Some("the sudo password is supplied only to a foreground command without pty or stdin (sudo ran with -n)")
    } else if args
        .first()
        .and_then(serde_json::Value::as_str)
        .is_none_or(|first| first.starts_with('-'))
    {
        Some("the sudo password is supplied only to a plain `sudo <command> [args...]` call without sudo options (sudo ran with -n)")
    } else {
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
    resolve_with(parameters, settings, system_sudo().as_deref(), false)
}

/// `host`: the backend runs commands directly on this host, where the
/// system sudo can raise privileges. None of the current backends does (the
/// process sandbox sets no-new-privileges, a remote host's sudo cannot be
/// verified, the others take no input), so [`resolve`] never supplies the
/// password today.
fn resolve_with(
    parameters: &serde_json::Value,
    settings: &TerminalSettings,
    system: Option<&str>,
    host: bool,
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
        match sudo_rest(&command) {
            Some(rest) => {
                request.sudo = true;
                if password.is_some() {
                    request.withheld = withhold(true, &request, background, &[], system, host);
                }
                object.insert("command".into(), program.into());
                object.insert(
                    "args".into(),
                    serde_json::json!([option, format!("sudo -n{rest}")]),
                );
            }
            None => {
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
        if let Some(option) = credential_option(&given) {
            return Err(format!(
                "sudo option `{option}` is not accepted: Starlings decides how sudo gets its password (-S, -A, -k, -K, -n, --stdin and --askpass are refused)"
            ));
        }
        let withheld = password
            .as_ref()
            .and_then(|_| withhold(false, &request, background, &given, system, host));
        let args = match (password, system) {
            // `/bin/sh -c TWO_STEP <system sudo> <command...>`
            (Some(password), Some(system)) if withheld.is_none() => {
                object.insert("command".into(), SYSTEM_SHELL.into());
                request.input = Some(format!("{password}\n").into_bytes());
                request.secret = Some(password);
                ["-c", TWO_STEP, system]
                    .into_iter()
                    .map(serde_json::Value::from)
                    .chain(given)
                    .collect()
            }
            (password, _) => {
                if password.is_some() {
                    request.withheld = withheld;
                }
                std::iter::once("-n".into()).chain(given).collect()
            }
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
                resolve_with(&call, &settings, Some("/usr/bin/sudo"), true).unwrap();
            assert_eq!(parameters, call, "{command}");
            assert!(!request.sudo && request.input.is_none() && request.secret.is_none());
        }
        std::env::remove_var("STARLINGS_TEST_SUDO_PW_A1");
    }

    #[test]
    fn the_password_is_withheld_with_a_reason() {
        let settings = password_settings("STARLINGS_TEST_SUDO_PW_A3", "hunter2");
        let sudo = Some("/usr/bin/sudo");
        for (call, system, host, reason) in [
            (
                json!({"command": "sudo id", "shell": true}),
                sudo,
                true,
                "shell",
            ),
            (
                json!({"command": "sudo", "args": ["id"]}),
                sudo,
                false,
                "directly on this host",
            ),
            (
                json!({"command": "sudo", "args": ["id"]}),
                None,
                true,
                "no system sudo",
            ),
            (
                json!({"command": "sudo", "args": ["id"], "pty": true}),
                sudo,
                true,
                "foreground",
            ),
            (
                json!({"command": "sudo", "args": ["id"], "background": true}),
                sudo,
                true,
                "foreground",
            ),
            (
                json!({"command": "sudo", "args": ["-u", "x", "id"]}),
                sudo,
                true,
                "plain",
            ),
        ] {
            let (parameters, request) = resolve_with(&call, &settings, system, host).unwrap();
            assert!(
                request.input.is_none() && request.secret.is_none(),
                "{call}"
            );
            assert!(parameters["args"].to_string().contains("-n"), "{call}");
            let result = request.annotate(json!({"exit_code": 0}));
            assert!(
                result["hint"].as_str().unwrap().contains(reason),
                "{call}: {result}"
            );
        }
        // `never` turns supply off entirely.
        let never = TerminalSettings {
            sudo_password: SudoPassword::Never,
            ..settings.clone()
        };
        let (_, request) = resolve_with(
            &json!({"command": "sudo", "args": ["id"]}),
            &never,
            sudo,
            true,
        )
        .unwrap();
        assert!(request.input.is_none() && request.withheld.is_none());
        std::env::remove_var("STARLINGS_TEST_SUDO_PW_A3");
    }

    #[test]
    fn the_password_goes_only_to_the_system_sudo_on_an_anonymous_pipe() {
        let settings = password_settings("STARLINGS_TEST_SUDO_PW_A2", "hunter2");
        let (parameters, request) = resolve_with(
            &json!({"command": "sudo", "args": ["apt", "update"]}),
            &settings,
            Some("/usr/bin/sudo"),
            true,
        )
        .unwrap();
        assert_eq!(parameters["command"], "/bin/sh");
        assert_eq!(
            parameters["args"],
            json!(["-c", TWO_STEP, "/usr/bin/sudo", "apt", "update"])
        );
        // The password exists only as the bytes for sudo's own stdin pipe:
        // not in arguments or the request's debug form; no file is made.
        assert_eq!(request.input.as_deref(), Some(b"hunter2\n".as_slice()));
        assert!(!parameters.to_string().contains("hunter2"));
        assert!(!format!("{request:?}").contains("hunter2"));
        std::env::remove_var("STARLINGS_TEST_SUDO_PW_A2");
    }

    /// Runs the two steps with a stand-in sudo; returns what the command
    /// printed from its standard input and what `sudo -v` read.
    #[cfg(unix)]
    fn run_two_step(cached: bool) -> (Vec<u8>, String) {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let directory =
            std::env::temp_dir().join(format!("starlings-sudo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let seen = directory.join("seen");
        // `-v`: with cached credentials sudo does not read its input.
        let validate = if cached {
            ": > \"$SEEN\"".to_string()
        } else {
            "IFS= read -r pw; printf %s \"$pw\" > \"$SEEN\"".to_string()
        };
        let fake = directory.join("sudo");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\ncase \"$1\" in\n  -S) {validate} ;;\n  -n) shift 2; exec \"$@\" ;;\nesac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", TWO_STEP])
            .arg(&fake)
            .arg("cat")
            .env("SEEN", &seen)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        pipe.write_all(b"hunter2\n").unwrap();
        drop(pipe);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let read = std::fs::read_to_string(&seen).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&directory);
        (output.stdout, read)
    }

    /// With credentials cached, `sudo -v` leaves the password in the pipe;
    /// the command still gets /dev/null and never reads it.
    #[cfg(unix)]
    #[test]
    fn the_command_behind_sudo_cannot_read_the_password_pipe() {
        let (printed, read) = run_two_step(true);
        assert!(printed.is_empty() && read.is_empty());
        let (printed, read) = run_two_step(false);
        assert!(printed.is_empty());
        assert_eq!(read, "hunter2");
    }

    #[test]
    fn sudo_options_that_choose_the_password_source_are_refused() {
        let settings = TerminalSettings::default();
        for args in [
            json!(["-S", "id"]),
            json!(["-A", "id"]),
            json!(["-k", "id"]),
            json!(["-K"]),
            json!(["-n", "id"]),
            json!(["-uSroot", "id"]),
            json!(["-Ek", "id"]),
            json!(["--stdin", "id"]),
            json!(["--askpass", "id"]),
            json!(["--non-interactive", "id"]),
        ] {
            let error = resolve_with(
                &json!({"command": "sudo", "args": args}),
                &settings,
                Some("/usr/bin/sudo"),
                true,
            )
            .unwrap_err();
            assert!(error.contains("not accepted"), "{args}: {error}");
        }
        // Options of the command itself are its own business.
        assert!(resolve_with(
            &json!({"command": "sudo", "args": ["ls", "-S"]}),
            &settings,
            Some("/usr/bin/sudo"),
            true,
        )
        .is_ok());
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
        let never: TerminalSettings = toml::from_str("sudo_password = \"never\"").unwrap();
        assert_eq!(never.sudo_password, SudoPassword::Never);
    }
}
