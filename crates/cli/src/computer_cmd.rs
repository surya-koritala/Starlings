//! `starlings computer-use install|status|doctor|permissions`,
//! `starlings desktop` (open the desktop app) and
//! `starlings browser status|close-profile`.

use std::path::{Path, PathBuf};

use kernel::computer_use::{DisplayDriver, HelperDisplayDriver};
use kernel::config::{config_file_path, Config};

const COMPUTER_USAGE: &str = "\
Usage:
  starlings computer-use status       Whether computer use is on and can run here
  starlings computer-use doctor       Each requirement with its fix; exit 1 when one fails
  starlings computer-use permissions  What the system and Starlings must allow
  starlings computer-use install [--profile NAME]
                                      Turn it on: [computer_use] enabled, and the MAC
                                      allow rule for NAME (default full-access)
  starlings computer-use uninstall    Turn it off";

const DESKTOP_USAGE: &str = "\
Usage:
  starlings desktop [--app PATH] [--print]
                     Open the Starlings desktop app: --app, [run] desktop_app,
                     STARLINGS_DESKTOP_APP, then where the installers put it.
                     --print only says which app would open.";

const BROWSER_USAGE: &str = "\
Usage:
  starlings browser status            The browser setting and its leftover profiles
  starlings browser close-profile     Stop browsers an earlier run of this data
                                      directory left behind and remove their profiles";

/// One requirement and, when it is not met, how to meet it.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|directory| directory.join(program))
            .find(|candidate| candidate.is_file())
    })
}

/// The requirements of computer use with `config`, in order.
pub fn computer_checks(config: &Config) -> Vec<Check> {
    let linux = cfg!(target_os = "linux");
    let helper = config.desktop.resolved_helper();
    let program = |name: &'static str, package: &str| Check {
        name,
        ok: which(name).is_some(),
        detail: which(name).map_or_else(
            || format!("not found; install {package} (it needs an administrator)"),
            |path| path.display().to_string(),
        ),
    };
    let mut checks = vec![
        Check {
            name: "platform",
            ok: linux,
            detail: if linux {
                "Linux: an isolated X display per agent".into()
            } else {
                format!(
                    "{}: computer use runs on Linux only (isolated displays need Xvfb)",
                    std::env::consts::OS
                )
            },
        },
        Check {
            name: "enabled",
            ok: config.computer_use.enabled,
            detail: if config.computer_use.enabled {
                "[computer_use] enabled = true".into()
            } else {
                "off; `starlings computer-use install` turns it on".into()
            },
        },
        Check {
            name: "allowed profiles",
            ok: !config.computer_use.allow_profiles.is_empty() || config.policy_file.is_some(),
            detail: if config.computer_use.allow_profiles.is_empty() {
                "no [computer_use] allow_profiles: the MAC policy denies the computer_use action unless your policy file allows it".into()
            } else {
                config.computer_use.allow_profiles.join(", ")
            },
        },
        Check {
            name: "helper",
            ok: helper.as_ref().is_some_and(|path| path.is_file()),
            detail: helper.map_or_else(
                || "starlings-desktop-helper not found: build it with `cargo build -p starlings-resources --features desktop` and set [desktop] helper".into(),
                |path| path.display().to_string(),
            ),
        },
    ];
    if linux {
        checks.push(program("Xvfb", "Xvfb (apt install xvfb)"));
        checks.push(program("dbus-daemon", "dbus (apt install dbus)"));
        let driver = HelperDisplayDriver::new(config.desktop.resolved_helper());
        checks.push(Check {
            name: "isolated session",
            ok: driver.availability().is_ok(),
            detail: driver
                .availability()
                .err()
                .unwrap_or_else(|| "a session can be opened".into()),
        });
    }
    checks
}

/// What the system and Starlings must allow for computer use.
pub fn permissions() -> Vec<String> {
    vec![
        "The system:".into(),
        if cfg!(target_os = "linux") {
            "  nothing to grant: each agent gets its own Xvfb display and accessibility bus, never your session".into()
        } else if cfg!(target_os = "macos") {
            "  macOS has no isolated display backend, so Accessibility and Screen Recording are not requested; computer use is unavailable here".into()
        } else {
            "  this system has no isolated display backend; computer use is unavailable here".into()
        },
        "Starlings:".into(),
        "  [computer_use] enabled = true, and allow_profiles (or a policy file rule) for the computer_use MAC action".into(),
        "  CAP_COMPUTER_USE, which only the full-access permission profile holds".into(),
        "  one grant per call from you at the machine: /peripheral lists the waiting call and grants it once".into(),
    ]
}

