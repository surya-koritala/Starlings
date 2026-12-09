//! The emergency stop: one switch that stops every agent of an
//! installation from starting a tool call or a turn, on every surface and
//! in every process that shares the data directory, until it is released.
//!
//! Linux analogue: SysRq's emergency remount/kill, as a persisted switch.
//! The switch is a file in the data directory (`emergency-stop.json`), so
//! it survives restarts and is seen at once by the CLI, the server, the
//! gateway and the desktop. A tool call or turn already past the check
//! finishes its current step; nothing new starts.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

/// The file that holds the switch, in the data directory.
pub const FILE_NAME: &str = "emergency-stop.json";

/// An engaged emergency stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    /// Why, as given by whoever engaged it.
    pub reason: String,
    /// Who engaged it (`cli`, `gateway:telegram:123`, `dashboard`, ...).
    pub by: String,
    /// RFC 3339 time it was engaged.
    pub at: String,
}

impl Stop {
    /// The message a refused call or turn carries.
    pub fn message(&self) -> String {
        let reason = if self.reason.is_empty() {
            String::new()
        } else {
            format!(": {}", self.reason)
        };
        format!(
            "emergency stop engaged by {} at {}{reason}; nothing runs until it is released (`starlings unpause`)",
            self.by, self.at
        )
    }
}

static PATH: RwLock<Option<PathBuf>> = RwLock::new(None);

/// The switch file for `data_dir`.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// Watch the switch of `data_dir` in this process (set when a kernel starts
/// from its configuration).
pub fn configure(data_dir: &Path) {
    *PATH.write().unwrap_or_else(|error| error.into_inner()) = Some(path(data_dir));
}

/// The stop in force in `data_dir`, if any. An unreadable switch file
/// counts as engaged: the stop fails closed.
pub fn status_at(data_dir: &Path) -> Option<Stop> {
    read(&path(data_dir))
}

fn read(path: &Path) -> Option<Stop> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            return Some(Stop {
                reason: format!("the switch file cannot be read: {error}"),
                by: "unknown".into(),
                at: String::new(),
            })
        }
    };
    Some(serde_json::from_slice(&bytes).unwrap_or_else(|_| Stop {
        reason: "the switch file is not valid".into(),
        by: "unknown".into(),
        at: String::new(),
    }))
}

/// The stop in force for this process's kernel, if any.
pub fn engaged() -> Option<Stop> {
    let path = PATH
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()?;
    read(&path)
}

/// Engage the stop for `data_dir`.
pub fn engage(data_dir: &Path, reason: &str, by: &str) -> Result<Stop, String> {
    let stop = Stop {
        reason: reason.chars().take(500).collect(),
        by: by.to_string(),
        at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    };
    std::fs::create_dir_all(data_dir).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec_pretty(&stop).map_err(|error| error.to_string())?;
    crate::config::write_owner_only_atomic(&path(data_dir), &bytes)
        .map_err(|error| error.to_string())?;
    Ok(stop)
}

/// Release the stop for `data_dir`; returns the stop that was in force.
pub fn release(data_dir: &Path) -> Result<Option<Stop>, String> {
    let was = status_at(data_dir);
    match std::fs::remove_file(path(data_dir)) {
        Ok(()) => Ok(was),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_persists_in_the_data_directory_until_released() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(status_at(directory.path()), None);
        let stop = engage(directory.path(), "runaway job", "cli").unwrap();
        assert_eq!(status_at(directory.path()), Some(stop.clone()));
        assert!(stop.message().contains("runaway job"));
        assert_eq!(release(directory.path()).unwrap(), Some(stop));
        assert_eq!(status_at(directory.path()), None);
        assert_eq!(release(directory.path()).unwrap(), None);
        // A damaged switch still stops everything.
        std::fs::write(path(directory.path()), "not json").unwrap();
        assert!(status_at(directory.path()).is_some());
    }
}
