//! Dashboard accounts: users with passwords, and the sessions a sign-in
//! starts.
//!
//! Kept in `<data_dir>/dashboard/accounts.json`, owner-only. A password is
//! stored as PBKDF2-HMAC-SHA256 with a random salt; a session is a random
//! token, stored only as its SHA-256. A sign-in returns the token, which the
//! web UI uses exactly like the dashboard's own token.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

const ITERATIONS: u32 = 210_000;
const MIN_PASSWORD: usize = 8;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct User {
    salt: String,
    hash: String,
    created: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    user: String,
    expires: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    users: BTreeMap<String, User>,
    /// SHA-256 of a session token (hex) → session.
    #[serde(default)]
    sessions: BTreeMap<String, Session>,
}

/// The accounts file of a data directory.
pub struct Accounts {
    path: PathBuf,
    lock: Mutex<()>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn random(bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; bytes];
    SystemRandom::new()
        .fill(&mut out)
        .map_err(|_| "no random numbers available".to_string())?;
    Ok(out)
}

fn derive(password: &str, salt: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(ITERATIONS).expect("non-zero"),
        salt,
        password.as_bytes(),
        &mut out,
    );
    out
}

fn token_key(token: &str) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, token.as_bytes()).as_ref())
}

/// Whether `name` can be a user name: 1-64 letters, digits, `.`, `-`, `_`
/// or `@`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@'))
}

impl Accounts {
    /// The accounts of `data_dir`.
    pub fn open(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join("dashboard").join("accounts.json"),
            lock: Mutex::new(()),
        }
    }

    fn load(&self) -> Result<Store, String> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("{}: {error}", self.path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(error) => Err(format!("{}: {error}", self.path.display())),
        }
    }

    fn save(&self, store: &Store) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("{}: {error}", self.path.display());
        if let Some(parent) = self.path.parent() {
            crate::api_server::private_dir(parent).map_err(failed)?;
        }
        let bytes = serde_json::to_vec_pretty(store).map_err(|error| error.to_string())?;
        kernel::config::write_owner_only_atomic(&self.path, &bytes).map_err(failed)
    }

    fn change<T>(&self, edit: impl FnOnce(&mut Store) -> Result<T, String>) -> Result<T, String> {
        let _held = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut store = self.load()?;
        let value = edit(&mut store)?;
        self.save(&store)?;
        Ok(value)
    }

    /// The user names, sorted.
    pub fn users(&self) -> Result<Vec<String>, String> {
        Ok(self.load()?.users.into_keys().collect())
    }

    /// Whether any account exists.
    pub fn any(&self) -> bool {
        self.load().is_ok_and(|store| !store.users.is_empty())
    }

    /// Add a user. Refused when the name is taken.
    pub fn register(&self, name: &str, password: &str) -> Result<(), String> {
        if !valid_name(name) {
            return Err(format!(
                "'{name}' is not a user name: use 1-64 letters, digits, '.', '-', '_' or '@'"
            ));
        }
        if password.chars().count() < MIN_PASSWORD {
            return Err(format!(
                "a password needs at least {MIN_PASSWORD} characters"
            ));
        }
        let salt = random(16)?;
        self.change(|store| {
            if store.users.contains_key(name) {
                return Err(format!(
                    "the user '{name}' exists; use `password` to change it"
                ));
            }
            store.users.insert(
                name.to_string(),
                User {
                    salt: hex(&salt),
                    hash: hex(&derive(password, &salt)),
                    created: now(),
                },
            );
            Ok(())
        })
    }

    /// Change a user's password and end their sessions.
    pub fn set_password(&self, name: &str, password: &str) -> Result<(), String> {
        if password.chars().count() < MIN_PASSWORD {
            return Err(format!(
                "a password needs at least {MIN_PASSWORD} characters"
            ));
        }
        let salt = random(16)?;
        self.change(|store| {
            let user = store
                .users
                .get_mut(name)
                .ok_or_else(|| format!("no user '{name}'"))?;
            user.salt = hex(&salt);
            user.hash = hex(&derive(password, &salt));
            store.sessions.retain(|_, session| session.user != name);
            Ok(())
        })
    }

    /// Remove a user and their sessions.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        self.change(|store| {
            store
                .users
                .remove(name)
                .ok_or_else(|| format!("no user '{name}'"))?;
            store.sessions.retain(|_, session| session.user != name);
            Ok(())
        })
    }

    /// End the sessions of `user`, or of everyone; how many ended.
    pub fn sign_out(&self, user: Option<&str>) -> Result<usize, String> {
        self.change(|store| {
            let before = store.sessions.len();
            store
                .sessions
                .retain(|_, session| user.is_some_and(|user| session.user != user));
            Ok(before - store.sessions.len())
        })
    }

    /// End the session of `token`; whether there was one.
    pub fn end_session(&self, token: &str) -> Result<bool, String> {
        let key = token_key(token);
        self.change(|store| Ok(store.sessions.remove(&key).is_some()))
    }

    /// Check a password and start a session of `hours`; its token.
    pub fn sign_in(&self, name: &str, password: &str, hours: u64) -> Result<String, String> {
        let token = hex(&random(32)?);
        let key = token_key(&token);
        self.change(|store| {
            let user = store.users.get(name);
            // The same work whether or not the user exists.
            let salt = user
                .and_then(|user| decode(&user.salt))
                .unwrap_or_else(|| vec![0; 16]);
            let derived = derive(password, &salt);
            let expected = user.and_then(|user| decode(&user.hash));
            let matches = expected.is_some_and(|expected| {
                expected.len() == derived.len()
                    && expected
                        .iter()
                        .zip(derived.iter())
                        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                        == 0
            });
            if !matches {
                return Err("wrong user name or password".into());
            }
            let now = now();
            store.sessions.retain(|_, session| session.expires > now);
            store.sessions.insert(
                key,
                Session {
                    user: name.to_string(),
                    expires: now.saturating_add(hours.max(1).saturating_mul(3600)),
                },
            );
            Ok(token)
        })
    }

    /// The user a session token belongs to, while it has not expired.
    pub fn session_user(&self, token: &str) -> Option<String> {
        let store = self.load().ok()?;
        store
            .sessions
            .get(&token_key(token))
            .filter(|session| session.expires > now())
            .map(|session| session.user.clone())
    }

    /// Open sessions per user.
    pub fn sessions(&self) -> Result<BTreeMap<String, usize>, String> {
        let now = now();
        let mut counts = BTreeMap::new();
        for session in self.load()?.sessions.values().filter(|s| s.expires > now) {
            *counts.entry(session.user.clone()).or_insert(0) += 1;
        }
        Ok(counts)
    }
}

