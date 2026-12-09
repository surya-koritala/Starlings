//! Applying `[mcp]` changes while the kernel runs.
//!
//! Linux analogue: `inotify` on a unit directory with `systemctl
//! daemon-reload`. The configuration file is checked every few seconds;
//! when its `[mcp]` table differs from the one in force, the servers are
//! reconciled ([`McpManager::reload`](super::McpManager::reload)): unchanged
//! servers keep running, the rest are stopped, started or restarted.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::AgentKernelImpl;

const INTERVAL: Duration = Duration::from_secs(2);

/// Read `[mcp]` from `path` now and apply it if it changed. `Ok(None)` when
/// it is the configuration already in force.
pub async fn reload_from(
    kernel: &AgentKernelImpl,
    path: &std::path::Path,
) -> Result<Option<super::McpReloadReport>, String> {
    let config = crate::config::Config::try_load_from(path).map_err(|error| error.to_string())?;
    if config.mcp == kernel.mcp().config() {
        return Ok(None);
    }
    kernel
        .reload_mcp(config.mcp)
        .await
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Watch `path` for as long as `kernel` lives, applying `[mcp]` changes
/// while `[mcp] auto_reload` is on (in the file as last read).
pub fn spawn(kernel: &Arc<AgentKernelImpl>, path: PathBuf) -> tokio::task::JoinHandle<()> {
    let kernel = Arc::downgrade(kernel);
    let stamp = |path: &std::path::Path| {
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
            if !kernel.mcp().config().auto_reload {
                // Still honoured when the new file turns it back on.
                match crate::config::Config::try_load_from(&path) {
                    Ok(config) if config.mcp.auto_reload => {}
                    _ => continue,
                }
            }
            match reload_from(&kernel, &path).await {
                Ok(Some(report)) => tracing::info!(
                    added = ?report.added,
                    removed = ?report.removed,
                    restarted = ?report.restarted,
                    "MCP servers reloaded after a configuration change"
                ),
                Ok(None) => {}
                // A half-written or invalid file: keep what is running.
                Err(error) => tracing::warn!("MCP configuration not reloaded: {error}"),
            }
        }
    })
}