/// Turn computer use on in the configuration file at `path`, allowing
/// `profile` the computer_use MAC action.
pub fn install(path: &Path, profile: &str) -> Result<Vec<String>, String> {
    crate::config_cmd::set(path, "computer_use.enabled", "true")?;
    let config = Config::try_load_from(path).map_err(|error| error.to_string())?;
    let mut profiles = config.computer_use.allow_profiles.clone();
    if !profiles.iter().any(|existing| existing == profile) {
        profiles.push(profile.to_string());
    }
    let list = serde_json::to_string(&profiles).map_err(|error| error.to_string())?;
    crate::config_cmd::set(path, "computer_use.allow_profiles", &list)?;
    Ok(vec![format!(
        "Computer use is on in {} for {}. `starlings computer-use doctor` checks what this machine still needs.",
        path.display(),
        profiles.join(", ")
    )])
}

fn print_lines(command: &str, result: Result<Vec<String>, String>) -> i32 {
    match result {
        Ok(lines) => {
            lines.iter().for_each(|line| println!("{line}"));
            0
        }
        Err(error) => {
            eprintln!("starlings {command}: {error}");
            1
        }
    }
}

/// Run `starlings computer-use ARGS`.
pub fn run_computer_use(args: &[String]) -> i32 {
    let path = config_file_path();
    let config = || Config::try_load_from(&path).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("status" | "doctor") => {
            let checks = computer_checks(&config());
            for check in &checks {
                println!(
                    "{} {:<17} {}",
                    if check.ok { "ok  " } else { "FAIL" },
                    check.name,
                    check.detail
                );
            }
            let ready = checks.iter().all(|check| check.ok);
            println!(
                "{}",
                if ready {
                    "Computer use can run."
                } else {
                    "Computer use cannot run until the FAIL lines are fixed."
                }
            );
            i32::from(args[0] == "doctor" && !ready)
        }
        Some("permissions") => print_lines("computer-use", Ok(permissions())),
        Some("install") => {
            let profile = args
                .iter()
                .position(|argument| argument == "--profile")
                .and_then(|index| args.get(index + 1))
                .map_or("full-access", String::as_str);
            print_lines("computer-use", install(&path, profile))
        }
        Some("uninstall") => print_lines(
            "computer-use",
            crate::config_cmd::set(&path, "computer_use.enabled", "false")
                .map(|()| vec!["Computer use is off.".into()]),
        ),
        Some("-h" | "--help" | "help") | None => {
            println!("{COMPUTER_USAGE}");
            0
        }
        Some(other) => {
            eprintln!("starlings computer-use: unknown '{other}'\n\n{COMPUTER_USAGE}");
            2
        }
    }
}

/// Where the desktop app may be, in the order they are tried.
pub fn desktop_candidates(given: Option<&Path>, config: &Config) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = given.map(Path::to_path_buf).into_iter().collect();
    candidates.extend(config.run.desktop_app.clone());
    candidates.extend(std::env::var_os("STARLINGS_DESKTOP_APP").map(PathBuf::from));
    let home = dirs::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("/Applications/Starlings.app"));
        candidates.push(home.join("Applications/Starlings.app"));
    } else if cfg!(windows) {
        for base in ["LOCALAPPDATA", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(base) {
                candidates.push(PathBuf::from(base).join("Starlings").join("Starlings.exe"));
            }
        }
    } else {
        candidates.extend(which("tauri-app"));
        candidates.push(PathBuf::from("/usr/bin/tauri-app"));
        for directory in [home.join("Applications"), home.join(".local/bin")] {
            let mut images: Vec<PathBuf> = std::fs::read_dir(&directory)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name().is_some_and(|name| {
                        let name = name.to_string_lossy();
                        name.starts_with("Starlings") && name.ends_with(".AppImage")
                    })
                })
                .collect();
            images.sort();
            candidates.extend(images.into_iter().rev());
        }
    }
    candidates
}

