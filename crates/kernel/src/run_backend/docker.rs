//! A kept Docker container as a run backend (`isolation = "docker"`).
//!
//! Unlike the qualified container backend ([`crate::docker_sandbox`]: one
//! hardened, digest-pinned, network-less `docker run` per command), this one
//! starts a container once, binds the agent's workspace into it and runs
//! each command with `docker exec`, so background commands, installed
//! packages and caches last between commands, and with `persistent` between
//! sessions. It drives the `docker` program (or `podman`, via
//! `docker_path`), so it works wherever that program does: Linux, macOS and
//! Windows.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{program_path, run_local, RemoteCommand, RemoteOutput, RunBackend};

/// `[sandbox.docker]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DockerSettings {
    /// Image the container is started from.
    pub image: String,
    /// Keep the container when the session ends and use it again next time.
    pub persistent: bool,
    /// `docker run --network` value (`bridge`, `none`, `host`, a network).
    pub network: String,
    /// Memory limit in MiB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u64>,
    /// CPU limit (`docker run --cpus`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    /// Process limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pids_limit: Option<u32>,
    /// Environment variables of this process passed into the container.
    pub env_passthrough: Vec<String>,
    /// Variables set in the container.
    pub env: BTreeMap<String, String>,
    /// Extra `host:container[:ro]` binds.
    pub volumes: Vec<String>,
    /// Extra `docker run` arguments, as given.
    pub run_args: Vec<String>,
    /// The `docker` program; searched on `PATH` when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docker_path: Option<PathBuf>,
}

impl Default for DockerSettings {
    fn default() -> Self {
        Self {
            image: "debian:stable-slim".into(),
            persistent: false,
            network: "bridge".into(),
            memory_mb: None,
            cpus: None,
            pids_limit: None,
            env_passthrough: Vec::new(),
            env: BTreeMap::new(),
            volumes: Vec::new(),
            run_args: Vec::new(),
            docker_path: None,
        }
    }
}

impl DockerSettings {
    pub fn validate(&self) -> Result<(), String> {
        let clean = |text: &str| {
            !text.is_empty() && !text.starts_with('-') && !text.contains(char::is_whitespace)
        };
        if !clean(&self.image) {
            return Err("[sandbox.docker] image is not an image reference".into());
        }
        if !clean(&self.network) {
            return Err("[sandbox.docker] network is not a network name".into());
        }
        Ok(())
    }
}

pub struct DockerBackend {
    settings: DockerSettings,
    workspace: PathBuf,
    name: String,
    started: tokio::sync::OnceCell<()>,
    /// Bind repository metadata and Starlings' state read-only (guarded
    /// security mode); off in open mode, like the local host commands.
    protect_workspace: bool,
}

impl DockerBackend {
    pub fn new(settings: DockerSettings, workspace: &Path, key: &str) -> Self {
        // A persistent container belongs to the workspace, not the session.
        let name = if settings.persistent {
            let digest = ring::digest::digest(
                &ring::digest::SHA256,
                workspace.to_string_lossy().as_bytes(),
            );
            let hex: String = digest.as_ref()[..8]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            format!("starlings-ws-{hex}")
        } else {
            format!("starlings-run-{key}")
        };
        Self {
            settings,
            workspace: workspace.to_path_buf(),
            name,
            started: tokio::sync::OnceCell::new(),
            protect_workspace: true,
        }
    }

    /// Whether `.git`, `.env`, `.starlings` and the other protected entries
    /// are bound read-only (the default; open security mode turns it off).
    pub fn with_protected_workspace(mut self, protect: bool) -> Self {
        self.protect_workspace = protect;
        self
    }

    fn docker(&self) -> PathBuf {
        program_path(self.settings.docker_path.as_ref(), "docker")
    }

