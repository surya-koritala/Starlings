//! Profiles: `starlings --profile NAME`, `STARLINGS_PROFILE` and
//! `starlings profile list|create|delete|use`. A profile is a separate
//! configuration directory, data directory (database, workspaces, gateway
//! state) and set of stored credentials.

use kernel::config::{
    active_profile, active_profile_file, profile_config_dir, profile_data_dir, profile_names,
    validate_profile_name, DEFAULT_PROFILE, PROFILE_ENV,
};
use starlings_i18n::t;

pub const USAGE: &str = "\
Usage:
  starlings profile list                 The profiles; * marks the one in use
  starlings profile create <NAME> [--clone]
                                         A new profile; --clone copies this profile's
                                         configuration (not its keys or data)
  starlings profile use <NAME>           Use NAME when neither --profile nor
                                         STARLINGS_PROFILE says otherwise
  starlings profile delete <NAME> --yes  Remove a profile's configuration, data and keys file
  starlings profile rename <OLD> <NEW>   Rename a profile (directories and stored keys)
  starlings profile purge-identity <NAME> --yes
                                         Remove its stored keys, receipt signing key, MCP
                                         sign-ins and gateway pairings; keep the rest
  starlings profile migrate-identity <FROM> <TO> --yes
                                         Move that identity from one profile to another

Any command takes --profile <NAME>, as does the STARLINGS_PROFILE variable.";

/// Take `--profile NAME` (or `--profile=NAME`) out of `argv` and select it
/// for this process by setting [`PROFILE_ENV`], which child processes
/// inherit. An invalid name, here or in the variable, is an error.
pub fn select(argv: &mut Vec<String>) -> Result<(), String> {
    let mut index = 1;
    while index < argv.len() {
        let argument = &argv[index];
        if argument == "--" {
            break;
        }
        let name = if argument == "--profile" {
            let name = argv
                .get(index + 1)
                .cloned()
                .ok_or(t!("--profile needs a profile name"))?;
            argv.drain(index..index + 2);
            Some(name)
        } else if let Some(name) = argument.strip_prefix("--profile=") {
            let name = name.to_string();
            argv.remove(index);
            Some(name)
        } else {
            index += 1;
            None
        };
        if let Some(name) = name {
            validate_profile_name(&name)?;
            if name != DEFAULT_PROFILE && !profile_config_dir(&name).is_dir() {
                return Err(t!(
                    "there is no profile '{name}' (starlings profile create {name})",
                    name = name
                ));
            }
            std::env::set_var(PROFILE_ENV, name);
        }
    }
    if let Ok(name) = std::env::var(PROFILE_ENV) {
        if !name.is_empty() {
            validate_profile_name(&name).map_err(|error| format!("{PROFILE_ENV}: {error}"))?;
        }
    }
    Ok(())
}

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings profile: {message}");
    1
}

/// `starlings profile …`.
pub fn run(args: &[String]) -> i32 {
    if let Some(code) = crate::profile_identity::run(args) {
        return code;
    }
    match args.first().map(String::as_str) {
        None | Some("list" | "ls") => {
            let active = active_profile();
            for name in std::iter::once(DEFAULT_PROFILE.to_string()).chain(profile_names()) {
                let mark = if name == active { "*" } else { " " };
                println!("{mark} {name:<20} {}", profile_config_dir(&name).display());
            }
            0
        }
        Some("create") => {
            let Some(name) = args.get(1) else {
                return fail(t!("create needs a name"));
            };
            if let Err(error) = validate_profile_name(name) {
                return fail(error);
            }
            let directory = profile_config_dir(name);
            if name == DEFAULT_PROFILE || directory.exists() {
                return fail(t!("a profile named '{name}' already exists", name = name));
            }
            let clone = args.iter().any(|argument| argument == "--clone");
            let created = std::fs::create_dir_all(&directory)
                .and_then(|()| std::fs::create_dir_all(profile_data_dir(name)));
            if let Err(error) = created {
                return fail(t!(
                    "cannot create {path}: {error}",
                    path = directory.display(),
                    error = error
                ));
            }
            if clone {
                if let Err(error) = clone_configuration(&directory.join("config.toml")) {
                    return fail(error);
                }
            }
            println!(
                "{} {}\n{}",
                t!(
                    "Created profile '{name}' in {path}.",
                    name = name,
                    path = directory.display()
                ),
                if clone {
                    t!(
                        "Its configuration is a copy; its keys are not: run `starlings --profile {name} setup` if it needs one.",
                        name = name
                    )
                } else {
                    t!(
                        "Run `starlings --profile {name} setup` to choose its provider.",
                        name = name
                    )
                },
                t!(
                    "Use it with `starlings --profile {name}` or `starlings profile use {name}`.",
                    name = name
                )
            );
            0
        }
        Some("use") => {
            let Some(name) = args.get(1) else {
                return fail(t!("use needs a name"));
            };
            if let Err(error) = validate_profile_name(name) {
                return fail(error);
            }
            let file = active_profile_file();
            let result = if name == DEFAULT_PROFILE {
                std::fs::remove_file(&file).or_else(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(error)
                    }
                })
            } else if !profile_config_dir(name).is_dir() {
                return fail(t!("there is no profile '{name}'", name = name));
            } else {
                file.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&file, format!("{name}\n")))
            };
            match result {
                Ok(()) => {
                    println!("{}", t!("Using profile '{name}'.", name = name));
                    0
                }
                Err(error) => fail(error),
            }
        }
        Some("delete" | "rm") => {
            let Some(name) = args.get(1) else {
                return fail(t!("delete needs a name"));
            };
            if let Err(error) = validate_profile_name(name) {
                return fail(error);
            }
            if name == DEFAULT_PROFILE {
                return fail(t!("the default profile cannot be deleted"));
            }
            if active_profile() == *name {
                return fail(t!(
                    "'{name}' is in use; switch first (starlings profile use default)",
                    name = name
                ));
            }
            let directory = profile_config_dir(name);
            if !directory.is_dir() {
                return fail(t!("there is no profile '{name}'", name = name));
            }
            if !args.iter().any(|argument| argument == "--yes") {
                return fail(t!(
                    "this removes {config} and {data}; add --yes to confirm",
                    config = directory.display(),
                    data = profile_data_dir(name).display()
                ));
            }
            for path in [directory, profile_data_dir(name)] {
                if let Err(error) = std::fs::remove_dir_all(&path) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        return fail(t!(
                            "cannot remove {path}: {error}",
                            path = path.display(),
                            error = error
                        ));
                    }
                }
            }
            println!(
                "{}",
                t!(
                    "Deleted profile '{name}'. Keys it kept in the system credential store under '{name}/…' are not removed.",
                    name = name
                )
            );
            0
        }
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            0
        }
        Some(other) => {
            eprintln!(
                "starlings profile: {}\n\n{USAGE}",
                t!("unknown command '{command}'", command = other)
            );
            2
        }
    }
}

/// Copy the active configuration to `target` without its `data_dir`, so
/// the new profile keeps its data in its own directory.
fn clone_configuration(target: &std::path::Path) -> Result<(), String> {
    let source = kernel::config::config_file_path();
    let text = match std::fs::read_to_string(&source) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(t!(
                "cannot read {path}: {error}",
                path = source.display(),
                error = error
            ))
        }
    };
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| format!("{}: {error}", source.display()))?;
    document.remove("data_dir");
    document.remove("api_keys");
    kernel::config::write_owner_only_atomic(target, document.to_string().as_bytes()).map_err(
        |error| {
            t!(
                "cannot write {path}: {error}",
                path = target.display(),
                error = error
            )
        },
    )
}
