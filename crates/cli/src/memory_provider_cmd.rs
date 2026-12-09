//! `starlings memory setup|status|off|reset`: the external memory provider
//! (`[external_memory]`, docs/MEMORY.md).

use std::time::{Duration, Instant};

use plugins::memory::{MemorySettings, PROVIDERS};
use plugins::PluginChannel;
use serde_json::{json, Value};

/// Usage of the command.
pub const MEMORY_PROVIDER_USAGE: &str = "starlings memory <COMMAND> (docs/MEMORY.md):\n\
  setup PROVIDER [--base-url URL] [--api-key-env NAME] [--user-id ID] [--workspace NAME]\n\
        [--path FILE]            choose mem0, honcho, zep, http, file or plugin:NAME and check it\n\
  status                         the provider, its key and one recall round trip\n\
  off                            stop using an external provider (its settings are kept)\n\
  reset --yes                    forget what the provider holds (file and plugin providers)\n\
  Options: --json prints JSON.";

fn set_keys(values: &[(&str, Option<toml_edit::Item>)]) -> Result<(), String> {
    let path = kernel::config::config_file_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let table = document
        .entry("external_memory")
        .or_insert_with(toml_edit::table)
        .as_table_mut()
        .ok_or("[external_memory] is not a table")?;
    for (key, value) in values {
        match value {
            Some(value) => {
                table.insert(key, value.clone());
            }
            None => {
                table.remove(key);
            }
        }
    }
    let check: toml::Table =
        toml::from_str(&document.to_string()).map_err(|error| error.to_string())?;
    if let Some(section) = check.get("external_memory") {
        section
            .clone()
            .try_into::<MemorySettings>()
            .map_err(|error| format!("invalid [external_memory]: {error}"))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(&path, document.to_string())
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn data_dir() -> std::path::PathBuf {
    kernel::config::Config::try_load()
        .map(|config| config.data_dir)
        .unwrap_or_default()
}

/// The provider's state and one recall round trip.
async fn status() -> Result<Value, String> {
    let settings = MemorySettings::load()?;
    if matches!(settings.provider.as_str(), "" | "none" | "off") {
        return Ok(
            json!({"provider": null, "note": "no external memory provider; `starlings memory setup PROVIDER` chooses one"}),
        );
    }
    let key = settings.key_variable();
    let key_set = key
        .as_ref()
        .is_some_and(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()));
    let mut value = json!({
        "provider": settings.provider,
        "base_url": settings.base_url,
        "key_variable": key,
        "key_set": key_set,
        "prefetch": settings.prefetch,
        "sync": settings.sync,
    });
    if settings.provider == "file" {
        value["file"] = json!(settings.file_path(&data_dir()).display().to_string());
    }
    let started = Instant::now();
    let reached: Result<(), String> = match settings.plugin() {
        Some(name) => match plugin_channel(name).await {
            Ok((_kernel, channel)) => channel
                .request(
                    "starlings/memory/prefetch",
                    json!({"session": "status-check", "query": "status check", "user_id": settings.user_id, "top_k": 1}),
                    Some(Duration::from_secs(settings.timeout_secs.max(1))),
                )
                .await
                .map(|_| ()),
            Err(error) => Err(error),
        },
        None => match plugins::memory::build(&settings, &data_dir(), |_| {
            Err("not a plugin".to_string())
        }) {
            Ok(Some(provider)) => tokio::time::timeout(
                Duration::from_secs(settings.timeout_secs.max(1) + 2),
                provider.prefetch("status-check", "status check"),
            )
            .await
            .map_err(|_| "timed out".to_string())
            .and_then(|reply| reply)
            .map(|_| ()),
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        },
    };
    value["reachable"] = json!(reached.is_ok());
    value["round_trip_ms"] = json!(started.elapsed().as_millis() as u64);
    if let Err(error) = reached {
        value["error"] = json!(error);
    }
    Ok(value)
}

/// A kernel running the enabled plugins' programs, and the channel to
/// plugin `name`.
async fn plugin_channel(
    name: &str,
) -> Result<
    (
        kernel::AgentKernelImpl,
        std::sync::Arc<plugins::host::McpChannel>,
    ),
    String,
> {
    let mut config = kernel::config::Config::default();
    let mut loaded = plugins::Loaded::from_config_file();
    loaded.apply(&mut config);
    if loaded
        .plugin(name)
        .is_none_or(|manifest| manifest.memory.is_none())
    {
        return Err(format!(
            "plugin '{name}' is not an installed, enabled memory provider"
        ));
    }
    let kernel = kernel::AgentKernelImpl::new().map_err(|error| error.to_string())?;
    kernel
        .configure_mcp(config.mcp)
        .map_err(|error| error.to_string())?;
    let channel = plugins::host::McpChannel::new(kernel.mcp().clone(), name);
    Ok((kernel, channel))
}

async fn run_command(arguments: &[String]) -> Result<Value, String> {
    let mut positional = Vec::new();
    let mut options: Vec<(&str, String)> = Vec::new();
    let mut yes = false;
    let mut iterator = arguments.iter();
    while let Some(argument) = iterator.next() {
        match argument.as_str() {
            "--json" => {}
            "--yes" | "-y" => yes = true,
            option @ ("--base-url" | "--api-key-env" | "--user-id" | "--workspace" | "--path") => {
                let value = iterator
                    .next()
                    .ok_or_else(|| format!("{option} needs a value"))?;
                options.push((option.trim_start_matches("--"), value.clone()));
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => positional.push(argument.clone()),
        }
    }
    match positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["setup", provider] => {
            if !PROVIDERS.contains(provider) && !provider.starts_with(plugins::PLUGIN_PREFIX) {
                return Err(format!(
                    "unknown provider '{provider}': {} or plugin:NAME",
                    PROVIDERS.join(", ")
                ));
            }
            let mut keys: Vec<(&str, Option<toml_edit::Item>)> =
                vec![("provider", Some(toml_edit::value(*provider)))];
            for (key, value) in &options {
                let key = key.replace('-', "_");
                let key: &str = match key.as_str() {
                    "base_url" => "base_url",
                    "api_key_env" => "api_key_env",
                    "user_id" => "user_id",
                    "workspace" => "workspace",
                    _ => "path",
                };
                keys.push((key, Some(toml_edit::value(value.as_str()))));
            }
            set_keys(&keys)?;
            let mut value = status().await?;
            value["configured"] = json!(true);
            Ok(value)
        }
        ["status"] | [] => status().await,
        ["off"] => {
            set_keys(&[("provider", Some(toml_edit::value("")))])?;
            Ok(
                json!({"provider": null, "note": "external memory is off; its settings are kept for `memory setup`"}),
            )
        }
        ["reset"] => {
            let settings = MemorySettings::load()?;
            if !yes {
                return Err(format!(
                    "reset forgets everything provider '{}' holds; run again with --yes",
                    settings.provider
                ));
            }
            match settings.plugin() {
                Some(name) => {
                    let (_kernel, channel) = plugin_channel(name).await?;
                    plugins::memory::reset_plugin(channel.as_ref()).await?;
                    Ok(json!({"reset": settings.provider}))
                }
                None if settings.provider == "file" => {
                    let file = settings.file_path(&data_dir());
                    match std::fs::remove_file(&file) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(format!("{}: {error}", file.display())),
                    }
                    Ok(json!({"reset": "file", "file": file.display().to_string()}))
                }
                None => Err(format!(
                    "provider '{}' keeps its memories in its own service: delete them there (its dashboard or API)",
                    settings.provider
                )),
            }
        }
        _ => Err(MEMORY_PROVIDER_USAGE.to_string()),
    }
}

