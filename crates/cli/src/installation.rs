//! `starlings update` and `starlings uninstall`: run the installer built into
//! this binary against the installation the binary belongs to.
//!
//! The installer (`scripts/install.sh`, `scripts/install.ps1`) is the one
//! implementation of download, checksum, signature and provenance checks,
//! placement and removal. Running the copy compiled into an already verified
//! binary means an update never executes downloaded code before the new
//! release has passed those checks.

use std::path::{Path, PathBuf};
use std::process::Command;

use starlings_i18n::t;

/// The POSIX installer for Linux and macOS.
pub const INSTALL_SH: &str = include_str!("../../../scripts/install.sh");
/// The PowerShell installer for Windows.
pub const INSTALL_PS1: &str = include_str!("../../../scripts/install.ps1");

const UPDATE_USAGE: &str = "\
Usage:
  starlings update [--check] [--channel stable|preview] [--version TAG] [--dry-run]
                   [--backup|--no-backup] [--allow-downgrade]

Install the newest release of this installation's channel, verified like a
first install: SHA-256, then the Sigstore signature (cosign) and GitHub build
provenance (gh) when those tools are present.

OPTIONS:
  --check            Only report whether an update is available
  --channel <NAME>   Switch channel: stable (releases) or preview (releases and
                     preview builds); the choice is kept for later updates
  --version <TAG>    Install exactly this release, also an older one
  --dry-run          Print what would be downloaded and written
  --backup           Copy the configuration and the database first (the default;
                     [updates] backup), into <data directory>/backups
  --no-backup        Do not
  --allow-downgrade  Install an older release when [updates] allow_downgrade is off";

const UNINSTALL_USAGE: &str = "\
Usage:
  starlings uninstall [--purge [--yes]] [--dry-run]

Remove the binaries, license files and PATH entry the installer added.
Configuration and data stay unless --purge is given.

OPTIONS:
  --purge     Also delete the default configuration and data directories
              (asks first)
  --yes       Do not ask before --purge deletes
  --dry-run   Print what would be removed";

/// An installation made by the installer: `<prefix>/bin/starlings` listed in
/// `<prefix>/share/starlings/install-manifest`.
#[derive(Debug, PartialEq, Eq)]
pub struct Installation {
    pub prefix: PathBuf,
}

impl Installation {
    /// The installation `exe` belongs to. Only a binary the manifest lists
    /// counts: a copy built with cargo or found in a container is refused
    /// with how to update it instead.
    pub fn of(exe: &Path) -> Result<Self, String> {
        let exe = exe.canonicalize().map_err(|error| error.to_string())?;
        let prefix = exe
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .ok_or_else(|| not_installed(&exe))?;
        let manifest = prefix
            .join("share")
            .join("starlings")
            .join("install-manifest");
        let listed = std::fs::read_to_string(manifest)
            .map_err(|_| not_installed(&exe))?
            .lines()
            .filter_map(|line| line.strip_prefix("file="))
            .any(|file| Path::new(file).canonicalize().ok().as_deref() == Some(&*exe));
        if listed {
            Ok(Self {
                prefix: without_verbatim_prefix(prefix),
            })
        } else {
            Err(not_installed(&exe))
        }
    }
}

/// `\\?\C:\...` -> `C:\...`: canonical Windows paths are verbatim, which
/// PowerShell's path handling does not accept everywhere.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

fn not_installed(exe: &Path) -> String {
    format!(
        "{}\n{}\n  cargo:  cargo install --locked --force --git https://github.com/surya-koritala/Starlings starlings-cli\n          ({})\n  Docker: docker pull ghcr.io/surya-koritala/starlings:<version>\n  Nix:    nix profile upgrade --all\n{}",
        t!(
            "{path} was not installed by the Starlings installer, so it cannot update or remove itself.",
            path = exe.display()
        ),
        t!("Use the way it was installed:"),
        t!("remove with: {command}", command = "cargo uninstall starlings-cli"),
        t!("Or install it with the installer: {path}", path = "docs/INSTALL.md")
    )
}

