//! Toolsets from the user's side: `-t/--toolsets`, `starlings toolsets`,
//! `starlings tools`, `/toolsets` and `/tools`. A toolset decides what a
//! model is offered; the syscall gate still decides every call.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use kernel::config::Config;
use kernel::drivers::DriverSettings;
use kernel::tools::ToolRegistry;
use kernel::toolsets::{self, Toolset, ToolsetDefinition};

/// `starlings toolsets` usage.
pub const USAGE: &str = "\
starlings toolsets — named groups of tools a model is offered.

USAGE:
  starlings toolsets [list] [--json]   Every toolset: tools, description, whether selected
  starlings toolsets show <NAME>       The tools of one toolset
  starlings toolsets enable <NAME>     Add NAME to `[agent] toolsets` in the configuration
  starlings toolsets disable <NAME>    Remove NAME from `[agent] toolsets`
  starlings tools [--json]             Every tool, its toolsets and whether it is offered

For one run: starlings -t coding,web \"prompt\". In a session: /toolsets, /tools.
With nothing selected the core tools are offered and the rest load through
tool_search. Define your own under `[toolsets.<name>]` (docs/TOOLSETS.md).";

/// `/toolsets` usage.
pub const SLASH_USAGE: &str = "/toolsets [NAME[,NAME…]|reset]";

/// The toolsets chosen for this process by `-t` or `/toolsets`; `None`
/// leaves the configuration's `[agent] toolsets` in force.
static SESSION: Mutex<Option<Vec<String>>> = Mutex::new(None);

fn session() -> Option<Vec<String>> {
    SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn set_session(names: Option<Vec<String>>) {
    *SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = names;
}

/// The value of `-t`, `--toolsets` or `--toolsets=`; an empty one is an error.
pub fn flag(argv: &[String]) -> Result<Option<Vec<String>>, String> {
    let mut index = 1;
    while index < argv.len() {
        let argument = argv[index].as_str();
        if argument == "--" {
            break;
        }
        let value = match argument {
            "-t" | "--toolsets" => Some(argv.get(index + 1).map(String::as_str).unwrap_or("")),
            _ => argument.strip_prefix("--toolsets="),
        };
        if let Some(value) = value {
            let names = toolsets::parse_list(value);
            if names.is_empty() {
                return Err("--toolsets needs a list such as coding,web".into());
            }
            return Ok(Some(names));
        }
        index += 1;
    }
    Ok(None)
}

/// Offer `names` for this run instead of `[agent] toolsets`.
pub fn apply_for_run(
    names: &[String],
    config: &Config,
    registry: &ToolRegistry,
) -> Result<(), String> {
    toolsets::apply(names, &config.toolsets, registry)?;
    set_session(Some(names.to_vec()));
    Ok(())
}

/// The toolsets in force: the run's selection, else the configuration's.
pub fn active(config: &Config) -> Vec<String> {
    session().unwrap_or_else(|| config.agent.toolsets.clone())
}

fn driver_available(settings: &DriverSettings, tool: &str) -> bool {
    kernel::drivers::catalog()
        .iter()
        .find(|(_, candidate)| candidate.name == tool)
        .is_none_or(|(family, _)| (family.available)(tool, settings))
}

fn selected_line(selected: &[String], from_run: bool) -> String {
    if selected.is_empty() {
        "Nothing selected: the core tools are offered and the rest load through tool_search.".into()
    } else {
        format!(
            "Selected: {} ({}).",
            selected.join(", "),
            if from_run {
                "this run"
            } else {
                "[agent] toolsets"
            }
        )
    }
}

/// The table `starlings toolsets` and `/toolsets` print.
pub fn list_lines(sets: &[Toolset], selected: &[String], from_run: bool) -> Vec<String> {
    let mut lines: Vec<String> = sets
        .iter()
        .map(|set| {
            format!(
                "{} {:<16} {:>3} tools  {}{}",
                if selected.contains(&set.name) {
                    "*"
                } else {
                    " "
                },
                set.name,
                set.tools.len(),
                set.description,
                if set.custom { " (yours)" } else { "" }
            )
        })
        .collect();
    lines.push(selected_line(selected, from_run));
    lines
}

/// The tools of toolset `name`, one per line.
pub fn show_lines(
    name: &str,
    custom: &BTreeMap<String, ToolsetDefinition>,
    registry: &ToolRegistry,
    settings: &DriverSettings,
) -> Result<Vec<String>, String> {
    let tools = toolsets::resolve(&[name.to_string()], custom, registry)?;
    let description = toolsets::list(custom, registry)
        .into_iter()
        .find(|set| set.name == name)
        .map(|set| set.description)
        .unwrap_or_default();
    let mut lines = vec![format!("{name} — {description} ({} tools)", tools.len())];
    lines.extend(tools.iter().map(|tool| {
        format!(
            "  {tool}{}",
            if driver_available(settings, tool) {
                ""
            } else {
                "  (not configured)"
            }
        )
    }));
    Ok(lines)
}

/// One row of `starlings tools`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ToolRow {
    /// Tool name.
    pub name: String,
    /// The toolsets that contain it (`all` and `safe` left out).
    pub toolsets: Vec<String>,
    /// `offered`, `on request` (loaded by `tool_search`) or `not configured`.
    pub state: &'static str,
}

