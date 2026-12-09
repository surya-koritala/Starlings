//! The encrypted vault: secrets (saved browser logins, keys) kept in one
//! file encrypted with a key derived from a passphrase, readable only while
//! the vault is unlocked.
//!
//! Linux analogue: an encrypted keyring (`ecryptfs` / `keyctl` with a
//! passphrase-derived key). The file is `vault.json` in the data directory:
//! a salt, the PBKDF2-HMAC-SHA256 iteration count, a check value, and each
//! entry sealed with ChaCha20-Poly1305 under its own random nonce, with the
//! entry's name as associated data so entries cannot be swapped. The key
//! lives only in memory while unlocked and is wiped on lock.
//!
//! An unlocked vault is an [`McpSecretStore`], the credential-store
//! interface the kernel's other secrets use.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::mcp::secrets::McpSecretStore;

/// The vault file in the data directory.
pub const FILE_NAME: &str = "vault.json";
#[cfg(not(test))]
const ITERATIONS: u32 = 600_000;
#[cfg(test)]
const ITERATIONS: u32 = 1_000;
const CHECK: &[u8] = b"starlings-vault";

/// `[vault]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VaultSettings {
    /// Environment variable that holds the passphrase, to unlock at start
    /// (a headless run, the server). Without it, `/vault unlock` unlocks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passphrase_env: Option<String>,
}

impl VaultSettings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    salt: String,
    iterations: u32,
    check: String,
    entries: BTreeMap<String, String>,
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| "the vault file is damaged".to_string())
}

fn derive(passphrase: &str, salt: &[u8], iterations: u32) -> Result<LessSafeKey, String> {
    let mut key = Zeroizing::new([0_u8; 32]);
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(iterations).ok_or("the vault file is damaged")?,
        salt,
        passphrase.as_bytes(),
        key.as_mut(),
    );
    Ok(LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, key.as_ref()).map_err(|_| "key setup failed")?,
    ))
}

fn seal(key: &LessSafeKey, name: &str, plain: &[u8]) -> Result<String, String> {
    let mut nonce = [0_u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "no randomness")?;
    let mut data = plain.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(name.as_bytes()),
        &mut data,
    )
    .map_err(|_| "encryption failed")?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&data);
    Ok(b64(&out))
}

fn open(key: &LessSafeKey, name: &str, sealed: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let bytes = unb64(sealed)?;
    if bytes.len() < NONCE_LEN {
        return Err("the vault file is damaged".into());
    }
    let (nonce, data) = bytes.split_at(NONCE_LEN);
    let mut data = Zeroizing::new(data.to_vec());
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| "the vault file is damaged")?;
    let plain = key
        .open_in_place(nonce, Aad::from(name.as_bytes()), data.as_mut())
        .map_err(|_| "wrong passphrase, or the vault file was changed".to_string())?
        .to_vec();
    Ok(Zeroizing::new(plain))
}

/// An unlocked vault.
pub struct Vault {
    path: PathBuf,
    key: LessSafeKey,
    file: Mutex<File>,
}

