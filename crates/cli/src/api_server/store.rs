//! What the API server keeps between requests, as files under
//! `<data_dir>/api_server/`: stored responses (`/v1/responses`), and which
//! conversation an OpenAI-style request continues.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A response kept for `GET /v1/responses/{id}` and `previous_response_id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredResponse {
    /// The response object as it was returned.
    pub response: Value,
    /// The conversation it belongs to.
    pub thread: String,
    /// Messages in the conversation when the response was complete.
    pub messages: usize,
}

/// The index file.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    /// Conversation key (derived from a request's opening) to thread.
    #[serde(default)]
    sessions: HashMap<String, String>,
    /// Thread to its newest stored response.
    #[serde(default)]
    latest: HashMap<String, String>,
    /// Stored response ids, oldest first.
    #[serde(default)]
    order: Vec<String>,
}

/// The store.
pub struct Store {
    dir: PathBuf,
    index: Mutex<Index>,
    max_responses: usize,
}

fn valid_id(id: &str) -> bool {
    id.len() <= 80
        && id
            .strip_prefix("resp_")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Write `bytes` to `path` atomically, owner-only from the first byte;
/// an error when the file cannot be owner-only.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    kernel::config::write_owner_only_atomic(path, bytes)
}

/// Create `dir` (and its parents) readable by the owner only; an existing
/// directory is narrowed to the owner.
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

impl Store {
    /// Open (and create) the store under `data_dir`. `max_responses` of 0
    /// keeps every response.
    pub fn open(data_dir: &Path, max_responses: usize) -> Result<Self, String> {
        let dir = data_dir.join("api_server");
        private_dir(&dir)
            .and_then(|()| private_dir(&dir.join("responses")))
            .map_err(|error| format!("{}: {error}", dir.display()))?;
        let index = std::fs::read(dir.join("index.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Ok(Self {
            dir,
            index: Mutex::new(index),
            max_responses,
        })
    }

    /// The directory, for the generated key file.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn save(&self, index: &Index) {
        if let Ok(bytes) = serde_json::to_vec(index) {
            if let Err(error) = write_private(&self.dir.join("index.json"), &bytes) {
                tracing::warn!(%error, "the API server index was not saved");
            }
        }
    }

    fn response_path(&self, id: &str) -> PathBuf {
        self.dir.join("responses").join(format!("{id}.json"))
    }

    /// The thread a conversation key continues.
    pub fn session(&self, key: &str) -> Option<String> {
        self.index.lock().expect("index").sessions.get(key).cloned()
    }

    /// Remember which thread a conversation key continues.
    pub fn set_session(&self, key: &str, thread: &str) {
        let mut index = self.index.lock().expect("index");
        index.sessions.insert(key.to_string(), thread.to_string());
        self.save(&index);
    }

    /// The newest stored response of a thread.
    pub fn latest(&self, thread: &str) -> Option<String> {
        self.index
            .lock()
            .expect("index")
            .latest
            .get(thread)
            .cloned()
    }

    /// A turn ran on the thread without a stored response: no stored
    /// response is its newest state any more.
    pub fn clear_latest(&self, thread: &str) {
        let mut index = self.index.lock().expect("index");
        if index.latest.remove(thread).is_some() {
            self.save(&index);
        }
    }

    /// Keep a response.
    pub fn put(&self, id: &str, stored: &StoredResponse) -> Result<(), String> {
        if !valid_id(id) {
            return Err("not a response id".into());
        }
        let bytes = serde_json::to_vec(stored).map_err(|error| error.to_string())?;
        write_private(&self.response_path(id), &bytes).map_err(|error| error.to_string())?;
        let mut index = self.index.lock().expect("index");
        index.latest.insert(stored.thread.clone(), id.to_string());
        index.order.push(id.to_string());
        while self.max_responses > 0 && index.order.len() > self.max_responses {
            let oldest = index.order.remove(0);
            let _ = std::fs::remove_file(self.response_path(&oldest));
            index.latest.retain(|_, latest| *latest != oldest);
        }
        self.save(&index);
        Ok(())
    }

    /// A stored response.
    pub fn get(&self, id: &str) -> Option<StoredResponse> {
        if !valid_id(id) {
            return None;
        }
        serde_json::from_slice(&std::fs::read(self.response_path(id)).ok()?).ok()
    }

    /// Forget a response. Returns whether it existed.
    pub fn delete(&self, id: &str) -> bool {
        if !valid_id(id) || std::fs::remove_file(self.response_path(id)).is_err() {
            return false;
        }
        let mut index = self.index.lock().expect("index");
        index.order.retain(|kept| kept != id);
        index.latest.retain(|_, latest| latest != id);
        self.save(&index);
        true
    }

    /// Forget everything about a thread.
    pub fn forget_thread(&self, thread: &str) {
        let mut index = self.index.lock().expect("index");
        index.sessions.retain(|_, kept| kept != thread);
        index.latest.remove(thread);
        self.save(&index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stored(thread: &str) -> StoredResponse {
        StoredResponse {
            response: json!({"id": "x"}),
            thread: thread.into(),
            messages: 3,
        }
    }

    #[test]
    fn responses_survive_a_reopen_and_ids_cannot_climb() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), 0).unwrap();
        store.put("resp_abc123", &stored("t1")).unwrap();
        store.set_session("key", "t1");
        assert!(store.put("resp_../x", &stored("t1")).is_err());
        assert!(store.get("../index").is_none());
        let store = Store::open(dir.path(), 0).unwrap();
        assert_eq!(store.get("resp_abc123").unwrap().messages, 3);
        assert_eq!(store.latest("t1").as_deref(), Some("resp_abc123"));
        assert_eq!(store.session("key").as_deref(), Some("t1"));
        assert!(store.delete("resp_abc123"));
        assert!(!store.delete("resp_abc123"));
        assert!(store.latest("t1").is_none());
    }

    #[test]
    fn the_oldest_response_goes_when_a_limit_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), 2).unwrap();
        for id in ["resp_a", "resp_b", "resp_c"] {
            store.put(id, &stored(id)).unwrap();
        }
        assert!(store.get("resp_a").is_none());
        assert!(store.get("resp_c").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn the_store_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), 0).unwrap();
        store.put("resp_abc123", &stored("t1")).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(store.dir()), 0o700);
        assert_eq!(mode(&store.dir().join("responses")), 0o700);
        assert_eq!(mode(&store.response_path("resp_abc123")), 0o600);
        assert_eq!(mode(&store.dir().join("index.json")), 0o600);
    }
}
