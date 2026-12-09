//! `starlings doctor --fix` and `--ack`: the repairs doctor can make by
//! itself, the checks that go with them, and warnings the user has seen.

use std::path::{Path, PathBuf};

use kernel::config::Config;

use crate::doctor::{Check, Status};

fn check(
    name: &'static str,
    status: Status,
    detail: impl Into<String>,
    fix: Option<&str>,
) -> Check {
    Check {
        name,
        status,
        detail: detail.into(),
        fix: fix.map(str::to_string),
    }
}

#[cfg(unix)]
fn open_to_others(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o077 != 0)
}

#[cfg(not(unix))]
fn open_to_others(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
fn make_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn make_private(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

fn private_files(config_path: &Path) -> Vec<PathBuf> {
    vec![
        config_path.to_path_buf(),
        config_path.with_file_name("credentials.json"),
    ]
}

/// Checks beyond `doctor::run`: file modes, unknown or outdated settings,
/// and what the Windows Subsystem for Linux changes.
pub fn checks(config_path: &Path) -> Vec<Check> {
    let mut checks = Vec::new();
    let open: Vec<String> = private_files(config_path)
        .iter()
        .filter(|path| open_to_others(path))
        .map(|path| path.display().to_string())
        .collect();
    if !open.is_empty() {
        checks.push(check(
            "file modes",
            Status::Warn,
            format!("readable by other users: {}", open.join(", ")),
            Some("run `starlings doctor --fix` (or chmod 600 the files)"),
        ));
    }
    if config_path.exists() {
        let mut problems = crate::config_cmd::check(config_path);
        if let Ok(text) = std::fs::read_to_string(config_path) {
            if let Ok(mut document) = text.parse::<toml_edit::DocumentMut>() {
                problems.extend(
                    crate::config_cmd::migrate(&mut document)
                        .into_iter()
                        .map(|change| format!("older spelling: {change}")),
                );
            }
        }
        problems.extend(crate::config_cmd::legacy_environment());
        checks.push(if problems.is_empty() {
            check("settings", Status::Ok, "every key is a known setting", None)
        } else {
            check(
                "settings",
                Status::Warn,
                problems.join("; "),
                Some("`starlings doctor --fix` rewrites older spellings; `starlings config check` lists the rest"),
            )
        });
    }
    if crate::subcommands::is_wsl() {
        checks.push(check(
            "wsl",
            Status::Info,
            "Windows Subsystem for Linux: Windows paths given to --in and --image are read from /mnt; the clipboard image comes from Windows",
            None,
        ));
    }
    checks
}

/// Make the repairs that need no decision: create the data directory, close
/// file modes, rewrite settings with a newer spelling. Returns what was done.
pub fn apply(config_path: &Path) -> Vec<String> {
    let mut done = Vec::new();
    for path in private_files(config_path) {
        if open_to_others(&path) {
            match make_private(&path) {
                Ok(()) => done.push(format!("{} is now readable by you only", path.display())),
                Err(error) => done.push(format!("{}: {error}", path.display())),
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(config_path) {
        if let Ok(mut document) = text.parse::<toml_edit::DocumentMut>() {
            let changes = crate::config_cmd::migrate(&mut document);
            let text = document.to_string();
            if !changes.is_empty() && Config::from_toml(&text).is_ok() {
                match kernel::config::write_owner_only_atomic(config_path, text.as_bytes()) {
                    Ok(()) => done.extend(
                        changes
                            .into_iter()
                            .map(|change| format!("rewrote {change}")),
                    ),
                    Err(error) => done.push(format!("{}: {error}", config_path.display())),
                }
            }
        }
    }
    if let Ok(config) = Config::try_load_from(config_path) {
        if !config.data_dir.is_dir() {
            match std::fs::create_dir_all(&config.data_dir) {
                Ok(()) => done.push(format!("created {}", config.data_dir.display())),
                Err(error) => done.push(format!("{}: {error}", config.data_dir.display())),
            }
        }
    }
    done
}

fn acknowledged_file(config: &Config) -> PathBuf {
    config.data_dir.join("doctor-acknowledged.json")
}

/// Remember that the warning `name` has been seen (`--ack NAME`).
pub fn acknowledge(config: &Config, name: &str) -> Result<(), String> {
    let path = acknowledged_file(config);
    let mut names: Vec<String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if !names.iter().any(|known| known == name) {
        names.push(name.to_string());
    }
    std::fs::create_dir_all(&config.data_dir).map_err(|error| error.to_string())?;
    std::fs::write(&path, serde_json::to_string(&names).unwrap_or_default())
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Show acknowledged warnings as information. Failures are never hidden.
pub fn apply_acknowledged(config: &Config, checks: &mut [Check]) {
    let names: Vec<String> = std::fs::read_to_string(acknowledged_file(config))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    for check in checks.iter_mut() {
        if check.status == Status::Warn && names.iter().any(|name| name == check.name) {
            check.status = Status::Info;
            check.detail.push_str(" (acknowledged)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn fix_closes_file_modes_rewrites_old_settings_and_creates_the_data_directory() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let data = directory.path().join("data");
        std::fs::write(
            &path,
            format!(
                "llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = {:?}\nweb_search_url = \"http://localhost:8888/search\"\n[api_keys]\n",
                data.to_string_lossy()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let before = checks(&path);
        assert!(before
            .iter()
            .any(|check| check.name == "file modes" && check.status == Status::Warn));
        assert!(before
            .iter()
            .any(|check| check.name == "settings" && check.detail.contains("web_search_url")));

        let done = apply(&path);
        assert_eq!(done.len(), 3, "{done:?}");
        assert!(data.is_dir());
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(Config::try_load_from(&path).unwrap().web_search.is_some());
        let after = checks(&path);
        assert!(
            !after.iter().any(|check| check.status == Status::Warn),
            "{after:?}"
        );
        assert!(apply(&path).is_empty(), "a second run has nothing to do");
    }

    #[test]
    fn an_acknowledged_warning_is_information_and_a_failure_stays() {
        let directory = tempfile::tempdir().unwrap();
        let config = Config {
            data_dir: directory.path().join("data"),
            ..Config::default()
        };
        acknowledge(&config, "git").unwrap();
        acknowledge(&config, "provider").unwrap();
        let mut checks = vec![
            check("git", Status::Warn, "git was not found", None),
            check("provider", Status::Fail, "no provider", None),
        ];
        apply_acknowledged(&config, &mut checks);
        assert_eq!(checks[0].status, Status::Info);
        assert_eq!(checks[1].status, Status::Fail);
    }
}
