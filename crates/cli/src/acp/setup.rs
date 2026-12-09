//! `starlings acp --check` and `starlings acp --setup`: is the agent ready
//! for an editor, and the editor's own configuration entry for it.
//!
//! Neither boots a kernel. `--setup` only ever adds or replaces the one
//! `Starlings` entry of an editor's agent list; a settings file it cannot
//! parse (comments, trailing commas) is left alone and the entry is printed
//! to paste.

use std::path::{Path, PathBuf};

use kernel::config::Config;
use serde_json::{json, Map, Value};

use super::schema::PROTOCOL_VERSION;

/// Usage of the two flags.
pub const USAGE: &str = "usage:
  starlings acp --check                       Is the agent ready for an editor? (exit 0 when it is)
  starlings acp --setup [EDITOR] [--print] [--orchestrate]
                                              Add Starlings to an editor's agents.
                                              EDITOR: zed, jetbrains, vscode or all (default).
                                              --print shows the entry and writes nothing.
  starlings acp --setup-browser [--yes] [--no-install] [--no-policy] [--executable PATH]
                                              Find or install Chrome/Chromium and turn on the
                                              browser tools for editor sessions.";

/// The editors `--setup` knows.
pub const EDITORS: &[&str] = &["zed", "jetbrains", "vscode"];

/// The name of the entry in an editor's agent list.
pub const ENTRY: &str = "Starlings";

/// What `--setup` did for one editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// The entry was added to or replaced in this file.
    File(PathBuf),
    /// The file exists and is not plain JSON; the entry is to be pasted.
    Paste(PathBuf),
    /// The editor has no settings file for agents; the entry is shown.
    Shown,
}

/// The settings file of `editor` under `home`, and the key of its agent
/// list. `None` for an editor without one.
pub fn settings_file(editor: &str, home: &Path) -> Option<PathBuf> {
    match editor {
        "zed" if cfg!(windows) => Some(
            dirs::config_dir()
                .unwrap_or_else(|| home.join("AppData").join("Roaming"))
                .join("Zed")
                .join("settings.json"),
        ),
        "zed" => Some(home.join(".config").join("zed").join("settings.json")),
        "jetbrains" => Some(home.join(".jetbrains").join("acp.json")),
        _ => None,
    }
}

/// The agent entry for `editor`: how it starts `command acp`.
pub fn entry(editor: &str, command: &str, orchestrate: bool) -> Value {
    let mut args = vec!["acp"];
    if orchestrate {
        args.push("--orchestrate");
    }
    let mut entry = json!({"command": command, "args": args, "env": {}});
    if editor == "zed" {
        entry["type"] = json!("custom");
    }
    entry
}

/// Add the entry to `editor`'s settings under `home`.
pub fn write(
    editor: &str,
    home: &Path,
    command: &str,
    orchestrate: bool,
) -> Result<Written, String> {
    let Some(path) = settings_file(editor, home) else {
        return Ok(Written::Shown);
    };
    let mut settings = match std::fs::read_to_string(&path) {
        Ok(text) if text.trim().is_empty() => Map::new(),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(settings)) => settings,
            _ => return Ok(Written::Paste(path)),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let servers = settings.entry("agent_servers").or_insert_with(|| json!({}));
    let Some(servers) = servers.as_object_mut() else {
        return Ok(Written::Paste(path));
    };
    servers.insert(ENTRY.into(), entry(editor, command, orchestrate));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(settings))
        .map_err(|error| error.to_string())?;
    text.push('\n');
    std::fs::write(&path, text)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(Written::File(path))
}

fn snippet(editor: &str, command: &str, orchestrate: bool) -> String {
    serde_json::to_string_pretty(&json!({
        "agent_servers": { ENTRY: entry(editor, command, orchestrate) }
    }))
    .unwrap_or_default()
}

