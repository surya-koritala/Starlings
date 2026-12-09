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
    let mut loaded = Loaded::from_config_file();
    loaded.apply(config);
    let problems = loaded.problems.clone();
    let _ = LOADED.set(loaded);
    problems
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