impl Vault {
    /// The vault file of `data_dir`.
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(FILE_NAME)
    }

    /// Whether `data_dir` has a vault.
    pub fn exists(data_dir: &Path) -> bool {
        Self::path(data_dir).exists()
    }

    /// Create the vault of `data_dir` with `passphrase` (an existing one is
    /// refused) and return it unlocked.
    pub fn create(data_dir: &Path, passphrase: &str) -> Result<Self, String> {
        if passphrase.chars().count() < 8 {
            return Err("the passphrase needs at least 8 characters".into());
        }
        if Self::exists(data_dir) {
            return Err("this data directory already has a vault".into());
        }
        let mut salt = [0_u8; 16];
        SystemRandom::new()
            .fill(&mut salt)
            .map_err(|_| "no randomness")?;
        let key = derive(passphrase, &salt, ITERATIONS)?;
        let file = File {
            salt: b64(&salt),
            iterations: ITERATIONS,
            check: seal(&key, "", CHECK)?,
            entries: BTreeMap::new(),
        };
        let vault = Self {
            path: Self::path(data_dir),
            key,
            file: Mutex::new(file),
        };
        vault.write()?;
        Ok(vault)
    }

    /// Unlock the vault of `data_dir`.
    pub fn unlock(data_dir: &Path, passphrase: &str) -> Result<Self, String> {
        let path = Self::path(data_dir);
        let text = std::fs::read_to_string(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "there is no vault yet: `starlings vault init` makes one".to_string()
            } else {
                error.to_string()
            }
        })?;
        let file: File =
            serde_json::from_str(&text).map_err(|_| "the vault file is damaged".to_string())?;
        let key = derive(passphrase, &unb64(&file.salt)?, file.iterations)?;
        if open(&key, "", &file.check)?.as_slice() != CHECK {
            return Err("wrong passphrase".into());
        }
        Ok(Self {
            path,
            key,
            file: Mutex::new(file),
        })
    }

    fn write(&self) -> Result<(), String> {
        let file = self.file.lock().unwrap_or_else(|error| error.into_inner());
        let text = serde_json::to_vec_pretty(&*file).map_err(|error| error.to_string())?;
        crate::config::write_owner_only_atomic(&self.path, &text).map_err(|error| error.to_string())
    }

    /// The names of the entries.
    pub fn names(&self) -> Vec<String> {
        self.file
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entries
            .keys()
            .cloned()
            .collect()
    }

    /// The secret named `name`.
    pub fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>, String> {
        let sealed = self
            .file
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entries
            .get(name)
            .cloned();
        match sealed {
            Some(sealed) => {
                let plain = open(&self.key, name, &sealed)?;
                Ok(Some(Zeroizing::new(
                    String::from_utf8(plain.to_vec()).map_err(|_| "not text")?,
                )))
            }
            None => Ok(None),
        }
    }

    /// Store `value` as `name`.
    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let sealed = seal(&self.key, name, value.as_bytes())?;
        self.file
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entries
            .insert(name.to_string(), sealed);
        self.write()
    }

    /// Remove `name`; `Ok(false)` when there was none.
    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let removed = self
            .file
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entries
            .remove(name)
            .is_some();
        if removed {
            self.write()?;
        }
        Ok(removed)
    }
}

/// An unlocked vault as the credential store saved logins and MCP keys
/// use: entry `NAMESPACE/KEY`.
pub struct VaultStore(pub Arc<Vault>);

impl McpSecretStore for VaultStore {
    fn load(&self, server: &str, key: &str) -> Result<Option<Zeroizing<String>>, String> {
        self.0.get(&format!("{server}/{key}"))
    }
    fn store(&self, server: &str, key: &str, value: &str) -> Result<(), String> {
        self.0.set(&format!("{server}/{key}"), value)
    }
    fn delete(&self, server: &str, key: &str) -> Result<bool, String> {
        self.0.remove(&format!("{server}/{key}"))
    }
    fn location(&self) -> String {
        format!("the encrypted vault {}", self.0.path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_sealed_and_need_the_passphrase() {
        let directory = tempfile::tempdir().unwrap();
        assert!(Vault::create(directory.path(), "short").is_err());
        let vault = Vault::create(directory.path(), "correct horse battery").unwrap();
        let store = VaultStore(Arc::new(vault));
        store
            .store("browser-vault", "login:bank", "p4ss-w0rd")
            .unwrap();
        let text = std::fs::read_to_string(Vault::path(directory.path())).unwrap();
        assert!(!text.contains("p4ss-w0rd"), "sealed on disk");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(Vault::path(directory.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0);
        }
        assert!(Vault::create(directory.path(), "another passphrase").is_err());
        assert!(Vault::unlock(directory.path(), "wrong passphrase").is_err());
        let again = Vault::unlock(directory.path(), "correct horse battery").unwrap();
        assert_eq!(
            again
                .get("browser-vault/login:bank")
                .unwrap()
                .unwrap()
                .as_str(),
            "p4ss-w0rd"
        );
        assert_eq!(again.names(), ["browser-vault/login:bank"]);
        // An entry moved to another name does not open.
        let mut file: serde_json::Value = serde_json::from_str(&text).unwrap();
        let sealed = file["entries"]["browser-vault/login:bank"].clone();
        file["entries"]["browser-vault/login:other"] = sealed;
        std::fs::write(Vault::path(directory.path()), file.to_string()).unwrap();
        let moved = Vault::unlock(directory.path(), "correct horse battery").unwrap();
        assert!(moved.get("browser-vault/login:other").is_err());
        assert!(moved.remove("browser-vault/login:bank").unwrap());
        assert_eq!(moved.get("browser-vault/login:bank").unwrap(), None);
    }
}
