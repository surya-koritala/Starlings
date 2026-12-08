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

/// The POSIX installer for Linux and macOS.
pub const INSTALL_SH: &str = include_str!("../../../scripts/install.sh");
/// The PowerShell installer for Windows.
pub const INSTALL_PS1: &str = include_str!("../../../scripts/install.ps1");

const UPDATE_USAGE: &str = "\
Usage:
  starlings update [--check] [--channel stable|preview] [--version TAG] [--dry-run]

Install the newest release of this installation's channel, verified like a
first install: SHA-256, then the Sigstore signature (cosign) and GitHub build
provenance (gh) when those tools are present.

OPTIONS:
  --check            Only report whether an update is available
  --channel <NAME>   Switch channel: stable (releases) or preview (releases and
                     preview builds); the choice is kept for later updates
  --version <TAG>    Install exactly this release, also an older one
  --dry-run          Print what would be downloaded and written";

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
        "{} was not installed by the Starlings installer, so it cannot update or remove itself.\n\
         Use the way it was installed:\n  \
         cargo:  cargo install --locked --force --git https://github.com/surya-koritala/Starlings starlings-cli\n          \
         (remove with: cargo uninstall starlings-cli)\n  \
         Docker: docker pull ghcr.io/surya-koritala/starlings:<version>\n  \
         Nix:    nix profile upgrade --all\n\
         Or install it with the installer: docs/INSTALL.md",
        exe.display()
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
        other => return Err(format!("unknown command '{other}'")),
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
                .ok_or_else(|| format!("{argument} needs a value"))?;
            args.extend([argument.to_string(), value.clone()]);
        } else {
            return Err(format!("unrecognized argument '{argument}'"));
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

/// Run `starlings update` or `starlings uninstall`; returns the exit code.
pub fn run(argv: &[String]) -> i32 {
    let usage = if argv.get(1).map(String::as_str) == Some("update") {
        UPDATE_USAGE
    } else {
        UNINSTALL_USAGE
    };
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
    match run_installer(&installation.prefix, &args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("starlings: could not run the installer: {error}");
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