/// Run `starlings desktop ARGS`.
pub fn run_desktop(args: &[String]) -> i32 {
    if args
        .iter()
        .any(|argument| argument == "-h" || argument == "--help")
    {
        println!("{DESKTOP_USAGE}");
        return 0;
    }
    let given = args
        .iter()
        .position(|argument| argument == "--app")
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from);
    let config = Config::try_load().unwrap_or_default();
    let Some(app) = desktop_candidates(given.as_deref(), &config)
        .into_iter()
        .find(|path| path.exists())
    else {
        eprintln!(
            "starlings desktop: the desktop app is not installed here. It is built from a checkout with\n  cd crates/tauri-app/ui && npm install && npx vite build && cargo build --release -p tauri-app --features desktop-shell\nthen `starlings desktop --app target/release/tauri-app` (or set [run] desktop_app)."
        );
        return 1;
    };
    if args.iter().any(|argument| argument == "--print") {
        println!("{}", app.display());
        return 0;
    }
    let mut command =
        if cfg!(target_os = "macos") && app.extension().is_some_and(|ext| ext == "app") {
            let mut open = std::process::Command::new("open");
            open.arg(&app);
            open
        } else {
            std::process::Command::new(&app)
        };
    match command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => {
            println!("Opened {}.", app.display());
            0
        }
        Err(error) => {
            eprintln!("starlings desktop: cannot start {}: {error}", app.display());
            1
        }
    }
}

/// Session directories under a browser profile root.
fn profile_sessions(root: &Path) -> usize {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|agent| {
            std::fs::read_dir(agent.path())
                .into_iter()
                .flatten()
                .count()
        })
        .sum()
}

/// Run `starlings browser ARGS`.
pub fn run_browser(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some(command @ ("status" | "close-profile")) => {
            let config = match Config::try_load() {
                Ok(config) => config,
                Err(error) => {
                    eprintln!("starlings browser: {error}");
                    return 1;
                }
            };
            println!(
                "browser: {}",
                if config.browser.enabled {
                    "on ([browser] enabled)"
                } else {
                    "off ([browser] enabled = false)"
                }
            );
            // Opening the store stops the browsers an earlier run left
            // behind and removes their profiles; a running Starlings holds
            // the store, and then nothing is touched.
            match crate::sessions_cmd::Store::open_with(config) {
                Ok(store) => {
                    let root = store.kernel.browser().profile_root().to_path_buf();
                    let left = profile_sessions(&root);
                    println!(
                        "profiles: {left} left in {} ({})",
                        root.display(),
                        if command == "close-profile" {
                            "leftover browsers were stopped and their profiles removed"
                        } else {
                            "profiles are private to one session and removed when it ends"
                        }
                    );
                    0
                }
                Err(error) => {
                    println!("profiles: in use by a running Starlings ({error}); its browser closes when that session ends");
                    i32::from(command == "close-profile")
                }
            }
        }
        Some("-h" | "--help" | "help") | None => {
            println!("{BROWSER_USAGE}");
            0
        }
        Some(other) => {
            eprintln!("starlings browser: unknown '{other}'\n\n{BROWSER_USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\n[api_keys]\n",
        )
        .unwrap();
        (directory, path)
    }

    #[test]
    fn install_turns_computer_use_on_for_a_profile_once() {
        let (_directory, path) = file();
        let before = computer_checks(&Config::try_load_from(&path).unwrap());
        assert!(
            !before
                .iter()
                .find(|check| check.name == "enabled")
                .unwrap()
                .ok
        );
        install(&path, "full-access").unwrap();
        install(&path, "full-access").unwrap();
        let config = Config::try_load_from(&path).unwrap();
        assert!(config.computer_use.enabled);
        assert_eq!(config.computer_use.allow_profiles, ["full-access"]);
        let after = computer_checks(&config);
        assert!(
            after
                .iter()
                .find(|check| check.name == "enabled")
                .unwrap()
                .ok
        );
        assert!(
            after
                .iter()
                .find(|check| check.name == "allowed profiles")
                .unwrap()
                .ok
        );
        assert_eq!(
            after
                .iter()
                .find(|check| check.name == "platform")
                .unwrap()
                .ok,
            cfg!(target_os = "linux")
        );
        assert!(permissions()
            .iter()
            .any(|line| line.contains("CAP_COMPUTER_USE")));
    }

    #[test]
    fn the_desktop_app_is_found_by_flag_setting_then_install_places() {
        let directory = tempfile::tempdir().unwrap();
        let app = directory.path().join("Starlings.AppImage");
        std::fs::write(&app, "").unwrap();
        let mut config = Config::default();
        config.run.desktop_app = Some(PathBuf::from("/nowhere/app"));
        let candidates = desktop_candidates(Some(&app), &config);
        assert_eq!(candidates[0], app);
        assert_eq!(candidates[1], PathBuf::from("/nowhere/app"));
        assert!(candidates.len() > 2);
    }
}
