//! `starlings import <agent>`: bring over another coding agent's skills,
//! memory, instruction files and MCP servers.
//!
//! Everything imported is untrusted until the user enables it:
//! - skills install `Imported`, unsigned, untrusted and **disabled**
//!   (`starlings skill enable NAME`);
//! - memory and instruction files become unverified memory entries with
//!   source `import` (`/memory pin ID` makes one trusted);
//! - MCP servers are written to a separate file the configuration does not
//!   read, with environment variable *names* only (values and credential
//!   files are never read or copied); adding them to `config.toml` enables
//!   them.
//!
//! Project instruction files (`AGENTS.md`, `CLAUDE.md` in the repository)
//! are not imported: Starlings reads them itself at every session start.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kernel::context::{FactCategory, MemoryListFilter, MemoryScope, MemorySource, NewMemory};
use kernel::skills::{SkillBundle, SkillStore};
use serde_json::Value;

const USAGE: &str = "\
Usage:
  starlings import                       Say which agents have something to import
  starlings import <claude-code|codex|openclaw|cursor> [--dry-run] [--secrets] [--sessions]
                   [--home DIR] [--project DIR]

Reads the agent's skills, memory, user-level instruction files and MCP
servers, and converts them. Nothing imported is trusted or switched on until
you enable it: skills install disabled (`starlings skill enable NAME`), memory
entries are unverified (`/memory pin ID`), and MCP servers are written to a
separate file for you to review and add to config.toml.

  --dry-run      Show what would be imported; change nothing
  --secrets      Also keep the provider keys found in the agent's settings and
                 environment files, where `starlings setup` keeps keys (their
                 values are never shown)
  --sessions     Also bring its conversations (claude-code, codex), newest 20;
                 `starlings sessions import` takes --limit
  --home DIR     The home directory to read from (default: yours)
  --project DIR  The project whose memory and settings to read (default: the
                 current directory)";

/// Most memory entries one import writes per source file.
const MAX_ENTRIES_PER_FILE: usize = 200;
/// Longest imported memory entry, in characters.
const MAX_ENTRY_CHARS: usize = 1000;

/// A source agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    ClaudeCode,
    Codex,
    OpenClaw,
    Cursor,
}

impl Source {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "claude-code" | "claude" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "openclaw" => Some(Self::OpenClaw),
            "cursor" => Some(Self::Cursor),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::OpenClaw => "openclaw",
            Self::Cursor => "cursor",
        }
    }
}

/// One file of memory or instructions to import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryFile {
    pub path: PathBuf,
    /// Entries go to the user's profile (true) or to the project.
    pub profile: bool,
    pub kind: FactCategory,
}

/// One MCP server, converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<String>,
    pub url: Option<String>,
    /// Whether the original sent headers (credentials are not copied).
    pub had_headers: bool,
}

/// What was found for a source.
#[derive(Debug, Default)]
pub struct Plan {
    pub skills: Vec<PathBuf>,
    pub memory: Vec<MemoryFile>,
    pub mcp: Vec<McpServer>,
    /// Things seen and deliberately left alone, with the reason.
    pub skipped: Vec<String>,
}

fn skill_dirs(root: &Path) -> Vec<PathBuf> {
    crate::skill_commands::skill_directories(root)
        .into_iter()
        .filter(|dir| dir.parent() == Some(root) || dir.parent() == Some(&root.join("skills")))
        .collect()
}

fn markdown_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("md" | "mdc")
                )
        })
        .collect();
    files.sort();
    files
}

