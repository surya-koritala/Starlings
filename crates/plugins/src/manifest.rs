//! `plugin.toml`: what a plugin is, how it is started and what it adds.

use std::path::{Path, PathBuf};

use kernel::hooks::{HookEvent, HookSpec};
use kernel::mcp::{McpServerConfig, McpTransport};
use kernel::tools::ApprovalPolicy;
use serde::{Deserialize, Serialize};

/// File name of a plugin's manifest, at the top of its directory.
pub const MANIFEST_FILE: &str = "plugin.toml";
/// Placeholder for the plugin's own directory in `command`, `args` and hook
/// commands.
pub const PLUGIN_DIR_PLACEHOLDER: &str = "{plugin_dir}";

/// What a plugin adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    /// Tools agents can call (through the syscall gate).
    Tools,
    /// Slash commands of the interactive clients.
    Commands,
    /// Hooks around tool calls and turns.
    Hooks,
    /// A model provider.
    Provider,
    /// A chat platform of the gateway.
    Platform,
    /// An external memory provider.
    Memory,
    /// Text to speech and speech to text.
    Voice,
    /// Skills shipped in the plugin's `skills/` directory.
    Skills,
    /// Pages of the web dashboard (`[[pages]]`).
    Pages,
    /// A context engine: writes compaction summaries and may assemble the
    /// prompt (`[context_engine]`).
    Context,
    /// A delegation backend sub-agents run on (`[delegation]`).
    Delegation,
}

impl PluginKind {
    /// Every kind, in listing order.
    pub const ALL: [Self; 11] = [
        Self::Tools,
        Self::Commands,
        Self::Hooks,
        Self::Provider,
        Self::Platform,
        Self::Memory,
        Self::Voice,
        Self::Skills,
        Self::Pages,
        Self::Context,
        Self::Delegation,
    ];

    /// The name used in manifests, indexes and listings.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tools => "tools",
            Self::Commands => "commands",
            Self::Hooks => "hooks",
            Self::Provider => "provider",
            Self::Platform => "platform",
            Self::Memory => "memory",
            Self::Voice => "voice",
            Self::Skills => "skills",
            Self::Pages => "pages",
            Self::Context => "context",
            Self::Delegation => "delegation",
        }
    }

    /// The kind called `name`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }
}

/// Which protocol the plugin's program speaks on standard input and output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginProtocol {
    /// MCP plus the `starlings/` extension methods (the default).
    #[default]
    Starlings,
    /// A plain MCP server: tools only.
    Mcp,
}

/// `[run]`: the program of a plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunSpec {
    /// A program on the sandbox `PATH`, a path relative to the plugin
    /// directory (`./bin/tool`), or a string that starts with
    /// `{plugin_dir}`.
    pub command: String,
    /// Arguments, passed verbatim; `{plugin_dir}` is replaced.
    pub args: Vec<String>,
    /// Names of environment variables the program receives.
    pub env: Vec<String>,
    /// Hosts the program may reach. Empty: no network.
    pub allowed_hosts: Vec<String>,
    /// Ports reachable on those hosts; empty means 80 and 443.
    pub allowed_ports: Vec<u16>,
    /// Further host paths the program may read.
    pub readonly_paths: Vec<PathBuf>,
    /// Memory budget in MiB.
    pub memory_mb: Option<u64>,
    /// Approval each tool that changes something needs; unset keeps the
    /// default of MCP servers.
    pub approval: Option<ApprovalPolicy>,
    /// Treat tools the program marks read-only as read-only.
    pub trust_read_only_hints: bool,
    /// Instead of a program: the URL of a remote MCP server (tools only).
    pub url: Option<String>,
    /// For `url`: the variable that holds its bearer token.
    pub bearer_token_env: Option<String>,
}

/// One `[[commands]]` entry: a slash command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    /// Name without the slash: lower-case letters, digits and `-`.
    pub name: String,
    /// One line for `/help`.
    #[serde(default)]
    pub description: String,
    /// A prompt template: the command becomes a turn with this text,
    /// `{args}` replaced by what followed the command. Absent: the
    /// plugin's program is asked (`starlings/command/run`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// One `[[hooks]]` entry; see `docs/HOOKS.md` for what a hook program reads
/// and writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginHook {
    /// When it runs.
    pub event: HookEvent,
    /// Tool-name matcher for tool events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Program and arguments; `{plugin_dir}` is replaced.
    pub command: Vec<String>,
    /// Wall-clock limit in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// A `pre_tool_use` or `post_tool_use` hook that may reply with changed
    /// arguments or a changed result (docs/HOOKS.md, "Rewriting calls").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewrite: bool,
}

