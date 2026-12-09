//! What a run loads besides the kernel's own configuration: plugins, an
//! external memory provider, the persona, and skills kept in directories.
//! Every entry point calls `prepare` before the kernel is built and
//! `install` after its providers are registered, so the terminal client,
//! the gateway and the server load the same things.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use kernel::config::Config;
use kernel::AgentKernelImpl;
use plugins::host::{CommandResult, Loaded, McpChannel};
use plugins::memory::MemorySettings;
use plugins::{PluginChannel, PluginKind};

use crate::commands::{Chat, Effect, Outcome};

static LOADED: OnceLock<Loaded> = OnceLock::new();

/// The plugins of this process (none before [`prepare`]).
pub fn loaded() -> Option<&'static Loaded> {
    LOADED.get()
}

/// Add the enabled plugins' programs and hooks to `config` (in memory) and
/// apply the settings that take effect before the kernel is built. Returns
/// what could not be loaded, one line each.
pub fn prepare(config: &mut Config) -> Vec<String> {
    if config.run.safe_mode {
        return Vec::new();
    }
    harness::instructions::set_subdirectory_hints(config.project_instructions.subdirectory_hints);
    if let Some(loaded) = LOADED.get() {
        // A second kernel in the same process gets the same plugins.
        let mut again = loaded.clone();
        return again.apply(config);
    }
    // `[plugins] auto_update`: fetched in the background, loaded next start.
    let _ = crate::plugin_cmd::spawn_auto_update();
    // Slow catalog listings are fetched in the background, never waited on.
    crate::plugin_cmd::warm_catalogs();
    let mut loaded = Loaded::from_config_file();
    loaded.apply(config);
    let problems = loaded.problems.clone();
    let _ = LOADED.set(loaded);
    problems
}

/// What a configuration reload adds to the file's contents: the same
/// plugins, so their servers and hooks survive a reload.
pub fn reload_prepare() -> kernel::mcp::watch::Prepare {
    std::sync::Arc::new(|config: &mut Config| {
        let _ = prepare(config);
    })
}

fn channel(kernel: &AgentKernelImpl, plugin: &str) -> Result<Arc<dyn PluginChannel>, String> {
    let manifest = loaded()
        .and_then(|loaded| loaded.plugin(plugin))
        .ok_or_else(|| {
            format!("plugin '{plugin}' is not installed and enabled (`starlings plugin list`)")
        })?;
    if !manifest.speaks_extension() {
        return Err(format!(
            "plugin '{plugin}' has no program that speaks the starlings protocol"
        ));
    }
    Ok(McpChannel::new(kernel.mcp().clone(), plugin))
}

/// Register what plugins and the configuration add to a built kernel: a
/// plugin's model provider, voice plugins, the external memory provider,
/// the persona, and skills from directories. Returns notes for the operator.
pub fn install(
    kernel: &Arc<AgentKernelImpl>,
    config: &Config,
    workspace: Option<&Path>,
) -> Vec<String> {
    if config.run.safe_mode {
        return vec!["Safe mode: no plugins, external memory, persona or skill directories".into()];
    }
    let mut notes = Vec::new();
    // `manage_connections` writes connector accounts to the configuration.
    kernel
        .mcp()
        .set_connection_store(Arc::new(crate::mcp::FileConnectionStore(
            kernel::config::config_file_path(),
        )));
    if let Some(name) = config.llm_provider.strip_prefix(plugins::PLUGIN_PREFIX) {
        let registered = channel(kernel, name).and_then(|channel| {
            let manifest = loaded()
                .and_then(|loaded| loaded.plugin(name))
                .ok_or("plugin not loaded")?;
            let provider =
                plugins::provider::PluginProvider::new(manifest, &config.default_model, channel)?;
            kernel
                .register_provider(Arc::new(provider))
                .map_err(|error| error.to_string())
        });
        if let Err(error) = registered {
            notes.push(format!("provider {}: {error}", config.llm_provider));
        }
    }
    if let Some(loaded) = loaded() {
        notes.extend(plugins::voice::register(
            loaded.plugins.iter().map(|(manifest, _)| manifest),
            |name| channel(kernel, name),
        ));
    }
    notes.extend(install_context_engine(kernel));
    notes.extend(install_delegation(kernel, config));
    match MemorySettings::load().and_then(|settings| {
        plugins::memory::build(&settings, &config.data_dir, |plugin| {
            channel(kernel, plugin)
        })
    }) {
        Ok(Some(provider)) => {
            notes.push(format!("External memory: {}", provider.name()));
            kernel.context_manager.set_external_memory(Some(provider));
        }
        Ok(None) => {}
        Err(error) => notes.push(format!("external memory is off: {error}")),
    }
    match crate::persona::PersonalitySettings::load() {
        Ok(settings) => notes.extend(crate::persona::install(kernel, &settings)),
        Err(error) => notes.push(error),
    }
    match crate::skill_hub::HubSettings::load() {
        Ok(settings) => {
            let hub = crate::skill_hub::Hub {
                store: kernel::skills::SkillStore::from_store(kernel.context_manager.clone()),
                tenant: kernel::context::DEFAULT_TENANT.to_string(),
                settings,
                data_dir: config.data_dir.clone(),
            };
            notes.extend(hub.sync_directories(workspace));
            notes.extend(plugin_skills(&hub));
        }
        Err(error) => notes.push(error),
    }
    notes
}