/// Claude Code keeps per-project data under `~/.claude/projects/<slug>`,
/// the slug being the path with every other character turned into `-`.
fn claude_slug(project: &Path) -> String {
    project
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// A server name Starlings accepts: lower-case letters, digits, `-`, `_`,
/// at most 32 characters, no `__`.
fn server_name(name: &str) -> String {
    let mut out: String = name
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let out = out.trim_matches(['_', '-']).to_string();
    let out: String = out.chars().take(32).collect();
    if out.is_empty() {
        "imported".into()
    } else {
        out
    }
}

fn mcp_from_json(servers: &Value) -> Vec<McpServer> {
    let Some(servers) = servers.as_object() else {
        return Vec::new();
    };
    servers
        .iter()
        .map(|(name, server)| McpServer {
            name: server_name(name),
            command: server["command"].as_str().map(str::to_string),
            args: server["args"]
                .as_array()
                .map(|args| {
                    args.iter()
                        .filter_map(|arg| arg.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            env: server["env"]
                .as_object()
                .map(|env| env.keys().cloned().collect())
                .unwrap_or_default(),
            url: server["url"]
                .as_str()
                .or(server["httpUrl"].as_str())
                .map(str::to_string),
            had_headers: server["headers"]
                .as_object()
                .is_some_and(|headers| !headers.is_empty()),
        })
        .collect()
}

fn mcp_from_codex_toml(text: &str) -> Vec<McpServer> {
    let Ok(document) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let Some(servers) = document.get("mcp_servers").and_then(|v| v.as_table()) else {
        return Vec::new();
    };
    servers
        .iter()
        .map(|(name, server)| McpServer {
            name: server_name(name),
            command: server
                .get("command")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            args: server
                .get("args")
                .and_then(|v| v.as_array())
                .map(|args| {
                    args.iter()
                        .filter_map(|arg| arg.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            env: server
                .get("env")
                .and_then(|v| v.as_table())
                .map(|env| env.keys().cloned().collect())
                .unwrap_or_default(),
            url: server
                .get("url")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            had_headers: server.get("http_headers").is_some()
                || server.get("bearer_token_env_var").is_some(),
        })
        .collect()
}

/// Find what `source` has under `home` for `project`. Reads directory
/// listings and the few configuration files that list MCP servers; never a
/// credential file.
pub fn plan(source: Source, home: &Path, project: &Path) -> Plan {
    let mut plan = Plan::default();
    let memory = |path: PathBuf, profile: bool, kind: FactCategory| {
        let found = path.is_file();
        found.then_some(MemoryFile {
            path,
            profile,
            kind,
        })
    };
    let mut memory_files = Vec::new();
    match source {
        Source::ClaudeCode => {
            let root = home.join(".claude");
            plan.skills.extend(skill_dirs(&root.join("skills")));
            plan.skills
                .extend(skill_dirs(&project.join(".claude").join("skills")));
            memory_files.extend(memory(
                root.join("CLAUDE.md"),
                true,
                FactCategory::Instruction,
            ));
            let project_memory = root
                .join("projects")
                .join(claude_slug(project))
                .join("memory");
            for file in markdown_files(&project_memory) {
                memory_files.extend(memory(file, false, FactCategory::Fact));
            }
            if let Some(config) = read_json(&home.join(".claude.json")) {
                plan.mcp.extend(mcp_from_json(&config["mcpServers"]));
                // Projects are keyed by path; on Windows with `/` separators.
                let native = project.to_string_lossy().into_owned();
                let mut keys = vec![native.replace('\\', "/"), native];
                keys.dedup();
                for key in keys {
                    plan.mcp.extend(mcp_from_json(
                        &config["projects"][key.as_str()]["mcpServers"],
                    ));
                }
            }
            if let Some(config) = read_json(&project.join(".mcp.json")) {
                plan.mcp.extend(mcp_from_json(&config["mcpServers"]));
            }
        }
        Source::Codex => {
            let root = home.join(".codex");
            plan.skills.extend(skill_dirs(&root.join("skills")));
            plan.skills
                .extend(skill_dirs(&home.join(".agents").join("skills")));
            memory_files.extend(memory(
                root.join("AGENTS.md"),
                true,
                FactCategory::Instruction,
            ));
            for file in markdown_files(&root.join("memories")) {
                memory_files.extend(memory(file, true, FactCategory::Fact));
            }
            if let Ok(text) = std::fs::read_to_string(root.join("config.toml")) {
                plan.mcp.extend(mcp_from_codex_toml(&text));
            }
            if root.join("memories_1.sqlite").is_file() {
                plan.skipped.push(
                    "~/.codex/memories_1.sqlite: the memory database's format is not documented; not read"
                        .into(),
                );
            }
        }
        Source::OpenClaw => {
            let root = [".openclaw", ".clawdbot", ".moltbot"]
                .iter()
                .map(|dir| home.join(dir))
                .find(|dir| dir.is_dir())
                .unwrap_or_else(|| home.join(".openclaw"));
            let workspace = root.join("workspace");
            plan.skills.extend(skill_dirs(&root.join("skills")));
            plan.skills.extend(skill_dirs(&workspace.join("skills")));
            for (file, kind) in [
                ("USER.md", FactCategory::Preference),
                ("AGENTS.md", FactCategory::Instruction),
                ("SOUL.md", FactCategory::Instruction),
                ("MEMORY.md", FactCategory::Fact),
            ] {
                memory_files.extend(memory(workspace.join(file), true, kind));
            }
            for file in markdown_files(&workspace.join("memory")) {
                memory_files.extend(memory(file, true, FactCategory::Fact));
            }
            if let Some(config) = read_json(&root.join("openclaw.json")) {
                plan.mcp.extend(mcp_from_json(&config["mcpServers"]));
                plan.mcp.extend(mcp_from_json(&config["mcp"]["servers"]));
            }
            if root.join(".env").is_file() {
                plan.skipped
                    .push("OpenClaw .env: holds credentials; not read".into());
            }
        }
        Source::Cursor => {
            plan.skills
                .extend(skill_dirs(&home.join(".cursor").join("skills")));
            plan.skills
                .extend(skill_dirs(&project.join(".cursor").join("skills")));
            for file in markdown_files(&project.join(".cursor").join("rules")) {
                memory_files.extend(memory(file, false, FactCategory::Instruction));
            }
            memory_files.extend(memory(
                project.join(".cursorrules"),
                false,
                FactCategory::Instruction,
            ));
            for path in [
                home.join(".cursor").join("mcp.json"),
                project.join(".cursor").join("mcp.json"),
            ] {
                if let Some(config) = read_json(&path) {
                    plan.mcp.extend(mcp_from_json(&config["mcpServers"]));
                }
            }
        }
    }
    plan.memory = memory_files;
    for name in ["AGENTS.md", "CLAUDE.md"] {
        if project.join(name).is_file() {
            plan.skipped.push(format!(
                "{name} in the project: Starlings reads it at every session start"
            ));
        }
    }
    let mut seen = BTreeSet::new();
    plan.mcp.retain(|server| seen.insert(server.name.clone()));
    plan
}

/// Split a Markdown memory or instruction file into entries: bullets and
/// paragraphs, without front matter and headings.
pub fn entries(text: &str) -> Vec<String> {
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            body = rest[end + 4..].trim_start_matches(['-', '\n']);
        }
    }
    fn flush(current: &mut String, out: &mut Vec<String>) {
        let entry = current.split_whitespace().collect::<Vec<_>>().join(" ");
        if entry.chars().count() >= 12 {
            out.push(entry.chars().take(MAX_ENTRY_CHARS).collect());
        }
        current.clear();
    }
    let mut out = Vec::new();
    let mut current = String::new();
    for line in body.lines() {
        let trimmed = line.trim();
        let bullet = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| {
                let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
                (digits > 0)
                    .then(|| trimmed[digits..].strip_prefix(". "))
                    .flatten()
            });
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("```") {
            flush(&mut current, &mut out);
        } else if let Some(item) = bullet {
            flush(&mut current, &mut out);
            current.push_str(item);
        } else {
            current.push(' ');
            current.push_str(trimmed);
        }
    }
    flush(&mut current, &mut out);
    out.truncate(MAX_ENTRIES_PER_FILE);
    out
}

/// The MCP servers as `[[mcp.servers]]` tables for `config.toml`, each with
/// a comment on what was left out.
pub fn mcp_toml(source: Source, servers: &[McpServer]) -> String {
    let quote = |text: &str| toml::Value::String(text.to_string()).to_string();
    let list = |items: &[String]| {
        format!(
            "[{}]",
            items
                .iter()
                .map(|item| quote(item))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let mut out = format!(
        "# MCP servers imported from {} by `starlings import`. Nothing here is\n# active: review each one, then copy it into config.toml to enable it.\n# Environment variables are listed by name; their values were not copied.\n",
        source.label()
    );
    for server in servers {
        out.push_str("\n[[mcp.servers]]\n");
        out.push_str(&format!("name = {}\n", quote(&server.name)));
        match (&server.command, &server.url) {
            (Some(command), _) => {
                out.push_str(&format!("command = {}\n", quote(command)));
                out.push_str(&format!("args = {}\n", list(&server.args)));
                if !server.env.is_empty() {
                    out.push_str(&format!("env = {}\n", list(&server.env)));
                }
            }
            (None, Some(url)) => {
                out.push_str("transport = \"http\"\n");
                out.push_str(&format!("url = {}\n", quote(url)));
                if let Some(host) = url
                    .split("://")
                    .nth(1)
                    .and_then(|rest| rest.split(['/', ':']).next())
                {
                    out.push_str(&format!("allowed_hosts = {}\n", list(&[host.to_string()])));
                }
                if server.had_headers {
                    out.push_str("# The original sent headers (credentials were not copied): set bearer_token_env.\n");
                }
            }
            (None, None) => out.push_str("# No command or URL was found for this server.\n"),
        }
    }
    out
}

struct Options {
    source: Source,
    dry_run: bool,
    secrets: bool,
    sessions: bool,
    home: PathBuf,
    project: PathBuf,
}

fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut source = None;
    let (mut dry_run, mut secrets, mut sessions) = (false, false, false);
    let mut home = dirs::home_dir();
    let mut project = std::env::current_dir().ok();
    let mut iterator = arguments.iter();
    while let Some(argument) = iterator.next() {
        match argument.as_str() {
            "--dry-run" => dry_run = true,
            "--secrets" | "--migrate-secrets" => secrets = true,
            "--sessions" => sessions = true,
            "--home" => home = iterator.next().map(PathBuf::from),
            "--project" => project = iterator.next().map(PathBuf::from),
            name if source.is_none() && !name.starts_with('-') => {
                source = Some(Source::parse(name).ok_or_else(|| format!("unknown agent `{name}`"))?)
            }
            other => return Err(format!("unexpected argument `{other}`")),
        }
    }
    Ok(Options {
        source: source.ok_or("name the agent to import from")?,
        dry_run,
        secrets,
        sessions,
        home: home.ok_or("no home directory")?,
        project: project.ok_or("no current directory")?,
    })
}

fn display(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Run `starlings import`; returns the exit status.
pub async fn run(arguments: &[String]) -> i32 {
    if arguments.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return 0;
    }
    if arguments.is_empty() {
        // No agent named: say where there is something to import.
        let project = std::env::current_dir().unwrap_or_default();
        if let Some(home) = dirs::home_dir() {
            for line in found_agents(&home, &project) {
                println!("{line}");
            }
            return 0;
        }
    }
    let options = match parse(arguments) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("starlings import: {message}\n\n{USAGE}");
            return 2;
        }
    };
    let imported = match import(&options).await {
        Ok(mut lines) if options.sessions => import_sessions(&options).await.map(|more| {
            lines.extend(more);
            lines
        }),
        other => other,
    };
    match imported {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            0
        }
        Err(message) => {
            eprintln!("starlings import: {message}");
            1
        }
    }
}

async fn import(options: &Options) -> Result<Vec<String>, String> {
    let plan = plan(options.source, &options.home, &options.project);
    let label = options.source.label();
    let mut lines = vec![format!(
        "Importing from {label}{}:",
        if options.dry_run { " (dry run)" } else { "" }
    )];
    if plan.skills.is_empty() && plan.memory.is_empty() && plan.mcp.is_empty() {
        lines.push("  nothing found to import".into());
    }
    if options.dry_run {
        for skill in &plan.skills {
            lines.push(format!("  skill   {}", display(skill, &options.home)));
        }
        for file in &plan.memory {
            let text = std::fs::read_to_string(&file.path).unwrap_or_default();
            lines.push(format!(
                "  memory  {} -> {} {} entries",
                display(&file.path, &options.home),
                entries(&text).len(),
                if file.profile { "profile" } else { "project" }
            ));
        }
        for server in &plan.mcp {
            lines.push(format!("  mcp     {}", server.name));
        }
        lines.extend(
            plan.skipped
                .iter()
                .map(|reason| format!("  skipped {reason}")),
        );
        if options.secrets {
            for (provider, variable, _) in secrets(options.source, &options.home) {
                lines.push(format!("  key     {variable} (for {provider})"));
            }
        }
        return Ok(lines);
    }

    let config = kernel::config::Config::try_load().map_err(|error| error.to_string())?;
    let kernel = kernel::AgentKernelImpl::from_config(&config).map_err(|error| {
        format!(
            "cannot open the data directory {} (is a Starlings process using it?): {error}",
            config.data_dir.display()
        )
    })?;
    let tenant = kernel::context::DEFAULT_TENANT;

    let store = SkillStore::from_store(kernel.context_manager.clone());
    for directory in &plan.skills {
        let shown = display(directory, &options.home);
        match SkillBundle::from_dir(directory)
            .and_then(|bundle| store.install_imported(tenant, &bundle))
        {
            Ok(record) if record.enabled => {
                lines.push(format!("  skill   {} (enabled, untrusted)", record.name))
            }
            Ok(record) => lines.push(format!(
                "  skill   {} (disabled; `starlings skill enable {}`)",
                record.name, record.name
            )),
            Err(error) => lines.push(format!("  skill   {shown}: not imported: {error}")),
        }
    }

    if !plan.memory.is_empty() {
        let owner = kernel
            .create_agent_full(kernel::AgentConfig {
                name: format!("import-{label}"),
                task: format!("memory imported from {label}"),
                llm_provider: config.llm_provider.clone(),
                permission_profile: "read-only".into(),
                priority: kernel::Priority::default(),
                sandbox_config: None,
            })
            .await
            .map_err(|error| error.to_string())?
            .id;
        let project_key = kernel::context::review::workspace_project_key(&options.project);
        kernel
            .context_manager
            .set_memory_project(owner, Some(&project_key))
            .map_err(|error| error.to_string())?;
        let memory = &kernel.context_manager;
        let mut known: BTreeSet<String> = memory
            .list_memory(owner, &MemoryListFilter::default())
            .map_err(|error| error.to_string())?
            .iter()
            .map(|fact| fact.content.to_lowercase())
            .collect();
        for file in &plan.memory {
            let text = std::fs::read_to_string(&file.path).map_err(|error| error.to_string())?;
            let shown = display(&file.path, &options.home);
            let scope = if file.profile {
                MemoryScope::Global
            } else {
                MemoryScope::Project(project_key.clone())
            };
            let mut written = 0;
            let scan = config.security.injection_scan;
            for entry in entries(&text) {
                if !known.insert(entry.to_lowercase()) {
                    continue;
                }
                let found = match scan {
                    kernel::injection_scan::ScanAction::Off => Vec::new(),
                    _ => kernel::injection_scan::scan(&entry),
                };
                if !found.is_empty() {
                    let skipped = scan == kernel::injection_scan::ScanAction::Block;
                    lines.push(format!(
                        "  memory  {shown}: possible prompt injection ({}){}",
                        found.join("; "),
                        if skipped { ": entry skipped" } else { "" }
                    ));
                    if skipped {
                        continue;
                    }
                }
                let mut new = NewMemory::unverified(
                    entry,
                    file.kind.clone(),
                    scope.clone(),
                    MemorySource::Import {
                        origin: Some(format!("{label} {shown}")),
                    },
                );
                new.confidence = Some(50);
                memory
                    .remember(owner, new)
                    .await
                    .map_err(|error| error.to_string())?;
                written += 1;
            }
            lines.push(format!(
                "  memory  {shown}: {written} unverified {} entries (`/memory pin ID` to trust one)",
                if file.profile { "profile" } else { "project" }
            ));
        }
    }

    if !plan.mcp.is_empty() {
        let directory = kernel::config::config_file_path()
            .parent()
            .map(|parent| parent.join("imports"))
            .ok_or("no configuration directory")?;
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let path = directory.join(format!("{label}-mcp.toml"));
        std::fs::write(&path, mcp_toml(options.source, &plan.mcp))
            .map_err(|error| error.to_string())?;
        lines.push(format!(
            "  mcp     {} servers written to {} (not active: review them and copy into config.toml)",
            plan.mcp.len(),
            path.display()
        ));
    }
    lines.extend(
        plan.skipped
            .iter()
            .map(|reason| format!("  skipped {reason}")),
    );
    if options.secrets {
        for (provider, variable, key) in secrets(options.source, &options.home) {
            match crate::credentials::store(provider, &key) {
                Ok(location) => lines.push(format!(
                    "  key     {variable} kept for {provider} in {location}"
                )),
                Err(error) => lines.push(format!("  key     {variable} was not kept: {error}")),
            }
        }
    }
    Ok(lines)
}

/// `--sessions`: the agent's conversations as saved conversations here.
async fn import_sessions(options: &Options) -> Result<Vec<String>, String> {
    let label = options.source.label();
    if !matches!(options.source, Source::ClaudeCode | Source::Codex) {
        return Ok(vec![format!(
            "  skipped conversations: {label} has no transcript files this can read"
        )]);
    }
    let mut lines = vec!["  conversations:".to_string()];
    let files = crate::sessions_cmd::transcript_files(label, &options.home)?;
    let store = if options.dry_run {
        None
    } else {
        Some(crate::sessions_cmd::Store::open()?)
    };
    for path in files.into_iter().take(20) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (messages, directory) = crate::sessions_cmd::transcript(&text);
        let Some(first) = messages.iter().find(|message| message.role == "user") else {
            continue;
        };
        let title: String = first
            .content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect();
        match &store {
            Some(store) => {
                let thread = store
                    .import(
                        &title,
                        label,
                        &options.project,
                        directory.as_deref(),
                        &messages,
                    )
                    .await?;
                lines.push(format!(
                    "    {}  {} messages  {title}",
                    &thread.to_string()[..8],
                    messages.len()
                ));
            }
            None => lines.push(format!("    {} messages  {title}", messages.len())),
        }
    }
    Ok(lines)
}

/// The files of `source` that may hold provider keys: settings with an
/// `env` table and `KEY=value` environment files.
fn secret_files(source: Source, home: &Path) -> Vec<PathBuf> {
    match source {
        Source::ClaudeCode => vec![
            home.join(".claude/settings.json"),
            home.join(".claude/settings.local.json"),
        ],
        Source::Codex => vec![home.join(".codex/auth.json"), home.join(".codex/.env")],
        Source::OpenClaw => vec![
            home.join(".openclaw/.env"),
            home.join(".openclaw/openclaw.json"),
        ],
        Source::Cursor => vec![home.join(".cursor/.env")],
    }
}

/// Provider keys in `source`'s settings: (provider, variable name, key),
/// one per provider, for the variables the provider catalog knows.
pub fn secrets(source: Source, home: &Path) -> Vec<(&'static str, &'static str, String)> {
    let mut found: Vec<(&'static str, &'static str, String)> = Vec::new();
    for path in secret_files(source, home) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut pairs: Vec<(String, String)> = Vec::new();
        match serde_json::from_str::<Value>(&text) {
            Ok(value) => {
                for table in [&value, &value["env"]] {
                    for (name, value) in table.as_object().into_iter().flatten() {
                        if let Some(value) = value.as_str() {
                            pairs.push((name.clone(), value.to_string()));
                        }
                    }
                }
            }
            Err(_) => {
                for line in text.lines() {
                    let line = line.trim().trim_start_matches("export ");
                    if let Some((name, value)) = line.split_once('=') {
                        pairs.push((
                            name.trim().to_string(),
                            value.trim().trim_matches(['"', '\'']).to_string(),
                        ));
                    }
                }
            }
        }
        for known in crate::providers::KNOWN_PROVIDERS.iter() {
            if found.iter().any(|(provider, _, _)| *provider == known.id) {
                continue;
            }
            if let Some((variable, key)) = known.key_env.iter().find_map(|variable| {
                pairs
                    .iter()
                    .find(|(name, value)| name == variable && value.len() >= 8)
                    .map(|(_, value)| (*variable, value.clone()))
            }) {
                found.push((known.id, variable, key));
            }
        }
    }
    found
}

