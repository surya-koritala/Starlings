//! Remote command execution over SSH for agents with
//! [`IsolationLevel::Remote`](crate::IsolationLevel::Remote).
//!
//! Commands reach the remote host only through the sandbox manager, so the
//! syscall gate, approvals and budgets decide every call as for local
//! commands; a remote command is never "contained" and is not approved
//! without a person. The host must be on the operator's allow list, the
//! operator's key and `known_hosts` are used (`BatchMode`, strict host-key
//! checking, no agent, X11 or port forwarding, no user `ssh_config`), and
//! one connection is reused for a minute. File tools still act on the local
//! workspace: nothing is copied either way.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

const MAX_OUTPUT_BYTES: u64 = 1024 * 1024;
const DEFAULT_TIMEOUT_SECS: u64 = 120;

/// `[sandbox.ssh]`: where agent commands run under `isolation = "ssh"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SshSettings {
    /// Host name or address commands run on. Must be in `allowed_hosts`.
    pub host: String,
    /// Remote user; the current user's name when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The operator's private key. Unset uses ssh's default identities.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<PathBuf>,
    /// `known_hosts` file; ssh's default when unset. The host key must
    /// already be in it: unknown hosts are refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub known_hosts_file: Option<PathBuf>,
    /// Remote directory commands start in (`cwd` is relative to it). The
    /// remote login directory when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_dir: Option<String>,
    /// Hosts commands may run on. `host` must be one of them.
    pub allowed_hosts: Vec<String>,
    /// Seconds one command may take (default 120).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Absolute path of `ssh`; searched on `PATH` when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_path: Option<PathBuf>,
}

fn clean(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && !text.chars().any(|c| c.is_control() || c.is_whitespace())
}

impl SshSettings {
    /// Refuse settings that could reach a host the operator did not list or
    /// smuggle options into the `ssh` command line.
    pub fn validate(&self) -> Result<(), String> {
        if !clean(&self.host) || self.host.contains('@') {
            return Err("[sandbox.ssh] host must be a host name or address".into());
        }
        if !self
            .allowed_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&self.host))
        {
            return Err(format!(
                "[sandbox.ssh] host {} is not in allowed_hosts",
                self.host
            ));
        }
        if let Some(user) = &self.user {
            if !clean(user) || user.contains('@') {
                return Err("[sandbox.ssh] user is not a valid user name".into());
            }
        }
        if self
            .remote_dir
            .as_deref()
            .is_some_and(|dir| dir.is_empty() || dir.contains(['\0', '\n']))
        {
            return Err("[sandbox.ssh] remote_dir is not a valid path".into());
        }
        for path in [&self.identity_file, &self.known_hosts_file, &self.ssh_path]
            .into_iter()
            .flatten()
        {
            if !path.is_absolute() {
                return Err(format!(
                    "[sandbox.ssh] {} must be an absolute path",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS).max(1))
    }
}

/// POSIX shell single-quoting: the remote shell sees exactly `word`.
pub fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// The command line the remote shell runs: change to the directory, then
/// `exec` the program with its arguments, every word quoted.
pub fn remote_command(directory: Option<&str>, program: &str, arguments: &[String]) -> String {
    let words = std::iter::once(program)
        .chain(arguments.iter().map(String::as_str))
        .map(shell_quote)
        .collect::<Vec<_>>()
        .join(" ");
    match directory {
        Some(directory) => format!("cd {} && exec {words}", remote_path(directory)),
        None => format!("exec {words}"),
    }
}

/// A remote directory: a leading `~/` stays unquoted so the remote shell
/// expands it.
fn remote_path(directory: &str) -> String {
    match directory.strip_prefix("~/") {
        Some(rest) if !rest.is_empty() => format!("~/{}", shell_quote(rest)),
        _ if directory == "~" => "~".into(),
        _ => shell_quote(directory),
    }
}

/// Directory for the shared connection's control socket: short enough for
/// a Unix socket path and private to this user.
fn control_directory() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let directory = PathBuf::from(format!("/tmp/starlings-ssh-{uid}"));
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&directory);
        let metadata = std::fs::symlink_metadata(&directory).ok()?;
        (metadata.is_dir() && metadata.uid() == uid && metadata.permissions().mode() & 0o077 == 0)
            .then_some(directory)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The `ssh` arguments for one command.
pub fn ssh_arguments(settings: &SshSettings, command: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-T",
        "-a",
        "-x",
        "-F",
        "none",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "PermitLocalCommand=no",
        "-o",
        "ServerAliveInterval=15",
    ]
    .map(String::from)
    .to_vec();
    if let Some(directory) = control_directory() {
        args.extend([
            "-o".into(),
            "ControlMaster=auto".into(),
            "-o".into(),
            format!("ControlPath={}/%C", directory.display()),
            "-o".into(),
            "ControlPersist=60".into(),
        ]);
    }
    if let Some(known_hosts) = &settings.known_hosts_file {
        args.extend([
            "-o".into(),
            format!("UserKnownHostsFile={}", known_hosts.display()),
        ]);
    }
    if let Some(identity) = &settings.identity_file {
        args.extend([
            "-i".into(),
            identity.display().to_string(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
        ]);
    }
    if let Some(port) = settings.port {
        args.extend(["-p".into(), port.to_string()]);
    }
    if let Some(user) = &settings.user {
        args.extend(["-l".into(), user.clone()]);
    }
    args.extend(["--".into(), settings.host.clone(), command.into()]);
    args
}