/// `[provider]`: a model provider, selected with `llm_provider =
/// "plugin:<plugin name>"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderSpec {
    /// Models it serves; the first is the default.
    pub models: Vec<String>,
    /// Context window of those models, in tokens.
    pub context_window: Option<u32>,
    /// Whether it accepts tool definitions and returns tool calls.
    pub tools: bool,
}

/// `[platform]`: a chat platform of the gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlatformSpec {
    /// Whether sent messages can be edited.
    pub edits: bool,
    /// Whether messages can carry buttons.
    pub buttons: bool,
    /// Longest message text, in bytes.
    pub max_len: usize,
}

impl Default for PlatformSpec {
    fn default() -> Self {
        Self {
            edits: false,
            buttons: false,
            max_len: 4000,
        }
    }
}

/// `[memory]`: the plugin is an external memory provider, selected with
/// `[external_memory] provider = "plugin:<plugin name>"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemorySpec {
    /// One line saying what it remembers and where.
    pub description: String,
}

/// `[voice]`: the plugin speaks and/or transcribes, selected with
/// `[voice.tts] provider = "plugin:<plugin name>"` and `[voice.stt]
/// provider = "plugin:<plugin name>"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceSpec {
    /// It answers `starlings/voice/speak`.
    pub tts: bool,
    /// It answers `starlings/voice/transcribe`.
    pub stt: bool,
    /// Longest text of one speak request, in characters.
    pub max_chars: usize,
    /// Seconds one request may take.
    pub timeout_secs: u64,
}

impl Default for VoiceSpec {
    fn default() -> Self {
        Self {
            tts: true,
            stt: true,
            max_chars: 4000,
            timeout_secs: 120,
        }
    }
}

/// One `[[pages]]` entry: a page of the web dashboard, an HTML file of the
/// plugin served in a sandbox (no scripts' access to the dashboard).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageSpec {
    /// Name in the page's address: lower-case letters, digits and `-`.
    pub name: String,
    /// Title in the dashboard's list of pages.
    pub title: String,
    /// The HTML file, relative to the plugin directory.
    pub file: String,
}

/// `[context_engine]`: the plugin writes the summary of a compacted span
/// (`starlings/context/compact`) and, with `assemble`, may rewrite the
/// messages of each model call (`starlings/context/assemble`). Selected with
/// `[context] engine = "plugin:<name>"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextEngineSpec {
    pub compact: bool,
    pub assemble: bool,
}

impl Default for ContextEngineSpec {
    fn default() -> Self {
        Self {
            compact: true,
            assemble: false,
        }
    }
}

/// One `[[idle_tasks]]` entry: work the program does when asked
/// (`starlings/idle/run`) at most every `every_minutes`, while the gateway
/// runs or by `starlings plugin idle-tasks run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleTaskSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_idle_minutes")]
    pub every_minutes: u64,
}

fn default_idle_minutes() -> u64 {
    60
}

/// A plugin's manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// 1 to 32 bytes: lower-case letters, digits, `-` and single `_`,
    /// starting with a letter or digit. Tools appear as
    /// `mcp__<name>__<tool>`.
    pub name: String,
    /// Semantic version.
    pub version: String,
    /// One line.
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// What it adds. Left out, it is derived from the sections present.
    #[serde(default)]
    pub kinds: Vec<PluginKind>,
    #[serde(default)]
    pub protocol: PluginProtocol,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<CommandSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<PluginHook>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<PlatformSpec>,
    /// `[memory]`: present (even empty) when the plugin is a memory provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemorySpec>,
    /// `[voice]`: present when the plugin is a voice provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<VoiceSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<PageSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_engine: Option<ContextEngineSpec>,
    /// `[delegation]`: a backend sub-agents run on, selected with
    /// `[delegation] backend = "plugin:<name>"`; the same methods as a
    /// provider (`starlings/provider/complete`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<ProviderSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idle_tasks: Vec<IdleTaskSpec>,
}