/// One line per agent that has something to import.
pub fn found_agents(home: &Path, project: &Path) -> Vec<String> {
    let mut lines: Vec<String> = detected(home, project)
        .into_iter()
        .map(|(_, line)| line)
        .collect();
    if lines.is_empty() {
        lines.push(
            "No other agent's files were found (claude-code, codex, openclaw, cursor).".into(),
        );
    } else {
        lines.push(
            "Import one with: starlings import <AGENT> [--dry-run] [--secrets] [--sessions]  (all of them: starlings migrate)".into(),
        );
    }
    lines
}

/// The agents with something to import under `home` and `project`, each
/// with a line saying what.
fn detected(home: &Path, project: &Path) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    for source in [
        Source::ClaudeCode,
        Source::Codex,
        Source::OpenClaw,
        Source::Cursor,
    ] {
        let plan = plan(source, home, project);
        let keys = secrets(source, home).len();
        let conversations = crate::sessions_cmd::transcript_files(source.label(), home)
            .map_or(0, |files| files.len());
        if plan.skills.is_empty()
            && plan.memory.is_empty()
            && plan.mcp.is_empty()
            && keys == 0
            && conversations == 0
        {
            continue;
        }
        found.push((
            source.label(),
            format!(
                "{:<12} {} skill(s), {} memory file(s), {} MCP server(s), {keys} key(s), {conversations} conversation(s)",
                source.label(),
                plan.skills.len(),
                plan.memory.len(),
                plan.mcp.len()
            ),
        ));
    }
    found
}

