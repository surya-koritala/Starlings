//! `starlings models` — list the configured provider's models and what each
//! can do (the `lscpu` of the provider layer).
//!
//! ```text
//! starlings models [--config <file>] [--json]
//! ```
//!
//! Reads the configuration, asks the provider for its model listing, and
//! prints the result. It boots no kernel and writes nothing. Returns the
//! process exit code (0 = success, 2 = usage error, 1 = failure).

use std::path::Path;

use kernel::config::Config;
use starlings_cli::models;
use starlings_i18n::t;

const USAGE: &str = "\
Usage:
  starlings models [--config <file>] [--json] [--refresh]

List the models the configured provider reports, with context window and
capabilities. Values come from discovery, then [provider.capabilities]
overrides, then adapter defaults; see docs/PROVIDERS.md.

OPTIONS:
  --config <file>   Read this configuration file instead of the default
  --json            Print machine-readable JSON
  --refresh         Download the model catalog ([model_catalog] url) first";

/// Run the `models` subcommand. `args` is the full process argv; this is only
/// called when `args[1] == "models"`.
pub async fn run(args: &[String]) -> i32 {
    let mut json = false;
    let mut refresh = false;
    let mut config_path: Option<&str> = None;
    let mut index = 2;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {
                json = true;
                starlings_i18n::use_english();
            }
            "--refresh" => refresh = true,
            "--config" => {
                index += 1;
                match args.get(index) {
                    Some(path) => config_path = Some(path),
                    None => {
                        eprintln!(
                            "starlings models: {}\n\n{USAGE}",
                            t!("--config needs a file")
                        );
                        return 2;
                    }
                }
            }
            "--help" | "-h" | "help" => {
                println!("{USAGE}");
                return 0;
            }
            other => {
                eprintln!(
                    "starlings models: {}\n\n{USAGE}",
                    t!("unrecognized argument '{argument}'", argument = other)
                );
                return 2;
            }
        }
        index += 1;
    }
    let config = match config_path {
        Some(path) => Config::try_load_from(Path::new(path)),
        None => Config::try_load(),
    };
    let mut config = match config {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings models: {error}");
            return 1;
        }
    };
    if let Some(note) = starlings_cli::providers::complete_for_run(&mut config) {
        eprintln!("{note}");
    }
    let settings = &config.model_catalog;
    if settings.enabled && (refresh || starlings_cli::catalog::is_stale(settings)) {
        match starlings_cli::catalog::refresh(settings).await {
            Ok(count) if refresh => {
                eprintln!("{}", t!("Model catalog: {count} models.", count = count))
            }
            Ok(_) => {}
            Err(error) => eprintln!(
                "starlings models: {}",
                t!("the model catalog was not updated: {error}", error = error)
            ),
        }
    }
    starlings_cli::catalog::install(&config);
    match models::list_models(&config).await {
        Ok(listing) if json => match serde_json::to_string_pretty(&listing) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(error) => {
                eprintln!("starlings models: {error}");
                1
            }
        },
        Ok(listing) => {
            print!("{}", models::render_table(&listing));
            0
        }
        Err(error) => {
            eprintln!("starlings models: {error}");
            1
        }
    }
}
