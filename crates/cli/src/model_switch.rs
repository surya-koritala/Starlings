//! `/model` in the interactive session: show the provider's models, or move
//! the conversation to another model or provider. The conversation is kept.

use std::path::Path;

use kernel::config::Config;
use kernel::AgentKernelImpl;

use crate::providers::{known_provider, provider_from_config, register_providers};

/// Usage of `/model`.
pub const USAGE: &str = "/model                     Show the model and the provider's other models
/model MODEL               Use MODEL of the same provider for the rest of the conversation
/model PROVIDER:MODEL      Use another provider (its key from setup or the environment)
/model --for TASK [MODEL]  Show or set the model of one task: auxiliary (memory and skill
                           reviews, triage, summaries), compaction, subagent, flock-lead,
                           flock-follower; MODEL may be PROVIDER:MODEL, `default` clears it
... --save                 Also write the choice to the configuration file";

/// A parsed `/model` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelCommand {
    Show,
    /// `/model --for TASK [MODEL]`: the model of one task.
    Task {
        task: String,
        model: Option<String>,
        save: bool,
    },
    Switch {
        provider: Option<String>,
        model: Option<String>,
        save: bool,
    },
}

/// `None` when `line` is not `/model`; `Err` with the usage when it is
/// malformed.
pub fn parse(line: &str) -> Option<Result<ModelCommand, String>> {
    let mut words = line.split_whitespace();
    if words.next() != Some("/model") {
        return None;
    }
    let mut save = false;
    let mut target = None;
    let mut task = None;
    while let Some(word) = words.next() {
        match word {
            "--save" => save = true,
            "--for" => {
                let Some(name) = words.next().map(|name| name.replace('-', "_")) else {
                    return Some(Err(format!("--for needs a task\n{USAGE}")));
                };
                if !kernel::config::MODEL_TASKS.contains(&name.as_str()) {
                    return Some(Err(format!("unknown task '{name}'\n{USAGE}")));
                }
                task = Some(name);
            }
            _ if word.starts_with('-') || target.is_some() => {
                return Some(Err(format!("unknown argument '{word}'\n{USAGE}")))
            }
            _ => target = Some(word),
        }
    }
    if let Some(task) = task {
        return Some(Ok(ModelCommand::Task {
            task,
            model: target.map(str::to_string),
            save,
        }));
    }
    Some(Ok(match target {
        None if save => return Some(Err(format!("--save needs a model\n{USAGE}"))),
        None => ModelCommand::Show,
        Some(target) => match target.split_once(':') {
            // `ollama` model names carry a tag (`qwen3:8b`): only a known
            // provider id before the colon names a provider.
            Some((provider, model)) if known_provider(provider).is_some() => ModelCommand::Switch {
                provider: Some(provider.to_string()),
                model: (!model.is_empty()).then(|| model.to_string()),
                save,
            },
            _ => ModelCommand::Switch {
                provider: None,
                model: Some(target.to_string()),
                save,
            },
        },
    }))
}

/// Run `command` for `agent`, whose session configuration is `config`.
/// Returns the text to show.
pub async fn run(
    kernel: &AgentKernelImpl,
    agent: kernel::AgentId,
    config: &mut Config,
    command: ModelCommand,
    config_path: &Path,
) -> String {
    match command {
        ModelCommand::Task { task, model, save } => {
            set_task_model(kernel, config, &task, model, save, config_path)
        }
        ModelCommand::Show => match crate::models::list_models(config).await {
            Ok(listing) => format!(
                "{}{}",
                crate::models::render_table(&listing),
                "Switch with /model MODEL or /model PROVIDER:MODEL (add --save to keep it)."
            ),
            Err(error) => format!("{error}\n{USAGE}"),
        },
        ModelCommand::Switch {
            provider,
            model,
            save,
        } => {
            let mut next = config.clone();
            if let Some(provider) = provider.filter(|provider| *provider != config.llm_provider) {
                next.llm_provider = provider;
                next.provider.base_url = None;
                next.provider.api_key_env = None;
                next.provider.capabilities = kernel::connector::CapabilityOverrides::default();
                next.default_model = String::new();
                crate::credentials::hydrate(&mut next);
            }
            if let Some(model) = model {
                next.default_model = model;
            }
            if next.default_model.is_empty() {
                // A local server's first model when none was named.
                if let Ok(listing) = crate::models::list_models(&next).await {
                    if let Some(first) = listing.models.first() {
                        next.default_model = first.id.clone();
                    }
                }
            }
            if provider_from_config(&next).is_none() {
                return format!(
                    "{} cannot be used: its key or address is missing. Run `starlings setup --provider {}`.",
                    next.llm_provider, next.llm_provider
                );
            }
            register_providers(kernel, &next);
            if let Err(error) = kernel.set_agent_provider(agent, &next.llm_provider) {
                return format!("The model was not changed: {error}");
            }
            let name = known_provider(&next.llm_provider)
                .map_or(next.llm_provider.as_str(), |known| known.name)
                .to_string();
            let mut text = format!(
                "Now using {name} with {} for this conversation.",
                next.default_model
            );
            if save {
                match crate::setup::write_configuration(
                    config_path,
                    &next.llm_provider,
                    &next.default_model,
                    next.provider.base_url.as_deref(),
                ) {
                    Ok(()) => text.push_str(&format!(" Saved to {}.", config_path.display())),
                    Err(error) => text.push_str(&format!(" Not saved: {error}")),
                }
            }
            *config = next;
            text
        }
    }
}

