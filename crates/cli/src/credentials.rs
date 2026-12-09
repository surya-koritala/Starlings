//! Where `starlings setup` keeps a provider's API key: the operating
//! system's credential store (macOS Keychain, Windows Credential Manager,
//! Linux Secret Service) where it works, otherwise `credentials.json` beside
//! the configuration file, readable by its owner only. Keys are never
//! printed, logged or written to the configuration file.
//!
//! The credential store entries are the ones the desktop app reads, so a
//! key entered in either is used by both.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use kernel::config::Config;

use crate::providers::known_provider;

/// Credential-store service name, shared with the desktop app.
pub const CREDENTIAL_SERVICE: &str = "com.starlings.desktop.provider";
/// `file` keeps keys in the owner-only file even where a credential store
/// exists (headless machines, tests).
pub const STORE_ENV: &str = "STARLINGS_CREDENTIAL_STORE";
/// A credential store that does not answer within this time is treated as
/// unavailable.
const STORE_TIMEOUT: Duration = Duration::from_secs(5);

/// Where a key is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyLocation {
    /// The operating system's credential store.
    CredentialStore,
    /// The owner-only file.
    File(PathBuf),
}

impl std::fmt::Display for KeyLocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CredentialStore => f.write_str(store_name()),
            Self::File(path) => write!(f, "{} (owner-only file)", path.display()),
        }
    }
}

/// The name of this platform's credential store.
pub fn store_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "the macOS Keychain"
    } else if cfg!(windows) {
        "the Windows Credential Manager"
    } else {
        "the Secret Service keyring"
    }
}

/// The owner-only key file: `credentials.json` beside the configuration.
pub fn credentials_path() -> PathBuf {
    kernel::config::config_file_path().with_file_name("credentials.json")
}

/// The credential-store account of `name` in the active profile: the name
/// itself in the default profile (the entries the desktop app reads), else
/// `<profile>/<name>`, so profiles never see each other's keys.
fn account(name: &str) -> String {
    let profile = kernel::config::active_profile();
    if profile == kernel::config::DEFAULT_PROFILE {
        name.to_string()
    } else {
        format!("{profile}/{name}")
    }
}

fn file_only() -> bool {
    std::env::var(STORE_ENV).is_ok_and(|value| value == "file")
}

/// Run a credential-store call on its own thread, bounded by
/// [`STORE_TIMEOUT`]: a Secret Service that never answers must not hang a
/// start.
fn bounded<T: Send + 'static>(call: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(call());
    });
    receiver.recv_timeout(STORE_TIMEOUT).ok().flatten()
}

fn read_file() -> BTreeMap<String, String> {
    std::fs::read_to_string(credentials_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_file(keys: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    let path = credentials_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(keys).map_err(|error| error.to_string())?;
    kernel::config::write_owner_only_atomic(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(path)
}

/// Keep `key` for `provider`: in the credential store where it works,
/// otherwise in the owner-only file. Returns where it went.
pub fn store(provider: &str, key: &str) -> Result<KeyLocation, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("the key is empty".into());
    }
    if !file_only() {
        let (account, secret) = (account(provider), key.to_string());
        let stored = bounded(move || {
            keyring::Entry::new(CREDENTIAL_SERVICE, &account)
                .and_then(|entry| entry.set_password(&secret))
                .ok()
        });
        if stored.is_some() {
            // A key left in the file from an earlier setup would be shadowed;
            // remove it so there is one copy.
            let mut keys = read_file();
            if keys.remove(provider).is_some() {
                write_file(&keys)?;
            }
            return Ok(KeyLocation::CredentialStore);
        }
    }
    let mut keys = read_file();
    keys.insert(provider.to_string(), key.to_string());
    write_file(&keys).map(KeyLocation::File)
}

/// Forget what is kept under `name`, in the credential store and in the
/// file. True when something was removed.
pub fn remove(name: &str) -> Result<bool, String> {
    let mut keys = read_file();
    let mut removed = keys.remove(name).is_some();
    if removed {
        write_file(&keys)?;
    }
    if !file_only() {
        let account = account(name);
        removed |= bounded(move || {
            keyring::Entry::new(CREDENTIAL_SERVICE, &account)
                .and_then(|entry| entry.delete_credential())
                .ok()
        })
        .is_some();
    }
    Ok(removed)
}

/// The stored key of `provider` and where it was found.
pub fn load(provider: &str) -> Option<(String, KeyLocation)> {
    if let Some(key) = read_file().remove(provider).filter(|key| !key.is_empty()) {
        return Some((key, KeyLocation::File(credentials_path())));
    }
    if file_only() {
        return None;
    }
    let account = account(provider);
    bounded(move || {
        keyring::Entry::new(CREDENTIAL_SERVICE, &account)
            .and_then(|entry| entry.get_password())
            .ok()
    })
    .filter(|key| !key.is_empty())
    .map(|key| (key, KeyLocation::CredentialStore))
}

/// Where the key `config`'s provider will use comes from, without its
/// value: the configuration file, an environment variable, or the store.
/// `None` when there is none.
pub fn key_source(config: &Config) -> Option<String> {
    let provider = config.llm_provider.as_str();
    if config
        .get_api_key(provider)
        .is_some_and(|key| !key.is_empty())
    {
        return Some("the configuration file ([api_keys])".into());
    }
    let configured = config.provider.api_key_env.as_deref();
    let variables = known_provider(provider).map_or(&[][..], |known| known.key_env);
    if let Some(variable) = configured
        .into_iter()
        .chain(variables.iter().copied())
        .find(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()))
    {
        return Some(format!("the environment variable {variable}"));
    }
    load(provider).map(|(_, location)| location.to_string())
}

/// Put the stored key of `config`'s provider into `config` (in memory only)
/// when neither the configuration file nor the environment supplies one.
/// Never save a configuration after this: the key would be written to it.
pub fn hydrate(config: &mut Config) {
    crate::secret_store::apply(config);
    let provider = config.llm_provider.clone();
    let Some(known) = known_provider(&provider) else {
        return;
    };
    if known.key_env.is_empty() || config.get_api_key(&provider).is_some() {
        return;
    }
    let from_environment = config
        .provider
        .api_key_env
        .as_deref()
        .into_iter()
        .chain(known.key_env.iter().copied())
        .any(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()));
    if from_environment {
        return;
    }
    if let Some((key, _)) = load(&provider) {
        config.set_api_key(&provider, key);
        return;
    }
    // No key anywhere: a sign-in (`starlings login`), when there is one.
    crate::auth::hydrate(config);
}
