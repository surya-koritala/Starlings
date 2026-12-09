//! `starlings config`: read, change, check and edit the configuration file.
//! Every key of the file is reachable: keys come from the configuration
//! structs (`config_schema`), and a change is kept only when the whole file
//! still loads.

use std::path::Path;

use kernel::config::{config_file_path, write_owner_only_atomic, Config};
use serde_json::Value;
use toml_edit::{DocumentMut, Item, Table};

use crate::config_schema::{self, flatten, nearest, Key};

pub const USAGE: &str = "\
Usage:
  starlings config list [--json] [--changed] [--show-secrets]
                                     Every key with its value (also `show`)
  starlings config get <KEY>         One key or table, e.g. budgets.max_steps
  starlings config set <KEY> <VALUE> Change one key; the file must still load
  starlings config unset <KEY>       Back to the default
  starlings config edit              Open the file in $VISUAL / $EDITOR, then check it
  starlings config path              Where the configuration file is
  starlings config env-path          Where keys stored by setup are kept
  starlings config check             Load the file and report what is wrong with it
  starlings config migrate [--dry-run]
                                     Rewrite settings that have a newer spelling
  starlings config reference         Every key, its type and default (docs/CONFIG_REFERENCE.md)
  starlings config pull              Fetch [config_backend] url into remote-config.toml (the
                                     local file still wins; refreshed at start every
                                     refresh_hours); keys that can run programs, reach
                                     addresses or raise privileges are held until
  starlings config trust-remote      trusts the fetched document as it is

