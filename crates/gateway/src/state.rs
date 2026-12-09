//! What the gateway remembers between starts: the paired owner of each
//! platform, the pairing code waiting to be used, and which thread each
//! chat talks to. Kept in `<data_dir>/gateway/state.json`, readable by its
//! owner only. `starlings gateway pair` writes a code while the gateway may
//! be running, so every change re-reads the file first.
//!
//! Pairing: `starlings gateway pair <platform>` (or setup) prints a
//! one-time code; whoever sends `/pair <code>` to the bot within an hour
//! becomes that platform's owner. Codes are 8 characters from a 32-letter
//! alphabet without look-alikes, stored only as a SHA-256 digest, used
//! once, and five wrong tries lock pairing for an hour.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use ring::rand::SecureRandom;
use serde::{Deserialize, Serialize};

const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// How long a pairing code is valid.
pub const CODE_TTL: Duration = Duration::hours(1);
/// Wrong codes before pairing locks.
pub const MAX_FAILURES: u32 = 5;
/// How long pairing stays locked.
pub const LOCKOUT: Duration = Duration::hours(1);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct PendingCode {
    digest: String,
    expires_at: DateTime<Utc>,
}

/// The stored state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Platform → the owner's user id.
    #[serde(default)]
    pub owners: BTreeMap<String, String>,
    #[serde(default)]
    pending: BTreeMap<String, PendingCode>,
    #[serde(default)]
    failures: BTreeMap<String, u32>,
    #[serde(default)]
    locked_until: BTreeMap<String, DateTime<Utc>>,
    /// `<platform>:<chat>` → the thread's agent id.
    #[serde(default)]
    pub threads: BTreeMap<String, String>,
}

/// Why `/pair` failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairError {
    /// No code is waiting, or it expired.
    NoCode,
    /// The code is wrong.
    Wrong,
    /// Too many wrong codes.
    Locked,
}

fn digest(code: &str) -> String {
    let normalized: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    ring::digest::digest(&ring::digest::SHA256, normalized.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The state file of a data directory.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("gateway").join("state.json")
}

impl State {
    /// Read the state file; a missing file is an empty state.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    /// Write the state file, readable by its owner only.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        kernel::config::write_owner_only_atomic(path, text.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Re-read `path`, apply `change`, write it back.
    pub fn update<T>(path: &Path, change: impl FnOnce(&mut Self) -> T) -> Result<T, String> {
        let mut state = Self::load(path)?;
        let result = change(&mut state);
        state.save(path)?;
        Ok(result)
    }

    /// A new one-time code for `platform`, replacing any earlier one.
    pub fn issue_code(&mut self, platform: &str, now: DateTime<Utc>) -> String {
        let mut bytes = [0u8; 8];
        ring::rand::SystemRandom::new()
            .fill(&mut bytes)
            .expect("the system random generator works");
        let code: String = bytes
            .iter()
            .map(|byte| ALPHABET[usize::from(byte & 31)] as char)
            .collect();
        self.pending.insert(
            platform.to_string(),
            PendingCode {
                digest: digest(&code),
                expires_at: now + CODE_TTL,
            },
        );
        self.failures.remove(platform);
        self.locked_until.remove(platform);
        format!("{}-{}", &code[..4], &code[4..])
    }

    /// Use `code` for `platform`: on success `user` becomes the owner.
    pub fn redeem(
        &mut self,
        platform: &str,
        user: &str,
        code: &str,
        now: DateTime<Utc>,
    ) -> Result<(), PairError> {
        if self
            .locked_until
            .get(platform)
            .is_some_and(|until| *until > now)
        {
            return Err(PairError::Locked);
        }
        let Some(pending) = self
            .pending
            .get(platform)
            .filter(|pending| pending.expires_at > now)
        else {
            self.pending.remove(platform);
            return Err(PairError::NoCode);
        };
        // Digests of the codes are compared, so timing tells nothing about the code.
        let matches = pending.digest == digest(code);
        if !matches {
            let failures = self.failures.entry(platform.to_string()).or_default();
            *failures += 1;
            if *failures >= MAX_FAILURES {
                self.pending.remove(platform);
                self.failures.remove(platform);
                self.locked_until
                    .insert(platform.to_string(), now + LOCKOUT);
                return Err(PairError::Locked);
            }
            return Err(PairError::Wrong);
        }
        self.pending.remove(platform);
        self.failures.remove(platform);
        self.owners.insert(platform.to_string(), user.to_string());
        Ok(())
    }

    /// Whether a code for `platform` is waiting.
    pub fn code_pending(&self, platform: &str, now: DateTime<Utc>) -> bool {
        self.pending
            .get(platform)
            .is_some_and(|pending| pending.expires_at > now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_pairs_once_expires_and_locks_after_wrong_tries() {
        let now = Utc::now();
        let mut state = State::default();
        assert_eq!(
            state.redeem("telegram", "1", "AAAA-AAAA", now),
            Err(PairError::NoCode)
        );
        let code = state.issue_code("telegram", now);
        assert_eq!(code.len(), 9);
        assert!(code
            .chars()
            .all(|c| c == '-' || ALPHABET.contains(&(c as u8))));
        assert_eq!(
            state.redeem("telegram", "2", "WRONG-CODE", now),
            Err(PairError::Wrong)
        );
        // Typed in lower case, without the dash: still the code.
        let typed = code.replace('-', " ").to_lowercase();
        assert_eq!(state.redeem("telegram", "1", &typed, now), Ok(()));
        assert_eq!(state.owners.get("telegram").map(String::as_str), Some("1"));
        // Single use.
        assert_eq!(
            state.redeem("telegram", "2", &code, now),
            Err(PairError::NoCode)
        );
        // Expiry.
        let code = state.issue_code("discord", now);
        assert_eq!(
            state.redeem("discord", "1", &code, now + CODE_TTL + Duration::seconds(1)),
            Err(PairError::NoCode)
        );
        // Lockout, which also discards the code.
        let code = state.issue_code("slack", now);
        for _ in 1..MAX_FAILURES {
            assert_eq!(
                state.redeem("slack", "9", "BAD", now),
                Err(PairError::Wrong)
            );
        }
        assert_eq!(
            state.redeem("slack", "9", "BAD", now),
            Err(PairError::Locked)
        );
        assert_eq!(
            state.redeem("slack", "1", &code, now),
            Err(PairError::Locked)
        );
        assert!(!state.owners.contains_key("slack"));
    }

    #[test]
    fn the_state_file_is_owner_only_and_never_holds_the_code() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        let code = State::update(&file, |state| state.issue_code("telegram", Utc::now())).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&code.replace('-', "")), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
    }
}