    /// The `docker run` arguments that start the container.
    pub fn run_arguments(&self) -> Vec<String> {
        let settings = &self.settings;
        let mut args: Vec<String> = [
            "run",
            "-d",
            "--name",
            &self.name,
            "--label",
            "starlings.run-backend=1",
        ]
        .map(String::from)
        .to_vec();
        args.extend(["--network".into(), settings.network.clone()]);
        args.extend([
            "-v".into(),
            format!("{}:/workspace", self.workspace.display()),
            "-w".into(),
            "/workspace".into(),
        ]);
        // Repository metadata and Starlings' own state stay read-only, and
        // commands run as this user, as in the local process sandbox.
        let protected = if self.protect_workspace {
            super::protected_entries(&self.workspace)
        } else {
            Vec::new()
        };
        for name in protected {
            args.extend([
                "-v".into(),
                format!(
                    "{}:/workspace/{name}:ro",
                    self.workspace.join(name).display()
                ),
            ]);
        }
        #[cfg(unix)]
        {
            // SAFETY: getuid and getgid have no preconditions.
            let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
            args.extend(["--user".into(), format!("{uid}:{gid}")]);
        }
        if let Some(memory) = settings.memory_mb {
            args.extend(["--memory".into(), format!("{memory}m")]);
        }
        if let Some(cpus) = settings.cpus {
            args.extend(["--cpus".into(), cpus.to_string()]);
        }
        if let Some(pids) = settings.pids_limit {
            args.extend(["--pids-limit".into(), pids.to_string()]);
        }
        for name in &settings.env_passthrough {
            if let Ok(value) = std::env::var(name) {
                args.extend(["-e".into(), format!("{name}={value}")]);
            }
        }
        for (name, value) in &settings.env {
            args.extend(["-e".into(), format!("{name}={value}")]);
        }
        for volume in &settings.volumes {
            args.extend(["-v".into(), volume.clone()]);
        }
        args.extend(settings.run_args.iter().cloned());
        args.extend([
            settings.image.clone(),
            "sh".into(),
            "-c".into(),
            "while :; do sleep 3600; done".into(),
        ]);
        args
    }

    async fn docker_command(&self, args: &[String]) -> Result<RemoteOutput, String> {
        run_local(
            &self.docker(),
            args,
            &RemoteCommand {
                script: String::new(),
                stdin: None,
                timeout: Duration::from_secs(600),
                max_output: 64 * 1024,
            },
            &[],
        )
        .await
    }

    async fn start(&self) -> Result<(), String> {
        let words = |words: &[&str]| {
            words
                .iter()
                .map(|word| word.to_string())
                .collect::<Vec<_>>()
        };
        let state = self
            .docker_command(&words(&["inspect", "-f", "{{.State.Running}}", &self.name]))
            .await?;
        match String::from_utf8_lossy(&state.stdout).trim() {
            "true" => return Ok(()),
            "false" => {
                let started = self.docker_command(&words(&["start", &self.name])).await?;
                if started.exit_code == Some(0) {
                    return Ok(());
                }
                let _ = self.docker_command(&words(&["rm", "-f", &self.name])).await;
            }
            _ => {}
        }
        let run = self.docker_command(&self.run_arguments()).await?;
        if run.exit_code == Some(0) {
            Ok(())
        } else {
            Err(format!(
                "the Docker container could not start: {}",
                String::from_utf8_lossy(&run.stderr).trim()
            ))
        }
    }
}

#[async_trait::async_trait]
impl RunBackend for DockerBackend {
    fn name(&self) -> &str {
        "docker"
    }

    fn workspace(&self) -> String {
        "/workspace".into()
    }

