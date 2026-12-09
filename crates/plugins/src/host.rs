//! Loading enabled plugins into a run: their programs become MCP servers,
//! their hooks operator hooks, and the extension methods are reached
//! through a [`PluginChannel`].

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kernel::config::Config;
use kernel::mcp::McpManager;
use serde_json::Value;

use crate::manifest::{CommandSpec, PluginManifest};
use crate::PluginSettings;

/// One request to a plugin's program, outside its tools.
#[async_trait::async_trait]
pub trait PluginChannel: Send + Sync {
    /// Send extension method `method` (a name under `starlings/`) and
    /// return its result.
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, String>;
}

/// The channel to a plugin running as an MCP server of a kernel.
pub struct McpChannel {
    manager: Arc<McpManager>,
    server: String,
}

impl McpChannel {
    /// The channel to plugin `name` of the kernel that owns `manager`.
    pub fn new(manager: Arc<McpManager>, name: &str) -> Arc<Self> {
        Arc::new(Self {
            manager,
            server: name.to_string(),
        })
    }
}

#[async_trait::async_trait]
impl PluginChannel for McpChannel {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, String> {
        self.manager
            .extension_request(&self.server, method, params, timeout)
            .await
    }
}

/// The enabled plugins of a run.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    /// Each usable plugin and its directory.
    pub plugins: Vec<(PluginManifest, PathBuf)>,
    /// What could not be loaded, one line each.
    pub problems: Vec<String>,
}

impl Loaded {
    /// The enabled plugins of `settings` (none when `[plugins] enabled` is
    /// off).
    pub fn from_settings(settings: &PluginSettings) -> Self {
        if !settings.enabled {
            return Self::default();
        }
        let (plugins, problems) = settings
            .store()
            .enabled(&settings.grants, crate::grant::load_security_mode());
        Self { plugins, problems }
    }

    /// The enabled plugins of the configuration file; an unreadable
    /// `[plugins]` table is a problem and loads nothing.
    pub fn from_config_file() -> Self {
        match PluginSettings::load() {
            Ok(settings) => Self::from_settings(&settings),
            Err(error) => Self {
                plugins: Vec::new(),
                problems: vec![error],
            },
        }
    }

    /// The manifest of enabled plugin `name`.
    pub fn plugin(&self, name: &str) -> Option<&PluginManifest> {
        self.plugins
            .iter()
            .map(|(manifest, _)| manifest)
            .find(|manifest| manifest.name == name)
    }

    /// Add the plugins' programs to `config.mcp.servers` and their hooks to
    /// `config.hooks`, in memory. A plugin whose name an MCP server already
    /// has is skipped and reported. Returns the problems.
    pub fn apply(&mut self, config: &mut Config) -> Vec<String> {
        let mut problems = Vec::new();
        self.plugins.retain(|(manifest, directory)| {
            if let Some(server) = manifest.server_config(directory) {
                if config
                    .mcp
                    .servers
                    .iter()
                    .any(|existing| existing.name == server.name)
                {
                    problems.push(format!(
                        "plugin '{}': an MCP server already has that name; not loaded",
                        manifest.name
                    ));
                    return false;
                }
                if let Err(error) = server.validate() {
                    problems.push(format!("plugin '{}': {error}; not loaded", manifest.name));
                    return false;
                }
                config.mcp.servers.push(server);
            }
            config.hooks.extend(manifest.hook_specs(directory));
            true
        });
        self.problems.extend(problems.clone());
        problems
    }

    /// Every slash command the plugins add: `(plugin, command)`. A name a
    /// plugin loaded earlier already uses is left out.
    pub fn commands(&self) -> Vec<(&PluginManifest, &CommandSpec)> {
        let mut seen = std::collections::BTreeSet::new();
        self.plugins
            .iter()
            .flat_map(|(manifest, _)| {
                manifest
                    .commands
                    .iter()
                    .map(move |command| (manifest, command))
            })
            .filter(|(_, command)| seen.insert(command.name.clone()))
            .collect()
    }
}

/// What a plugin command asks the client to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandResult {
    /// Show this text.
    Text(String),
    /// Run this as a turn.
    Prompt(String),
}