A KEY is a dotted path; quote a part that contains a dot: api_keys.\"my.provider\".
A VALUE is TOML (true, 12, \"text\", [\"a\", \"b\"]); anything else is taken as text.";

/// Split `a.b."c.d"` into its parts.
pub fn split_key(key: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for character in key.chars() {
        match character {
            '"' => quoted = !quoted,
            '.' if !quoted => parts.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    parts.push(current);
    if quoted || parts.iter().any(String::is_empty) {
        return Err(format!("'{key}' is not a key (use table.key)"));
    }
    Ok(parts)
}

/// A schema path with list indexes and chosen names made generic:
/// `mcp.servers[].name`, `api_keys.<name>`.
fn matches_schema(parts: &[String], key: &Key) -> bool {
    let pattern: Vec<&str> = key.path.split('.').collect();
    // Below a table of chosen names or a free-form value anything goes.
    if pattern.len() < parts.len() && !(key.kind.starts_with("table of") || key.kind == "value") {
        return false;
    }
    parts.iter().zip(&pattern).all(|(part, pattern)| {
        let pattern = pattern.trim_end_matches("[]");
        pattern == "<name>" || pattern == part
    })
}

fn is_secret(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let last = lower.rsplit('.').next().unwrap_or(&lower);
    lower.starts_with("api_keys.")
        || (["key", "token", "secret", "password"]
            .iter()
            .any(|word| last.contains(word))
            && !last.ends_with("_env")
            && !last.ends_with("_envs")
            && !last.ends_with("_file")
            && !last.ends_with("_path"))
}

/// `value` as it would be written in the file.
pub fn render(value: &Value) -> String {
    match value {
        Value::Null => "(unset)".into(),
        Value::String(text) => format!("{text:?}"),
        other => other.to_string(),
    }
}

fn shown(path: &str, value: &Value, secrets: bool) -> String {
    match value {
        Value::String(text) if !secrets && is_secret(path) && !text.is_empty() => {
            "\"********\"".into()
        }
        other => render(other),
    }
}

/// The effective configuration (file plus defaults) as JSON.
fn effective(config: &Config) -> Value {
    serde_json::to_value(config).unwrap_or(Value::Null)
}

fn lookup<'a>(root: &'a Value, parts: &[String]) -> Option<&'a Value> {
    parts.iter().try_fold(root, |value, part| match value {
        Value::Object(map) => map.get(part),
        Value::Array(list) => list.get(part.parse::<usize>().ok()?),
        _ => None,
    })
}

/// The lines of `config get KEY`.
pub fn get(config: &Config, key: &str, secrets: bool) -> Result<Vec<String>, String> {
    let parts = split_key(key)?;
    let root = effective(config);
    match lookup(&root, &parts) {
        Some(Value::Object(map)) if !map.is_empty() => Ok(flatten(&Value::Object(map.clone()))
            .into_iter()
            .map(|(path, value)| {
                let path = format!("{key}.{path}");
                format!("{path} = {}", shown(&path, &value, secrets))
            })
            .collect()),
        Some(value) => Ok(vec![shown(key, value, secrets)]),
        None => {
            let keys = config_schema::keys();
            if keys.iter().any(|known| matches_schema(&parts, known)) {
                Ok(vec!["(unset)".into()])
            } else {
                Err(unknown_key(key, &keys))
            }
        }
    }
}

fn unknown_key(key: &str, keys: &[Key]) -> String {
    match nearest(key, keys.iter().map(|known| known.path.as_str())) {
        Some(near) => format!("there is no key '{key}'; did you mean '{near}'?"),
        None => format!("there is no key '{key}' (starlings config list shows them)"),
    }
}

/// The lines of `config list`.
pub fn list(config: &Config, changed_only: bool, secrets: bool) -> Vec<String> {
    let values = flatten(&effective(config));
    let defaults = flatten(&effective(&Config::default()));
    let mut lines = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (path, value) in &values {
        seen.insert(path.clone());
        let changed = defaults.get(path) != Some(value);
        if changed_only && !changed {
            continue;
        }
        lines.push(format!(
            "{path} = {}{}",
            shown(path, value, secrets),
            if changed && !changed_only { "  *" } else { "" }
        ));
    }
    if !changed_only {
        for key in config_schema::keys() {
            let generic = key.path.contains("<name>") || key.path.contains("[]");
            let below_a_value = seen
                .iter()
                .any(|path| key.path.starts_with(&format!("{path}.")));
            if !generic && !below_a_value && seen.insert(key.path.clone()) {
                lines.push(format!("{} = (unset)", key.path));
            }
        }
        lines.sort();
    }
    lines
}

fn parse_value(text: &str) -> toml_edit::Value {
    format!("v = {text}")
        .parse::<DocumentMut>()
        .ok()
        .and_then(|document| document.get("v").and_then(Item::as_value).cloned())
        .unwrap_or_else(|| toml_edit::Value::from(text))
}

fn read_document(path: &Path) -> Result<DocumentMut, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    text.parse()
        .map_err(|error| format!("{} is not valid TOML: {error}", path.display()))
}

