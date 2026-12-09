//! `starlings fallback`: the `[[fallback]]` chain, edited in the
//! configuration file (comments kept) and checked.

use std::path::Path;

use kernel::config::{Config, FallbackSettings};

pub const USAGE: &str = "\
Usage:
  starlings fallback list [--json]       The chain, in the order it is tried
  starlings fallback add PROVIDER[:MODEL] [--model MODEL] [--base-url URL] [--at N]
                                         Add an entry (at the end, or at position N)
  starlings fallback remove N|PROVIDER[:MODEL]
                                         Remove an entry
  starlings fallback clear               Remove every entry
  starlings fallback check [--live]      Whether each entry can be set up; --live also
                                         makes one short call to each (it is billed)

The chain is tried in order when the provider before it fails with a rate limit, a
server error, a timeout or a dropped connection (docs/PROVIDERS.md).";

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings fallback: {message}");
    1
}

/// `PROVIDER:MODEL` split, as `[models]` values are.
fn parse_entry(config: &Config, spec: &str) -> FallbackSettings {
    let (provider, model) = match crate::providers::split_model_spec_in(config, spec) {
        (Some(provider), model) => (provider.to_string(), Some(model.to_string())),
        (None, provider) => (provider.to_string(), None),
    };
    FallbackSettings {
        provider,
        model: model.filter(|model| !model.is_empty()),
        base_url: None,
    }
}

fn describe(entry: &FallbackSettings) -> String {
    let mut text = entry.provider.clone();
    if let Some(model) = &entry.model {
        text.push_str(&format!(" {model}"));
    }
    if let Some(url) = &entry.base_url {
        text.push_str(&format!(" at {url}"));
    }
    text
}

/// Write `chain` as the `[[fallback]]` tables of the file at `path`.
pub fn write_chain(path: &Path, chain: &[FallbackSettings]) -> Result<(), String> {
    let mut file = crate::mcp::ConfigFile::open(path)?;
    let document = file.document_mut();
    document.remove("fallback");
    if !chain.is_empty() {
        let mut tables = toml_edit::ArrayOfTables::new();
        for entry in chain {
            let mut table = toml_edit::Table::new();
            table["provider"] = toml_edit::value(entry.provider.as_str());
            if let Some(model) = &entry.model {
                table["model"] = toml_edit::value(model.as_str());
            }
            if let Some(url) = &entry.base_url {
                table["base_url"] = toml_edit::value(url.as_str());
            }
            tables.push(table);
        }
        document.insert("fallback", toml_edit::Item::ArrayOfTables(tables));
    }
    Config::from_toml(&document.to_string())
        .map_err(|error| format!("the configuration would not load: {error}"))?;
    file.save()
}

/// The position (from 0) `target` names: a number from 1, or an entry.
fn position(config: &Config, chain: &[FallbackSettings], target: &str) -> Option<usize> {
    if let Ok(number) = target.parse::<usize>() {
        return (1..=chain.len()).contains(&number).then(|| number - 1);
    }
    let wanted = parse_entry(config, target);
    chain.iter().position(|entry| {
        entry.provider == wanted.provider && (wanted.model.is_none() || entry.model == wanted.model)
    })
}