/// Whether `name` can name a plugin (the rule of MCP server names).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && !name.contains("__")
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn valid_command_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl PluginManifest {
    /// Parse and check a manifest.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut manifest: Self =
            toml::from_str(text).map_err(|error| format!("invalid {MANIFEST_FILE}: {error}"))?;
        manifest.normalize()?;
        Ok(manifest)
    }

    /// Read and check the manifest of the plugin in `directory`.
    pub fn load(directory: &Path) -> Result<Self, String> {
        let path = directory.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut manifest = Self::parse(&text)?;
        if directory.join("skills").is_dir() && !manifest.kinds.contains(&PluginKind::Skills) {
            manifest.kinds.push(PluginKind::Skills);
            manifest.kinds.sort();
        }
        Ok(manifest)
    }

    fn normalize(&mut self) -> Result<(), String> {
        if !valid_name(&self.name) {
            return Err(format!(
                "plugin name '{}' must be 1 to 32 lower-case letters, digits, '-' or single '_'",
                self.name
            ));
        }
        semver::Version::parse(&self.version).map_err(|_| {
            format!(
                "plugin version '{}' is not a semantic version (for example 1.0.0)",
                self.version
            )
        })?;
        if self.description.contains('\n') || self.description.len() > 300 {
            return Err("the description must be one line of at most 300 bytes".into());
        }
        let runs = self.run.as_ref().is_some_and(|run| !run.command.is_empty());
        let remote = self.run.as_ref().is_some_and(|run| run.url.is_some());
        if runs && remote {
            return Err("[run] takes either `command` or `url`, not both".into());
        }
        if self.run.is_some() && !runs && !remote {
            return Err("[run] needs `command` (a program) or `url` (a remote MCP server)".into());
        }
        let extension = runs && self.protocol == PluginProtocol::Starlings;
        for command in &self.commands {
            if !valid_command_name(&command.name) {
                return Err(format!(
                    "command name '{}' must be lower-case letters, digits and '-'",
                    command.name
                ));
            }
            if command.prompt.is_none() && !extension {
                return Err(format!(
                    "command '{}' has no `prompt`, so it needs a [run] program that speaks the starlings protocol",
                    command.name
                ));
            }
        }
        for hook in &self.hooks {
            if hook.command.is_empty() {
                return Err("a hook needs a command".into());
            }
        }
        for page in &self.pages {
            if !valid_command_name(&page.name)
                || page.file.is_empty()
                || page.file.starts_with('/')
                || page.file.split(['/', '\\']).any(|part| part == "..")
            {
                return Err(format!(
                    "page '{}' needs a lower-case name and a file inside the plugin",
                    page.name
                ));
            }
        }
        for task in &self.idle_tasks {
            if !valid_command_name(&task.name) || task.every_minutes == 0 {
                return Err(format!(
                    "idle task '{}' needs a lower-case name and every_minutes above 0",
                    task.name
                ));
            }
        }
        for (section, present) in [
            ("provider", self.provider.is_some()),
            ("platform", self.platform.is_some()),
            ("memory", self.memory.is_some()),
            ("voice", self.voice.is_some()),
            ("context_engine", self.context_engine.is_some()),
            ("delegation", self.delegation.is_some()),
            ("idle_tasks", !self.idle_tasks.is_empty()),
        ] {
            if present && !extension {
                return Err(format!(
                    "[{section}] needs a [run] program that speaks the starlings protocol"
                ));
            }
        }
        for (section, spec) in [
            ("provider", &self.provider),
            ("delegation", &self.delegation),
        ] {
            if spec.as_ref().is_some_and(|spec| spec.models.is_empty()) {
                return Err(format!("[{section}] needs at least one model in `models`"));
            }
        }
        let mut derived = Vec::new();
        if runs || remote {
            // A program may offer no tools; the kinds list says so then.
            derived.push(PluginKind::Tools);
        }
        if !self.commands.is_empty() {
            derived.push(PluginKind::Commands);
        }
        if !self.hooks.is_empty() {
            derived.push(PluginKind::Hooks);
        }
        if self.provider.is_some() {
            derived.push(PluginKind::Provider);
        }
        if self.platform.is_some() {
            derived.push(PluginKind::Platform);
        }
        if self.memory.is_some() {
            derived.push(PluginKind::Memory);
        }
        if let Some(voice) = &self.voice {
            if !voice.tts && !voice.stt {
                return Err("[voice] serves neither tts nor stt".into());
            }
            derived.push(PluginKind::Voice);
        }
        if !self.pages.is_empty() {
            derived.push(PluginKind::Pages);
        }
        if self.context_engine.is_some() {
            derived.push(PluginKind::Context);
        }
        if self.delegation.is_some() {
            derived.push(PluginKind::Delegation);
        }
        if self.kinds.is_empty() {
            self.kinds = derived;
        } else {
            for kind in &self.kinds {
                let backed = match kind {
                    PluginKind::Tools => runs || remote,
                    PluginKind::Skills => true,
                    other => derived.contains(other),
                };
                if !backed {
                    return Err(format!(
                        "kind '{}' is listed but the manifest has no section for it",
                        kind.as_str()
                    ));
                }
            }
            self.kinds.sort();
            self.kinds.dedup();
        }
        Ok(())
    }

    /// Whether the plugin has a program (or remote server) to talk to.
    pub fn has_server(&self) -> bool {
        self.run.is_some()
    }

    /// Whether the program answers the `starlings/` extension methods.
    pub fn speaks_extension(&self) -> bool {
        self.protocol == PluginProtocol::Starlings
            && self.run.as_ref().is_some_and(|run| !run.command.is_empty())
    }

    /// The MCP server entry that starts this plugin installed in
    /// `directory`, or `None` when it has no program.
    pub fn server_config(&self, directory: &Path) -> Option<McpServerConfig> {
        let run = self.run.as_ref()?;
        let mut server = McpServerConfig {
            name: self.name.clone(),
            env: run.env.clone(),
            allowed_hosts: run.allowed_hosts.clone(),
            allowed_ports: run.allowed_ports.clone(),
            memory_mb: run.memory_mb,
            trust_read_only_hints: run.trust_read_only_hints,
            ..Default::default()
        };
        if let Some(approval) = run.approval {
            server.approval = approval;
        }
        if let Some(url) = &run.url {
            server.transport = McpTransport::Http;
            server.url = Some(url.clone());
            server.bearer_token_env = run.bearer_token_env.clone();
            return Some(server);
        }
        server.command = Some(resolve_program(&run.command, directory));
        server.args = run
            .args
            .iter()
            .map(|argument| substitute(argument, directory))
            .collect();
        server.readonly_paths = run.readonly_paths.clone();
        server.readonly_paths.push(directory.to_path_buf());
        Some(server)
    }

    /// The operator hooks this plugin, installed in `directory`, adds.
    pub fn hook_specs(&self, directory: &Path) -> Vec<HookSpec> {
        self.hooks
            .iter()
            .enumerate()
            .map(|(index, hook)| {
                let mut command: Vec<String> = hook
                    .command
                    .iter()
                    .map(|part| substitute(part, directory))
                    .collect();
                command[0] = resolve_program(&hook.command[0], directory);
                HookSpec {
                    name: Some(format!("plugin.{}.{index}", self.name)),
                    event: hook.event,
                    tool: hook.tool.clone(),
                    url: None,
                    headers: Default::default(),
                    blocking: None,
                    fail_closed: false,
                    rewrite: hook.rewrite,
                    command,
                    timeout_ms: hook
                        .timeout_ms
                        .unwrap_or(kernel::hooks::DEFAULT_HOOK_TIMEOUT_MS),
                    read_only_paths: vec![directory.to_path_buf()],
                }
            })
            .collect()
    }
}

