//! `/mcp` and `/reload mcp` inside a session: the servers' state, their
//! tools, and changes applied to the running kernel.

use std::path::Path;

use kernel::mcp::printable;
use kernel::AgentKernelImpl;

use crate::mcp::ConfigFile;
use starlings_i18n::t;

/// What `/mcp` takes.
pub const MCP_USAGE: &str =
    "/mcp [tools NAME | enable NAME | disable NAME | restart [NAME] | reload]";

/// One line saying what a reload changed.
pub fn reloaded(report: Option<kernel::mcp::McpReloadReport>) -> String {
    match report {
        None => t!("MCP servers are up to date with the configuration.").into(),
        Some(report) => {
            let part = |label: &str, names: &[String]| {
                (!names.is_empty()).then(|| format!("{label} {}", names.join(", ")))
            };
            let parts: Vec<String> = [
                part("added", &report.added),
                part("removed", &report.removed),
                part("restarted", &report.restarted),
            ]
            .into_iter()
            .flatten()
            .collect();
            if parts.is_empty() {
                t!("MCP settings reloaded; no server changed.").into()
            } else {
                t!(
                    "MCP servers reloaded: {changes}.",
                    changes = parts.join("; ")
                )
            }
        }
    }
}

/// Apply `[mcp]` of the file at `path` to the running kernel.
pub async fn reload(kernel: &AgentKernelImpl, path: &Path) -> String {
    let prepare = crate::extensions::reload_prepare();
    match kernel::mcp::watch::reload_from(kernel, path, &prepare).await {
        Ok(report) => reloaded(report),
        Err(error) => t!(
            "MCP servers were not reloaded: {error}",
            error = printable(&error)
        ),
    }
}

async fn list(kernel: &AgentKernelImpl) -> Vec<String> {
    let statuses = kernel.mcp().status().await;
    if statuses.is_empty() {
        return vec![t!("No MCP servers. Add one with `starlings mcp add` (docs/MCP.md).").into()];
    }
    statuses
        .into_iter()
        .map(|status| {
            let state = if status.running {
                "running"
            } else if status.on_demand {
                "starts on first call"
            } else {
                "stopped"
            };
            let hidden = if status.hidden.is_empty() {
                String::new()
            } else {
                format!(" ({} hidden)", status.hidden.len())
            };
            format!(
                "  {}  {state}  {} tools{hidden}{}",
                status.name,
                status.tools.len(),
                status
                    .last_error
                    .map(|error| format!("  error: {}", printable(&error)))
                    .unwrap_or_default()
            )
        })
        .collect()
}

/// Run `/mcp REST...` against the running kernel; `path` is the
/// configuration file that `enable`, `disable` and `reload` use.
pub async fn run(kernel: &AgentKernelImpl, path: &Path, rest: &[&str]) -> Vec<String> {
    match rest {
        [] | ["list"] => list(kernel).await,
        ["tools", name] => {
            let statuses = kernel.mcp().status().await;
            let Some(status) = statuses.into_iter().find(|status| status.name == *name) else {
                return vec![t!("MCP server '{name}' is not configured.", name = name)];
            };
            let mut lines: Vec<String> = status
                .tools
                .iter()
                .map(|tool| format!("  [x] {}", printable(tool)))
                .collect();
            lines.extend(
                status
                    .hidden
                    .iter()
                    .map(|tool| format!("  [ ] {} (hidden)", printable(tool))),
            );
            lines.extend(
                status
                    .skipped
                    .iter()
                    .map(|reason| format!("  not offered: {}", printable(reason))),
            );
            if lines.is_empty() {
                lines.push(format!(
                    "'{name}' has no tools registered{}.",
                    status
                        .last_error
                        .map(|error| format!(": {}", printable(&error)))
                        .unwrap_or_default()
                ));
            }
            lines.push(format!(
                "Choose which are offered with `starlings mcp configure {name}`."
            ));
            lines
        }
        [verb @ ("enable" | "disable"), name] => {
            let saved = ConfigFile::open(path).and_then(|mut file| {
                let mut server = file.server(name)?;
                server.enabled = *verb == "enable";
                file.upsert(&server)?;
                file.save()
            });
            match saved {
                Ok(()) => vec![
                    format!("MCP server '{name}' {verb}d."),
                    reload(kernel, path).await,
                ],
                Err(error) => vec![printable(&error)],
            }
        }
        ["restart"] | ["restart", _] => match kernel.mcp().restart(rest.get(1).copied()).await {
            Ok(names) if names.is_empty() => vec![t!("No MCP server is enabled.").into()],
            Ok(names) => {
                let mut lines = vec![t!("Restarted: {names}.", names = names.join(", "))];
                lines.extend(list(kernel).await);
                lines
            }
            Err(error) => vec![printable(&error)],
        },
        ["reload"] => vec![reload(kernel, path).await],
        _ => vec![format!("Use: {MCP_USAGE}")],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reload_is_described_by_what_changed() {
        assert!(reloaded(None).contains("up to date"));
        let report = kernel::mcp::McpReloadReport {
            added: vec!["a".into()],
            restarted: vec!["b".into(), "c".into()],
            ..Default::default()
        };
        assert_eq!(
            reloaded(Some(report)),
            "MCP servers reloaded: added a; restarted b, c."
        );
        assert!(reloaded(Some(Default::default())).contains("no server changed"));
    }
}