fn decode(text: &str) -> Option<Vec<u8>> {
    text.len()
        .is_multiple_of(2)
        .then(|| {
            (0..text.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
                .collect()
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_sign_in_change_passwords_and_sign_out() {
        let dir = tempfile::tempdir().unwrap();
        let accounts = Accounts::open(dir.path());
        assert!(!accounts.any());
        accounts.register("ada", "correct horse").unwrap();
        assert!(accounts.register("ada", "another one").is_err());
        assert!(accounts.register("bob", "short").is_err());
        assert!(accounts.register("no spaces", "long enough").is_err());
        assert!(accounts.sign_in("ada", "wrong password", 1).is_err());
        assert!(accounts.sign_in("nobody", "correct horse", 1).is_err());
        let token = accounts.sign_in("ada", "correct horse", 1).unwrap();
        assert_eq!(accounts.session_user(&token).as_deref(), Some("ada"));
        assert!(accounts.session_user("forged").is_none());
        // The file never holds the token or the password.
        let text = std::fs::read_to_string(dir.path().join("dashboard/accounts.json")).unwrap();
        assert!(!text.contains(&token) && !text.contains("correct horse"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("dashboard/accounts.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        accounts.set_password("ada", "battery staple").unwrap();
        assert!(accounts.session_user(&token).is_none());
        let token = accounts.sign_in("ada", "battery staple", 1).unwrap();
        assert_eq!(accounts.sessions().unwrap()["ada"], 1);
        assert_eq!(accounts.sign_out(Some("ada")).unwrap(), 1);
        assert!(accounts.session_user(&token).is_none());
        let token = accounts.sign_in("ada", "battery staple", 1).unwrap();
        assert!(accounts.end_session(&token).unwrap());
        assert!(accounts.session_user(&token).is_none());
        accounts.remove("ada").unwrap();
        assert!(accounts.users().unwrap().is_empty());
    }
}