    fn shares_workspace(&self) -> bool {
        true
    }

    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
        self.started.get_or_try_init(|| self.start()).await?;
        let mut args = vec!["exec".to_string()];
        if command.stdin.is_some() {
            args.push("-i".into());
        }
        args.extend([
            self.name.clone(),
            "sh".into(),
            "-c".into(),
            command.script.clone(),
        ]);
        run_local(&self.docker(), &args, &command, &[]).await
    }

    async fn close(&self) {
        if !self.settings.persistent && self.started.initialized() {
            let _ = self
                .docker_command(&["rm".into(), "-f".into(), self.name.clone()])
                .await;
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;

    /// A stand-in container program: records its arguments, answers
    /// `inspect`, and runs `exec ... sh -c SCRIPT` with the local shell.
    pub fn fake_program(directory: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = directory.join(name);
        let log = directory.join("calls.log");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {log}\ncase \"$1\" in\n  inspect) if [ -f {dir}/running ]; then echo true; else exit 1; fi ;;\n  run) : > {dir}/running; echo id ;;\n  rm) rm -f {dir}/running ;;\n  instance) case \"$2\" in start) : > {dir}/running ;; list) if [ -f {dir}/running ]; then echo \"$3\"; else exit 1; fi ;; esac ;;\n  exec) while [ \"$1\" != sh ]; do shift; done; shift; shift; exec sh -c \"$1\" ;;\nesac\n",
                log = log.display(),
                dir = directory.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn the_container_starts_once_binds_the_workspace_and_is_removed_at_the_end() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join(".git")).unwrap();
        std::fs::write(workspace.path().join(".env"), "A=1").unwrap();
        std::os::unix::fs::symlink("/tmp", workspace.path().join(".starlings")).unwrap();
        let settings = DockerSettings {
            image: "alpine:3".into(),
            memory_mb: Some(512),
            cpus: Some(2),
            network: "none".into(),
            env: [("MODE".to_string(), "test".to_string())].into(),
            docker_path: Some(fake_program(directory.path(), "docker")),
            ..Default::default()
        };
        settings.validate().unwrap();
        let backend = DockerBackend::new(settings, workspace.path(), "abc");
        let command = |script: &str, stdin: Option<&[u8]>| RemoteCommand {
            script: script.into(),
            stdin: stdin.map(<[u8]>::to_vec),
            timeout: Duration::from_secs(20),
            max_output: 4096,
        };
        let output = backend
            .run(command("cat; echo done", Some(b"in ")))
            .await
            .unwrap();
        assert_eq!(output.stdout, b"in done\n");
        backend.run(command("true", None)).await.unwrap();
        backend.close().await;
        let calls = std::fs::read_to_string(directory.path().join("calls.log")).unwrap();
        assert_eq!(
            calls
                .lines()
                .filter(|line| line.starts_with("run "))
                .count(),
            1
        );
        let run = calls.lines().find(|line| line.starts_with("run ")).unwrap();
        for expected in [
            "--name starlings-run-abc",
            "--network none",
            &format!("-v {}:/workspace", workspace.path().display()),
            "--memory 512m",
            "--cpus 2",
            "-e MODE=test",
            "alpine:3 sh -c",
            &format!(
                "-v {}:/workspace/.git:ro",
                workspace.path().join(".git").display()
            ),
            &format!(
                "-v {}:/workspace/.env:ro",
                workspace.path().join(".env").display()
            ),
            &format!("--user {}:{}", unsafe { libc::getuid() }, unsafe {
                libc::getgid()
            }),
        ] {
            assert!(run.contains(expected), "{expected} in {run}");
        }
        assert!(
            !run.contains("/workspace/.starlings"),
            "a link is not bound: {run}"
        );
        assert!(calls.contains("exec -i starlings-run-abc sh -c"));
        assert!(calls.trim_end().ends_with("rm -f starlings-run-abc"));
    }

    #[tokio::test]
    async fn a_persistent_container_is_named_for_the_workspace_and_kept() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let settings = DockerSettings {
            persistent: true,
            docker_path: Some(fake_program(directory.path(), "docker")),
            ..Default::default()
        };
        let first = DockerBackend::new(settings.clone(), workspace.path(), "one");
        let second = DockerBackend::new(settings, workspace.path(), "two");
        assert_eq!(first.name, second.name);
        let command = RemoteCommand {
            script: "true".into(),
            stdin: None,
            timeout: Duration::from_secs(20),
            max_output: 4096,
        };
        first.run(command.clone()).await.unwrap();
        first.close().await;
        second.run(command).await.unwrap();
        let calls = std::fs::read_to_string(directory.path().join("calls.log")).unwrap();
        assert_eq!(
            calls
                .lines()
                .filter(|line| line.starts_with("run "))
                .count(),
            1
        );
        assert!(!calls.contains("rm -f"));
        assert!(DockerSettings {
            image: "--privileged".into(),
            ..Default::default()
        }
        .validate()
        .is_err());
    }
}