/// Read a stream to its end, keeping the first [`MAX_OUTPUT_BYTES`] (the
/// rest is drained so the remote side never blocks on a full pipe).
async fn read_bounded(stream: Option<impl tokio::io::AsyncRead + Unpin>) -> Vec<u8> {
    let mut kept = Vec::new();
    let Some(mut stream) = stream else {
        return kept;
    };
    let mut chunk = [0_u8; 8192];
    while let Ok(read) = stream.read(&mut chunk).await {
        if read == 0 {
            break;
        }
        let room = (MAX_OUTPUT_BYTES as usize).saturating_sub(kept.len());
        kept.extend_from_slice(&chunk[..read.min(room)]);
    }
    kept
}

/// Run `program` with `arguments` on the configured host, in `remote_dir`
/// joined with `cwd`. Returns `stdout`, `stderr` and `exit_code` like the
/// other backends; exit code 255 with an `ssh:` message is a connection
/// failure.
pub async fn execute(
    settings: &SshSettings,
    cwd: Option<&std::path::Path>,
    program: &str,
    arguments: &[String],
) -> Result<serde_json::Value, String> {
    execute_with_input(settings, cwd, program, arguments, None).await
}

/// [`execute`] with bytes for the remote command's standard input, which is
/// then closed (the password of `sudo -S`).
pub async fn execute_with_input(
    settings: &SshSettings,
    cwd: Option<&std::path::Path>,
    program: &str,
    arguments: &[String],
    input: Option<&[u8]>,
) -> Result<serde_json::Value, String> {
    settings.validate()?;
    let directory = match (settings.remote_dir.as_deref(), cwd) {
        (base, Some(cwd)) if !cwd.as_os_str().is_empty() => {
            let relative = cwd.to_string_lossy();
            Some(format!(
                "{}/{relative}",
                base.unwrap_or("~").trim_end_matches('/')
            ))
        }
        (base, _) => base.map(str::to_string),
    };
    let command = remote_command(directory.as_deref(), program, arguments);
    let ssh = settings
        .ssh_path
        .clone()
        .unwrap_or_else(|| PathBuf::from("ssh"));
    let mut child = tokio::process::Command::new(&ssh)
        .args(ssh_arguments(settings, &command))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", std::env::var_os("HOME").unwrap_or_default())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", ssh.display()))?;
    if let (Some(bytes), Some(mut pipe)) = (input, child.stdin.take()) {
        use tokio::io::AsyncWriteExt;
        let _ = pipe.write_all(bytes).await;
        let _ = pipe.shutdown().await;
    }
    let stdout_read = tokio::spawn(read_bounded(child.stdout.take()));
    let stderr_read = tokio::spawn(read_bounded(child.stderr.take()));
    let status = match tokio::time::timeout(settings.timeout(), child.wait()).await {
        Ok(status) => status.map_err(|error| format!("ssh failed: {error}"))?,
        Err(_) => {
            let _ = child.kill().await;
            return Err(format!(
                "the remote command did not finish within {} s",
                settings.timeout().as_secs()
            ));
        }
    };
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    let stdout = stdout_read.await.map_err(|_| "ssh stdout task failed")?;
    let stderr = stderr_read.await.map_err(|_| "ssh stderr task failed")?;
    Ok(serde_json::json!({
        "stdout": text(stdout),
        "stderr": text(stderr),
        "exit_code": status.code(),
        "host": settings.host,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> SshSettings {
        SshSettings {
            host: "build.example.test".into(),
            user: Some("agent".into()),
            port: Some(2222),
            identity_file: Some("/keys/id_ed25519".into()),
            known_hosts_file: Some("/keys/known_hosts".into()),
            remote_dir: Some("~/work".into()),
            allowed_hosts: vec!["build.example.test".into()],
            ..Default::default()
        }
    }

    #[test]
    fn only_an_allow_listed_host_with_clean_fields_is_accepted() {
        assert!(settings().validate().is_ok());
        for broken in [
            SshSettings {
                allowed_hosts: vec!["other.example.test".into()],
                ..settings()
            },
            SshSettings {
                host: "-oProxyCommand=evil".into(),
                allowed_hosts: vec!["-oProxyCommand=evil".into()],
                ..settings()
            },
            SshSettings {
                host: "root@build.example.test".into(),
                allowed_hosts: vec!["root@build.example.test".into()],
                ..settings()
            },
            SshSettings {
                user: Some("-l root".into()),
                ..settings()
            },
            SshSettings {
                identity_file: Some("relative/key".into()),
                ..settings()
            },
        ] {
            assert!(broken.validate().is_err(), "{broken:?}");
        }
    }

    #[test]
    fn every_word_reaches_the_remote_shell_quoted() {
        let command = remote_command(
            Some("~/work/sub dir"),
            "printf",
            &["%s\n".into(), "a'b; rm -rf /".into(), "$(id)".into()],
        );
        assert_eq!(
            command,
            r#"cd ~/'work/sub dir' && exec 'printf' '%s
' 'a'\''b; rm -rf /' '$(id)'"#
        );
        assert_eq!(remote_command(None, "ls", &[]), "exec 'ls'");
    }

    #[test]
    fn the_ssh_command_line_is_strict_and_ends_with_the_host_and_command() {
        let args = ssh_arguments(&settings(), "exec 'true'");
        for expected in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "ClearAllForwardings=yes",
            "IdentitiesOnly=yes",
            "UserKnownHostsFile=/keys/known_hosts",
        ] {
            assert!(args.iter().any(|arg| arg == expected), "{expected}");
        }
        assert_eq!(&args[3..5], ["-F", "none"]);
        let tail = &args[args.len() - 3..];
        assert_eq!(tail, ["--", "build.example.test", "exec 'true'"]);
        let user = args.iter().position(|arg| arg == "-l").unwrap();
        assert_eq!(args[user + 1], "agent");
    }
}