fn setup(args: &[String]) -> i32 {
    let mut print = false;
    let mut orchestrate = false;
    let mut editor = "all";
    for argument in args {
        match argument.as_str() {
            "--setup" => {}
            "--print" => print = true,
            "--orchestrate" => orchestrate = true,
            name if name == "all" || EDITORS.contains(&name) => editor = name,
            other => {
                eprintln!("starlings: unknown argument '{other}'\n\n{USAGE}");
                return 2;
            }
        }
    }
    let command = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "starlings".into());
    let Some(home) = dirs::home_dir() else {
        eprintln!("starlings: no home directory to find editor settings in");
        return 1;
    };
    let mut status = 0;
    for name in EDITORS
        .iter()
        .filter(|name| editor == "all" || **name == editor)
    {
        let shown = snippet(name, &command, orchestrate);
        let result = if print {
            Ok(Written::Shown)
        } else {
            write(name, &home, &command, orchestrate)
        };
        match result {
            Ok(Written::File(path)) => println!("{name}: added {ENTRY} to {}", path.display()),
            Ok(Written::Paste(path)) => println!(
                "{name}: {} is not plain JSON, so it was left as it is. Add this entry to it:\n{shown}",
                path.display()
            ),
            Ok(Written::Shown) if *name == "vscode" => println!(
                "vscode: VS Code reads agents from the ACP client extension you use. Give it this command:\n  {command} acp{}",
                if orchestrate { " --orchestrate" } else { "" }
            ),
            Ok(Written::Shown) => match settings_file(name, &home) {
                Some(path) => println!("{name}: entry for {}:\n{shown}", path.display()),
                None => println!("{name}:\n{shown}"),
            },
            Err(error) => {
                eprintln!("starlings: {name}: {error}");
                status = 1;
            }
        }
    }
    status
}

fn check() -> i32 {
    println!("starlings {}", env!("CARGO_PKG_VERSION"));
    println!("Agent Client Protocol version {PROTOCOL_VERSION}, on stdin and stdout");
    let path = kernel::config::config_file_path();
    let mut config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => {
            println!("configuration: {} cannot be read: {error}", path.display());
            return 1;
        }
    };
    let _ = crate::providers::complete_for_run(&mut config);
    match crate::first_run::missing_provider_guidance(&config, &path) {
        None => {
            println!(
                "provider: {} {}",
                config.llm_provider,
                crate::commands::configured_model(&config)
            );
            println!("ready: point an editor at `starlings acp` (starlings acp --setup)");
            0
        }
        Some(_) => {
            println!("provider: none is set up");
            println!(
                "not ready: run `starlings setup`, or choose \"Set up a model provider\" when the editor offers it"
            );
            1
        }
    }
}

/// Run `starlings acp --check` or `--setup`; `args` follow `acp`. `None`
/// when neither flag is there and the agent itself should start.
pub fn run(args: &[String]) -> Option<i32> {
    if args.iter().any(|argument| argument == "--setup-browser") {
        return Some(super::browser::run(args));
    }
    if args.iter().any(|argument| argument == "--setup") {
        return Some(setup(args));
    }
    if args.iter().any(|argument| argument == "--check") {
        if args.len() > 1 {
            eprintln!("starlings: --check takes no other argument\n\n{USAGE}");
            return Some(2);
        }
        return Some(check());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_adds_one_entry_and_keeps_the_rest_of_the_settings() {
        let home = tempfile::tempdir().unwrap();
        let path = settings_file("zed", home.path()).unwrap();
        if cfg!(windows) {
            return;
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"theme": "One Dark", "agent_servers": {"Other": {"command": "other"}}}"#,
        )
        .unwrap();
        let written = write("zed", home.path(), "/bin/starlings", false).unwrap();
        assert_eq!(written, Written::File(path.clone()));
        let settings: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(settings["theme"], "One Dark");
        assert_eq!(settings["agent_servers"]["Other"]["command"], "other");
        assert_eq!(
            settings["agent_servers"][ENTRY],
            json!({"type": "custom", "command": "/bin/starlings", "args": ["acp"], "env": {}})
        );
        // Again: the entry is replaced, not repeated.
        write("zed", home.path(), "/bin/starlings", true).unwrap();
        let settings: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            settings["agent_servers"][ENTRY]["args"],
            json!(["acp", "--orchestrate"])
        );
        assert_eq!(settings["agent_servers"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn setup_creates_a_missing_file_and_leaves_one_with_comments_alone() {
        let home = tempfile::tempdir().unwrap();
        let written = write("jetbrains", home.path(), "starlings", false).unwrap();
        let path = home.path().join(".jetbrains").join("acp.json");
        assert_eq!(written, Written::File(path.clone()));
        let settings: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            settings["agent_servers"][ENTRY],
            json!({"command": "starlings", "args": ["acp"], "env": {}})
        );

        let commented = "// mine\n{\"agent_servers\": {}}\n";
        std::fs::write(&path, commented).unwrap();
        assert_eq!(
            write("jetbrains", home.path(), "starlings", false).unwrap(),
            Written::Paste(path.clone())
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), commented);
        assert_eq!(
            write("vscode", home.path(), "starlings", false).unwrap(),
            Written::Shown
        );
    }

    #[test]
    fn flags_are_checked_before_anything_is_written() {
        assert_eq!(run(&["--orchestrate".into()]), None);
        assert_eq!(run(&[]), None);
        assert_eq!(run(&["--setup".into(), "emacs".into()]), Some(2));
        assert_eq!(run(&["--check".into(), "extra".into()]), Some(2));
    }
}
