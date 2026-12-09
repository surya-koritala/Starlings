//! Saved logins for `browser_vault`.
//!
//! Linux analogue: the key retention service again (`security/keys`): a
//! process holds a key's serial number, never its payload. The model names a
//! login; the kernel types its secret into the login form of a page on the
//! login's own host. The secret never appears in a tool result, an error, a
//! log line or the conversation. Logins live in the kernel's credential
//! store (the operating system's store, or the owner-only file store).

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::mcp::secrets::McpSecretStore;

/// Namespace of the logins in the credential store.
const NAMESPACE: &str = "browser-vault";
/// Key of the list of saved logins (no secrets).
const INDEX_KEY: &str = "index";
const LOGIN_PREFIX: &str = "login:";

/// A saved login as the model and the operator see it: no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultLogin {
    /// Name the model uses.
    pub name: String,
    /// Host the login belongs to (`example.com`); it is filled only into
    /// pages on this host or one of its subdomains.
    pub host: String,
    /// User name or e-mail address; may be empty.
    pub username: String,
}

impl VaultLogin {
    /// Whether a page on `page_host` may receive this login.
    pub fn matches_host(&self, page_host: &str) -> bool {
        let page = page_host.trim_end_matches('.').to_ascii_lowercase();
        let own = self.host.trim_end_matches('.').to_ascii_lowercase();
        !own.is_empty() && (page == own || page.ends_with(&format!(".{own}")))
    }
}

type StoreSource = dyn Fn() -> Option<Arc<dyn McpSecretStore>> + Send + Sync;

/// The kernel's saved logins.
pub struct BrowserVault {
    store: Box<StoreSource>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

impl BrowserVault {
    /// A vault in the store `store` returns at each use (the store can be
    /// replaced while the kernel runs).
    pub fn new(
        store: impl Fn() -> Option<Arc<dyn McpSecretStore>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            store: Box::new(store),
        }
    }

    fn store(&self) -> Result<Arc<dyn McpSecretStore>, String> {
        (self.store)().ok_or_else(|| "the credential store is not available".to_string())
    }

    /// Every saved login, without secrets.
    pub fn list(&self) -> Result<Vec<VaultLogin>, String> {
        let store = self.store()?;
        Ok(match store.load(NAMESPACE, INDEX_KEY)? {
            Some(index) => serde_json::from_str(&index)
                .map_err(|_| "the saved-login index is damaged".to_string())?,
            None => Vec::new(),
        })
    }

    /// The login named `name`, if saved.
    pub fn get(&self, name: &str) -> Result<Option<VaultLogin>, String> {
        Ok(self.list()?.into_iter().find(|login| login.name == name))
    }

    /// The secret of the login named `name`.
    pub(crate) fn secret(&self, name: &str) -> Result<Zeroizing<String>, String> {
        self.store()?
            .load(NAMESPACE, &format!("{LOGIN_PREFIX}{name}"))?
            .ok_or_else(|| format!("no saved login is named '{name}'"))
    }

    /// Save (or replace) a login.
    pub fn save(&self, login: VaultLogin, secret: &str) -> Result<(), String> {
        if !valid_name(&login.name) {
            return Err("a login name is 1 to 64 letters, digits, '-', '_' or '.'".into());
        }
        if login.host.trim().is_empty() || login.host.contains(['/', ':', ' ']) {
            return Err("a login's host is a bare host name such as example.com".into());
        }
        let store = self.store()?;
        store.store(NAMESPACE, &format!("{LOGIN_PREFIX}{}", login.name), secret)?;
        let mut index = self.list()?;
        index.retain(|saved| saved.name != login.name);
        index.push(login);
        index.sort_by(|a, b| a.name.cmp(&b.name));
        store.store(
            NAMESPACE,
            INDEX_KEY,
            &serde_json::to_string(&index).unwrap_or_default(),
        )
    }

    /// Remove a login; `Ok(false)` when none had that name.
    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let store = self.store()?;
        let removed = store.delete(NAMESPACE, &format!("{LOGIN_PREFIX}{name}"))?;
        let mut index = self.list()?;
        let before = index.len();
        index.retain(|saved| saved.name != name);
        if index.len() != before {
            store.store(
                NAMESPACE,
                INDEX_KEY,
                &serde_json::to_string(&index).unwrap_or_default(),
            )?;
        }
        Ok(removed || index.len() != before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::secrets::FileSecretStore;

    fn vault(root: &std::path::Path) -> BrowserVault {
        let root = root.to_path_buf();
        BrowserVault::new(move || {
            Some(Arc::new(FileSecretStore::new(&root)) as Arc<dyn McpSecretStore>)
        })
    }

    #[test]
    fn logins_are_saved_listed_and_removed_without_their_secret() {
        let directory = tempfile::tempdir().unwrap();
        let vault = vault(directory.path());
        let login = VaultLogin {
            name: "mail".into(),
            host: "example.com".into(),
            username: "me@example.com".into(),
        };
        vault.save(login.clone(), "hunter2").unwrap();
        assert_eq!(vault.list().unwrap(), vec![login.clone()]);
        assert!(!serde_json::to_string(&vault.list().unwrap())
            .unwrap()
            .contains("hunter2"));
        assert_eq!(vault.secret("mail").unwrap().as_str(), "hunter2");
        assert!(vault.remove("mail").unwrap());
        assert!(vault.list().unwrap().is_empty());
        assert!(vault.secret("mail").is_err());
        assert!(vault
            .save(
                VaultLogin {
                    name: "bad name".into(),
                    ..login
                },
                "x"
            )
            .is_err());
    }

    #[test]
    fn a_login_is_offered_only_to_its_own_host() {
        let login = VaultLogin {
            name: "mail".into(),
            host: "example.com".into(),
            username: String::new(),
        };
        assert!(login.matches_host("example.com"));
        assert!(login.matches_host("accounts.example.com"));
        assert!(!login.matches_host("example.com.evil.test"));
        assert!(!login.matches_host("notexample.com"));
    }
}
