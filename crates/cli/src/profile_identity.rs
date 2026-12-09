//! `starlings profile rename|purge-identity|migrate-identity`. A profile's
//! identity is what proves who it is or signs in for it: stored provider
//! keys (`credentials.json` and the credential store), the receipt signing
//! key, MCP sign-in tokens and gateway pairings. Configuration and
//! conversations are not part of it.

use std::path::{Path, PathBuf};

use kernel::config::{
    active_profile, active_profile_file, profile_config_dir, profile_data_dir,
    validate_profile_name, DEFAULT_PROFILE,
};

use crate::credentials::CREDENTIAL_SERVICE;

/// An identity file or directory and what it holds.
type Item = (PathBuf, &'static str);

/// Where one profile keeps things.
#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Place {
    /// The directories of profile `name`; a `data_dir` set in its
    /// configuration file wins over the default one.
    pub fn of(name: &str) -> Self {
        let config_dir = profile_config_dir(name);
        let data_dir = std::fs::read_to_string(config_dir.join("config.toml"))
            .ok()
            .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
            .and_then(|document| document.get("data_dir")?.as_str().map(PathBuf::from))
            .unwrap_or_else(|| profile_data_dir(name));
        Self {
            name: name.to_string(),
            config_dir,
            data_dir,
        }
    }

    /// The identity files and directories, as `(path, what)`.
    pub fn identity(&self) -> Vec<Item> {
        vec![
            (
                self.config_dir.join("credentials.json"),
                "stored provider keys",
            ),
            (
                self.data_dir
                    .join(kernel::receipt::RECEIPT_SIGNING_KEY_FILE),
                "receipt signing key",
            ),
            (self.data_dir.join("mcp"), "MCP sign-in tokens"),
            (
                self.data_dir.join("gateway").join("state.json"),
                "gateway pairings",
            ),
        ]
    }
}

/// The credential-store account of `name` in `profile`.
fn account(profile: &str, name: &str) -> String {
    if profile == DEFAULT_PROFILE {
        name.to_string()
    } else {
        format!("{profile}/{name}")
    }
}

/// The names keys may be stored under: every known provider.
fn key_names() -> Vec<String> {
    crate::providers::KNOWN_PROVIDERS
        .iter()
        .map(|known| known.id.to_string())
        .collect()
}

fn keychain_take(profile: &str, name: &str) -> Option<String> {
    let entry = keyring::Entry::new(CREDENTIAL_SERVICE, &account(profile, name)).ok()?;
    let secret = entry.get_password().ok()?;
    let _ = entry.delete_credential();
    Some(secret)
}

