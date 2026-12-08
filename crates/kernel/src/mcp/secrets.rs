//! Credentials of MCP servers: OAuth tokens and environment values that are
//! not in the configuration file.
//!
//! Linux analogue: the key retention service (`security/keys`). The kernel
//! asks a store for a server's key when it connects; the store is the
//! operating system's credential store (installed by the CLI) or, by
//! default, an owner-only file per server. Values are never logged, never
//! written to the database, receipts or status reports, and never visible to
//! a stdio server's sandbox.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

/// Key of a server's OAuth token set.
pub const OAUTH_KEY: &str = "oauth";
/// Prefix of the key of an environment value: `env:<NAME>`.
pub const ENV_KEY_PREFIX: &str = "env:";

/// Where the kernel keeps MCP credentials.
pub trait McpSecretStore: Send + Sync {
    /// The value stored under `key` for `server`.
    fn load(&self, server: &str, key: &str) -> Result<Option<Zeroizing<String>>, String>;
    /// Store `value` under `key` for `server`, replacing any earlier value.
    fn store(&self, server: &str, key: &str, value: &str) -> Result<(), String>;
    /// Remove `key`; `Ok(false)` when there was nothing to remove.
    fn delete(&self, server: &str, key: &str) -> Result<bool, String>;
    /// Where the values live, for status output.
    fn location(&self) -> String;
}

/// One owner-only (0600) JSON file per server under a 0700 directory,
/// replaced atomically on every change.
pub struct FileSecretStore {
    root: PathBuf,
}

impl FileSecretStore {
    /// A store under `root` (created on the first write).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self, server: &str) -> Result<PathBuf, String> {
        if !super::valid_server_name(server) {
            return Err(format!("'{server}' is not a valid MCP server name"));
        }
        Ok(self.root.join(format!("{server}.json")))
    }

    fn read(path: &Path) -> Result<BTreeMap<String, String>, String> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| format!("MCP credential file {} is damaged", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(format!(
                "MCP credential file {} could not be read: {error}",
                path.display()
            )),
        }
    }

    /// Apply `change` to the server's values under an exclusive lock and
    /// write the result through a fresh owner-only file.
    fn update<T>(
        &self,
        server: &str,
        change: impl FnOnce(&mut BTreeMap<String, String>) -> T,
    ) -> Result<T, String> {
        let path = self.path(server)?;
        let failed = |error: std::io::Error| format!("MCP credentials could not be saved: {error}");
        create_private_dir(&self.root).map_err(failed)?;
        let lock =
            private_file(&self.root.join(format!(".{server}.lock")), false).map_err(failed)?;
        lock.lock().map_err(failed)?;
        let mut values = Self::read(&path)?;
        let outcome = change(&mut values);
        let temporary = self
            .root
            .join(format!(".{server}.{}.tmp", uuid::Uuid::new_v4().simple()));
        let written = private_file(&temporary, true)
            .and_then(|mut file| {
                file.write_all(&serde_json::to_vec(&values).unwrap_or_default())?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&temporary, &path));
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written.map_err(failed)?;
        Ok(outcome)
    }
}

/// Create `directory` (and its parents) with owner-only permissions.
pub(crate) fn create_private_dir(directory: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory)
}

/// Open `path` for writing with owner-only permissions; `fresh` refuses an
/// existing file.
pub(crate) fn private_file(path: &Path, fresh: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if fresh {
        options.create_new(true);
    } else {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

impl McpSecretStore for FileSecretStore {
    fn load(&self, server: &str, key: &str) -> Result<Option<Zeroizing<String>>, String> {
        let values = Self::read(&self.path(server)?)?;
        Ok(values.get(key).map(|value| Zeroizing::new(value.clone())))
    }

    fn store(&self, server: &str, key: &str, value: &str) -> Result<(), String> {
        self.update(server, |values| {
            values.insert(key.to_string(), value.to_string());
        })
    }

    fn delete(&self, server: &str, key: &str) -> Result<bool, String> {
        if !self.path(server)?.exists() {
            return Ok(false);
        }
        self.update(server, |values| values.remove(key).is_some())
    }

    fn location(&self) -> String {
        format!("owner-only files in {}", self.root.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip_in_an_owner_only_file() {
        let root = std::env::temp_dir().join(format!("starlings-secrets-{}", uuid::Uuid::new_v4()));
        let store = FileSecretStore::new(&root);
        assert_eq!(store.load("docs", OAUTH_KEY).unwrap(), None);
        assert!(!store.delete("docs", OAUTH_KEY).unwrap());
        store.store("docs", OAUTH_KEY, "{\"a\":1}").unwrap();
        store.store("docs", "env:TOKEN", "t0k3n").unwrap();
        assert_eq!(
            store
                .load("docs", "env:TOKEN")
                .unwrap()
                .as_deref()
                .map(String::as_str),
            Some("t0k3n")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&root.join("docs.json")), 0o600);
            assert_eq!(mode(&root), 0o700);
        }
        assert!(store.delete("docs", OAUTH_KEY).unwrap());
        assert_eq!(store.load("docs", OAUTH_KEY).unwrap(), None);
        assert!(store.load("../x", OAUTH_KEY).is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