/// Check `document` as a configuration and write it to `path`.
fn save(path: &Path, document: &DocumentMut) -> Result<(), String> {
    let text = document.to_string();
    Config::from_toml(&text).map_err(|error| error.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    write_owner_only_atomic(path, text.as_bytes())
        .map_err(|error| format!("could not write {}: {error}", path.display()))
}

/// Set `key` to `value` in the file at `path`. Nothing is written unless
/// the result loads as a configuration.
pub fn set(path: &Path, key: &str, value: &str) -> Result<(), String> {
    let parts = split_key(key)?;
    let keys = config_schema::keys();
    if !keys.iter().any(|known| matches_schema(&parts, known)) {
        return Err(unknown_key(key, &keys));
    }
    let mut document = read_document(path)?;
    let (last, tables) = parts.split_last().ok_or("no key given")?;
    let mut table: &mut Table = document.as_table_mut();
    for part in tables {
        let item = table
            .entry(part)
            .or_insert_with(|| Item::Table(Table::new()));
        table = item
            .as_table_mut()
            .ok_or_else(|| format!("'{part}' in '{key}' is a value, not a table"))?;
    }
    table.insert(last, Item::Value(parse_value(value)));
    save(path, &document).map_err(|error| format!("'{key}' was not changed: {error}"))
}

/// `starlings setup SECTION`: ask for each key of one table in turn,
/// showing its value; an empty answer keeps it. Returns how many changed.
pub fn setup_section(
    path: &Path,
    section: &str,
    input: &mut dyn std::io::BufRead,
    out: &mut dyn std::io::Write,
) -> Result<usize, String> {
    let prefix = format!("{section}.");
    let keys: Vec<Key> = config_schema::keys()
        .into_iter()
        .filter(|key| {
            key.path.starts_with(&prefix)
                && !key.path.contains("<name>")
                && !key.path.contains("[]")
        })
        .collect();
    if keys.is_empty() {
        let mut sections: Vec<&str> = Vec::new();
        let all = config_schema::keys();
        for key in &all {
            if let Some((table, _)) = key.path.split_once('.') {
                if !sections.contains(&table) {
                    sections.push(table);
                }
            }
        }
        let near = nearest(section, sections.iter().copied())
            .map(|near| format!("; did you mean '{near}'?"))
            .unwrap_or_default();
        return Err(format!(
            "there is no section '{section}'{near} (sections: {})",
            sections.join(", ")
        ));
    }
    let write = |out: &mut dyn std::io::Write, text: String| {
        out.write_all(text.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|error| error.to_string())
    };
    write(
        out,
        format!("[{section}]: Enter keeps a value; a value is TOML or text.\n"),
    )?;
    let mut changed = 0;
    for key in keys {
        let config = Config::try_load_from(path).unwrap_or_default();
        let current = get(&config, &key.path, false)?.join(", ");
        write(out, format!("{} ({}) [{current}]: ", key.path, key.kind))?;
        let mut line = String::new();
        if input
            .read_line(&mut line)
            .map_err(|error| error.to_string())?
            == 0
        {
            write(out, "\n".into())?;
            break;
        }
        let answer = line.trim();
        if answer.is_empty() {
            continue;
        }
        match set(path, &key.path, answer) {
            Ok(()) => changed += 1,
            Err(error) => write(out, format!("  not changed: {error}\n"))?,
        }
    }
    Ok(changed)
}

/// Remove `key` from the file at `path`; `false` when it was not there.
pub fn unset(path: &Path, key: &str) -> Result<bool, String> {
    let parts = split_key(key)?;
    let mut document = read_document(path)?;
    let (last, tables) = parts.split_last().ok_or("no key given")?;
    let mut table: &mut Table = document.as_table_mut();
    for part in tables {
        match table.get_mut(part).and_then(Item::as_table_mut) {
            Some(next) => table = next,
            None => return Ok(false),
        }
    }
    if table.remove(last).is_none() {
        return Ok(false);
    }
    save(path, &document).map_err(|error| format!("'{key}' was not removed: {error}"))?;
    Ok(true)
}

/// Problems of the file at `path`: what does not load, and keys that are
/// not settings (a misspelled top-level key is otherwise ignored).
pub fn check(path: &Path) -> Vec<String> {
    let document = match read_document(path) {
        Ok(document) => document,
        Err(error) => return vec![error],
    };
    let mut problems = Vec::new();
    if let Err(error) = Config::from_toml(&document.to_string()) {
        problems.push(error.to_string());
    }
    let keys = config_schema::keys();
    for (name, _) in document.as_table().iter() {
        let part = [name.to_string()];
        if !keys.iter().any(|known| matches_schema(&part, known)) {
            problems.push(format!("{name}: {}", unknown_key(name, &keys)));
        }
    }
    problems
}

/// Settings with a newer spelling, rewritten in `document`; returns what
/// was changed.
pub fn migrate(document: &mut DocumentMut) -> Vec<String> {
    let mut changes = Vec::new();
    // `web_search_url` became `[web_search] provider = "searxng"`.
    let root = document.as_table_mut();
    if let Some(url) = root
        .get("web_search_url")
        .and_then(Item::as_str)
        .map(str::to_string)
    {
        if root.get("web_search").is_none() {
            root.remove("web_search_url");
            let mut table = Table::new();
            table.insert("provider", toml_edit::value("searxng"));
            table.insert("endpoint", toml_edit::value(url));
            root.insert("web_search", Item::Table(table));
            changes.push("web_search_url -> [web_search] provider = \"searxng\", endpoint".into());
        }
    }
    changes
}

/// Environment variables set under a name from before the rename.
pub fn legacy_environment() -> Vec<String> {
    kernel::config::legacy_env::LEGACY_ENV_ALIASES
        .iter()
        .filter(|(current, legacy)| {
            std::env::var_os(legacy).is_some() && std::env::var_os(current).is_none()
        })
        .map(|(current, legacy)| {
            format!("environment: {legacy} is read; its name is now {current}")
        })
        .collect()
}

/// The reference of every key: `docs/CONFIG_REFERENCE.md`.
pub fn reference() -> String {
    let home = dirs::home_dir().map(|home| home.to_string_lossy().into_owned());
    let data_dir = Config::default().data_dir.to_string_lossy().into_owned();
    let mut out = String::from(
        "# Configuration reference\n\n\
         <!-- Generated from the configuration structs by `cargo test -p starlings-cli --test config_reference`; \
         regenerate with STARLINGS_UPDATE_CONFIG_REFERENCE=1. Do not edit by hand. -->\n\n\
         Every key of the configuration file (`starlings config path` prints where it is) with its\n\
         type and default. Read one with `starlings config get KEY`, change one with\n\
         `starlings config set KEY VALUE`, or open the file with `starlings config edit`.\n\
         `starlings config list` shows the values in effect. In a key, `<name>` is a name you\n\
         choose and `[]` marks the entries of a list of tables (`[[table]]` in the file).\n\n",
    );
    let mut section = None::<String>;
    for key in config_schema::keys() {
        let table = match key.path.rsplit_once('.') {
            Some((table, _)) => table.to_string(),
            None => String::new(),
        };
        if section.as_ref() != Some(&table) {
            let title = if table.is_empty() {
                "Top level".to_string()
            } else {
                format!("`[{table}]`")
            };
            out.push_str(&format!(
                "{}## {title}\n\n| Key | Type | Default |\n|---|---|---|\n",
                if section.is_some() { "\n" } else { "" }
            ));
            section = Some(table);
        }
        let default = match &key.default {
            None => "unset".to_string(),
            Some(Value::String(text)) if *text == data_dir => {
                "the platform's data directory".into()
            }
            Some(value) => {
                let mut text = render(value).replace(&data_dir, "<data_dir>");
                if let Some(home) = &home {
                    text = text.replace(home.as_str(), "~");
                }
                if text.chars().count() > 120 {
                    text = text.chars().take(117).collect::<String>() + "...";
                }
                format!("`{}`", text.replace('|', "\\|"))
            }
        };
        out.push_str(&format!(
            "| `{}` | {}{} | {default} |\n",
            key.path,
            key.kind.replace('|', "\\|"),
            if key.optional { ", optional" } else { "" },
        ));
    }
    out
}

fn editor() -> Vec<String> {
    let chosen = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .ok()
        .filter(|editor| !editor.trim().is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".into()
            } else {
                "vi".into()
            }
        });
    chosen.split_whitespace().map(str::to_string).collect()
}

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings: {message}");
    1
}