/// Run slash command `command` of a plugin with `args`: a prompt template
/// is filled in here; otherwise the program is asked through `channel`.
pub async fn run_command(
    command: &CommandSpec,
    args: &str,
    channel: Option<&dyn PluginChannel>,
) -> Result<CommandResult, String> {
    if let Some(template) = &command.prompt {
        let prompt = if template.contains("{args}") {
            template.replace("{args}", args)
        } else if args.is_empty() {
            template.clone()
        } else {
            format!("{template}\n\n{args}")
        };
        return Ok(CommandResult::Prompt(prompt.trim().to_string()));
    }
    let channel = channel.ok_or("the plugin's program is not running")?;
    let reply = channel
        .request(
            "starlings/command/run",
            serde_json::json!({"name": command.name, "args": args}),
            None,
        )
        .await?;
    if let Some(prompt) = reply.get("prompt").and_then(Value::as_str) {
        return Ok(CommandResult::Prompt(prompt.to_string()));
    }
    Ok(CommandResult::Text(
        reply
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::LocalChannel;
    use crate::scan::ScanMode;
    use crate::source::Location;

    fn settings(root: &std::path::Path) -> PluginSettings {
        PluginSettings {
            dir: Some(root.join("installed")),
            ..Default::default()
        }
    }

    fn write_plugin(root: &std::path::Path, name: &str, manifest: &str) -> Location {
        let directory = root.join(format!("src-{name}"));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("plugin.toml"), manifest).unwrap();
        std::fs::write(directory.join("run.sh"), "#!/bin/sh\n").unwrap();
        Location::Path(directory)
    }

    #[test]
    fn enabled_plugins_become_mcp_servers_and_operator_hooks() {
        if std::env::var_os(crate::PLUGINS_DIR_ENV).is_some() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let settings = settings(temp.path());
        let store = settings.store();
        let full = write_plugin(
            temp.path(),
            "full",
            "name = \"full\"\nversion = \"1.0.0\"\n[run]\ncommand = \"./run.sh\"\n[[hooks]]\nevent = \"turn_end\"\ncommand = [\"./run.sh\"]\n[[commands]]\nname = \"hello\"\nprompt = \"Say hello to {args}\"\n",
        );
        let off = write_plugin(
            temp.path(),
            "off",
            "name = \"off\"\nversion = \"1.0.0\"\nprotocol = \"mcp\"\n[run]\ncommand = \"./run.sh\"\n",
        );
        let clash = write_plugin(
            temp.path(),
            "taken",
            "name = \"taken\"\nversion = \"1.0.0\"\nprotocol = \"mcp\"\n[run]\ncommand = \"./run.sh\"\n",
        );
        store.install(&full, true, ScanMode::Off, false).unwrap();
        store.install(&off, false, ScanMode::Off, false).unwrap();
        store.install(&clash, true, ScanMode::Off, false).unwrap();

        let mut config = Config::default();
        config.mcp.servers.push(kernel::mcp::McpServerConfig {
            name: "taken".into(),
            command: Some("x".into()),
            ..Default::default()
        });
        let mut loaded = Loaded::from_settings(&settings);
        assert_eq!(loaded.plugins.len(), 2);
        let problems = loaded.apply(&mut config);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("plugin 'taken'"));
        let servers: Vec<&str> = config.mcp.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(servers, ["taken", "full"]);
        let server = &config.mcp.servers[1];
        let directory = store.directory("full");
        assert_eq!(
            server.command.as_deref(),
            Some(directory.join("run.sh").to_string_lossy().as_ref())
        );
        assert_eq!(server.readonly_paths, [directory]);
        assert_eq!(config.hooks.len(), 1);
        assert_eq!(config.hooks[0].name.as_deref(), Some("plugin.full.0"));
        assert!(config.mcp.validate().is_ok());
        assert_eq!(loaded.commands().len(), 1);
        assert!(loaded.plugin("full").is_some() && loaded.plugin("taken").is_none());

        // Switched off, nothing loads.
        let disabled = PluginSettings {
            enabled: false,
            ..settings
        };
        assert!(Loaded::from_settings(&disabled).plugins.is_empty());
    }

    #[tokio::test]
    async fn a_command_is_a_filled_template_or_the_programs_answer() {
        let template = CommandSpec {
            name: "review".into(),
            description: String::new(),
            prompt: Some("Review {args} for bugs".into()),
        };
        assert_eq!(
            run_command(&template, "src/lib.rs", None).await.unwrap(),
            CommandResult::Prompt("Review src/lib.rs for bugs".into())
        );
        let appended = CommandSpec {
            prompt: Some("Summarise the diff".into()),
            ..template.clone()
        };
        assert_eq!(
            run_command(&appended, "briefly", None).await.unwrap(),
            CommandResult::Prompt("Summarise the diff\n\nbriefly".into())
        );
        let asked = |name: &str| CommandSpec {
            name: name.into(),
            description: String::new(),
            prompt: None,
        };
        let channel = LocalChannel::default();
        assert_eq!(
            run_command(&asked("shout"), "hello", Some(&channel))
                .await
                .unwrap(),
            CommandResult::Text("HELLO".into())
        );
        assert_eq!(
            run_command(&asked("ask"), "the time", Some(&channel))
                .await
                .unwrap(),
            CommandResult::Prompt("Please answer: the time".into())
        );
        assert!(run_command(&asked("shout"), "x", None).await.is_err());
        assert!(run_command(&asked("missing"), "x", Some(&channel))
            .await
            .is_err());
    }
}
