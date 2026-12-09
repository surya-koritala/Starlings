//! Applying `[mcp]` and `[[hooks]]` changes while the kernel runs.
//!
//! Linux analogue: `inotify` on a unit directory with `systemctl
//! daemon-reload`. The configuration file is checked every few seconds;
//! when its `[mcp]` table differs from the one in force, the servers are
//! reconciled ([`McpManager::reload`](super::McpManager::reload)): unchanged
//! servers keep running, the rest are stopped, started or restarted. When
//! its hooks differ, the hooks are installed again, so a revoked hook stops
//! running.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::config::Config;
use crate::AgentKernelImpl;

const INTERVAL: Duration = Duration::from_secs(2);

/// What the entry point adds to a configuration read from the file before
/// it is applied (plugins' servers and hooks), so a reload keeps them.
pub type Prepare = Arc<dyn Fn(&mut Config) + Send + Sync>;

/// A preparation that adds nothing.
pub fn no_prepare() -> Prepare {
    Arc::new(|_| {})
}

/// What a reload changed.
#[derive(Debug, Default)]
pub struct ConfigReload {
    /// The MCP servers, when `[mcp]` changed.
    pub mcp: Option<super::McpReloadReport>,
    /// Whether the hooks were installed again.
    pub hooks: bool,
}

fn read(path: &Path, prepare: &Prepare) -> Result<Config, String> {
    let mut config = Config::try_load_from(path).map_err(|error| error.to_string())?;
    prepare(&mut config);
    Ok(config)
}

/// Read `[mcp]` from `path` now and apply it if it changed. `Ok(None)` when
/// it is the configuration already in force.
pub async fn reload_from(
    kernel: &AgentKernelImpl,
    path: &Path,
    prepare: &Prepare,
) -> Result<Option<super::McpReloadReport>, String> {
    let config = read(path, prepare)?;
    reload_mcp(kernel, config).await
}

async fn reload_mcp(
    kernel: &AgentKernelImpl,
    config: Config,
) -> Result<Option<super::McpReloadReport>, String> {
    if config.mcp == kernel.mcp().config() {
        return Ok(None);
    }
    kernel
        .reload_mcp(config.mcp)
        .await
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Install the hooks of `config` if they differ from those in force.
pub fn reload_hooks(kernel: &AgentKernelImpl, config: &Config) -> Result<bool, String> {
    let wanted = (config.hooks.clone(), config.allow_workspace_hooks);
    if kernel.hook_config() == wanted {
        return Ok(false);
    }
    kernel
        .configure_hooks(&wanted.0, wanted.1)
        .map(|()| true)
        .map_err(|error| error.to_string())
}

/// Read `path` and apply what changed, each part only while its
/// auto-reload switch (`[mcp] auto_reload`, `hooks_auto_reload`) is on in
/// the file.
pub async fn reload_changed(
    kernel: &AgentKernelImpl,
    path: &Path,
    prepare: &Prepare,
) -> Result<ConfigReload, String> {
    let config = read(path, prepare)?;
    let hooks = if config.hooks_auto_reload {
        reload_hooks(kernel, &config)?
    } else {
        false
    };
    let mcp = if config.mcp.auto_reload {
        reload_mcp(kernel, config).await?
    } else {
        None
    };
    Ok(ConfigReload { mcp, hooks })
}

/// Watch `path` for as long as `kernel` lives and apply changes with
/// [`reload_changed`].
pub fn spawn(
    kernel: &Arc<AgentKernelImpl>,
    path: PathBuf,
    prepare: Prepare,
) -> tokio::task::JoinHandle<()> {
    let kernel = Arc::downgrade(kernel);
    let stamp = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .map(|metadata| (metadata.modified().ok(), metadata.len()))
    };
    let mut seen = stamp(&path);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(INTERVAL).await;
            let Some(kernel) = kernel.upgrade() else {
                return;
            };
            let now = stamp(&path);
            if now == seen {
                continue;
            }
            seen = now;
            match reload_changed(&kernel, &path, &prepare).await {
                Ok(report) => {
                    if let Some(report) = report.mcp {
                        tracing::info!(
                            added = ?report.added,
                            removed = ?report.removed,
                            restarted = ?report.restarted,
                            "MCP servers reloaded after a configuration change"
                        );
                    }
                    if report.hooks {
                        tracing::info!("hooks reloaded after a configuration change");
                    }
                }
                // A half-written or invalid file: keep what is running.
                Err(error) => tracing::warn!("configuration not reloaded: {error}"),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::{HookEvent, HookSpec};

    #[tokio::test]
    async fn a_removed_hook_is_uninstalled_and_prepared_ones_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let write = |hooks: &str| {
            std::fs::write(
                &path,
                format!(
                    "llm_provider = \"llamacpp\"\ndefault_model = \"default\"\ndata_dir = {:?}\n{hooks}\n[api_keys]\n",
                    dir.path().join("data").to_string_lossy()
                ),
            )
            .unwrap();
        };
        write(
            "[[hooks]]\nname = \"audit\"\nevent = \"turn_end\"\nurl = \"http://127.0.0.1:9/a\"\n",
        );
        let config = Config::try_load_from(&path).expect("the test configuration loads");
        let kernel = AgentKernelImpl::from_config(&config).unwrap();
        let plugin = HookSpec {
            name: Some("plugin.p.0".into()),
            ..HookSpec::http(HookEvent::TurnEnd, "http://127.0.0.1:9/p")
        };
        let prepare: Prepare = {
            let plugin = plugin.clone();
            Arc::new(move |config: &mut Config| config.hooks.push(plugin.clone()))
        };
        let names = |kernel: &AgentKernelImpl| -> Vec<Option<String>> {
            kernel.hook_config().0.into_iter().map(|h| h.name).collect()
        };
        assert!(
            reload_changed(&kernel, &path, &prepare)
                .await
                .unwrap()
                .hooks
        );
        assert_eq!(
            names(&kernel),
            [Some("audit".into()), Some("plugin.p.0".into())]
        );
        assert!(
            !reload_changed(&kernel, &path, &prepare)
                .await
                .unwrap()
                .hooks
        );
        write("");
        assert!(
            reload_changed(&kernel, &path, &prepare)
                .await
                .unwrap()
                .hooks
        );
        assert_eq!(names(&kernel), [Some("plugin.p.0".into())]);
        write("hooks_auto_reload = false\n[[hooks]]\nname = \"x\"\nevent = \"turn_end\"\nurl = \"http://127.0.0.1:9/x\"\n");
        assert!(
            !reload_changed(&kernel, &path, &prepare)
                .await
                .unwrap()
                .hooks
        );
    }
}
