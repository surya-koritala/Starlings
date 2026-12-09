//! What `starlings` says when it is started before a model provider is set up.
//!
//! Without this the first run booted the kernel, created the data directory
//! and an agent row, and then stopped at a connection error that named a
//! provider the user never chose. In a terminal the first run starts
//! `starlings setup` instead; this text is for runs without one.

use std::path::Path;

use kernel::config::Config;
use starlings_i18n::t;

use crate::providers::provider_from_config;

/// Guidance for a start with no usable model provider, or `None` when the
/// configured provider can be built.
///
/// `config_path` is where the configuration was looked for; the text says
/// whether a file exists there so the reader knows what to create or edit.
pub fn missing_provider_guidance(config: &Config, config_path: &Path) -> Option<String> {
    // Building the on-device adapter loads the model; the normal start-up
    // path does that once and reports its own errors.
    if config.llm_provider == "on-device"
        || config.llm_provider.starts_with(plugins::PLUGIN_PREFIX)
        || provider_from_config(config).is_some()
    {
        return None;
    }
    let file_state = if config_path.exists() {
        t!("found, but it does not configure a usable provider")
    } else {
        t!("not found")
    };
    let provider = if config.llm_provider.is_empty() {
        t!("none").to_string()
    } else {
        t!(
            "{provider} (API key or address missing, or the name is unknown)",
            provider = config.llm_provider
        )
    };
    Some(format!(
        "{}\n\n  provider:      {provider}\n  configuration: {path} ({file_state})\n\n{}\n\n  starlings setup --provider anthropic --model claude-haiku-5-5 --non-interactive\n\n{}",
        t!("no model provider is configured, so there is nothing to send the prompt to."),
        t!("Run `starlings setup` in a terminal: it finds provider keys in the environment\nand model servers on this machine, lists the provider's models, makes one test\ncall and writes the file. Without a terminal:"),
        t!("with ANTHROPIC_API_KEY set (`starlings setup --help` lists every provider and\nflag), or export ANTHROPIC_API_KEY, OPENAI_API_KEY, OPENROUTER_API_KEY or\nGEMINI_API_KEY and run again. `starlings doctor` checks everything, and\n`starlings models` lists what the provider offers. More in docs/QUICKSTART.md."),
        path = config_path.display(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfigured_start_points_at_setup_and_a_configured_one_is_silent() {
        let missing = std::env::temp_dir().join(format!(
            "starlings-first-run-{}/config.toml",
            uuid::Uuid::new_v4()
        ));
        // A provider that needs an endpoint and has none, independent of any
        // key a developer shell may export.
        let unconfigured = Config {
            llm_provider: "no-such-provider".into(),
            ..Config::default()
        };
        let text = missing_provider_guidance(&unconfigured, &missing).expect("guidance");
        assert!(text.contains("no model provider is configured"));
        assert!(text.contains("no-such-provider"));
        assert!(text.contains(&missing.display().to_string()));
        assert!(text.contains("not found"));
        assert!(text.contains("starlings setup"));
        assert!(text.contains("docs/QUICKSTART.md"));

        let nothing = missing_provider_guidance(&Config::default(), &missing).expect("guidance");
        assert!(nothing.contains("provider:      none"), "{nothing}");

        // The preset has a default address and needs no key.
        let configured = Config {
            llm_provider: "llamacpp".into(),
            ..Config::default()
        };
        assert_eq!(missing_provider_guidance(&configured, &missing), None);
    }
}
