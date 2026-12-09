//! Remote command execution over SSH for agents with
//! [`IsolationLevel::Remote`](crate::IsolationLevel::Remote).
//!
//! Commands reach the remote host only through the sandbox manager, so the
//! syscall gate, approvals and budgets decide every call as for local
//! commands; a remote command is never "contained" and is not approved
//! without a person. The host must be on the operator's allow list, the
//! operator's key and `known_hosts` are used (`BatchMode`, strict host-key
//! checking, no agent, X11 or port forwarding, no user `ssh_config`), and
//! one connection is reused for a minute. It is one of the run backends
//! ([`crate::run_backend`]): background commands and file sync between the
//! local workspace and `remote_dir` come from there.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use crate::run_backend::shell_quote;
use crate::run_backend::{RemoteCommand, RemoteOutput, RunBackend};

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

/// The SSH host as a run backend. Without `remote_dir`, each sandbox gets
/// a directory of its own under `~/starlings-workspaces`.
pub struct SshBackend {
    settings: SshSettings,
    workspace: String,
}

impl SshBackend {
    pub fn new(settings: SshSettings, key: &str) -> Self {
        let workspace = match settings.remote_dir.as_deref() {
            Some(directory) => remote_path(directory),
            None => remote_path(&format!("~/starlings-workspaces/{key}")),
        };
        Self {
            settings,
            workspace,
        }
    }
}

#[async_trait::async_trait]
impl RunBackend for SshBackend {
    fn name(&self) -> &str {
        "ssh"
    }

    fn workspace(&self) -> String {
        self.workspace.clone()
    }

    /// Exit code 255 with an `ssh:` message is a connection failure.
    async fn run(&self, mut command: RemoteCommand) -> Result<RemoteOutput, String> {
        self.settings.validate()?;
        if let Some(seconds) = self.settings.timeout_secs {
            command.timeout = Duration::from_secs(seconds.max(1));
        }
        let ssh = self
            .settings
            .ssh_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("ssh"));
        // The login shell may not be POSIX; the script always runs in `sh`.
        let remote = format!("exec sh -c {}", shell_quote(&command.script));
        crate::run_backend::run_local(&ssh, &ssh_arguments(&self.settings, &remote), &command, &[])
            .await
    }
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
