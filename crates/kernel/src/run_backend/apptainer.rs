//! An Apptainer (Singularity) instance as a run backend
//! (`isolation = "apptainer"` or `"singularity"`), for hosts where Docker is
//! not allowed: one instance per sandbox with the agent's workspace bound at
//! `/workspace`, each command through `apptainer exec instance://NAME`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{run_local, RemoteCommand, RemoteOutput, RunBackend};

/// `[sandbox.apptainer]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApptainerSettings {
    /// A `.sif` file or a URI (`docker://debian:stable-slim`).
    pub image: String,
    /// Start the instance with `--containall` (own home, `/tmp`, PID and
    /// IPC namespaces; no host environment).
    pub contain: bool,
    /// Extra `src:dest[:ro]` binds.
    pub binds: Vec<String>,
    /// Extra `instance start` arguments, as given (`--nv`, `--net`, ...).
    pub start_args: Vec<String>,
    /// The `apptainer` or `singularity` program; both are searched on
    /// `PATH` when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apptainer_path: Option<PathBuf>,
}

impl Default for ApptainerSettings {
    fn default() -> Self {
        Self {
            image: String::new(),
            contain: true,
            binds: Vec::new(),
            start_args: Vec::new(),
            apptainer_path: None,
        }
    }
}

impl ApptainerSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.image.is_empty() || self.image.starts_with('-') {
            return Err(
                "[sandbox.apptainer] image must be a .sif file or a URI such as docker://debian:stable-slim"
                    .into(),
            );
        }
        Ok(())
    }

    /// The configured program, else `apptainer`, else `singularity`.
    pub fn program(&self) -> PathBuf {
        if let Some(path) = &self.apptainer_path {
            return path.clone();
        }
        let search = std::env::var_os("PATH").unwrap_or_default();
        ["apptainer", "singularity"]
            .into_iter()
            .find(|name| std::env::split_paths(&search).any(|dir| dir.join(name).is_file()))
            .unwrap_or("apptainer")
            .into()
    }
}

pub struct ApptainerBackend {
    settings: ApptainerSettings,
    workspace: PathBuf,
    name: String,
    started: tokio::sync::OnceCell<()>,
    /// Bind repository metadata and Starlings' state read-only (guarded
    /// security mode); off in open mode, like the local host commands.
    protect_workspace: bool,
}

impl ApptainerBackend {
    pub fn new(settings: ApptainerSettings, workspace: &Path, key: &str) -> Self {
        Self {
            settings,
            workspace: workspace.to_path_buf(),
            name: format!("starlings-{key}"),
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

    /// The `instance start` arguments.
    pub fn start_arguments(&self) -> Vec<String> {
        let mut args: Vec<String> = vec!["instance".into(), "start".into()];
        if self.settings.contain {
            args.push("--containall".into());
        }
        args.extend([
            "--bind".into(),
            format!("{}:/workspace", self.workspace.display()),
        ]);
        // Repository metadata and Starlings' own state stay read-only.
        let protected = if self.protect_workspace {
            super::protected_entries(&self.workspace)
        } else {
            Vec::new()
        };
        for name in protected {
            args.extend([
                "--bind".into(),
                format!(
                    "{}:/workspace/{name}:ro",
                    self.workspace.join(name).display()
                ),
            ]);
        }
        for bind in &self.settings.binds {
            args.extend(["--bind".into(), bind.clone()]);
        }
        args.extend(self.settings.start_args.iter().cloned());
        args.extend([self.settings.image.clone(), self.name.clone()]);
        args
    }

    async fn control(&self, args: Vec<String>) -> Result<RemoteOutput, String> {
        run_local(
            &self.settings.program(),
            &args,
            &RemoteCommand {
                script: String::new(),
                stdin: None,
                timeout: Duration::from_secs(900),
                max_output: 64 * 1024,
            },
            &[],
        )
        .await
    }

    async fn start(&self) -> Result<(), String> {
        let listed = self
            .control(vec!["instance".into(), "list".into(), self.name.clone()])
            .await?;
        if listed.exit_code == Some(0)
            && String::from_utf8_lossy(&listed.stdout).contains(&self.name)
        {
            return Ok(());
        }
        let started = self.control(self.start_arguments()).await?;
        if started.exit_code == Some(0) {
            Ok(())
        } else {
            Err(format!(
                "the Apptainer instance could not start: {}",
                String::from_utf8_lossy(&started.stderr).trim()
            ))
        }
    }
}

#[async_trait::async_trait]
impl RunBackend for ApptainerBackend {
    fn name(&self) -> &str {
        "apptainer"
    }

    fn workspace(&self) -> String {
        "/workspace".into()
    }

    fn shares_workspace(&self) -> bool {
        true
    }

    async fn run(&self, command: RemoteCommand) -> Result<RemoteOutput, String> {
        self.started.get_or_try_init(|| self.start()).await?;
        let args = vec![
            "exec".to_string(),
            "--pwd".into(),
            "/workspace".into(),
            format!("instance://{}", self.name),
            "sh".into(),
            "-c".into(),
            command.script.clone(),
        ];
        run_local(&self.settings.program(), &args, &command, &[]).await
    }

    async fn close(&self) {
        if self.started.initialized() {
            let _ = self
                .control(vec!["instance".into(), "stop".into(), self.name.clone()])
                .await;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::docker::tests::fake_program;
    use super::*;

    #[test]
    fn open_mode_binds_the_protected_entries_writable() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join(".git")).unwrap();
        let settings = ApptainerSettings {
            image: "docker://alpine:3".into(),
            ..Default::default()
        };
        let guarded = ApptainerBackend::new(settings.clone(), workspace.path(), "k1");
        assert!(guarded
            .start_arguments()
            .iter()
            .any(|arg| arg.ends_with(".git:ro")));
        let open =
            ApptainerBackend::new(settings, workspace.path(), "k1").with_protected_workspace(false);
        assert!(!open.start_arguments().iter().any(|arg| arg.contains(":ro")));
    }

    #[tokio::test]
    async fn commands_run_in_one_contained_instance_with_the_workspace_bound() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join(".git")).unwrap();
        let settings = ApptainerSettings {
            image: "docker://alpine:3".into(),
            binds: vec!["/data:/data:ro".into()],
            apptainer_path: Some(fake_program(directory.path(), "apptainer")),
            ..Default::default()
        };
        settings.validate().unwrap();
        let backend = ApptainerBackend::new(settings, workspace.path(), "k1");
        let command = RemoteCommand {
            script: "echo inside".into(),
            stdin: None,
            timeout: Duration::from_secs(20),
            max_output: 4096,
        };
        assert_eq!(
            backend.run(command.clone()).await.unwrap().stdout,
            b"inside\n"
        );
        backend.run(command).await.unwrap();
        backend.close().await;
        let calls = std::fs::read_to_string(directory.path().join("calls.log")).unwrap();
        let start = format!(
            "instance start --containall --bind {ws}:/workspace --bind {ws}/.git:/workspace/.git:ro --bind /data:/data:ro docker://alpine:3 starlings-k1",
            ws = workspace.path().display()
        );
        assert_eq!(
            calls.lines().filter(|line| *line == start).count(),
            1,
            "{calls}"
        );
        assert!(calls.contains("exec --pwd /workspace instance://starlings-k1 sh -c echo inside"));
        assert!(calls.trim_end().ends_with("instance stop starlings-k1"));
        assert!(ApptainerSettings::default().validate().is_err());
    }
}
