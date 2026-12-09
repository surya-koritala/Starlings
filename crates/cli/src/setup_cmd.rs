//! `starlings setup`, `starlings model` and `starlings doctor`: argument
//! parsing. None of them boots a kernel.

use std::io::{self, BufRead};
use std::path::PathBuf;

use starlings_cli::setup::{Prompter, SetupOptions};
use starlings_i18n::t;

const SETUP_USAGE: &str = "\
Usage:
  starlings setup [OPTIONS]
  starlings setup <SECTION>   Go through one table of the configuration key by key
                              (`provider` or `model`: the provider setup above)
                              (display, sessions, run, logging, network, updates,
                              budgets, sandbox, ...; docs/CONFIG_REFERENCE.md)
  starlings model [MODEL] [OPTIONS]

`setup` chooses a provider (keys found in the environment and model servers
running on this machine are offered first), takes its API key, lists the
provider's models, makes one test call and writes the configuration. Only the
provider lines of an existing configuration change. A key you type is kept in
the operating system's credential store (macOS Keychain, Windows Credential
Manager, Linux Secret Service), or where there is none in credentials.json
beside the configuration, readable only by you.

`model` does the same for the model only, keeping the provider unless
--provider names another.

Answers come from a terminal or, line by line, from standard input; with
--non-interactive nothing is asked and flags, the environment and what is
detected decide.