/// Run `starlings config ...`; returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let path = config_file_path();
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|argument| !argument.starts_with("--"))
        .collect();
    let load = || Config::try_load_from(&path).map_err(|error| error.to_string());
    match words.as_slice() {
        [] | ["help"] => {
            println!("{USAGE}");
            0
        }
        _ if flag("--help") => {
            println!("{USAGE}");
            0
        }
        ["path"] => {
            println!("{}", path.display());
            0
        }
        ["env-path"] => {
            println!(
                "{} ({})",
                crate::credentials::credentials_path().display(),
                crate::credentials::store_name()
            );
            0
        }
        ["list" | "show"] => match load() {
            Ok(config) if flag("--json") => {
                let mut value = effective(&config);
                if !flag("--show-secrets") {
                    redact(&mut value, "");
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
                0
            }
            Ok(config) => {
                for line in list(&config, flag("--changed"), flag("--show-secrets")) {
                    println!("{line}");
                }
                0
            }
            Err(error) => fail(error),
        },
        ["get", key] => match load().and_then(|config| get(&config, key, flag("--show-secrets"))) {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                0
            }
            Err(error) => fail(error),
        },
        ["set", key, value] => match set(&path, key, value) {
            Ok(()) => {
                eprintln!("Set {key} in {}", path.display());
                0
            }
            Err(error) => fail(error),
        },
        ["unset", key] => match unset(&path, key) {
            Ok(true) => {
                eprintln!("Removed {key} from {}", path.display());
                0
            }
            Ok(false) => {
                eprintln!("{key} is not set in {}", path.display());
                0
            }
            Err(error) => fail(error),
        },
        ["check"] => {
            let mut problems = check(&path);
            problems.extend(legacy_environment());
            if problems.is_empty() {
                println!("{}: no problems", path.display());
                0
            } else {
                for problem in &problems {
                    println!("{problem}");
                }
                1
            }
        }
        ["migrate"] => {
            let mut document = match read_document(&path) {
                Ok(document) => document,
                Err(error) => return fail(error),
            };
            let changes = migrate(&mut document);
            for line in changes.iter().chain(&legacy_environment()) {
                println!("{line}");
            }
            if changes.is_empty() {
                println!("{}: nothing to rewrite", path.display());
            } else if flag("--dry-run") {
                println!("Dry run: {} was not changed.", path.display());
            } else if let Err(error) = save(&path, &document) {
                return fail(error);
            }
            0
        }
        ["reference"] => {
            print!("{}", reference());
            0
        }
        ["edit"] => {
            if !path.exists() {
                if let Err(error) = save(&path, &DocumentMut::new()) {
                    return fail(error);
                }
            }
            let editor = editor();
            let status = std::process::Command::new(&editor[0])
                .args(&editor[1..])
                .arg(&path)
                .status();
            match status {
                Ok(status) if status.success() => {
                    let problems = check(&path);
                    for problem in &problems {
                        eprintln!("{problem}");
                    }
                    i32::from(!problems.is_empty())
                }
                Ok(status) => fail(format!("{} ended with {status}", editor[0])),
                Err(error) => fail(format!(
                    "could not start the editor '{}': {error} (set EDITOR)",
                    editor[0]
                )),
            }
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

fn redact(value: &mut Value, path: &str) {
    match value {
        Value::Object(map) => {
            for (name, child) in map.iter_mut() {
                let path = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}.{name}")
                };
                redact(child, &path);
            }
        }
        Value::String(text) if is_secret(path) && !text.is_empty() => {
            *text = "********".into();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        (directory, path)
    }

    #[test]
    fn a_setup_section_asks_each_key_and_keeps_blank_answers() {
        let (_directory, path) =
            file("llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\n[api_keys]\n");
        let keys: Vec<String> = config_schema::keys()
            .into_iter()
            .filter(|key| key.path.starts_with("display."))
            .map(|key| key.path)
            .collect();
        let interface = keys
            .iter()
            .position(|key| key == "display.interface")
            .unwrap();
        let mut answers = "\n".repeat(interface);
        answers.push_str("plain\n");
        let mut shown = Vec::new();
        let changed = setup_section(&path, "display", &mut answers.as_bytes(), &mut shown).unwrap();
        let shown = String::from_utf8(shown).unwrap();
        assert_eq!(changed, 1, "{shown}");
        assert!(shown.contains("display.interface (string)"), "{shown}");
        let config = Config::try_load_from(&path).unwrap();
        assert_eq!(config.display.interface, "plain");
        assert_eq!(config.llm_provider, "anthropic");
        let error = setup_section(&path, "displa", &mut "".as_bytes(), &mut Vec::new());
        assert!(error.unwrap_err().contains("did you mean 'display'"));
    }

    #[test]
    fn set_get_and_unset_reach_nested_keys_and_keep_comments() {
        let (_directory, path) = file("# mine\nllm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\n[api_keys]\n");
        set(&path, "budgets.max_steps", "77").unwrap();
        set(&path, "display.interface", "plain").unwrap();
        set(&path, "run.toolsets", "[\"web\", \"files\"]").unwrap();
        set(&path, "api_keys.\"my.provider\"", "sk-secret").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        let config = Config::try_load_from(&path).unwrap();
        assert_eq!(config.budgets.max_steps, 77);
        assert_eq!(config.run.toolsets, ["web", "files"]);
        assert_eq!(get(&config, "budgets.max_steps", false).unwrap(), ["77"]);
        assert_eq!(
            get(&config, "display.interface", false).unwrap(),
            ["\"plain\""]
        );
        assert_eq!(get(&config, "timezone", false).unwrap(), ["(unset)"]);
        assert_eq!(
            get(&config, "api_keys.\"my.provider\"", false).unwrap(),
            ["\"********\""]
        );
        assert_eq!(
            get(&config, "api_keys.\"my.provider\"", true).unwrap(),
            ["\"sk-secret\""]
        );
        assert!(get(&config, "display", false)
            .unwrap()
            .contains(&"display.interface = \"plain\"".to_string()));
        assert!(unset(&path, "budgets.max_steps").unwrap());
        assert!(!unset(&path, "budgets.max_steps").unwrap());
        assert_ne!(Config::try_load_from(&path).unwrap().budgets.max_steps, 77);
    }

    #[test]
    fn a_wrong_key_or_value_changes_nothing_and_names_the_nearest_key() {
        let (_directory, path) = file("llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\n[api_keys]\n");
        let before = std::fs::read_to_string(&path).unwrap();
        let error = set(&path, "budgets.max_stps", "3").unwrap_err();
        assert!(error.contains("budgets.max_steps"), "{error}");
        assert!(set(&path, "budgets.max_steps", "many").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn list_marks_changed_keys_and_hides_secrets() {
        let (_directory, path) = file("llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\n[api_keys]\nanthropic = \"sk-live\"\n");
        let config = Config::try_load_from(&path).unwrap();
        let all = list(&config, false, false);
        assert!(
            all.contains(&"llm_provider = \"anthropic\"  *".to_string()),
            "{all:?}"
        );
        assert!(all.contains(&"api_keys.anthropic = \"********\"  *".to_string()));
        assert!(all.contains(&"timezone = (unset)".to_string()));
        assert!(all
            .iter()
            .any(|line| line.starts_with("budgets.max_steps = ")));
        let changed = list(&config, true, true);
        assert!(changed.contains(&"api_keys.anthropic = \"sk-live\"".to_string()));
        assert!(!changed.iter().any(|line| line.starts_with("budgets.")));
    }

    #[test]
    fn check_reports_unknown_keys_and_migrate_rewrites_the_old_search_setting() {
        let (_directory, path) = file("llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\ntimezon = \"UTC\"\nweb_search_url = \"http://localhost:8888/search\"\n[api_keys]\n");
        let problems = check(&path);
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("did you mean 'timezone'")),
            "{problems:?}"
        );
        let mut document = read_document(&path).unwrap();
        assert_eq!(migrate(&mut document).len(), 1);
        let config = Config::from_toml(&document.to_string()).unwrap();
        assert!(config.web_search_url.is_none());
        assert_eq!(
            config.web_search.unwrap().endpoint.as_deref(),
            Some("http://localhost:8888/search")
        );
    }

    #[test]
    fn the_reference_has_a_row_for_every_key() {
        let reference = reference();
        for key in config_schema::keys() {
            assert!(
                reference.contains(&format!("| `{}` |", key.path)),
                "{}",
                key.path
            );
        }
    }
}