/// The plugin a `plugin:<name>` value of `[table] key` names.
fn selected_plugin(table: &str, key: &str) -> Result<Option<String>, String> {
    let table = plugins::config_table(table)?;
    Ok(table
        .get(key)
        .and_then(|value| value.as_str())
        .and_then(|value| value.strip_prefix(plugins::PLUGIN_PREFIX))
        .map(str::to_string))
}

fn loaded_manifest(name: &str) -> Result<&'static plugins::PluginManifest, String> {
    loaded()
        .and_then(|loaded| loaded.plugin(name))
        .ok_or_else(|| format!("plugin '{name}' is not installed and enabled"))
}

/// `[context] engine = "plugin:<name>"`: that plugin writes compaction
/// summaries and, if it says so, assembles each model call.
fn install_context_engine(kernel: &Arc<AgentKernelImpl>) -> Option<String> {
    let name = match selected_plugin("context", "engine") {
        Ok(Some(name)) => name,
        Ok(None) => return None,
        Err(error) => return Some(error),
    };
    let engine = loaded_manifest(&name).and_then(|manifest| {
        plugins::context::PluginContextEngine::new(manifest, channel(kernel, &name)?)
    });
    Some(match engine {
        Ok(engine) => {
            kernel
                .context_manager
                .set_context_engine(Some(Arc::new(engine)));
            format!("Context engine: plugin {name}")
        }
        Err(error) => format!("context engine plugin:{name} is off: {error}"),
    })
}

/// `[delegation] backend = "plugin:<name>"`: sub-agents that name no
/// provider run on that plugin's backend. Their tool calls still come back
/// through this kernel's gate.
fn install_delegation(kernel: &Arc<AgentKernelImpl>, config: &Config) -> Option<String> {
    let name = match selected_plugin("delegation", "backend") {
        Ok(Some(name)) => name,
        Ok(None) => return None,
        Err(error) => return Some(error),
    };
    let registered = loaded_manifest(&name).and_then(|manifest| {
        if manifest.delegation.is_none() {
            return Err(format!("plugin '{name}' has no [delegation] backend"));
        }
        let id = plugins::provider::provider_id(&name);
        if config.llm_provider != id {
            let provider =
                plugins::provider::PluginProvider::new(manifest, "", channel(kernel, &name)?)?;
            kernel
                .register_provider(Arc::new(provider))
                .map_err(|error| error.to_string())?;
        }
        kernel.set_subagent_provider(Some(id));
        Ok(())
    });
    Some(match registered {
        Ok(()) => format!("Sub-agents run on plugin {name}"),
        Err(error) => format!("delegation backend plugin:{name} is off: {error}"),
    })
}

/// Install the skills enabled plugins ship in their `skills/` directories.
fn plugin_skills(hub: &crate::skill_hub::Hub) -> Vec<String> {
    let Some(loaded) = loaded() else {
        return Vec::new();
    };
    let dirs: Vec<std::path::PathBuf> = loaded
        .plugins
        .iter()
        .filter(|(manifest, _)| manifest.kinds.contains(&PluginKind::Skills))
        .map(|(_, directory)| directory.join("skills"))
        .collect();
    if dirs.is_empty() {
        return Vec::new();
    }
    let with_plugins = crate::skill_hub::Hub {
        store: hub.store.clone(),
        tenant: hub.tenant.clone(),
        settings: crate::skill_hub::HubSettings {
            external_dirs: dirs,
            project_discovery: false,
            ..hub.settings.clone()
        },
        data_dir: hub.data_dir.clone(),
    };
    with_plugins.sync_directories(None)
}

