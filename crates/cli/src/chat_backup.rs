//! `/backup export` and `/backup import` in a running chat: a portable
//! bundle of the whole installation made from an online snapshot, and
//! conversations brought in from exported files.

use std::path::{Path, PathBuf};

use harness_server::ConversationHub;
use kernel::config::Config;
use kernel::AgentKernelImpl;

/// Write a portable bundle of the installation to `target` (default
/// `<data_dir>/exports/<time>`), from a consistent snapshot taken while
/// Starlings runs. Returns where it went.
pub fn export_bundle(
    kernel: &AgentKernelImpl,
    config: &Config,
    target: Option<&Path>,
) -> Result<PathBuf, String> {
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let snapshots = config.data_dir.join("backups");
    let name = format!("export-{stamp}");
    std::fs::create_dir_all(&snapshots)
        .map_err(|error| format!("cannot create {}: {error}", snapshots.display()))?;
    kernel
        .context_manager
        .create_backup(&snapshots, &name)
        .map_err(|error| format!("the snapshot failed: {error}"))?;
    let snapshot = snapshots.join(&name);
    let bundle = target
        .map(Path::to_path_buf)
        .unwrap_or_else(|| config.data_dir.join("exports").join(&stamp));
    if let Some(parent) = bundle.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let key = config
        .storage_encryption
        .key_path
        .as_deref()
        .map(kernel::storage_encryption::load_storage_encryption_key)
        .transpose()
        .map_err(|error| error.to_string())?;
    let exported = kernel::storage::export_portable_storage(
        &kernel::storage::resolve_database_path(&snapshot),
        &bundle,
        key.as_ref(),
    )
    .map_err(|error| format!("the export failed: {error}"));
    let _ = std::fs::remove_dir_all(&snapshot);
    Ok(exported?.bundle_dir)
}

/// `/backup import PATH`: a conversation exported as JSON joins this
/// installation; a portable bundle is checked and the offline command that
/// replaces the installation with it is given.
pub async fn import(
    kernel: &AgentKernelImpl,
    hub: &ConversationHub,
    config: &Config,
    path: &str,
) -> Result<Vec<String>, String> {
    let given = Path::new(path);
    if given.is_dir() {
        let manifest = kernel::storage::verify_portable_storage(given)
            .map_err(|error| format!("{path} is not a portable bundle: {error}"))?;
        return Ok(vec![
            format!(
                "{path} is a verified bundle of installation {}.",
                manifest.installation_id
            ),
            "It replaces this installation's database, so it is imported with Starlings stopped. Quit, then run:".into(),
            format!(
                "  starlingsctl storage-portable-import {path} {}",
                kernel::storage::resolve_database_path(&config.data_dir).display()
            ),
            "To bring in single conversations instead, export them with `starlings sessions export ID` and /backup import the file.".into(),
        ]);
    }
    crate::sessions_cmd::import_file_into(kernel, hub, config, path, &[])
        .await
        .map(|(_, lines)| lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_installation_exports_a_bundle_and_imports_a_conversation() {
        let data = tempfile::tempdir().unwrap();
        let mut config = Config {
            data_dir: data.path().to_path_buf(),
            llm_provider: "local".into(),
            ..Config::default()
        };
        config.provider.base_url = Some("http://127.0.0.1:9".into());
        let store = crate::sessions_cmd::Store::open_with(config.clone()).unwrap();

        let bundle = export_bundle(&store.kernel, &config, None).unwrap();
        assert!(kernel::storage::verify_portable_storage(&bundle).is_ok());
        assert!(std::fs::read_dir(data.path().join("backups"))
            .unwrap()
            .flatten()
            .all(|entry| !entry.file_name().to_string_lossy().starts_with("export-")));
        let lines = import(&store.kernel, &store.hub, &config, bundle.to_str().unwrap())
            .await
            .unwrap();
        assert!(lines[2].contains("storage-portable-import"), "{lines:?}");

        let file = data.path().join("one.json");
        std::fs::write(
            &file,
            serde_json::json!({
                "session": {"title": "Brought in"},
                "messages": [{"role": "user", "content": "hello"}]
            })
            .to_string(),
        )
        .unwrap();
        let lines = import(&store.kernel, &store.hub, &config, file.to_str().unwrap())
            .await
            .unwrap();
        assert!(lines[0].starts_with("Imported as"), "{lines:?}");
        let titles: Vec<String> = crate::sessions_cmd::entries(&store.kernel, &store.hub)
            .await
            .into_iter()
            .map(|entry| entry.title)
            .collect();
        assert!(titles.contains(&"Brought in".to_string()), "{titles:?}");
    }
}