/// Every registered tool with its toolsets and whether a model is offered it.
pub fn tool_rows(
    custom: &BTreeMap<String, ToolsetDefinition>,
    registry: &ToolRegistry,
    available: impl Fn(&str) -> bool,
) -> Vec<ToolRow> {
    let sets = toolsets::list(custom, registry);
    registry
        .list_tools()
        .into_iter()
        .map(|name| {
            let toolsets = sets
                .iter()
                .filter(|set| !matches!(set.name.as_str(), "all" | "safe"))
                .filter(|set| set.tools.contains(&name))
                .map(|set| set.name.clone())
                .collect();
            let state = if !available(&name) {
                "not configured"
            } else if registry.offers(&name) {
                "offered"
            } else {
                "on request"
            };
            ToolRow {
                name,
                toolsets,
                state,
            }
        })
        .collect()
}

fn tool_lines(rows: &[ToolRow]) -> Vec<String> {
    let offered = rows.iter().filter(|row| row.state == "offered").count();
    let mut lines: Vec<String> = rows
        .iter()
        .map(|row| {
            format!(
                "  {:<28} {:<14} {}",
                row.name,
                row.state,
                row.toolsets.join(", ")
            )
        })
        .collect();
    lines.push(format!(
        "{} tools, {offered} offered. \"on request\" tools load through tool_search.",
        rows.len()
    ));
    lines
}