/// The installer arguments for `starlings update|uninstall ...` (POSIX spelling).
/// `Ok(None)` means help was asked for.
pub fn installer_args(argv: &[String]) -> Result<Option<Vec<String>>, String> {
    let command = argv.get(1).map(String::as_str).unwrap_or_default();
    let (mut args, switches, values): (_, &[&str], &[&str]) = match command {
        "update" => (
            vec!["--update".to_string()],
            &["--check", "--dry-run"],
            &["--channel", "--version"],
        ),
        "uninstall" => (
            vec!["--uninstall".to_string()],
            &["--purge", "--yes", "--dry-run"],
            &[],
        ),
        other => return Err(t!("unknown command '{command}'", command = other)),
    };
    let mut rest = argv[2..].iter();
    while let Some(argument) = rest.next() {
        let argument = argument.as_str();
        if matches!(argument, "-h" | "--help") {
            return Ok(None);
        }
        if switches.contains(&argument) {
            args.push(argument.to_string());
        } else if values.contains(&argument) {
            let value = rest
                .next()
                .filter(|value| !value.starts_with('-'))
                .ok_or_else(|| t!("{flag} needs a value", flag = argument))?;
            args.extend([argument.to_string(), value.clone()]);
        } else {
            return Err(t!(
                "unrecognized argument '{argument}'",
                argument = argument
            ));
        }
    }
    Ok(Some(args))
}

/// `--dry-run` -> `-DryRun`: the PowerShell installer's parameter names.
pub fn powershell_args(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|argument| match argument.strip_prefix("--") {
            Some(flag) => {
                let words = flag.split('-').map(|word| {
                    let mut chars = word.chars();
                    chars.next().map_or_else(String::new, |first| {
                        first.to_uppercase().chain(chars).collect()
                    })
                });
                format!("-{}", words.collect::<String>())
            }
            None => argument.clone(),
        })
        .collect()
}

/// `major.minor.patch` and whether a pre-release suffix follows, for
/// ordering release tags (`v0.4.0-preview.2`, `0.4.0-rc.1`).
pub fn version_key(version: &str) -> Option<([u64; 3], bool)> {
    let version = version.trim().trim_start_matches('v');
    let (numbers, rest) = match version.find(['-', '+']) {
        Some(index) => (&version[..index], &version[index..]),
        None => (version, ""),
    };
    let mut parts = numbers.split('.').map(str::parse::<u64>);
    let key = [
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    ];
    parts
        .next()
        .is_none()
        .then_some((key, !rest.starts_with('-')))
}

/// Whether release `candidate` is newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (version_key(candidate), version_key(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

/// The options of `starlings update` this program handles itself, taken out
/// of `argv`: (`--backup` / `--no-backup`, `--allow-downgrade`).
fn take_update_options(argv: &mut Vec<String>) -> (Option<bool>, bool) {
    let mut backup = None;
    let mut allow_downgrade = false;
    argv.retain(|argument| match argument.as_str() {
        "--backup" => {
            backup = Some(true);
            false
        }
        "--no-backup" => {
            backup = Some(false);
            false
        }
        "--allow-downgrade" => {
            allow_downgrade = true;
            false
        }
        _ => true,
    });
    (backup, allow_downgrade)
}