fn lines(value: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    match value.get("provider").and_then(Value::as_str) {
        None => lines.push(
            value["note"]
                .as_str()
                .unwrap_or("no external memory provider")
                .to_string(),
        ),
        Some(provider) => {
            lines.push(format!("Provider: {provider}"));
            if let Some(key) = value["key_variable"].as_str() {
                lines.push(format!(
                    "Key: {key} ({})",
                    if value["key_set"] == true {
                        "set"
                    } else {
                        "NOT set"
                    }
                ));
            }
            if let Some(file) = value["file"].as_str() {
                lines.push(format!("File: {file}"));
            }
            if value.get("reachable").is_some() {
                lines.push(match value["error"].as_str() {
                    None => format!("Recall: ok ({} ms)", value["round_trip_ms"]),
                    Some(error) => format!("Recall: FAILED: {error}"),
                });
            }
        }
    }
    if let Some(reset) = value["reset"].as_str() {
        lines = vec![format!("Forgot everything {reset} held.")];
    }
    lines
}

/// `starlings memory ...`; the exit status.
pub async fn run(arguments: &[String]) -> i32 {
    if arguments
        .iter()
        .any(|argument| matches!(argument.as_str(), "-h" | "--help" | "help"))
    {
        println!("{MEMORY_PROVIDER_USAGE}");
        return 0;
    }
    let json_output = arguments.iter().any(|argument| argument == "--json");
    match run_command(arguments).await {
        Ok(value) => {
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
            } else {
                for line in lines(&value) {
                    println!("{}", kernel::mcp::printable(&line));
                }
            }
            if value.get("error").is_some() {
                1
            } else {
                0
            }
        }
        Err(error) => {
            eprintln!("starlings memory: {}", kernel::mcp::printable(&error));
            2
        }
    }
}