/// The chat platforms enabled plugins add to the gateway, named
/// `plugin:<name>`; one that would collide with `taken` (the platforms
/// already built) is refused. Returns the platforms and the problems.
pub fn platforms(
    kernel: &AgentKernelImpl,
    taken: &[&str],
) -> (Vec<Arc<dyn gateway::platform::Platform>>, Vec<String>) {
    let Some(loaded) = loaded() else {
        return (Vec::new(), Vec::new());
    };
    let (platforms, problems) = plugins::platform::plugin_platforms(
        loaded.plugins.iter().map(|(manifest, _)| manifest),
        taken,
        |name| channel(kernel, name),
    );
    (
        platforms
            .into_iter()
            .map(|platform| Arc::new(platform) as Arc<dyn gateway::platform::Platform>)
            .collect(),
        problems,
    )
}

fn text(text: impl Into<String>) -> Outcome {
    Outcome {
        lines: text.into().lines().map(str::to_string).collect(),
        effect: Effect::None,
    }
}

fn turn(prompt: String) -> Outcome {
    Outcome {
        lines: Vec::new(),
        effect: Effect::Turn(prompt),
    }
}

/// Every `period`: run the plugins' idle tasks that are due and start an
/// automatic update when one is due. The gateway runs this for its whole
/// life.
pub async fn plugin_timer(kernel: Arc<AgentKernelImpl>, period: std::time::Duration) {
    let mut ticker = tokio::time::interval(period);
    loop {
        ticker.tick().await;
        let _ = crate::plugin_cmd::spawn_auto_update();
        crate::plugin_cmd::warm_catalogs();
        let (Some(loaded), Ok(settings)) = (loaded(), plugins::PluginSettings::load()) else {
            continue;
        };
        let root = settings.store().root().to_path_buf();
        let runs = plugins::idle::last_runs(&root);
        let due = plugins::idle::due(
            loaded.plugins.iter().map(|(manifest, _)| manifest),
            &runs,
            chrono::Utc::now(),
        );
        for (plugin, task) in due {
            let said = match channel(&kernel, &plugin) {
                Ok(channel) => plugins::idle::run(&root, &plugin, &task, channel.as_ref()).await,
                Err(error) => Err(error),
            };
            match said {
                Ok(text) => tracing::info!(plugin, task, "idle task: {text}"),
                Err(error) => tracing::warn!(plugin, task, %error, "idle task failed"),
            }
        }
    }
}

