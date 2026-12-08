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
... --save                 Also write the choice to the configuration file";

/// A parsed `/model` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelCommand {
    Show,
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
    for word in words {
        match word {
            "--save" => save = true,
            _ if word.starts_with('-') || target.is_some() => {
                return Some(Err(format!("unknown argument '{word}'\n{USAGE}")))
            }
            _ => target = Some(word),
        }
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
        assert!(parse("/model a b").unwrap().is_err());
        assert!(parse("/model --save").unwrap().is_err());
    }
}
