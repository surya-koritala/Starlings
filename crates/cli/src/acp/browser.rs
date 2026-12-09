//! `starlings acp --setup-browser`: find (or install) a Chromium-family
//! browser and turn the browser tools on for the agent an editor starts.
//!
//! It finds an installed Chrome, Chromium or Edge; when there is none it
//! runs the system package manager's install command (after asking, or
//! with `--yes`). It then writes `[browser] enabled` and `executable`, and,
//! unless `--no-policy`, a MAC rule letting the `standard` and `elevated`
//! profiles use the `browser` action.

use std::path::{Path, PathBuf};

use kernel::config::Config;
use kernel::mac::PolicyRule;

use crate::mcp::ConfigFile;

use super::setup::USAGE;

/// Program names looked up on `PATH`, most specific first.
const NAMES: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "chrome",
    "microsoft-edge",
    "msedge",
];

/// Where browsers live outside `PATH`.
fn known_locations() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if cfg!(target_os = "macos") {
        for (app, binary) in [
            ("Google Chrome", "Google Chrome"),
            ("Chromium", "Chromium"),
            ("Microsoft Edge", "Microsoft Edge"),
        ] {
            let relative = format!("{app}.app/Contents/MacOS/{binary}");
            paths.push(Path::new("/Applications").join(&relative));
            if let Some(home) = dirs::home_dir() {
                paths.push(home.join("Applications").join(&relative));
            }
        }
    }
    if cfg!(windows) {
        for base in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(base) {
                let base = PathBuf::from(base);
                paths.push(base.join("Google/Chrome/Application/chrome.exe"));
                paths.push(base.join("Chromium/Application/chrome.exe"));
                paths.push(base.join("Microsoft/Edge/Application/msedge.exe"));
            }
        }
    }
    paths
}

/// An executable named `name` on `path` (a `PATH` value).
fn on_path(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path).find_map(|dir| {
        let candidates = if cfg!(windows) {
            vec![dir.join(format!("{name}.exe"))]
        } else {
            vec![dir.join(name)]
        };
        candidates.into_iter().find(|candidate| candidate.is_file())
    })
}

/// The browser to use: `configured` if it exists, else the first one found
/// on `path` or in the usual install locations.
pub fn find(configured: Option<&Path>, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if let Some(configured) = configured.filter(|candidate| candidate.is_file()) {
        return Some(configured.to_path_buf());
    }
    let from_path = path.and_then(|path| NAMES.iter().find_map(|name| on_path(name, path)));
    from_path.or_else(|| known_locations().into_iter().find(|path| path.is_file()))
}

/// The command that installs Chromium on this system, when one is known.
pub fn install_command() -> Option<Vec<&'static str>> {
    let has = |program: &str| {
        std::env::var_os("PATH").is_some_and(|path| on_path(program, &path).is_some())
    };
    if cfg!(target_os = "macos") {
        return has("brew").then(|| vec!["brew", "install", "--cask", "chromium"]);
    }
    if cfg!(windows) {
        return has("winget")
            .then(|| vec!["winget", "install", "--exact", "--id", "Hibbiki.Chromium"]);
    }
    if has("apt-get") {
        Some(vec!["sudo", "apt-get", "install", "-y", "chromium"])
    } else if has("dnf") {
        Some(vec!["sudo", "dnf", "install", "-y", "chromium"])
    } else if has("pacman") {
        Some(vec!["sudo", "pacman", "-S", "--noconfirm", "chromium"])
    } else if has("zypper") {
        Some(vec!["sudo", "zypper", "install", "-y", "chromium"])
    } else {
        None
    }
}

/// Whether `rules` let `profile` use the `browser` action.
fn allows(rules: &[PolicyRule], profile: &str) -> bool {
    let subject = format!("profile:{profile}");
    rules.iter().any(|rule| {
        (rule.subject == "*" || rule.subject == subject)
            && (rule.action == "*" || rule.action == "browser")
            && rule.decision == "allow"
    })
}

/// Write `[browser] enabled` and `executable` and (with `policy`) the MAC
/// rules the editor's profiles need into the configuration at `path`.
/// Returns the profiles a rule was added for.
pub fn configure(path: &Path, executable: &Path, policy: bool) -> Result<Vec<String>, String> {
    let config = match Config::try_load_from(path) {
        Ok(config) => config,
        Err(_) if !path.exists() => Config::default(),
        Err(error) => return Err(error.to_string()),
    };
    let mut file = ConfigFile::open(path)?;
    let document = file.document_mut();
    let browser = document
        .entry("browser")
        .or_insert_with(toml_edit::table)
        .as_table_mut()
        .ok_or("[browser] in the configuration is not a table")?;
    browser["enabled"] = toml_edit::value(true);
    browser["executable"] = toml_edit::value(executable.to_string_lossy().into_owned());
    let mut added = Vec::new();
    if policy && config.policy_file.is_none() {
        let mut rules = config.mac_rules.clone();
        for profile in ["standard", "elevated"] {
            if !allows(&rules, profile) {
                rules.push(PolicyRule {
                    subject: format!("profile:{profile}"),
                    action: "browser".into(),
                    object: "*".into(),
                    decision: "allow".into(),
                });
                added.push(profile.to_string());
            }
        }
        if !added.is_empty() {
            // The whole list is written: `mac_rules` in the file replaces
            // the built-in rules, so they are carried over as they are.
            let mut tables = toml_edit::ArrayOfTables::new();
            for rule in &rules {
                let mut table = toml_edit::Table::new();
                table["subject"] = toml_edit::value(rule.subject.as_str());
                table["action"] = toml_edit::value(rule.action.as_str());
                table["object"] = toml_edit::value(rule.object.as_str());
                table["decision"] = toml_edit::value(rule.decision.as_str());
                tables.push(table);
            }
            file.document_mut()["mac_rules"] = toml_edit::Item::ArrayOfTables(tables);
        }
    }
    file.save()?;
    Config::try_load_from(path)
        .map_err(|error| format!("the configuration is no longer valid: {error}"))?;
    Ok(added)
}

