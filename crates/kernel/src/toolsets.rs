//! Toolsets: named groups of tools an operator selects for what models are
//! offered (like systemd targets: a name that pulls in a set of units).
//!
//! A selection of toolsets offers exactly the tools of those sets (plus MCP,
//! package and custom tools, which are always offered). Nothing selected keeps
//! the default: the core tools, with every other tool loaded by `tool_search`.
//! Operator sets (`[toolsets]` in `config.toml`: a name and a list of tool or
//! toolset names) sit beside the built-in ones. A toolset changes what a
//! model is shown, never what the gate allows.

use crate::tools::{
    ToolRegistry, BROWSER_TOOL_NAMES, COMPUTER_USE_TOOL_NAMES, CORE_TOOL_NAMES, DESKTOP_TOOL_NAMES,
    MESSAGING_TOOL_NAMES, TOOL_SEARCH,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Operator toolsets: each name maps to tool names and names of other
/// toolsets (`[toolsets]`).
pub type CustomToolsets = BTreeMap<String, Vec<String>>;

/// One toolset as listed to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Toolset {
    /// Name used in `toolsets = [...]` and `-t`.
    pub name: String,
    /// What it is for.
    pub description: String,
    /// The registered tools it offers, sorted.
    pub tools: Vec<String>,
    /// Whether the operator defined it.
    pub custom: bool,
}

const FILES: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "apply_patch",
    "delete_file",
    "list_directory",
    "grep",
    "glob",
    "create_directory",
    "stat_path",
];
const TERMINAL: &[&str] = &[
    "run_command",
    "process_list",
    "process_kill",
    "process_wait",
    "process_input",
];
const GIT: &[&str] = &["git_status", "git_diff", "git_commit"];
const WEB: &[&str] = &["web_search", "web_fetch", "http_get", "browse_url"];
const MEMORY: &[&str] = &[
    "memory_store",
    "memory_query",
    "memory_list",
    "memory_update",
    "memory_retract",
    "memory_confirm",
];
const SKILLS: &[&str] = &["skill", "skill_read", "skill_propose"];
const TODO: &[&str] = &["todo_read", "todo_write"];
const DELEGATION: &[&str] = &["spawn_agent", "delegate_task", "delegation_status"];
const SESSIONS: &[&str] = &["session_search", "session_summary"];
const CRON: &[&str] = &["schedule_job"];
const CLARIFY: &[&str] = &["ask_user"];

/// (name, description, fixed tools, driver families, included sets).
type Builtin = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);

const BUILTIN: &[Builtin] = &[
    (
        "core",
        "The default tools: files, one command, git, web, todo, memory, tool_search",
        &[],
        &[],
        &[],
    ),
    (
        "files",
        "Read, write, edit and search files",
        FILES,
        &[],
        &[],
    ),
    (
        "terminal",
        "Run commands and manage background processes",
        TERMINAL,
        &[],
        &[],
    ),
    ("git", "Git status, diff, log and commit", GIT, &[], &[]),
    ("web", "Web search and page fetch", WEB, &["webx"], &[]),
    ("browser", "Drive a browser", &[], &[], &[]),
    (
        "vision",
        "Analyse images and video",
        &["vision_analyze", "video_analyze"],
        &[],
        &[],
    ),
    (
        "image_gen",
        "Generate images",
        &["image_generate"],
        &[],
        &[],
    ),
    (
        "video",
        "Generate and analyse video",
        &[
            "video_generate",
            "video_edit",
            "video_extend",
            "video_analyze",
        ],
        &[],
        &[],
    ),
    (
        "tts",
        "Text to speech and transcription",
        &[],
        &["sound"],
        &[],
    ),
    (
        "code_execution",
        "Run a script that calls tools",
        &[],
        &["code"],
        &[],
    ),
    ("memory", "Long-term memory", MEMORY, &[], &[]),
    ("skills", "Read and manage skills", SKILLS, &[], &[]),
    ("todo", "The working plan", TODO, &[], &[]),
    (
        "session_search",
        "Search earlier conversations",
        SESSIONS,
        &[],
        &[],
    ),
    ("clarify", "Ask the user a question", CLARIFY, &[], &[]),
    (
        "delegation",
        "Sub-agents and delegated tasks",
        DELEGATION,
        &[],
        &[],
    ),
    ("messaging", "Messages between agents", &[], &[], &[]),
    ("kanban", "The task board", &[], &["board"], &[]),
    ("cronjob", "Scheduled jobs", CRON, &[], &[]),
    (
        "media",
        "Image and video generation and analysis",
        &[],
        &["media"],
        &[],
    ),
    (
        "integrations",
        "Connections and chat-platform tools",
        &[],
        &["misc"],
        &[],
    ),
    (
        "desktop",
        "Desktop control through the accessibility tree",
        &[],
        &[],
        &[],
    ),
    (
        "computer_use",
        "Screen, pointer and keyboard on an isolated display",
        &[],
        &[],
        &[],
    ),
    (
        "desktop_ui",
        "The desktop app or web dashboard window: terminals, preview, panes, tips, theme, projects",
        &[],
        &["desktop_ui"],
        &[],
    ),
    ("safe", "Every tool that changes nothing", &[], &[], &[]),
    (
        "coding",
        "Files, terminal, git, todo, code execution, web",
        &[TOOL_SEARCH],
        &[],
        &[
            "files",
            "terminal",
            "git",
            "todo",
            "code_execution",
            "web",
            "clarify",
            "memory",
            "skills",
        ],
    ),
    (
        "debugging",
        "Files, terminal, git and web",
        &[TOOL_SEARCH],
        &[],
        &["files", "terminal", "git", "web"],
    ),
    (
        "research",
        "Web, browser, vision, memory and session search",
        &[TOOL_SEARCH],
        &[],
        &[
            "web",
            "browser",
            "vision",
            "memory",
            "session_search",
            "todo",
        ],
    ),
    (
        "cli",
        "The terminal client's bundle",
        &[],
        &[],
        &[
            "core",
            "terminal",
            "skills",
            "session_search",
            "delegation",
            "code_execution",
            "vision",
            "image_gen",
            "tts",
            "cronjob",
            "kanban",
        ],
    ),
    (
        "gateway",
        "The messaging gateway's bundle",
        &[],
        &[],
        &[
            "core",
            "skills",
            "session_search",
            "vision",
            "image_gen",
            "tts",
            "cronjob",
            "kanban",
            "integrations",
        ],
    ),
    (
        "telegram",
        "Bundle for Telegram chats",
        &[],
        &[],
        &["gateway"],
    ),
    (
        "discord",
        "Bundle for Discord chats",
        &[],
        &[],
        &["gateway"],
    ),
    ("slack", "Bundle for Slack chats", &[], &[], &["gateway"]),
    ("email", "Bundle for email threads", &[], &[], &["gateway"]),
    ("all", "Every tool", &[], &[], &[]),
];