fn remove(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// Remove `place`'s identity; with `keychain`, its credential-store
/// entries too. Returns one line per thing removed.
pub fn purge(place: &Place, keychain: bool) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for (path, what) in place.identity() {
        if path.exists() {
            remove(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            lines.push(format!("removed {what} ({})", path.display()));
        }
    }
    if keychain {
        for name in key_names() {
            if keychain_take(&place.name, &name).is_some() {
                lines.push(format!(
                    "removed the stored {name} key from {}",
                    crate::credentials::store_name()
                ));
            }
        }
    }
    Ok(lines)
}

/// Move `from`'s identity to `to`. Nothing moves when `to` already has any
/// of it (purge it first).
pub fn migrate(from: &Place, to: &Place, keychain: bool) -> Result<Vec<String>, String> {
    let pairs: Vec<(Item, Item)> = from
        .identity()
        .into_iter()
        .zip(to.identity())
        .filter(|((source, _), _)| source.exists())
        .collect();
    if let Some((_, (taken, what))) = pairs.iter().find(|(_, (target, _))| target.exists()) {
        return Err(format!(
            "'{}' already has {what} ({}); `starlings profile purge-identity {} --yes` first",
            to.name,
            taken.display(),
            to.name
        ));
    }
    let mut lines = Vec::new();
    for ((source, what), (target, _)) in pairs {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        if std::fs::rename(&source, &target).is_err() {
            // Another file system: copy, then remove.
            copy(&source, &target).map_err(|error| format!("{}: {error}", source.display()))?;
            remove(&source).map_err(|error| format!("{}: {error}", source.display()))?;
        }
        lines.push(format!("moved {what} to {}", target.display()));
    }
    if keychain {
        for name in key_names() {
            if let Some(secret) = keychain_take(&from.name, &name) {
                keyring::Entry::new(CREDENTIAL_SERVICE, &account(&to.name, &name))
                    .and_then(|entry| entry.set_password(&secret))
                    .map_err(|error| {
                        format!(
                            "the {name} key could not be stored for '{}': {error}",
                            to.name
                        )
                    })?;
                lines.push(format!("moved the stored {name} key"));
            }
        }
    }
    Ok(lines)
}

fn copy(source: &Path, target: &Path) -> std::io::Result<()> {
    if source.is_dir() {
        std::fs::create_dir_all(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(source, target).map(|_| ())
    }
}

/// Rename profile `old` to `new`: its directories, its credential-store
/// entries and, when it is the one in use, the record of that.
pub fn rename(old: &Place, new: &Place, keychain: bool) -> Result<Vec<String>, String> {
    if new.config_dir.exists() {
        return Err(format!("a profile named '{}' already exists", new.name));
    }
    let mut lines = Vec::new();
    for (from, to) in [
        (&old.config_dir, &new.config_dir),
        (&old.data_dir, &new.data_dir),
    ] {
        if !from.exists() || from == to {
            continue;
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::rename(from, to)
            .map_err(|error| format!("{} -> {}: {error}", from.display(), to.display()))?;
        lines.push(format!("moved {} to {}", from.display(), to.display()));
    }
    if keychain {
        for name in key_names() {
            if let Some(secret) = keychain_take(&old.name, &name) {
                let _ = keyring::Entry::new(CREDENTIAL_SERVICE, &account(&new.name, &name))
                    .and_then(|entry| entry.set_password(&secret));
                lines.push(format!("moved the stored {name} key"));
            }
        }
    }
    Ok(lines)
}

fn uses_keychain() -> bool {
    std::env::var(crate::credentials::STORE_ENV).map_or(true, |value| value != "file")
}

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings profile: {message}");
    1
}

fn print(result: Result<Vec<String>, String>, done: String) -> i32 {
    match result {
        Ok(lines) => {
            lines.iter().for_each(|line| println!("  {line}"));
            println!("{done}");
            0
        }
        Err(error) => fail(error),
    }
}

/// Run `starlings profile rename|purge-identity|migrate-identity ARGS`;
/// `None` for the other profile commands.
pub fn run(args: &[String]) -> Option<i32> {
    let yes = args.iter().any(|argument| argument == "--yes");
    let names: Vec<&str> = args[1..]
        .iter()
        .map(String::as_str)
        .filter(|argument| !argument.starts_with("--"))
        .collect();
    let checked = |name: &str| -> Result<Place, String> {
        validate_profile_name(name)?;
        let place = Place::of(name);
        if name != DEFAULT_PROFILE && !place.config_dir.is_dir() {
            return Err(format!("there is no profile '{name}'"));
        }
        Ok(place)
    };
    Some(match (args.first().map(String::as_str)?, names.as_slice()) {
        ("rename", [old, new]) => {
            if *old == DEFAULT_PROFILE || *new == DEFAULT_PROFILE {
                return Some(fail("the default profile cannot be renamed"));
            }
            if let Err(error) = validate_profile_name(new) {
                return Some(fail(error));
            }
            let old_place = match checked(old) {
                Ok(place) => place,
                Err(error) => return Some(fail(error)),
            };
            let new_place = Place {
                name: new.to_string(),
                config_dir: profile_config_dir(new),
                data_dir: if old_place.data_dir == profile_data_dir(old) {
                    profile_data_dir(new)
                } else {
                    old_place.data_dir.clone()
                },
            };
            let result = rename(&old_place, &new_place, uses_keychain());
            if result.is_ok() && active_profile() == *old {
                let _ = std::fs::write(active_profile_file(), format!("{new}\n"));
            }
            print(result, format!("Renamed profile '{old}' to '{new}'."))
        }
        ("purge-identity", [name]) => match checked(name) {
            Ok(place) if yes => print(
                purge(&place, uses_keychain()),
                format!("'{name}' has no stored keys, signing key, sign-ins or pairings now; a new signing key is made at its next start."),
            ),
            Ok(place) => fail(format!(
                "this removes {}; add --yes to confirm",
                place
                    .identity()
                    .iter()
                    .map(|(_, what)| *what)
                    .chain(["the keys in the credential store"])
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Err(error) => fail(error),
        },
        ("migrate-identity", [from, to]) => match (checked(from), checked(to)) {
            (Ok(from_place), Ok(to_place)) if yes => print(
                migrate(&from_place, &to_place, uses_keychain()),
                format!("'{to}' now has the identity '{from}' had."),
            ),
            (Ok(_), Ok(_)) => fail(format!(
                "this moves the stored keys, signing key, MCP sign-ins and gateway pairings of '{from}' to '{to}'; add --yes to confirm"
            )),
            (Err(error), _) | (_, Err(error)) => fail(error),
        },
        ("rename" | "purge-identity" | "migrate-identity", _) => fail(
            "use: profile rename OLD NEW | purge-identity NAME --yes | migrate-identity FROM TO --yes",
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(root: &Path, name: &str) -> Place {
        Place {
            name: name.into(),
            config_dir: root.join("config").join(name),
            data_dir: root.join("data").join(name),
        }
    }

    fn give_identity(place: &Place) {
        std::fs::create_dir_all(place.data_dir.join("mcp")).unwrap();
        std::fs::create_dir_all(place.data_dir.join("gateway")).unwrap();
        std::fs::create_dir_all(&place.config_dir).unwrap();
        std::fs::write(
            place.config_dir.join("credentials.json"),
            "{\"anthropic\":\"sk\"}",
        )
        .unwrap();
        std::fs::write(
            place
                .data_dir
                .join(kernel::receipt::RECEIPT_SIGNING_KEY_FILE),
            "key",
        )
        .unwrap();
        std::fs::write(place.data_dir.join("mcp/tokens.json"), "{}").unwrap();
        std::fs::write(place.data_dir.join("gateway/state.json"), "{}").unwrap();
        std::fs::write(place.data_dir.join("starlings.db"), "conversations").unwrap();
        std::fs::write(place.config_dir.join("config.toml"), "").unwrap();
    }

    #[test]
    fn purge_removes_the_identity_and_keeps_conversations() {
        let root = tempfile::tempdir().unwrap();
        let work = place(root.path(), "work");
        give_identity(&work);
        let lines = purge(&work, false).unwrap();
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(work.identity().iter().all(|(path, _)| !path.exists()));
        assert!(work.data_dir.join("starlings.db").exists());
        assert!(work.config_dir.join("config.toml").exists());
        assert!(purge(&work, false).unwrap().is_empty());
    }

    #[test]
    fn migrate_moves_the_identity_only_into_a_profile_without_one() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = (place(root.path(), "old"), place(root.path(), "new"));
        give_identity(&old);
        give_identity(&new);
        assert!(migrate(&old, &new, false)
            .unwrap_err()
            .contains("purge-identity"));
        purge(&new, false).unwrap();
        assert_eq!(migrate(&old, &new, false).unwrap().len(), 4);
        assert!(new.data_dir.join("mcp/tokens.json").exists());
        assert!(old.identity().iter().all(|(path, _)| !path.exists()));
        assert!(
            old.data_dir.join("starlings.db").exists(),
            "conversations stay"
        );
    }

    #[test]
    fn rename_moves_both_directories() {
        let root = tempfile::tempdir().unwrap();
        let (old, new) = (place(root.path(), "old"), place(root.path(), "new"));
        give_identity(&old);
        rename(&old, &new, false).unwrap();
        assert!(!old.config_dir.exists() && !old.data_dir.exists());
        assert!(new.data_dir.join("starlings.db").exists());
        give_identity(&old);
        assert!(rename(&old, &new, false)
            .unwrap_err()
            .contains("already exists"));
    }
}