OPTIONS:
  --provider <ID>       anthropic, openai, openrouter, gemini, local (Ollama),
                        lmstudio, vllm, llamacpp, openai-compatible, groq,
                        deepseek, huggingface, azure-openai, mistral, xai,
                        together, fireworks, cerebras, perplexity, bedrock,
                        vertex, glyd
                        (default: STARLINGS_PROVIDER)
  --model <ID>          The model (default: STARLINGS_MODEL, else chosen from
                        the provider's list)
  --base-url <URL>      The server address (local and OpenAI-compatible servers)
  --api-key-stdin       Read the API key from the first line of standard input
  --non-interactive     Never ask (also --yes)
  --no-test             Skip the test call
  --config <FILE>       Write this configuration file instead of the default
  -h, --help            Print this help";

const DOCTOR_USAGE: &str = "\
Usage:
  starlings doctor [--call] [--fix] [--ack <CHECK>] [--json] [--config <FILE>]

Check the configuration, the API key (never shown), that the provider answers
and lists the model, the process sandbox of this platform, the data directory
and its disk, MCP servers, and git. Each problem comes with its fix. Exit
status 1 when something must be fixed before a run.

OPTIONS:
  --call             Also make one short model call (also --live)
  --fix              First make the repairs that need no decision: create the data
                     directory, make the configuration and key files readable by
                     you only, rewrite settings that have a newer spelling
  --ack <CHECK>      Show the warning of CHECK as information from now on
  --json             Print the checks as JSON
  --config <FILE>    Check this configuration file instead of the default";

fn usage_error(command: &str, message: &str, usage: &str) -> i32 {
    eprintln!("starlings {command}: {message}\n\n{usage}");
    2
}

fn value(args: &[String], index: &mut usize) -> Option<String> {
    *index += 1;
    args.get(*index).cloned()
}

fn stdin_is_terminal() -> bool {
    // SAFETY: isatty only inspects the descriptor.
    unsafe { libc::isatty(0) != 0 }
}

/// `STARLINGS_CONFIG` holding a relative path is refused, as at a start.
fn relative_config_path(command: &str) -> bool {
    if let Some(Err(path)) = kernel::config::explicit_config_path() {
        eprintln!(
            "starlings {command}: {}",
            t!(
                "{variable} must be an absolute path, not {path}",
                variable = kernel::config::CONFIG_PATH_ENV,
                path = path.display()
            )
        );
        return true;
    }
    false
}

/// Run `starlings setup` or `starlings model`. `args` is the full argv.
pub async fn run_setup(args: &[String]) -> i32 {
    let command = args[1].as_str();
    if relative_config_path(command) {
        return 1;
    }
    let mut options = SetupOptions {
        provider: std::env::var("STARLINGS_PROVIDER")
            .ok()
            .filter(|value| !value.is_empty()),
        model: std::env::var("STARLINGS_MODEL")
            .ok()
            .filter(|value| !value.is_empty()),
        model_only: command == "model",
        config_path: kernel::config::config_file_path(),
        ..SetupOptions::default()
    };
    let mut index = 2;
    while index < args.len() {
        let flag = args[index].as_str();
        match flag {
            "-h" | "--help" | "help" => {
                println!("{SETUP_USAGE}");
                return 0;
            }
            "--provider" | "--model" | "--base-url" | "--config" => {
                let Some(given) = value(args, &mut index) else {
                    return usage_error(
                        command,
                        &t!("{flag} needs a value", flag = flag),
                        SETUP_USAGE,
                    );
                };
                match flag {
                    "--provider" => options.provider = Some(given),
                    "--model" => options.model = Some(given),
                    "--base-url" => options.base_url = Some(given),
                    _ => options.config_path = PathBuf::from(given),
                }
            }
            "--api-key-stdin" => options.api_key_stdin = true,
            "--non-interactive" | "--yes" | "-y" => options.non_interactive = true,
            "--no-test" => options.skip_test = true,
            "provider" | "model" if command == "setup" && index == 2 => {}
            _ if command == "setup" && index == 2 && !flag.starts_with('-') => {
                let path = kernel::config::config_file_path();
                let stdin = std::io::stdin();
                return match starlings_cli::config_cmd::setup_section(
                    &path,
                    flag,
                    &mut stdin.lock(),
                    &mut std::io::stderr(),
                ) {
                    Ok(changed) => {
                        eprintln!(
                            "{}",
                            t!(
                                "{count} setting(s) changed in {path}",
                                count = changed,
                                path = path.display()
                            )
                        );
                        0
                    }
                    Err(error) => usage_error(command, &error, SETUP_USAGE),
                };
            }
            _ if command == "model" && !flag.starts_with('-') && options.model.is_none() => {
                options.model = Some(flag.to_string());
                options.non_interactive = true;
            }
            _ => {
                return usage_error(
                    command,
                    &t!("unrecognized argument '{argument}'", argument = flag),
                    SETUP_USAGE,
                )
            }
        }
        index += 1;
    }
    if !options.config_path.is_absolute() {
        options.config_path = match std::path::absolute(&options.config_path) {
            Ok(path) => path,
            Err(error) => return usage_error(command, &error.to_string(), SETUP_USAGE),
        };
    }
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut out = io::stdout();
    let terminal = stdin_is_terminal();
    let mut prompter = Prompter::new(&mut input as &mut dyn BufRead, &mut out, terminal);
    match starlings_cli::setup::run(options, &mut prompter).await {
        Ok(_) => 0,
        Err(error) => {
            eprintln!("starlings {command}: {error}");
            1
        }
    }
}

/// Run `starlings doctor`. `args` is the full argv.
pub async fn run_doctor(args: &[String]) -> i32 {
    if relative_config_path("doctor") {
        return 1;
    }
    let (mut call, mut json, mut fix) = (false, false, false);
    let mut acknowledge = Vec::new();
    let mut path = kernel::config::config_file_path();
    let mut index = 2;
    while index < args.len() {
        match args[index].as_str() {
            "-h" | "--help" | "help" => {
                println!("{DOCTOR_USAGE}");
                return 0;
            }
            "--call" | "--live" => call = true,
            "--json" => {
                json = true;
                starlings_i18n::use_english();
            }
            "--fix" => fix = true,
            "--ack" => match value(args, &mut index) {
                Some(name) => acknowledge.push(name),
                None => {
                    return usage_error("doctor", t!("--ack needs a check's name"), DOCTOR_USAGE)
                }
            },
            "--config" => match value(args, &mut index) {
                Some(given) => path = PathBuf::from(given),
                None => return usage_error("doctor", t!("--config needs a file"), DOCTOR_USAGE),
            },
            other => {
                return usage_error(
                    "doctor",
                    &t!("unrecognized argument '{argument}'", argument = other),
                    DOCTOR_USAGE,
                )
            }
        }
        index += 1;
    }
    if fix {
        let done = starlings_cli::doctor_fix::apply(&path);
        for line in &done {
            eprintln!("{}", t!("fixed: {change}", change = line));
        }
        if done.is_empty() {
            eprintln!("{}", t!("Nothing could be fixed automatically."));
        }
    }
    let mut checks = starlings_cli::doctor::run(&path, call).await;
    checks.extend(starlings_cli::doctor_fix::checks(&path));
    if let Ok(config) = kernel::config::Config::try_load_from(&path) {
        for name in &acknowledge {
            if let Err(error) = starlings_cli::doctor_fix::acknowledge(&config, name) {
                eprintln!("starlings: {error}");
            }
        }
        starlings_cli::doctor_fix::apply_acknowledged(&config, &mut checks);
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&checks).unwrap_or_default()
        );
    } else {
        print!("{}", starlings_cli::doctor::render(&checks));
    }
    i32::from(
        checks
            .iter()
            .any(|check| check.status == starlings_cli::doctor::Status::Fail),
    )
}

/// Run the interactive setup for a first start in a terminal; its text goes
/// to standard error, like the session's prompts.
pub async fn first_run_setup() -> Result<(), String> {
    let options = SetupOptions {
        config_path: kernel::config::config_file_path(),
        ..SetupOptions::default()
    };
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut out = io::stderr();
    let mut prompter = Prompter::new(&mut input as &mut dyn BufRead, &mut out, true);
    starlings_cli::setup::run(options, &mut prompter)
        .await
        .map(|_| ())
}