/// `starlings fallback ...`. Returns the exit status.
pub async fn run(args: &[String]) -> i32 {
    let path = kernel::config::config_file_path();
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let mut chain = config.fallback.clone();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["list"] | ["list", "--json"] => {
            if words.contains(&"--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&chain).unwrap_or_default()
                );
            } else if chain.is_empty() {
                println!("No fallback is configured. Add one with `starlings fallback add PROVIDER[:MODEL]`.");
            } else {
                println!("Primary: {} {}", config.llm_provider, config.default_model);
                for (index, entry) in chain.iter().enumerate() {
                    println!("  {}. {}", index + 1, describe(entry));
                }
            }
            0
        }
        ["add", spec, rest @ ..] => {
            let mut entry = parse_entry(&config, spec);
            let mut at = chain.len();
            let mut options = rest.iter();
            while let Some(option) = options.next() {
                let Some(value) = options.next() else {
                    return fail(format!("{option} needs a value\n\n{USAGE}"));
                };
                match *option {
                    "--model" => entry.model = Some(value.to_string()),
                    "--base-url" => entry.base_url = Some(value.to_string()),
                    "--at" => match value.parse::<usize>() {
                        Ok(number) if (1..=chain.len() + 1).contains(&number) => at = number - 1,
                        _ => return fail(format!("--at takes 1 to {}", chain.len() + 1)),
                    },
                    other => return fail(format!("unknown option '{other}'\n\n{USAGE}")),
                }
            }
            if crate::providers::known_provider(&entry.provider).is_none()
                && !config.providers.contains_key(&entry.provider)
            {
                return fail(format!(
                    "unknown provider '{}' (`starlings setup --provider ID` lists them)",
                    entry.provider
                ));
            }
            let shown = describe(&entry);
            chain.insert(at, entry);
            match write_chain(&path, &chain) {
                Ok(()) => {
                    println!("Fallback {}: {shown}.", at + 1);
                    0
                }
                Err(error) => fail(error),
            }
        }
        ["remove" | "rm", target] => match position(&config, &chain, target) {
            Some(index) => {
                let removed = chain.remove(index);
                match write_chain(&path, &chain) {
                    Ok(()) => {
                        println!("Removed fallback {}: {}.", index + 1, describe(&removed));
                        0
                    }
                    Err(error) => fail(error),
                }
            }
            None => fail(format!(
                "no fallback '{target}' (`starlings fallback list`)"
            )),
        },
        ["clear"] => match write_chain(&path, &[]) {
            Ok(()) => {
                println!("Removed {} fallback(s).", chain.len());
                0
            }
            Err(error) => fail(error),
        },
        ["check", rest @ ..] if rest.iter().all(|word| *word == "--live") => {
            let live = !rest.is_empty();
            let mut failed = 0;
            for (index, entry) in chain.iter().enumerate() {
                let fallback = crate::providers::fallback_config(&config, entry);
                let state = if crate::providers::provider_from_config(&fallback).is_none() {
                    failed += 1;
                    "cannot be set up (no key or address); it is skipped".to_string()
                } else if live {
                    match crate::setup::test_call(&fallback).await {
                        Ok((took, reply)) => {
                            format!("answered in {} ms: {reply}", took.as_millis())
                        }
                        Err(error) => {
                            failed += 1;
                            format!("failed: {error}")
                        }
                    }
                } else {
                    "can be set up".to_string()
                };
                println!("  {}. {}: {state}", index + 1, describe(entry));
            }
            if chain.is_empty() {
                println!("No fallback is configured.");
            }
            i32::from(failed > 0)
        }
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            0
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chain_is_written_in_order_and_keeps_the_rest_of_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "# mine\nllm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/x\"\n[api_keys]\n",
        )
        .unwrap();
        let config = Config::default();
        let chain = vec![
            parse_entry(&config, "openrouter:anthropic/claude-sonnet-4.5"),
            FallbackSettings {
                base_url: Some("http://127.0.0.1:8080/v1".into()),
                ..parse_entry(&config, "llamacpp")
            },
        ];
        write_chain(&path, &chain).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mine"));
        let loaded = Config::from_toml(&text).unwrap();
        assert_eq!(loaded.fallback, chain);
        assert_eq!(position(&loaded, &loaded.fallback, "2"), Some(1));
        assert_eq!(position(&loaded, &loaded.fallback, "openrouter"), Some(0));
        assert_eq!(position(&loaded, &loaded.fallback, "groq"), None);
        assert_eq!(position(&loaded, &loaded.fallback, "3"), None);
        write_chain(&path, &[]).unwrap();
        assert!(Config::from_toml(&std::fs::read_to_string(&path).unwrap())
            .unwrap()
            .fallback
            .is_empty());
    }

    #[test]
    fn a_model_with_a_colon_stays_whole() {
        let config = Config::default();
        assert_eq!(
            parse_entry(&config, "local:qwen3:8b").model.as_deref(),
            Some("qwen3:8b")
        );
    }
}
