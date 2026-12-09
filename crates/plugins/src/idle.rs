//! Idle tasks: work a plugin's program does on a period (`[[idle_tasks]]`,
//! `starlings/idle/run`), run by the gateway while it is up and by
//! `starlings plugin idle-tasks run`. When each task last ran is kept in
//! the plugin directory's `idle-tasks.json`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::host::PluginChannel;
use crate::manifest::PluginManifest;

const STATE_FILE: &str = "idle-tasks.json";
/// Longest one idle task may take.
pub const IDLE_TASK_TIMEOUT: Duration = Duration::from_secs(300);

/// When each task (`plugin/task`) last ran.
pub fn last_runs(root: &Path) -> BTreeMap<String, DateTime<Utc>> {
    std::fs::read_to_string(root.join(STATE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn record(root: &Path, key: &str, at: DateTime<Utc>) -> Result<(), String> {
    let mut runs = last_runs(root);
    runs.insert(key.to_string(), at);
    std::fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let text = serde_json::to_string_pretty(&runs).map_err(|error| error.to_string())?;
    std::fs::write(root.join(STATE_FILE), text).map_err(|error| error.to_string())
}

/// `plugin/task` for every idle task of `plugins` that is due at `now`.
pub fn due<'a>(
    plugins: impl IntoIterator<Item = &'a PluginManifest>,
    runs: &BTreeMap<String, DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for manifest in plugins {
        for task in &manifest.idle_tasks {
            let key = format!("{}/{}", manifest.name, task.name);
            let every = chrono::Duration::minutes(task.every_minutes.min(i64::MAX as u64) as i64);
            if runs.get(&key).is_none_or(|last| now - *last >= every) {
                found.push((manifest.name.clone(), task.name.clone()));
            }
        }
    }
    found
}

/// Run task `task` of plugin `plugin` through `channel`, record when, and
/// return what the program said.
pub async fn run(
    root: &Path,
    plugin: &str,
    task: &str,
    channel: &dyn PluginChannel,
) -> Result<String, String> {
    let reply = channel
        .request(
            "starlings/idle/run",
            json!({"name": task}),
            Some(IDLE_TASK_TIMEOUT),
        )
        .await;
    record(root, &format!("{plugin}/{task}"), Utc::now())?;
    let reply = reply?;
    Ok(reply
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("done")
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::LocalChannel;

    #[tokio::test]
    async fn tasks_fall_due_on_their_period_and_runs_are_recorded() {
        let manifest = PluginManifest::parse(
            "name = \"tidy\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\n[[idle_tasks]]\nname = \"sweep\"\nevery_minutes = 30\n[[idle_tasks]]\nname = \"daily\"\nevery_minutes = 1440\n",
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let now = Utc::now();
        assert_eq!(due([&manifest], &last_runs(root.path()), now).len(), 2);
        let said = run(root.path(), "tidy", "sweep", &LocalChannel::default())
            .await
            .unwrap();
        assert!(said.starts_with("sweep: done"), "{said}");
        let runs = last_runs(root.path());
        assert_eq!(
            due([&manifest], &runs, Utc::now()),
            [("tidy".to_string(), "daily".to_string())]
        );
        assert_eq!(
            due(
                [&manifest],
                &runs,
                Utc::now() + chrono::Duration::minutes(31)
            )
            .len(),
            2
        );
        assert!(PluginManifest::parse(
            "name = \"bad\"\nversion = \"1.0.0\"\n[[idle_tasks]]\nname = \"x\"\n"
        )
        .is_err());
    }
}