fn substitute(text: &str, directory: &Path) -> String {
    text.replace(PLUGIN_DIR_PLACEHOLDER, &directory.to_string_lossy())
}

/// `command` as the sandbox takes it: a bare program name stays, a path
/// relative to the plugin directory becomes absolute.
fn resolve_program(command: &str, directory: &Path) -> String {
    let command = substitute(command, directory);
    if Path::new(&command).is_absolute() || !command.contains(['/', '\\']) {
        command
    } else {
        directory
            .join(command.trim_start_matches("./"))
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
name = "weather"
version = "1.2.0"
description = "Weather tools"

[run]
command = "./bin/weather"
args = ["--data", "{plugin_dir}/data"]
env = ["WEATHER_KEY"]
allowed_hosts = ["api.weather.example"]
approval = "none"

[[commands]]
name = "forecast"
description = "Forecast for a place"
prompt = "Give the forecast for {args}"

[[commands]]
name = "units"

[[hooks]]
event = "pre_tool_use"
tool = "run_command"
command = ["./hooks/check.sh", "{plugin_dir}"]

[provider]
models = ["tiny"]

[platform]
max_len = 500

[memory]

[voice]
stt = false
"#;

    #[test]
    fn a_manifest_yields_a_sandboxed_server_and_hooks_inside_its_directory() {
        let manifest = PluginManifest::parse(FULL).unwrap();
        assert_eq!(
            manifest.kinds,
            [
                PluginKind::Tools,
                PluginKind::Commands,
                PluginKind::Hooks,
                PluginKind::Provider,
                PluginKind::Platform,
                PluginKind::Memory,
                PluginKind::Voice
            ]
        );
        let voice = manifest.voice.clone().unwrap();
        assert!(voice.tts && !voice.stt && voice.max_chars == 4000);
        let directory = std::env::temp_dir().join("plugins").join("weather");
        let directory = directory.as_path();
        let inside = |path: &str| directory.join(path).to_string_lossy().into_owned();
        let root = directory.to_string_lossy().into_owned();
        let server = manifest.server_config(directory).unwrap();
        assert_eq!(server.name, "weather");
        assert_eq!(server.command, Some(inside("bin/weather")));
        assert_eq!(server.args, ["--data".to_string(), format!("{root}/data")]);
        assert_eq!(server.readonly_paths, [directory.to_path_buf()]);
        assert_eq!(server.allowed_hosts, ["api.weather.example"]);
        assert_eq!(server.approval, ApprovalPolicy::None);
        assert!(server.validate().is_ok(), "{:?}", server.validate());
        let hooks = manifest.hook_specs(directory);
        assert_eq!(hooks[0].name.as_deref(), Some("plugin.weather.0"));
        assert_eq!(hooks[0].command, [inside("hooks/check.sh"), root]);
        assert_eq!(hooks[0].read_only_paths, [directory.to_path_buf()]);
        assert!(manifest.speaks_extension());
    }

    #[test]
    fn a_plain_mcp_server_and_a_remote_one_are_tool_plugins() {
        let stdio = PluginManifest::parse(
            "name = \"files\"\nversion = \"0.1.0\"\nprotocol = \"mcp\"\n[run]\ncommand = \"npx\"\nargs = [\"server\"]\n",
        )
        .unwrap();
        assert_eq!(stdio.kinds, [PluginKind::Tools]);
        assert!(!stdio.speaks_extension());
        let server = stdio.server_config(Path::new("/p/files")).unwrap();
        assert_eq!(server.command.as_deref(), Some("npx"));
        // Unset approval keeps the default of MCP servers.
        assert_eq!(server.approval, McpServerConfig::default().approval);
        let remote = PluginManifest::parse(
            "name = \"docs\"\nversion = \"0.1.0\"\n[run]\nurl = \"https://mcp.example/mcp\"\nallowed_hosts = [\"mcp.example\"]\n",
        )
        .unwrap();
        let server = remote.server_config(Path::new("/p/docs")).unwrap();
        assert_eq!(server.transport, McpTransport::Http);
        assert!(server.validate().is_ok(), "{:?}", server.validate());
    }

    #[test]
    fn manifests_that_promise_what_they_cannot_do_are_refused() {
        for (text, expected) in [
            ("name = \"Bad\"\nversion = \"1.0.0\"\n", "plugin name"),
            ("name = \"a__b\"\nversion = \"1.0.0\"\n", "plugin name"),
            ("name = \"ok\"\nversion = \"one\"\n", "semantic version"),
            (
                "name = \"ok\"\nversion = \"1.0.0\"\n[[commands]]\nname = \"x\"\n",
                "no `prompt`",
            ),
            (
                "name = \"ok\"\nversion = \"1.0.0\"\n[provider]\nmodels = [\"m\"]\n",
                "[provider] needs",
            ),
            (
                "name = \"ok\"\nversion = \"1.0.0\"\nprotocol = \"mcp\"\n[run]\ncommand = \"x\"\n[memory]\n",
                "[memory] needs",
            ),
            (
                "name = \"ok\"\nversion = \"1.0.0\"\nkinds = [\"hooks\"]\n",
                "kind 'hooks'",
            ),
            (
                "name = \"ok\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\nurl = \"https://h/\"\n",
                "not both",
            ),
            ("name = \"ok\"\nversion = \"1.0.0\"\nsurprise = 1\n", "invalid"),
        ] {
            let error = PluginManifest::parse(text).unwrap_err();
            assert!(error.contains(expected), "{text}: {error}");
        }
        // Prompt-only commands need no program.
        let manifest = PluginManifest::parse(
            "name = \"ok\"\nversion = \"1.0.0\"\n[[commands]]\nname = \"x\"\nprompt = \"Do {args}\"\n",
        )
        .unwrap();
        assert_eq!(manifest.kinds, [PluginKind::Commands]);
        assert!(manifest.server_config(Path::new("/p")).is_none());
    }
}