/// Names of the built-in toolsets.
pub fn builtin_names() -> Vec<&'static str> {
    BUILTIN.iter().map(|(name, ..)| *name).collect()
}

fn builtin_tools(
    name: &str,
    registry: &ToolRegistry,
    seen: &mut BTreeSet<String>,
) -> Option<BTreeSet<String>> {
    let (_, _, fixed, families, includes) = BUILTIN.iter().find(|(set, ..)| *set == name)?;
    let mut tools: BTreeSet<String> = fixed.iter().map(|tool| (*tool).to_string()).collect();
    for family in *families {
        tools.extend(
            crate::drivers::family_tool_names(family)
                .into_iter()
                .map(str::to_string),
        );
    }
    let fixed_group: &[&str] = match name {
        "core" => &CORE_TOOL_NAMES,
        "browser" => &BROWSER_TOOL_NAMES,
        "messaging" => &MESSAGING_TOOL_NAMES,
        "desktop" => &DESKTOP_TOOL_NAMES,
        "computer_use" => &COMPUTER_USE_TOOL_NAMES,
        _ => &[],
    };
    tools.extend(fixed_group.iter().map(|tool| (*tool).to_string()));
    match name {
        "all" => tools.extend(registry.list_tools()),
        "safe" => tools.extend(
            registry
                .list_tools()
                .into_iter()
                .filter(|tool| registry.is_read_only(tool) == Some(true)),
        ),
        "browser" => tools.extend(
            registry
                .list_tools()
                .into_iter()
                .filter(|tool| tool.starts_with("browser_")),
        ),
        _ => {}
    }
    for include in *includes {
        if seen.insert((*include).to_string()) {
            tools.extend(builtin_tools(include, registry, seen).unwrap_or_default());
        }
    }
    Some(tools)
}

fn resolve_one(
    name: &str,
    custom: &CustomToolsets,
    registry: &ToolRegistry,
    seen: &mut BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    if !seen.insert(name.to_string()) {
        return Ok(BTreeSet::new());
    }
    if let Some(entries) = custom.get(name) {
        let mut tools = BTreeSet::new();
        for entry in entries {
            if registry.has_tool(entry) {
                tools.insert(entry.clone());
            } else {
                tools.extend(resolve_one(entry, custom, registry, seen)?);
            }
        }
        return Ok(tools);
    }
    if let Some(tools) = builtin_tools(name, registry, seen) {
        return Ok(tools);
    }
    // Any other name stands for the registered tools called NAME or NAME_*.
    let prefix = format!("{name}_");
    let tools: BTreeSet<String> = registry
        .list_tools()
        .into_iter()
        .filter(|tool| tool == name || tool.starts_with(&prefix))
        .collect();
    if !tools.is_empty() {
        return Ok(tools);
    }
    let custom_names: Vec<&str> = custom.keys().map(String::as_str).collect();
    Err(format!(
        "there is no toolset '{name}': it is not in [toolsets]{}, not a built-in toolset ({}) and no tool is named {name} or {name}_*",
        if custom_names.is_empty() {
            String::new()
        } else {
            format!(" ({})", custom_names.join(", "))
        },
        builtin_names().join(", ")
    ))
}

