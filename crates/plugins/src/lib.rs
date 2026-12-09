//! Plugins: programs outside the kernel that add tools, slash commands,
//! hooks, model providers, chat platforms, memory providers, voice
//! providers and skills.
//!
//! Linux analogue: user-space drivers and filesystems (FUSE, CUSE, UIO).
//! The driver is an ordinary process; the kernel keeps the policy and talks
//! to it over a narrow channel. Here the channel is JSON-RPC on the
//! program's standard input and output: MCP for tools, plus a few methods
//! under `starlings/` for everything else. Every plugin program is started
//! as an MCP server, so it runs in the process sandbox with the network it
//! declared, its tools are ordinary `mcp__<plugin>__<tool>` tools behind
//! the syscall gate, and an existing MCP server is a tool plugin as it is.
//! Hooks a plugin declares become operator hooks; they can only deny.
//!
//! Why not WebAssembly: a plugin has to call a provider's API, keep a
//! socket to a chat service or wrap an existing command-line tool, in the
//! language its author already uses. A separate process does all of that
//! today and is contained by the sandbox the kernel already has; a
//! component model host would need a capability surface of its own for
//! each of those and a toolchain on the author's side. A WebAssembly
//! program can still be a plugin: its `command` is the runtime.
//!
//! This crate is user space. It reads `plugin.toml` manifests
//! ([`manifest`]), keeps installed plugins ([`store`]), reads indexes
//! ([`index`]), scans content before install ([`scan`]), turns enabled
//! plugins into configuration the kernel already understands ([`host`]) and
//! adapts the extension methods to the kernel's and the gateway's traits
//! ([`provider`], [`platform`], [`memory`], [`voice`]).

pub mod bundled;
pub mod catalog;
pub mod context;
pub mod example;
pub mod grant;
pub mod host;
pub mod idle;
pub mod index;
pub mod manifest;
pub mod memory;
pub mod pack;
pub mod platform;
pub mod provider;
pub mod scan;
pub mod source;
pub mod store;
pub mod voice;

use std::path::PathBuf;

use serde::Deserialize;

pub use host::{Loaded, PluginChannel};
pub use manifest::{PluginKind, PluginManifest};
pub use store::PluginStore;

/// Environment variable that overrides the plugin directory.
pub const PLUGINS_DIR_ENV: &str = "STARLINGS_PLUGINS_DIR";
/// Prefix of `llm_provider` and `[external_memory] provider` values that
/// name a plugin.
pub const PLUGIN_PREFIX: &str = "plugin:";

/// `[plugins]` in the configuration file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct PluginSettings {
    /// Load installed plugins (default `true`).
    pub enabled: bool,
    /// Where plugins are installed.
    pub dir: Option<PathBuf>,
    /// Indexes `plugin search` and `plugin install NAME` consult.
    pub indexes: Vec<String>,
    /// What the content scan does at install: `warn` (default), `block`
    /// or `off`.
    pub scan: scan::ScanMode,
    /// Fetch every plugin again when a session or the gateway starts, at
    /// most every `auto_update_hours`.
    pub auto_update: bool,
    /// Least hours between two automatic updates (default 24); the
    /// gateway also updates on this period while it runs.
    pub auto_update_hours: u64,
    /// How long a fetched catalog listing is reused, in hours (default 24).
    pub catalog_cache_hours: u64,
    /// `[plugins.<name>]`: what the user grants a plugin beyond its
    /// install-time grant (see [`grant`]).
    #[serde(flatten)]
    pub grants: std::collections::BTreeMap<String, grant::Grant>,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: None,
            indexes: vec![
                index::DEFAULT_INDEX.to_string(),
                bundled::BUILTIN_SOURCE.to_string(),
                "mcp-registry".to_string(),
            ],
            scan: scan::ScanMode::Warn,
            auto_update: false,
            auto_update_hours: 24,
            catalog_cache_hours: 24,
            grants: Default::default(),
        }
    }
}

/// Table `name` of the configuration file, or an empty table. Settings of
/// this crate live beside the kernel's in the same file; the kernel ignores
/// tables it does not know.
pub fn config_table(name: &str) -> Result<toml::Table, String> {
    let path = kernel::config::config_file_path();
    let text = match kernel::config::effective_configuration_text(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(toml::Table::new()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let document: toml::Table =
        toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    match document.get(name) {
        Some(toml::Value::Table(table)) => Ok(table.clone()),
        Some(_) => Err(format!("[{name}] in {} must be a table", path.display())),
        None => Ok(toml::Table::new()),
    }
}

/// Section `name` of the configuration file as `T` (its defaults when the
/// section is absent).
pub fn config_section<T: serde::de::DeserializeOwned>(name: &str) -> Result<T, String> {
    toml::Value::Table(config_table(name)?)
        .try_into()
        .map_err(|error| format!("invalid [{name}] configuration: {error}"))
}

impl PluginSettings {
    /// `[plugins]` of the configuration file.
    pub fn load() -> Result<Self, String> {
        config_section("plugins")
    }

    /// The plugin directory: [`PLUGINS_DIR_ENV`], `[plugins] dir`, or
    /// `~/.starlings/plugins` (`~/.starlings/profiles/<name>/plugins` for a
    /// profile). It is deliberately outside the data directory: a plugin's
    /// program may read its own directory, and nothing in the sandbox may
    /// read Starlings' data.
    pub fn directory(&self) -> PathBuf {
        if let Some(directory) = std::env::var_os(PLUGINS_DIR_ENV).filter(|value| !value.is_empty())
        {
            return PathBuf::from(directory);
        }
        if let Some(directory) = &self.dir {
            return directory.clone();
        }
        let home = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".starlings");
        let profile = kernel::config::active_profile();
        if profile == kernel::config::DEFAULT_PROFILE {
            home.join("plugins")
        } else {
            home.join("profiles").join(profile).join("plugins")
        }
    }

    /// The store these settings point at.
    pub fn store(&self) -> PluginStore {
        PluginStore::new(self.directory())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_to_on_with_the_default_index_and_a_warning_scan() {
        let settings: PluginSettings = toml::from_str("").unwrap();
        assert!(settings.enabled && !settings.auto_update);
        assert_eq!(
            settings.indexes,
            [index::DEFAULT_INDEX, "builtin", "mcp-registry"]
        );
        assert_eq!(
            (settings.auto_update_hours, settings.catalog_cache_hours),
            (24, 24)
        );
        assert_eq!(settings.scan, scan::ScanMode::Warn);
        let custom: PluginSettings = toml::from_str(
            "enabled = false\ndir = \"/srv/plugins\"\nindexes = [\"https://github.com/o/r\", \"/srv/index.json\"]\nscan = \"block\"\n",
        )
        .unwrap();
        assert!(!custom.enabled);
        assert_eq!(custom.indexes.len(), 2);
        assert_eq!(custom.scan, scan::ScanMode::Block);
        let granted: PluginSettings = toml::from_str(
            "scan = \"off\"\n[weather]\nenv = [\"WEATHER_KEY\"]\nreadonly_paths = [\"/srv/maps\"]\n",
        )
        .unwrap();
        assert_eq!(granted.grants["weather"].env, ["WEATHER_KEY"]);
        assert!(toml::from_str::<PluginSettings>("[weather]\nshell = true\n").is_err());
        if std::env::var_os(PLUGINS_DIR_ENV).is_none() {
            assert_eq!(custom.directory(), PathBuf::from("/srv/plugins"));
        }
    }
}