/// Add or remove `name` in `[agent] toolsets` of the configuration at
/// `path`, keeping every other line. Returns the new list.
pub fn write_selection(path: &Path, name: &str, enable: bool) -> Result<Vec<String>, String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let mut document: toml_edit::DocumentMut = existing
        .parse()
        .map_err(|error| format!("the configuration is not valid TOML: {error}"))?;
    let mut names: Vec<String> = document
        .get("agent")
        .and_then(|agent| agent.get("toolsets"))
        .and_then(|item| item.as_array())
        .map(|array| {
            array
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    names.retain(|existing| existing != name);
    if enable {
        names.push(name.to_string());
    }
    if !document.contains_key("agent") {
        document["agent"] = toml_edit::table();
    }
    if names.is_empty() {
        if let Some(table) = document["agent"].as_table_like_mut() {
            table.remove("toolsets");
        }
    } else {
        let mut array = toml_edit::Array::new();
        array.extend(names.iter().map(String::as_str));
        document["agent"]["toolsets"] = toml_edit::value(array);
    }
    let text = document.to_string();
    Config::from_toml(&text)
        .map_err(|error| format!("the new configuration does not load: {error}"))?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    kernel::config::write_owner_only_atomic(path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(names)
}

fn load_config() -> Result<Config, String> {
    if let Some(Err(path)) = kernel::config::explicit_config_path() {
        return Err(format!(
            "{} must be an absolute path, not {}",
            kernel::config::CONFIG_PATH_ENV,
            path.display()
        ));
    }
    Config::try_load().map_err(|error| format!("failed to load configuration: {error}"))
}

/// The built-in registry with the configuration's selection applied: what
/// a session started now would offer. No kernel or database is opened, so
/// MCP, package and custom tools (always offered) are not listed.
fn offline_registry(config: &Config) -> Result<ToolRegistry, String> {
    let registry = ToolRegistry::with_default_toolset();
    registry.set_offer_messaging_tools(config.agent.messaging_tools);
    toolsets::apply(&config.agent.toolsets, &config.toolsets, &registry)?;
    Ok(registry)
}

fn print(lines: &[String]) -> i32 {
    println!("{}", lines.join("\n"));
    0
}

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings: {message}");
    1
}

/// `starlings toolsets …`.
pub fn run(args: &[String]) -> i32 {
    let json = args.iter().any(|argument| argument == "--json");
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|argument| *argument != "--json")
        .collect();
    if matches!(words.first(), Some(&("-h" | "--help" | "help"))) {
        println!("{USAGE}");
        return 0;
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let registry = match offline_registry(&config) {
        Ok(registry) => registry,
        Err(error) => return fail(error),
    };
    match words.as_slice() {
        [] | ["list" | "ls"] => {
            let sets = toolsets::list(&config.toolsets, &registry);
            if json {
                let rows: Vec<serde_json::Value> = sets
                    .iter()
                    .map(|set| {
                        serde_json::json!({
                            "name": set.name,
                            "description": set.description,
                            "tools": set.tools,
                            "custom": set.custom,
                            "selected": config.agent.toolsets.contains(&set.name),
                        })
                    })
                    .collect();
                println!("{}", serde_json::Value::Array(rows));
                return 0;
            }
            print(&list_lines(&sets, &config.agent.toolsets, false))
        }
        ["show", name] => {
            match show_lines(name, &config.toolsets, &registry, &config.driver_settings()) {
                Ok(lines) => print(&lines),
                Err(error) => fail(error),
            }
        }
        [verb @ ("enable" | "disable"), name] => {
            let enable = *verb == "enable";
            if enable {
                if let Err(error) =
                    toolsets::resolve(&[(*name).to_string()], &config.toolsets, &registry)
                {
                    return fail(error);
                }
            } else if !config.agent.toolsets.iter().any(|set| set == name) {
                println!(
                    "{name} is not in [agent] toolsets. {}",
                    selected_line(&config.agent.toolsets, false)
                );
                return 0;
            }
            let path = kernel::config::config_file_path();
            match write_selection(&path, name, enable) {
                Ok(names) => {
                    println!(
                        "{} {name} in {}. {}",
                        if enable { "Enabled" } else { "Disabled" },
                        path.display(),
                        selected_line(&names, false)
                    );
                    0
                }
                Err(error) => fail(error),
            }
        }
        _ => {
            eprintln!("starlings toolsets: unknown arguments\n\n{USAGE}");
            2
        }
    }
}

/// `starlings tools`.
pub fn run_tools(args: &[String]) -> i32 {
    if args
        .iter()
        .any(|argument| matches!(argument.as_str(), "-h" | "--help" | "help"))
    {
        println!("{USAGE}");
        return 0;
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let registry = match offline_registry(&config) {
        Ok(registry) => registry,
        Err(error) => return fail(error),
    };
    let settings = config.driver_settings();
    let rows = tool_rows(&config.toolsets, &registry, |tool| {
        driver_available(&settings, tool)
    });
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => print(&tool_lines(&rows)),
        ["--json"] => {
            println!("{}", serde_json::to_string(&rows).unwrap_or_default());
            0
        }
        _ => {
            eprintln!("starlings tools: unknown arguments\n\n{USAGE}");
            2
        }
    }
}

/// `/toolsets [NAME[,NAME…]|reset]` in a session.
pub fn slash_toolsets(kernel: &kernel::AgentKernelImpl, config: &Config, argument: &str) -> String {
    let registry = &kernel.tool_registry;
    let argument = argument.trim();
    if argument.is_empty() || argument == "list" {
        let sets = toolsets::list(&config.toolsets, registry);
        let mut lines = list_lines(&sets, &active(config), session().is_some());
        lines.push(format!("Use: {SLASH_USAGE}"));
        return lines.join("\n");
    }
    if argument == "reset" {
        return match toolsets::apply(&config.agent.toolsets, &config.toolsets, registry) {
            Ok(()) => {
                set_session(None);
                format!("Reset. {}", selected_line(&config.agent.toolsets, false))
            }
            Err(error) => error,
        };
    }
    if let Some(name) = argument.strip_prefix("show ") {
        return match show_lines(
            name.trim(),
            &config.toolsets,
            registry,
            &kernel.resource_broker.drivers().settings(),
        ) {
            Ok(lines) => lines.join("\n"),
            Err(error) => error,
        };
    }
    let names = toolsets::parse_list(argument);
    match apply_for_run(&names, config, registry) {
        Ok(()) => format!(
            "{} The next turn is offered these tools; `/toolsets reset` returns to the configuration.",
            selected_line(&names, true)
        ),
        Err(error) => error,
    }
}

/// `/tools` in a session: every registered tool, MCP and custom ones too.
pub fn slash_tools(kernel: &kernel::AgentKernelImpl, config: &Config) -> String {
    let drivers = kernel.resource_broker.drivers();
    tool_lines(&tool_rows(
        &config.toolsets,
        &kernel.tool_registry,
        |tool| drivers.available(tool),
    ))
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_string()).collect()
    }

    #[test]
    fn the_flag_is_read_in_every_spelling() {
        let names = Some(vec!["coding".to_string(), "web".to_string()]);
        assert_eq!(
            flag(&argv(&["starlings", "-t", "coding,web"])),
            Ok(names.clone())
        );
        assert_eq!(
            flag(&argv(&["starlings", "--toolsets", "coding web", "-c", "x"])),
            Ok(names.clone())
        );
        assert_eq!(
            flag(&argv(&["starlings", "--toolsets=coding,web"])),
            Ok(names)
        );
        assert_eq!(flag(&argv(&["starlings", "-c", "x"])), Ok(None));
        assert_eq!(flag(&argv(&["starlings", "--", "-t", "x"])), Ok(None));
        assert!(flag(&argv(&["starlings", "-t"])).is_err());
    }

    #[test]
    fn rows_say_what_is_offered_and_which_sets_hold_a_tool() {
        let registry = ToolRegistry::with_default_toolset();
        let custom = BTreeMap::new();
        toolsets::apply(&["files".to_string()], &custom, &registry).unwrap();
        let rows = tool_rows(&custom, &registry, |tool| tool != "grep");
        let row = |name: &str| rows.iter().find(|row| row.name == name).unwrap();
        assert_eq!(row("read_file").state, "offered");
        assert!(row("read_file").toolsets.contains(&"files".to_string()));
        assert!(!row("read_file").toolsets.contains(&"all".to_string()));
        assert_eq!(row("run_command").state, "on request");
        assert_eq!(row("grep").state, "not configured");
        let lines = list_lines(
            &toolsets::list(&custom, &registry),
            &["files".to_string()],
            true,
        );
        assert!(lines.iter().any(|line| line.starts_with("* files")));
        assert!(lines.last().unwrap().contains("this run"));
    }

    #[test]
    fn the_selection_is_written_and_other_lines_stay() {
        let directory =
            std::env::temp_dir().join(format!("starlings-toolsets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("config.toml");
        std::fs::write(&path, "# kept\nllm_provider = \"local\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/x\"\n[api_keys]\n").unwrap();
        assert_eq!(write_selection(&path, "coding", true).unwrap(), ["coding"]);
        assert_eq!(
            write_selection(&path, "web", true).unwrap(),
            ["coding", "web"]
        );
        assert_eq!(
            write_selection(&path, "coding", true).unwrap(),
            ["web", "coding"]
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# kept") && text.contains("toolsets = [\"web\", \"coding\"]"));
        assert_eq!(
            Config::from_toml(&text).unwrap().agent.toolsets,
            ["web", "coding"]
        );
        write_selection(&path, "web", false).unwrap();
        assert!(write_selection(&path, "coding", false).unwrap().is_empty());
        assert!(!std::fs::read_to_string(&path).unwrap().contains("toolsets"));
        let _ = std::fs::remove_dir_all(directory);
    }
}