/// The tools `names` select, limited to registered ones. An operator-defined
/// set wins over a built-in of the same name.
pub fn resolve(
    names: &[String],
    custom: &CustomToolsets,
    registry: &ToolRegistry,
) -> Result<BTreeSet<String>, String> {
    let mut tools = BTreeSet::new();
    for name in names {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        tools.extend(resolve_one(name, custom, registry, &mut BTreeSet::new())?);
    }
    tools.retain(|tool| registry.has_tool(tool));
    Ok(tools)
}

/// Split a `-t a,b` value into toolset names.
pub fn parse_list(value: &str) -> Vec<String> {
    value
        .split([',', ' '])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// Every toolset with the registered tools it offers.
pub fn list(custom: &CustomToolsets, registry: &ToolRegistry) -> Vec<Toolset> {
    let mut sets: Vec<Toolset> = BUILTIN
        .iter()
        .filter(|(name, ..)| !custom.contains_key(*name))
        .map(|(name, description, ..)| ((*name).to_string(), (*description).to_string(), false))
        .chain(
            custom
                .keys()
                .map(|name| (name.clone(), "Defined in [toolsets]".to_string(), true)),
        )
        .filter_map(|(name, description, is_custom)| {
            let tools = resolve(std::slice::from_ref(&name), custom, registry).ok()?;
            Some(Toolset {
                name,
                description,
                tools: tools.into_iter().collect(),
                custom: is_custom,
            })
        })
        .collect();
    sets.sort_by(|a, b| a.name.cmp(&b.name));
    sets
}

/// Apply the operator's selection to what `registry` offers. An empty
/// selection restores the default offering.
pub fn apply(
    names: &[String],
    custom: &CustomToolsets,
    registry: &ToolRegistry,
) -> Result<(), String> {
    if names.iter().all(|name| name.trim().is_empty()) {
        registry.set_offered_toolset(None);
        return Ok(());
    }
    let tools = resolve(names, custom, registry)?;
    registry.set_offered_toolset(Some(tools.into_iter().collect()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn builtin_sets_resolve_to_registered_tools() {
        let registry = ToolRegistry::with_default_toolset();
        let custom = BTreeMap::new();
        let files = resolve(&names(&["files"]), &custom, &registry).unwrap();
        assert!(files.contains("read_file") && files.contains("grep"));
        assert!(!files.contains("run_command"));
        let coding = resolve(&names(&["coding"]), &custom, &registry).unwrap();
        assert!(coding.contains("run_command") && coding.contains("read_file"));
        let all = resolve(&names(&["all"]), &custom, &registry).unwrap();
        assert_eq!(all.len(), registry.list_tools().len());
        let safe = resolve(&names(&["safe"]), &custom, &registry).unwrap();
        assert!(safe.contains("read_file") && !safe.contains("write_file"));
        for name in builtin_names() {
            resolve(&names(&[name]), &custom, &registry).unwrap();
        }
    }

    #[test]
    fn every_tool_a_builtin_set_names_is_registered() {
        let registry = ToolRegistry::with_default_toolset();
        for (set, _, fixed, families, _) in BUILTIN {
            for tool in *fixed {
                assert!(
                    registry.has_tool(tool),
                    "toolset {set} names unknown tool {tool}"
                );
            }
            for family in *families {
                assert!(
                    crate::drivers::FAMILIES.iter().any(|f| f.name == *family),
                    "toolset {set} names unknown family {family}"
                );
            }
        }
    }

    #[test]
    fn custom_sets_include_others_and_unknown_names_fail() {
        let registry = ToolRegistry::with_default_toolset();
        let mut custom = BTreeMap::new();
        custom.insert(
            "mine".to_string(),
            vec!["read_file".into(), "web".into(), "mine".into()],
        );
        let mine = resolve(&names(&["mine"]), &custom, &registry).unwrap();
        assert!(mine.contains("read_file") && mine.contains("web_search"));
        custom.insert("broken".to_string(), vec!["no_such_tool".into()]);
        assert!(resolve(&names(&["broken"]), &custom, &registry).is_err());
        let error = resolve(&names(&["nope"]), &custom, &registry).unwrap_err();
        assert!(
            error.contains("no toolset 'nope'") && error.contains("(broken, mine)"),
            "{error}"
        );
        assert!(list(&custom, &registry)
            .iter()
            .any(|set| set.name == "mine" && set.custom));
    }

    #[tokio::test]
    async fn a_selection_decides_what_is_offered_and_clears() {
        let registry = ToolRegistry::with_default_toolset();
        apply(&names(&["files"]), &BTreeMap::new(), &registry).unwrap();
        assert!(registry.offers("read_file"));
        assert!(!registry.offers("web_search"));
        assert!(!registry.offers("run_command"));
        apply(&[], &BTreeMap::new(), &registry).unwrap();
        assert!(registry.offers("web_search"));
        assert_eq!(
            parse_list("web, files terminal"),
            names(&["web", "files", "terminal"])
        );
    }
}