/// Show or set the model of `task`. auxiliary, compaction and subagent
/// apply to agents started from now on in this session; the flock roles
/// apply to the next `starlings flock run`, so they are written when saved.
fn set_task_model(
    kernel: &AgentKernelImpl,
    config: &mut Config,
    task: &str,
    model: Option<String>,
    save: bool,
    config_path: &Path,
) -> String {
    let Some(model) = model else {
        return match config.models.task(task) {
            Some(spec) => format!("{task}: {spec}"),
            None => format!(
                "{task}: the main model ({} {}). Set one with /model --for {task} MODEL.",
                config.llm_provider, config.default_model
            ),
        };
    };
    let model = (model != "default").then_some(model);
    let mut next = config.clone();
    next.models.set_task(task, model.clone());
    let registered = match task {
        "auxiliary" => {
            kernel.set_auxiliary_provider(None);
            crate::providers::register_auxiliary_model(kernel, &next);
            kernel.auxiliary_provider().is_some()
        }
        "compaction" => {
            let id = crate::providers::register_task_model(kernel, &next, task);
            let found = id.is_some();
            kernel.set_compaction_provider(id);
            found
        }
        "subagent" => {
            let id = crate::providers::register_task_model(kernel, &next, task);
            let found = id.is_some();
            kernel.set_subagent_provider(id);
            found
        }
        "review" | "title" | "approval" | "triage" | "verifier" | "mcp" | "vision" => {
            let id = crate::providers::register_task_model(kernel, &next, task);
            let found = id.is_some();
            match task {
                "mcp" => kernel.set_default_sampling_provider(
                    id.clone().or_else(|| Some(next.llm_provider.clone())),
                ),
                "vision" => kernel.connector.set_vision_provider(id.clone()),
                _ => {}
            }
            kernel.set_task_provider(task, id);
            found
        }
        _ => true,
    };
    if model.is_some() && !registered {
        return format!("{task} was not changed: that model's provider cannot be set up (key or address missing).");
    }
    let mut text = match &model {
        Some(model) => format!("{task} now uses {model}."),
        None => format!("{task} now uses the main model."),
    };
    if save || task.starts_with("flock_") {
        match write_task_model(config_path, task, model.as_deref()) {
            Ok(()) => text.push_str(&format!(" Saved to {}.", config_path.display())),
            Err(error) => text.push_str(&format!(" Not saved: {error}")),
        }
    }
    *config = next;
    text
}

/// Write `[models] <task>` (or remove it) in the configuration at `path`,
/// keeping every other line.
pub fn write_task_model(path: &Path, task: &str, model: Option<&str>) -> Result<(), String> {
    let existing = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut document: toml_edit::DocumentMut = existing
        .parse()
        .map_err(|error| format!("the configuration is not valid TOML: {error}"))?;
    match model {
        Some(model) => {
            if !document.contains_key("models") {
                document["models"] = toml_edit::table();
            }
            document["models"][task] = toml_edit::value(model);
        }
        None => {
            if let Some(table) = document
                .get_mut("models")
                .and_then(|item| item.as_table_like_mut())
            {
                table.remove(task);
            }
        }
    }
    let text = document.to_string();
    Config::from_toml(&text)
        .map_err(|error| format!("the new configuration does not load: {error}"))?;
    kernel::config::write_owner_only_atomic(path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_lines_parse() {
        assert_eq!(parse("/help"), None);
        assert_eq!(parse("/model"), Some(Ok(ModelCommand::Show)));
        assert_eq!(
            parse("/model claude-haiku-5-5"),
            Some(Ok(ModelCommand::Switch {
                provider: None,
                model: Some("claude-haiku-5-5".into()),
                save: false
            }))
        );
        assert_eq!(
            parse("/model local:qwen3:8b --save"),
            Some(Ok(ModelCommand::Switch {
                provider: Some("local".into()),
                model: Some("qwen3:8b".into()),
                save: true
            }))
        );
        // An Ollama tag is part of the model name, not a provider.
        assert_eq!(
            parse("/model qwen3:8b"),
            Some(Ok(ModelCommand::Switch {
                provider: None,
                model: Some("qwen3:8b".into()),
                save: false
            }))
        );
        assert_eq!(
            parse("/model --for flock-lead groq:llama-3.3-70b-versatile --save"),
            Some(Ok(ModelCommand::Task {
                task: "flock_lead".into(),
                model: Some("groq:llama-3.3-70b-versatile".into()),
                save: true
            }))
        );
        assert_eq!(
            parse("/model --for compaction"),
            Some(Ok(ModelCommand::Task {
                task: "compaction".into(),
                model: None,
                save: false
            }))
        );
        assert!(parse("/model --for nothing m").unwrap().is_err());
        assert!(parse("/model --for").unwrap().is_err());
        assert!(parse("/model a b").unwrap().is_err());
        assert!(parse("/model --save").unwrap().is_err());
    }
}