/// The `starlings import` argument lists `starlings migrate ARGS` runs: the
/// named agent, or every agent found under `--home` / `--project` (default:
/// the home and current directories), each with the same options.
pub fn migrate_plan(arguments: &[String]) -> Result<Vec<Vec<String>>, String> {
    if arguments
        .first()
        .is_some_and(|first| Source::parse(first).is_some())
    {
        return Ok(vec![arguments.to_vec()]);
    }
    let value = |name: &str| {
        arguments
            .iter()
            .position(|argument| argument == name)
            .and_then(|index| arguments.get(index + 1))
            .map(PathBuf::from)
    };
    let home = value("--home")
        .or_else(dirs::home_dir)
        .ok_or("no home directory")?;
    let project = value("--project")
        .or_else(|| std::env::current_dir().ok())
        .ok_or("no current directory")?;
    Ok(detected(&home, &project)
        .into_iter()
        .map(|(label, _)| {
            std::iter::once(label.to_string())
                .chain(arguments.iter().cloned())
                .collect()
        })
        .collect())
}

/// `starlings migrate [AGENT] [OPTIONS]`: import from every agent found
/// (or the one named), with `starlings import`'s options.
pub async fn migrate(arguments: &[String]) -> i32 {
    if arguments.iter().any(|a| a == "--help" || a == "-h") {
        println!("Usage:\n  starlings migrate [AGENT] [--dry-run] [--secrets] [--sessions] [--home DIR] [--project DIR]\n\nFind Claude Code, Codex CLI, OpenClaw and Cursor setups and import each\n(skills, memory, instruction files, MCP servers; keys with --secrets,\nconversations with --sessions). Everything imported starts untrusted.\n\n{USAGE}");
        return 0;
    }
    let runs = match migrate_plan(arguments) {
        Ok(runs) => runs,
        Err(message) => {
            eprintln!("starlings migrate: {message}");
            return 1;
        }
    };
    if runs.is_empty() {
        println!("No other agent's files were found (claude-code, codex, openclaw, cursor).");
        return 0;
    }
    let mut status = 0;
    for run_arguments in runs {
        println!("== {}", run_arguments[0]);
        status = status.max(Box::pin(run(&run_arguments)).await);
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn markdown_becomes_entries_without_front_matter_or_headings() {
        let text = "---\nname: x\ntype: user\n---\n# Title\n\n- Prefers short answers.\n- Uses tabs, not\n  spaces, for indentation.\n\nA paragraph that spans\ntwo lines here.\n\n```\ncode\n```\n1. Run tests first always.\n";
        assert_eq!(
            entries(text),
            [
                "Prefers short answers.",
                "Uses tabs, not spaces, for indentation.",
                "A paragraph that spans two lines here.",
                "code",
                "Run tests first always."
            ]
            .iter()
            .filter(|entry| entry.len() >= 12)
            .map(|entry| entry.to_string())
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn claude_code_plan_reads_skills_memory_instructions_and_mcp_without_secrets() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let (home, project) = (home.path(), project.path());
        write(
            &home.join(".claude/skills/tidy/SKILL.md"),
            "---\nname: tidy\ndescription: Tidy up.\n---\nSteps.\n",
        );
        write(
            &home.join(".claude/CLAUDE.md"),
            "- Answer briefly, always.\n",
        );
        write(
            &home
                .join(".claude/projects")
                .join(claude_slug(project))
                .join("memory/build.md"),
            "- The build uses make release.\n",
        );
        write(
            &home.join(".claude.json"),
            r#"{"userID":"secret","mcpServers":{"GitHub Tools":{"command":"npx","args":["-y","gh-mcp"],"env":{"GITHUB_TOKEN":"ghp_secret"}}},"projects":{}}"#,
        );
        write(
            &project.join(".mcp.json"),
            r#"{"mcpServers":{"docs":{"type":"http","url":"https://docs.example.com/mcp","headers":{"Authorization":"Bearer x"}}}}"#,
        );
        write(&project.join("CLAUDE.md"), "Project rules.\n");

        let plan = plan(Source::ClaudeCode, home, project);
        assert_eq!(plan.skills.len(), 1);
        assert_eq!(plan.memory.len(), 2);
        assert!(plan
            .memory
            .iter()
            .any(|file| file.profile && file.kind == FactCategory::Instruction));
        assert!(plan.memory.iter().any(|file| !file.profile));
        assert_eq!(plan.mcp.len(), 2);
        assert!(plan
            .skipped
            .iter()
            .any(|reason| reason.starts_with("CLAUDE.md")));
        let toml = mcp_toml(Source::ClaudeCode, &plan.mcp);
        assert!(toml.contains("name = \"github_tools\""), "{toml}");
        assert!(toml.contains("env = [\"GITHUB_TOKEN\"]"));
        assert!(!toml.contains("ghp_secret") && !toml.contains("Bearer"));
        assert!(toml.contains("allowed_hosts = [\"docs.example.com\"]"));
        let parsed: toml::Table = toml.parse().unwrap();
        let servers = parsed["mcp"]["servers"].as_array().unwrap();
        assert_eq!(servers.len(), 2);
    }

    #[test]
    fn keys_are_found_in_settings_and_environment_files_by_their_variable_names() {
        let home = tempfile::tempdir().unwrap();
        write(
            &home.path().join(".claude/settings.json"),
            r#"{"env": {"ANTHROPIC_API_KEY": "sk-ant-fixture-key", "EDITOR": "vi"}}"#,
        );
        write(
            &home.path().join(".codex/.env"),
            "export OPENAI_API_KEY=\"sk-fixture-openai\"\nOTHER=1\n",
        );
        let found = secrets(Source::ClaudeCode, home.path());
        assert_eq!(
            found,
            [(
                "anthropic",
                "ANTHROPIC_API_KEY",
                "sk-ant-fixture-key".to_string()
            )]
        );
        let found = secrets(Source::Codex, home.path());
        assert_eq!(found[0].0, "openai");
        assert_eq!(found[0].2, "sk-fixture-openai");
        assert!(secrets(Source::Cursor, home.path()).is_empty());
        let lines = found_agents(home.path(), home.path());
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("claude-code") && line.contains("1 key(s)")),
            "{lines:?}"
        );
    }

    #[test]
    fn codex_and_cursor_plans_find_their_files() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let (home, project) = (home.path(), project.path());
        write(
            &home.join(".codex/AGENTS.md"),
            "- Prefer small commits always.\n",
        );
        write(
            &home.join(".codex/config.toml"),
            "[mcp_servers.search]\ncommand = \"search-mcp\"\nargs = [\"--stdio\"]\nenv = { API_KEY = \"k\" }\n",
        );
        let codex = plan(Source::Codex, home, project);
        assert_eq!(codex.memory.len(), 1);
        assert_eq!(codex.mcp[0].env, ["API_KEY"]);
        write(
            &project.join(".cursor/rules/style.mdc"),
            "---\ndescription: style\n---\n- Use the logger, never print.\n",
        );
        write(
            &project.join(".cursor/mcp.json"),
            r#"{"mcpServers":{"db":{"command":"db-mcp"}}}"#,
        );
        let cursor = plan(Source::Cursor, home, project);
        assert_eq!(cursor.memory.len(), 1);
        assert!(!cursor.memory[0].profile);
        assert_eq!(cursor.mcp[0].name, "db");
    }

    #[test]
    fn migrate_imports_every_agent_found_with_the_same_options() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".codex")).unwrap();
        std::fs::write(
            home.path().join(".codex/AGENTS.md"),
            "Prefer small commits.",
        )
        .unwrap();
        let skill = home.path().join(".claude/skills/review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: review\ndescription: review code\n---\nRead the diff.",
        )
        .unwrap();
        let arguments: Vec<String> = [
            "--dry-run",
            "--home",
            home.path().to_str().unwrap(),
            "--project",
            project.path().to_str().unwrap(),
        ]
        .iter()
        .map(|word| word.to_string())
        .collect();
        let runs = migrate_plan(&arguments).unwrap();
        let agents: Vec<&str> = runs.iter().map(|run| run[0].as_str()).collect();
        assert_eq!(agents, ["claude-code", "codex"]);
        assert!(runs.iter().all(|run| run[1..] == arguments[..]));
        let named: Vec<String> = vec!["cursor".into(), "--dry-run".into()];
        assert_eq!(migrate_plan(&named).unwrap(), vec![named.clone()]);
    }
}