/// Copy the configuration files and a consistent copy of the database to
/// `<data_dir>/backups/pre-update-<time>`; returns the directory.
pub fn backup_before_update(config: &kernel::config::Config) -> Result<PathBuf, String> {
    let name = format!("pre-update-{}", chrono::Utc::now().format("%Y%m%d-%H%M%S"));
    let root = config.data_dir.join("backups");
    std::fs::create_dir_all(&root).map_err(|error| format!("{}: {error}", root.display()))?;
    let database = kernel::storage::resolve_database_path(&config.data_dir);
    if database.exists() {
        let store = kernel::context::SqliteContextManager::new(&database)
            .map_err(|error| t!("could not open the database: {error}", error = error))?;
        store
            .create_backup(&root, &name)
            .map_err(|error| t!("the database was not backed up: {error}", error = error))?;
    }
    let settings = root.join(format!("{name}-configuration"));
    create_private_dir(&settings).map_err(|error| format!("{}: {error}", settings.display()))?;
    let directory = kernel::config::config_file_path();
    for entry in std::fs::read_dir(directory.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .flatten()
    {
        if entry.metadata().is_ok_and(|metadata| metadata.is_file()) {
            std::fs::copy(entry.path(), settings.join(entry.file_name()))
                .map_err(|error| format!("{}: {error}", entry.path().display()))?;
        }
    }
    Ok(root.join(name))
}

fn update_cache(config: &kernel::config::Config) -> PathBuf {
    config.data_dir.join("update-check.json")
}

/// The newest release tag of `listing` (the releases API's JSON) that a
/// build of `current` would be offered: releases, and pre-releases only
/// when `current` is one itself.
pub fn newest_release(listing: &serde_json::Value, current: &str) -> Option<String> {
    let preview = version_key(current).is_some_and(|(_, release)| !release);
    listing
        .as_array()?
        .iter()
        .filter(|release| release["draft"].as_bool() != Some(true))
        .filter_map(|release| release["tag_name"].as_str())
        .filter(|tag| version_key(tag).is_some_and(|(_, release)| release || preview))
        .max_by_key(|tag| version_key(tag))
        .map(str::to_string)
}

/// "A newer release is available" for the start of an interactive session,
/// from the last look. When that look is older than `[updates]
/// interval_hours`, another is made in the background for the next start;
/// nothing here waits for the network.
pub fn update_notice(config: &kernel::config::Config) -> Option<String> {
    if !config.updates.check {
        return None;
    }
    let cache = update_cache(config);
    let cached: serde_json::Value = std::fs::read_to_string(&cache)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let fresh = cached["checked_at"]
        .as_str()
        .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
        .is_some_and(|time| {
            chrono::Utc::now() - time.with_timezone(&chrono::Utc)
                < chrono::Duration::hours(i64::from(config.updates.interval_hours.max(1)))
        });
    if !fresh {
        std::thread::spawn(move || {
            let api = std::env::var("STARLINGS_INSTALL_API_URL")
                .unwrap_or_else(|_| "https://api.github.com".into());
            let repository = std::env::var("STARLINGS_REPO")
                .unwrap_or_else(|_| "surya-koritala/Starlings".into());
            let listing = reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .user_agent("starlings")
                .build()
                .and_then(|client| {
                    client
                        .get(format!("{api}/repos/{repository}/releases"))
                        .send()
                })
                .and_then(reqwest::blocking::Response::error_for_status)
                .and_then(|response| response.json::<serde_json::Value>());
            // A failed look is recorded too, so it is not repeated at every start.
            let latest = listing
                .ok()
                .and_then(|listing| newest_release(&listing, env!("CARGO_PKG_VERSION")));
            let record = serde_json::json!({
                "checked_at": chrono::Utc::now().to_rfc3339(),
                "latest": latest,
            });
            let _ = std::fs::write(cache, record.to_string());
        });
    }
    let latest = cached["latest"].as_str()?;
    is_newer(latest, env!("CARGO_PKG_VERSION")).then(|| {
        t!(
            "Starlings {latest} is available (this is {current}): starlings update   ([updates] check = false stops this notice)",
            latest = latest,
            current = env!("CARGO_PKG_VERSION")
        )
    })
}

/// Run `starlings update` or `starlings uninstall`; returns the exit code.
pub fn run(argv: &[String]) -> i32 {
    let update = argv.get(1).map(String::as_str) == Some("update");
    let usage = if update {
        UPDATE_USAGE
    } else {
        UNINSTALL_USAGE
    };
    let mut argv = argv.to_vec();
    let (backup, allow_downgrade) = if update {
        take_update_options(&mut argv)
    } else {
        (None, false)
    };
    let argv = &argv;
    let args = match installer_args(argv) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{usage}");
            return 0;
        }
        Err(error) => {
            eprintln!("starlings: {error}\n\n{usage}");
            return 2;
        }
    };
    let installation = match std::env::current_exe()
        .map_err(|error| error.to_string())
        .and_then(|exe| Installation::of(&exe))
    {
        Ok(installation) => installation,
        Err(error) => {
            eprintln!("starlings: {error}");
            return 1;
        }
    };
    let changes = update
        && !args
            .iter()
            .any(|argument| matches!(argument.as_str(), "--check" | "--dry-run"));
    if changes {
        let config = kernel::config::Config::try_load().unwrap_or_default();
        let version = args
            .iter()
            .position(|argument| argument == "--version")
            .and_then(|index| args.get(index + 1));
        if let Some(version) =
            version.filter(|version| is_newer(env!("CARGO_PKG_VERSION"), version))
        {
            if !(allow_downgrade || config.updates.allow_downgrade) {
                eprintln!(
                    "starlings: {}",
                    t!(
                        "{version} is older than this version ({current}); add --allow-downgrade to install it",
                        version = version,
                        current = env!("CARGO_PKG_VERSION")
                    )
                );
                return 1;
            }
            eprintln!(
                "{}",
                t!(
                    "Downgrading from {current} to {version}.",
                    current = env!("CARGO_PKG_VERSION"),
                    version = version
                )
            );
        }
        if backup.unwrap_or(config.updates.backup) {
            match backup_before_update(&config) {
                Ok(path) => eprintln!(
                    "{}",
                    t!("Backup before the update: {path}", path = path.display())
                ),
                // An explicit --backup that cannot be made stops the update.
                Err(error) if backup == Some(true) => {
                    eprintln!("starlings: {error}");
                    return 1;
                }
                Err(error) => eprintln!(
                    "starlings: {}",
                    t!("no backup was made: {error}", error = error)
                ),
            }
        }
    }
    match run_installer(&installation.prefix, &args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!(
                "starlings: {}",
                t!("could not run the installer: {error}", error = error)
            );
            1
        }
    }
}