/// Run `starlings acp --setup-browser ...`.
pub fn run(args: &[String]) -> i32 {
    let mut yes = false;
    let mut install = true;
    let mut policy = true;
    let mut executable = None;
    let mut args = args.iter();
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--setup-browser" => {}
            "--yes" | "-y" => yes = true,
            "--no-install" => install = false,
            "--no-policy" => policy = false,
            "--executable" => match args.next() {
                Some(path) => executable = Some(PathBuf::from(path)),
                None => {
                    eprintln!("starlings: --executable needs a path\n\n{USAGE}");
                    return 2;
                }
            },
            other => {
                eprintln!("starlings: unknown argument '{other}'\n\n{USAGE}");
                return 2;
            }
        }
    }
    let path = kernel::config::config_file_path();
    let configured = Config::try_load_from(&path)
        .ok()
        .and_then(|config| config.browser.executable);
    let wanted = executable
        .or(configured)
        .or_else(|| std::env::var_os(kernel::browser::BROWSER_EXECUTABLE_ENV).map(PathBuf::from));
    let mut found = find(wanted.as_deref(), std::env::var_os("PATH").as_deref());
    if found.is_none() {
        let Some(command) = install_command().filter(|_| install) else {
            eprintln!(
                "starlings: no Chrome, Chromium or Edge found. Install one, then run this again (or pass --executable PATH)."
            );
            return 1;
        };
        let shown = command.join(" ");
        let go = yes
            || (std::io::IsTerminal::is_terminal(&std::io::stdin()) && {
                eprint!("No browser found. Install Chromium with `{shown}`? [y/N] ");
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer).is_ok()
                    && matches!(answer.trim(), "y" | "Y" | "yes")
            });
        if !go {
            eprintln!("starlings: no browser found. Install one with `{shown}` (or run again with --yes).");
            return 1;
        }
        match std::process::Command::new(command[0])
            .args(&command[1..])
            .status()
        {
            Ok(status) if status.success() => {}
            Ok(status) => {
                eprintln!("starlings: `{shown}` failed ({status})");
                return 1;
            }
            Err(error) => {
                eprintln!("starlings: `{shown}` could not run: {error}");
                return 1;
            }
        }
        found = find(None, std::env::var_os("PATH").as_deref());
    }
    let Some(found) = found else {
        eprintln!(
            "starlings: the browser was installed but cannot be found; pass --executable PATH"
        );
        return 1;
    };
    match configure(&path, &found, policy) {
        Ok(profiles) => {
            println!("browser: {}", found.display());
            println!("configuration: [browser] enabled in {}", path.display());
            if !profiles.is_empty() {
                println!(
                    "policy: profiles {} may use the browser",
                    profiles.join(" and ")
                );
            }
            if !cfg!(feature = "browser") {
                println!(
                    "note: this build of starlings has no browser driver; install a release built with the `browser` feature"
                );
            }
            0
        }
        Err(error) => {
            eprintln!("starlings: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_is_found_on_the_path_and_configured_with_its_rules() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let name = if cfg!(windows) {
            "chromium.exe"
        } else {
            "chromium"
        };
        std::fs::write(bin.join(name), "").unwrap();
        let found = find(None, Some(bin.as_os_str())).unwrap();
        assert_eq!(found, bin.join(name));
        assert!(
            find(
                Some(&dir.path().join("missing")),
                Some(dir.path().as_os_str())
            )
            .is_none()
                || cfg!(target_os = "macos")
                || cfg!(windows)
        );

        let config = dir.path().join("config.toml");
        std::fs::write(
            &config,
            format!(
                "llm_provider = \"llamacpp\"\ndefault_model = \"default\"\ndata_dir = {:?}\n[api_keys]\n",
                dir.path().join("data").to_string_lossy()
            ),
        )
        .unwrap();
        let added = configure(&config, &found, true).unwrap();
        assert_eq!(added, ["standard", "elevated"]);
        let loaded = Config::try_load_from(&config).unwrap();
        assert!(loaded.browser.enabled);
        assert_eq!(loaded.browser.executable.as_deref(), Some(found.as_path()));
        assert!(allows(&loaded.mac_rules, "standard"));
        // The built-in rules are kept.
        assert!(loaded.mac_rules.len() > Config::default().mac_rules.len());
        assert!(configure(&config, &found, true).unwrap().is_empty());
    }
}