/// The installed, enabled plugins and their directories.
fn enabled_plugins(
    settings: &plugins::PluginSettings,
) -> Vec<(plugins::PluginManifest, std::path::PathBuf)> {
    settings
        .store()
        .enabled(&settings.grants, plugins::grant::load_security_mode())
        .0
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The dashboard's page listing the pages enabled plugins add.
pub fn plugin_pages_index() -> String {
    plugins::PluginSettings::load()
        .map(|settings| pages_index(&settings))
        .unwrap_or_else(|error| html_escape(&error))
}

fn pages_index(settings: &plugins::PluginSettings) -> String {
    let mut items = String::new();
    for (manifest, _) in enabled_plugins(settings) {
        for page in &manifest.pages {
            items.push_str(&format!(
                "<li><a href=\"/plugins/{}/{}\">{}</a> <small>({})</small></li>",
                html_escape(&manifest.name),
                html_escape(&page.name),
                html_escape(&page.title),
                html_escape(&manifest.name)
            ));
        }
    }
    if items.is_empty() {
        items.push_str("<li>No enabled plugin adds a page. <code>starlings plugin search --kind pages</code></li>");
    }
    format!("<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Plugin pages</title></head><body><h1>Plugin pages</h1><ul>{items}</ul></body></html>")
}

/// The HTML of page `page` of enabled plugin `plugin`, read from inside the
/// plugin's directory only.
pub fn plugin_page(plugin: &str, page: &str) -> Option<Vec<u8>> {
    page_in(&plugins::PluginSettings::load().ok()?, plugin, page)
}

fn page_in(settings: &plugins::PluginSettings, plugin: &str, page: &str) -> Option<Vec<u8>> {
    let (manifest, directory) = enabled_plugins(settings)
        .into_iter()
        .find(|(manifest, _)| manifest.name == plugin)?;
    let spec = manifest.pages.iter().find(|spec| spec.name == page)?;
    let root = std::fs::canonicalize(&directory).ok()?;
    let file = std::fs::canonicalize(directory.join(&spec.file)).ok()?;
    if !file.starts_with(&root) {
        return None;
    }
    std::fs::read(file)
        .ok()
        .filter(|bytes| bytes.len() <= 4 * 1024 * 1024)
}

/// The lines of `/plugins`.
pub fn plugins_lines() -> Vec<String> {
    let settings = match plugins::PluginSettings::load() {
        Ok(settings) => settings,
        Err(error) => return vec![error],
    };
    let store = settings.store();
    let installed = store.list().unwrap_or_default();
    if installed.is_empty() {
        return vec![
            "No plugins installed. `starlings plugin search` lists what the indexes offer; `starlings plugin install NAME|PATH|GIT_URL` installs one.".into(),
        ];
    }
    let mut lines: Vec<String> = installed
        .iter()
        .map(|plugin| {
            let kinds = store
                .manifest(&plugin.name)
                .map(|manifest| {
                    manifest
                        .kinds
                        .iter()
                        .map(|kind| kind.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|error| error);
            format!(
                "{} {:<24} {:<10} {}",
                if plugin.enabled { "*" } else { " " },
                plugin.name,
                plugin.version,
                kinds
            )
        })
        .collect();
    lines.push("* enabled. Changes apply from the next start: `starlings plugin enable|disable|update|remove NAME`.".into());
    if let Some(loaded) = loaded() {
        lines.extend(loaded.problems.iter().cloned());
        let commands: Vec<String> = loaded
            .commands()
            .iter()
            .map(|(_, command)| format!("/{}", command.name))
            .collect();
        if !commands.is_empty() {
            lines.push(format!("Plugin commands: {}", commands.join(" ")));
        }
    }
    lines
        .iter()
        .map(|line| starlings_tui::chat::sanitize(line).into_owned())
        .collect()
}

/// `/plugins [list | enable NAME | disable NAME]`: with nothing after it, a
/// picker of the installed plugins (Enter turns one on or off) and their
/// commands.
pub fn plugins_command(argument: &str) -> Outcome {
    let words: Vec<&str> = argument.split_whitespace().collect();
    match words.as_slice() {
        ["list"] => Outcome {
            lines: plugins_lines(),
            effect: Effect::None,
        },
        [action @ ("enable" | "disable"), name] => {
            let changed = plugins::PluginSettings::load()
                .and_then(|settings| settings.store().set_enabled(name, *action == "enable"));
            text(match changed {
                Ok(plugin) => format!(
                    "{} is {}; it takes effect at the next start.",
                    plugin.name,
                    if plugin.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    }
                ),
                Err(error) => format!("/plugins {action}: {error}"),
            })
        }
        [] => match plugin_choices() {
            Ok(items) if !items.is_empty() => Outcome {
                lines: Vec::new(),
                effect: Effect::Client(crate::slash::ClientEffect::Choose {
                    title: "Plugins (Enter turns one on or off; a command fills the input)".into(),
                    items,
                }),
            },
            _ => Outcome {
                lines: plugins_lines(),
                effect: Effect::None,
            },
        },
        _ => text("Use: /plugins [list | enable NAME | disable NAME]"),
    }
}

/// The installed plugins, then the commands of the loaded ones, as picker
/// entries. Manifest text is not ours: it is made inert.
fn plugin_choices() -> Result<Vec<starlings_tui::chat::Choice>, String> {
    use starlings_tui::chat::{sanitize, Choice, ChoiceRun};
    let store = plugins::PluginSettings::load()?.store();
    let mut items: Vec<Choice> = store
        .list()?
        .iter()
        .map(|plugin| Choice {
            label: format!(
                "{}{}",
                if plugin.enabled { "✓ " } else { "  " },
                sanitize(&plugin.name)
            ),
            detail: format!(
                "{} · {}",
                sanitize(&plugin.version),
                if plugin.enabled {
                    "enabled"
                } else {
                    "disabled"
                }
            ),
            key: plugin.name.clone(),
            run: ChoiceRun::Command(format!(
                "/plugins {} {}",
                if plugin.enabled { "disable" } else { "enable" },
                plugin.name
            )),
        })
        .collect();
    if let Some(loaded) = loaded() {
        for (manifest, command) in loaded.commands() {
            items.push(Choice {
                label: sanitize(&format!("/{}", command.name)).into_owned(),
                detail: sanitize(&format!(
                    "{} (plugin {})",
                    command.description, manifest.name
                ))
                .into_owned(),
                key: command.name.clone(),
                run: ChoiceRun::Draft(format!("/{} ", command.name)),
            });
        }
    }
    Ok(items)
}

/// The commands this module adds by name.
pub async fn slash(chat: &mut Chat, name: &str, argument: &str) -> Outcome {
    match name {
        "/plugins" => plugins_command(argument),
        "/personality" => text(crate::persona::command(&chat.kernel, chat.thread, argument).await),
        "/journey" => text(crate::journey::command(&chat.kernel, chat.thread, argument)),
        "/learn" => turn(crate::skill_hub::learn_prompt(argument)),
        _ => text(format!("Unknown command {name}. /help lists them.")),
    }
}

/// A command that is not built in: a plugin's slash command, or an enabled
/// skill's name. `None` when it is neither.
pub async fn dynamic(chat: &mut Chat, name: &str, argument: &str) -> Option<Outcome> {
    let bare = name.strip_prefix('/')?;
    if let Some((manifest, command)) = loaded().and_then(|loaded| {
        loaded
            .commands()
            .into_iter()
            .find(|(_, command)| command.name == bare)
    }) {
        let channel = channel(&chat.kernel, &manifest.name).ok();
        return Some(
            match plugins::host::run_command(command, argument, channel.as_deref()).await {
                Ok(CommandResult::Prompt(prompt)) => turn(prompt),
                Ok(CommandResult::Text(shown)) => {
                    // A plugin's words are shown as data, never interpreted.
                    text(starlings_tui::chat::sanitize_lines(&shown))
                }
                Err(error) => text(format!("/{bare} failed: {error}")),
            },
        );
    }
    let slash_commands = crate::skill_hub::HubSettings::load()
        .map(|settings| settings.slash_commands)
        .unwrap_or(true);
    if !slash_commands {
        return None;
    }
    let skills = chat.hub.thread_skills(chat.thread).await.ok()?;
    skills
        .iter()
        .any(|skill| skill.enabled && skill.name == bare)
        .then(|| turn(crate::skill_hub::skill_prompt(bare, argument)))
}

/// Usage lines of the plugin and skill commands, for `/help`.
pub fn help_lines(skills: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(loaded) = loaded() {
        for (manifest, command) in loaded.commands() {
            lines.push(
                starlings_tui::chat::sanitize(&format!(
                    "/{:<22} {} (plugin {})",
                    command.name, command.description, manifest.name
                ))
                .into_owned(),
            );
        }
    }
    if !skills.is_empty() {
        lines.push(format!(
            "Skills as commands: {}",
            skills
                .iter()
                .map(|skill| format!("/{skill}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    lines
}

#[cfg(test)]
mod safe_mode_tests {
    use super::*;

    #[tokio::test]
    async fn safe_mode_loads_no_extensions() {
        let mut config = Config::default();
        config.run.safe_mode = true;
        config.llm_provider = format!("{}missing", plugins::PLUGIN_PREFIX);
        assert!(prepare(&mut config).is_empty());
        let kernel = Arc::new(AgentKernelImpl::new().unwrap());
        assert_eq!(
            install(&kernel, &config, None),
            vec!["Safe mode: no plugins, external memory, persona or skill directories"]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_pages_are_listed_and_served_from_inside_the_plugin_only() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("board");
        std::fs::create_dir_all(source.join("pages")).unwrap();
        std::fs::write(
            source.join("plugin.toml"),
            "name = \"board\"\nversion = \"1.0.0\"\n[[pages]]\nname = \"tasks\"\ntitle = \"Task <board>\"\nfile = \"pages/tasks.html\"\n[[pages]]\nname = \"gone\"\ntitle = \"Missing\"\nfile = \"pages/none.html\"\n",
        )
        .unwrap();
        std::fs::write(source.join("pages/tasks.html"), "<h1>Tasks</h1>").unwrap();
        std::fs::write(temp.path().join("secret.html"), "secret").unwrap();
        let settings = plugins::PluginSettings {
            dir: Some(temp.path().join("installed")),
            ..Default::default()
        };
        let store = settings.store();
        store
            .install(
                &plugins::source::Location::Path(source),
                true,
                plugins::scan::ScanMode::Off,
                false,
            )
            .unwrap();
        assert_eq!(
            store.manifest("board").unwrap().kinds,
            [plugins::PluginKind::Pages]
        );
        let index = pages_index(&settings);
        assert!(index.contains("href=\"/plugins/board/tasks\""), "{index}");
        assert!(
            index.contains("Task &lt;board&gt;"),
            "titles are escaped: {index}"
        );
        assert_eq!(
            page_in(&settings, "board", "tasks").unwrap(),
            b"<h1>Tasks</h1>"
        );
        assert_eq!(page_in(&settings, "board", "gone"), None);
        assert_eq!(page_in(&settings, "board", "other"), None);
        assert_eq!(page_in(&settings, "nobody", "tasks"), None);
        store.set_enabled("board", false).unwrap();
        assert_eq!(page_in(&settings, "board", "tasks"), None);
    }
}