/// Create `path`, readable by its owner only where the platform has modes.
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(path)
    }
}

/// Write the built-in installer to a private directory and run it on `prefix`.
fn run_installer(prefix: &Path, args: &[String]) -> std::io::Result<i32> {
    let directory = std::env::temp_dir().join(format!(
        "starlings-installer-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    // Creating fails on an existing path, so nothing planted there is used.
    create_private_dir(&directory)?;
    let status = (|| {
        if cfg!(windows) {
            let script = directory.join("install.ps1");
            std::fs::write(&script, INSTALL_PS1)?;
            Command::new("powershell.exe")
                .args([
                    "-NoLogo",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&script)
                .args(powershell_args(args))
                .arg("-Prefix")
                .arg(prefix)
                .status()
        } else {
            let script = directory.join("install.sh");
            std::fs::write(&script, INSTALL_SH)?;
            Command::new("sh")
                .arg(&script)
                .args(args)
                .arg("--prefix")
                .arg(prefix)
                .status()
        }
    })();
    let _ = std::fs::remove_dir_all(&directory);
    Ok(status?.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        std::iter::once("starlings")
            .chain(words.iter().copied())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn commands_map_to_installer_flags_and_reject_the_rest() {
        assert_eq!(
            installer_args(&argv(&["update", "--check", "--channel", "preview"])),
            Ok(Some(
                argv(&["--update", "--check", "--channel", "preview"])[1..].to_vec()
            ))
        );
        assert_eq!(
            installer_args(&argv(&["uninstall", "--purge", "--yes"])),
            Ok(Some(
                argv(&["--uninstall", "--purge", "--yes"])[1..].to_vec()
            ))
        );
        assert_eq!(installer_args(&argv(&["update", "-h"])), Ok(None));
        for bad in [
            &["update", "--purge"][..],
            &["update", "--channel"],
            &["update", "--version", "--check"],
            &["uninstall", "--channel", "preview"],
            &["uninstall", "--prefix", "/"],
        ] {
            assert!(installer_args(&argv(bad)).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn releases_are_ordered_and_a_stable_build_is_not_offered_previews() {
        assert!(is_newer("v0.4.1", "0.4.0"));
        assert!(
            is_newer("v0.4.0", "0.4.0-rc.1"),
            "a release follows its pre-releases"
        );
        assert!(!is_newer("v0.4.0-preview.3", "0.4.0"));
        assert!(!is_newer("v0.4.0", "0.4.0"));
        assert!(!is_newer("nightly", "0.4.0"));
        let listing = serde_json::json!([
            {"tag_name": "v0.5.0-preview.1"},
            {"tag_name": "v0.4.2"},
            {"tag_name": "v0.4.10"},
            {"tag_name": "v9.0.0", "draft": true},
            {"tag_name": "desktop-latest"},
        ]);
        assert_eq!(
            newest_release(&listing, "0.4.0").as_deref(),
            Some("v0.4.10")
        );
        assert_eq!(
            newest_release(&listing, "0.4.0-preview.2").as_deref(),
            Some("v0.5.0-preview.1")
        );
    }

    #[test]
    fn the_update_notice_comes_from_the_last_look_and_can_be_switched_off() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = kernel::config::Config {
            data_dir: directory.path().to_path_buf(),
            ..Default::default()
        };
        let record = |latest: &str| {
            std::fs::write(
                update_cache(&config),
                serde_json::json!({"checked_at": chrono::Utc::now().to_rfc3339(), "latest": latest})
                    .to_string(),
            )
            .unwrap();
        };
        record("v999.0.0");
        assert!(update_notice(&config).unwrap().contains("v999.0.0"));
        record("v0.0.1");
        assert_eq!(update_notice(&config), None);
        record("v999.0.0");
        config.updates.check = false;
        assert_eq!(update_notice(&config), None);
    }

    #[test]
    fn update_options_handled_here_do_not_reach_the_installer() {
        let mut args = argv(&[
            "update",
            "--no-backup",
            "--version",
            "v0.3.0",
            "--allow-downgrade",
        ]);
        assert_eq!(take_update_options(&mut args), (Some(false), true));
        assert_eq!(
            installer_args(&args),
            Ok(Some(
                argv(&["--update", "--version", "v0.3.0"])[1..].to_vec()
            ))
        );
    }

    #[test]
    fn the_backup_before_an_update_holds_the_database_and_the_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let config = kernel::config::Config {
            data_dir: directory.path().join("data"),
            ..Default::default()
        };
        std::fs::create_dir_all(&config.data_dir).unwrap();
        let database = kernel::storage::resolve_database_path(&config.data_dir);
        drop(kernel::context::SqliteContextManager::new(&database).unwrap());
        let backup = backup_before_update(&config).unwrap();
        assert!(backup.is_dir(), "{}", backup.display());
        assert!(std::fs::read_dir(&backup).unwrap().next().is_some());
    }

    #[test]
    fn powershell_spelling_of_installer_flags() {
        assert_eq!(
            powershell_args(&argv(&["--update", "--dry-run", "--channel", "preview"])[1..]),
            ["-Update", "-DryRun", "-Channel", "preview"]
        );
    }

    #[test]
    fn only_a_binary_listed_in_the_manifest_is_an_installation() {
        let root = tempfile::tempdir().unwrap();
        let prefix = root.path().join("prefix");
        let bin = prefix.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("starlings");
        std::fs::write(&exe, "binary").unwrap();
        let error = Installation::of(&exe).unwrap_err();
        assert!(error.contains("cargo install --locked --force"), "{error}");

        let manifest = prefix.join("share/starlings/install-manifest");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(
            &manifest,
            format!("version=v1.0.0\nfile={}\n", bin.join("other").display()),
        )
        .unwrap();
        assert!(Installation::of(&exe).is_err());

        std::fs::write(
            &manifest,
            format!("version=v1.0.0\nfile={}\n", exe.display()),
        )
        .unwrap();
        assert_eq!(
            Installation::of(&exe),
            Ok(Installation {
                prefix: without_verbatim_prefix(prefix.canonicalize().unwrap())
            })
        );
    }

    #[test]
    fn the_built_in_installers_are_the_repository_scripts() {
        assert!(INSTALL_SH.starts_with("#!/bin/sh\n"));
        assert!(INSTALL_SH.trim_end().ends_with("main \"$@\""));
        assert!(INSTALL_PS1.contains("function Install-Release"));
    }
}
