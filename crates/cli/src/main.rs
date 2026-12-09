//! Starlings — CLI (headless terminal agent)
//!
//! Usage:
//!   starlings                        # Interactive chat (full screen on a terminal)
//!   starlings --plain                # Interactive line REPL
//!   starlings --version              # Print the exact build version and exit
//!   starlings --conversation ID      # Resume conversation
//!   starlings -c "do something"      # One-shot command
//!   starlings --dry-run -c "..."     # Plan only: no changing tool executes
//!   starlings -c "..." --output json # Newline-delimited JSON events (docs/HEADLESS.md)
//!   echo "text" | starlings "prompt" # Pipe mode
//!   starlings acp                    # Agent Client Protocol agent on stdio
//!   starlings update | uninstall     # Update or remove an installer-made installation
//!   starlings mcp add|list|test|...  # Manage MCP servers (docs/MCP.md)
//!
//! Every prompt is a turn on the in-process conversation hub
//! (`harness_server::ConversationHub`), the same runtime `starlings-server`
//! serves to wire clients: this binary builds no agent executor of its own.

use std::io::{self, BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use harness_server::{ConversationHub, HubConfig};
use kernel::config::Config;
use kernel::connector::AgentConnector;
use kernel::conversation::{StopReason, TurnMode};
use kernel::AgentKernelImpl;
use starlings_cli::commands::{self, Chat, Effect};
use starlings_cli::providers::register_providers;
use starlings_cli::session::{failure_event, output_format, OutputFormat, Terminal, TurnReport};
use starlings_tui::chat::sanitize_lines as inert;
use tokio::sync::Notify;

mod flock_cmd;
mod logging;
mod mcp_cmd;
mod models_cmd;
mod policy_cmd;
mod setup_cmd;
/// Canonical `starlings` usage text, mirroring the module documentation above.
const USAGE: &str = "\
Starlings — headless terminal agent.

USAGE:
  starlings                          Interactive chat (the first start runs setup; the line
                                     REPL when not on a terminal)
  starlings setup                    Choose a provider, key and model; test; save
  starlings model [MODEL]            Change the model (or, with --provider, the provider)
  starlings doctor [--call]          Check everything a run needs, with a fix for each problem
  starlings \"prompt\"                 One-shot prompt (also reads piped stdin)
  starlings -c \"do something\"        One-shot command
  starlings --conversation ID        Resume a conversation (the ID printed by /id)
  starlings --orchestrate            Plan first: research runs, changes wait for approval
  starlings acp [--orchestrate]      Agent Client Protocol agent on stdin/stdout (docs/ACP.md)
  starlings acp --check | --setup [zed|jetbrains|vscode|all] [--print]
                                     Is it ready for an editor; add it to an editor's agents
  starlings acp --setup-browser [--yes]
                                     Find or install Chromium; turn on the browser tools
  starlings --dry-run -c \"...\"       Plan only: read-only tools run, no changing tool executes
  starlings policy <ARGS...>         Validate or dry-run a policy document (offline)
  starlings models [--json] [--refresh]
                                     List the provider's models and capabilities
                                     (--refresh downloads the model catalog first)
  starlings hooks <COMMAND>          List, test and check the configured hooks
                                     (starlings hooks help, docs/HOOKS.md)
  starlings mcp <COMMAND>            Add, list, test, sign in to and remove MCP servers
                                     (starlings mcp help, docs/MCP.md)
  starlings flock run [OPTIONS] TASK...  A lead writes a skill per task family; followers
                                     run it (starlings flock --help, docs/FLOCK.md)
  starlings update [--check]         Install the newest release of this installation's
                                     channel (starlings update --help, docs/INSTALL.md)
  starlings uninstall [--purge]      Remove what the installer added
  starlings skill install <GIT_URL|PATH>  Install Agent Skills (a skill directory or a
                                     repository of them); also list, show, enable, ...
                                     (starlings skill --help, docs/SKILLS.md)
  starlings skill search|browse|install|update|audit ...
                                     The skills hub: shipped skills, indexes and git sources
  starlings plugin list|install|remove|enable|disable|update|search
                                     Plugins: tools, commands, hooks, providers, platforms,
                                     memory providers (starlings plugin --help, docs/PLUGINS.md)
  starlings journey [--graph mermaid|dot]  What Starlings has learned over time
  starlings memory setup|status|off|reset   The external memory provider ([external_memory])
  starlings import <claude-code|codex|openclaw|cursor> [--dry-run]
                                     Bring over another agent's skills, memory, instruction
                                     files and MCP servers, untrusted until you enable them
  starlings gateway [setup|pair|status]  Talk to the agent from Telegram, Discord, Slack or
                                     email (starlings gateway --help, docs/GATEWAY.md)
  starlings connectors [list|accounts|connect|rename|disconnect]
                                     Hosted app connectors (Linear, Notion, GitHub, ...)
                                     and their accounts (docs/CONNECTORS.md)
  starlings dashboard [start|stop|status|register|password|users|sign-out]
                                     The web dashboard and its accounts
                                     (starlings dashboard --help, docs/DASHBOARD.md)
  starlings serve [--bind ADDR]      HTTP API: OpenAI-compatible /v1/chat/completions,
                                     /v1/responses, /v1/models; sessions and jobs
                                     (starlings serve --help, docs/API_SERVER.md)
  starlings device serve [OPTIONS]   Run a hosted agent's commands on this computer
                                     (starlings device --help, docs/SANDBOX.md)
  starlings voice [status|models [--download]]
                                     Voice setup; check or fetch wake word models (docs/VOICE.md)
  starlings jobs add|list|remove|pause|resume|run-now
                                     Scheduled prompts, run by the gateway (starlings jobs --help)
  starlings approvals test TOOL [JSON]  What [approvals] does with that call
  starlings pause [--reason TEXT] | unpause
                                     Emergency stop: no agent starts a tool call or turn on
                                     any surface until unpause (--status shows it)
  starlings vault init|list|set|remove|status
                                     The encrypted vault for saved logins and keys
  starlings security audit [--fail-on LEVEL] [--json]
                                     Settings that weaken security, each with its fix
  starlings login [NAME]             Sign in to a provider in the browser or with a device
                                     code; logout NAME forgets it (docs/AUTH.md)
  starlings auth list|add|remove|priority|refresh
                                     Stored keys, key pools and sign-ins (no values shown)
  starlings fallback list|add|remove|clear|check [--live]
                                     The fallback provider chain
  starlings usage [--provider ID]    The provider's rate limits and account credit
  starlings moa list|configure|delete|run
                                     Mixtures of agents (docs/MOA.md); /moa in a conversation
  starlings local hardware|list|download|remove|run
                                     Model files on this machine and a local server for them
  starlings peer add|list|remove|send   Peer gateways and messages to them (docs/PEERS.md)
  starlings profile list|create|use|delete
                                     Separate configurations, data and keys
  starlings browser connect|vault
                                     Attach to a running browser; saved logins (docs/COMPUTER_CONTROL.md)
  starlings board list|show|create|move|comment|done
                                     The task board the agents' kanban_* tools work on

OPTIONS:
  -c <COMMAND>                   Run one command and exit
  --conversation <ID>            Resume conversation <ID>; with --orchestrate a plan
                                 left waiting for approval is shown again
  --orchestrate                  Understand, plan and report before changing anything;
                                 with -c or piped input a plan that needs approval ends
                                 the run with exit status 3 (see docs/HARNESS.md)
  --dry-run                      Judge changing tool calls instead of executing them;
                                 the output ends with a table of what would have happened
  --output <text|json>           What a headless run (-c, a prompt argument, piped input)
                                 writes on standard output: the answer (text, default) or
                                 newline-delimited JSON events (docs/HEADLESS.md)
  --reasoning-effort <LEVEL>     Ask the model for minimal, low, medium, high, xhigh or max effort
                                 where it supports a setting (default: [provider]
                                 reasoning_effort, else the provider's own)
  --backend <NAME>               Run commands on this backend for this run: process, ssh,
                                 docker, apptainer, modal, daytona, vercel, device, gateway
                                 or plugin (default: [sandbox] isolation; docs/SANDBOX.md)
  --approvals <MODE>             Approval mode for this run: manual, smart (a second model
                                 screens each call) or off (default: [approvals] mode)
  --yolo                         The same as --approvals off
  --no-project-instructions      Do not add AGENTS.md / CLAUDE.md files to the prompt
  --plain                        Use the line REPL instead of the full-screen chat
  --profile <NAME>               Use profile NAME (also STARLINGS_PROFILE)
  --open | --guarded             Security mode of this run (default open; also
                                 STARLINGS_SECURITY_MODE and [security] mode). Open gives
                                 the model your full machine access: every tool, no
                                 approval prompts, commands on this machine. See
                                 docs/SECURITY_MODES.md
  -h, --help                     Print this help and exit
  -V, --version                  Print the exact build version and exit

Provider, model, data directory and permission profile come from the configuration
file `starlings setup` writes (with no file, a provider key in the environment is
used); see docs/QUICKSTART.md and docs/PROVIDERS.md. `starlingsctl` is the canonical
operator client for an already-running kernel.";

/// Options `starlings` understands. Anything else beginning with `-` is a usage
/// error: without this the argument fell through and was treated as a prompt,
/// so a typo booted the kernel and persisted an agent row.
const KNOWN_FLAGS: [&str; 15] = [
    "-c",
    "--approvals",
    "--yolo",
    "--backend",
    "--plain",
    "--conversation",
    "--output",
    "--reasoning-effort",
    "--no-project-instructions",
    "--orchestrate",
    "--dry-run",
    "-h",
    "--help",
    "-V",
    "--version",
];

/// First unrecognized option in `argv`, if any. `-c` and `--conversation`
/// consume the following value, which may itself begin with `-`.
fn unrecognized_flag(argv: &[String]) -> Option<&str> {
    let mut index = 1;
    while index < argv.len() {
        let argument = argv[index].as_str();
        if argument == "--" {
            return None;
        }
        if argument.starts_with('-')
            && argument != "-"
            && !argument.starts_with("--output=")
            && !argument.starts_with("--toolsets=")
        {
            if !KNOWN_FLAGS.contains(&argument) {
                return Some(argument);
            }
            if matches!(
                argument,
                "-c" | "--conversation"
                    | "--output"
                    | "--reasoning-effort"
                    | "--backend"
                    | "--approvals"
            ) {
                index += 1;
            }
        }
        index += 1;
    }
    None
}

/// The value after `flag`, if the flag is given; a missing value is a usage
/// error.
fn flag_value(argv: &[String], flag: &str) -> Option<String> {
    let index = argv.iter().position(|argument| argument == flag)?;
    match argv.get(index + 1) {
        Some(value) => Some(value.clone()),
        None => usage_error(&format!("{flag} needs a value")),
    }
}

fn usage_error(message: &str) -> ! {
    eprintln!("starlings: {message}\n\n{USAGE}");
    std::process::exit(2);
}

/// The `--reasoning-effort` value, if given; an invalid one is a usage
/// error.
fn reasoning_effort_flag(argv: &[String]) -> Option<kernel::connector::ReasoningEffort> {
    let index = argv
        .iter()
        .position(|argument| argument == "--reasoning-effort")?;
    let Some(value) = argv.get(index + 1) else {
        eprintln!("starlings: --reasoning-effort needs minimal, low, medium, high, xhigh or max\n\n{USAGE}");
        std::process::exit(2);
    };
    match value.parse() {
        Ok(effort) => Some(effort),
        Err(error) => {
            eprintln!("starlings: {error}\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

fn main() {
    // Answered before the async runtime, its worker threads and the TLS
    // provider exist: neither command needs them, and `--version` is the
    // installer's and scripts' cold-start probe.
    let mut argv: Vec<String> = std::env::args().collect();
    // `--profile NAME` selects the configuration, data and keys of every
    // command below, so it is taken first.
    if let Err(error) = starlings_cli::profile_cmd::select(&mut argv) {
        eprintln!("starlings: {error}");
        std::process::exit(2);
    }
    // `--open` / `--guarded` apply to every command, like `--profile`.
    if let Err(error) = starlings_cli::security_mode::select(&mut argv) {
        eprintln!("starlings: {error}");
        std::process::exit(2);
    }
    starlings_cli::language::select(&mut argv);
    if argv.len() == 2 && matches!(argv[1].as_str(), "--version" | "-V") {
        println!("starlings {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if matches!(
        argv.get(1).map(String::as_str),
        Some("update" | "uninstall")
    ) {
        std::process::exit(starlings_cli::installation::run(&argv));
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| fail(format!("failed to start the async runtime: {error}")))
        .block_on(run(argv));
}

async fn run(mut argv: Vec<String>) {
    // TLS: select the rustls crypto provider before anything builds a config.
    kernel::crypto::install_default_crypto_provider();
    // Slow plugin catalogs are fetched by a detached `plugin catalog-refresh`.
    plugins::catalog::set_background_refresh(starlings_cli::plugin_cmd::spawn_catalog_refresh);
    let mut profile = starlings_cli::run_flags::Profile::default();
    // The commands of `starlings_cli::subcommands` (config, sessions, usage, ...).
    if let Some(code) = starlings_cli::subcommands::dispatch(&mut argv).await {
        std::process::exit(code);
    }
    // Offline subcommands that don't need a kernel/DB are dispatched before any
    // initialization. `starlings policy …` validates/dry-runs a declarative policy
    // document (the SELinux checkpolicy/sesearch analogue) — see docs/POLICY.md.
    // `policy` claims its own arguments first, so `starlings policy --help` reaches
    // the policy usage rather than this one.
    if argv.get(1).map(String::as_str) == Some("policy") {
        std::process::exit(policy_cmd::run(&argv));
    }
    // `models` talks to the configured provider only; no kernel is booted.
    if argv.get(1).map(String::as_str) == Some("models") {
        std::process::exit(models_cmd::run(&argv).await);
    }
    // `mcp` edits the configuration and talks to servers; no kernel is booted.
    if argv.get(1).map(String::as_str) == Some("mcp") {
        std::process::exit(mcp_cmd::run(&argv).await);
    }
    // `skill` and `import` open the local store themselves; `setup`, `model`
    // and `doctor` read and write the configuration only.
    match argv.get(1).map(String::as_str) {
        Some("hooks") => std::process::exit(starlings_cli::hooks_cmd::run(&argv).await),
        Some("skill") => {
            if let Some(code) = starlings_cli::skill_hub::run_cli(&argv[2..]).await {
                std::process::exit(code);
            }
            std::process::exit(starlings_cli::skill_commands::run_cli(&argv[2..]))
        }
        Some("plugin" | "plugins") => {
            std::process::exit(starlings_cli::plugin_cmd::run(&argv[2..]).await)
        }
        Some("journey") => std::process::exit(starlings_cli::journey::run(&argv[2..])),
        Some("memory") => {
            std::process::exit(starlings_cli::memory_provider_cmd::run(&argv[2..]).await)
        }
        Some("import") => std::process::exit(starlings_cli::import_cmd::run(&argv[2..]).await),
        Some("setup" | "model") => std::process::exit(setup_cmd::run_setup(&argv).await),
        Some("doctor") => std::process::exit(setup_cmd::run_doctor(&argv).await),
        Some("peer") => std::process::exit(starlings_cli::peer_cmd::run(&argv[2..]).await),
        Some("profile") => std::process::exit(starlings_cli::profile_cmd::run(&argv[2..])),
        Some("browser") => std::process::exit(starlings_cli::browser_cmd::run(&argv[2..]).await),
        Some("board") => std::process::exit(starlings_cli::board_cmd::run(&argv[2..]).await),
        Some("connectors") => std::process::exit(mcp_cmd::run_connectors(&argv).await),
        Some("dashboard") => {
            logging::init_logging_to_stderr();
            std::process::exit(starlings_cli::dashboard_cmd::run(&argv[2..]).await)
        }
        Some("serve") => {
            logging::init_logging_to_stderr();
            std::process::exit(starlings_cli::serve_cmd::run(&argv[2..]).await)
        }
        Some("approvals") => {
            std::process::exit(starlings_cli::security_cmd::run_approvals(&argv[2..]))
        }
        Some("vault") => std::process::exit(starlings_cli::vault_cmd::run(&argv[2..])),
        Some("pause") => std::process::exit(starlings_cli::estop_cmd::run(false, &argv[2..])),
        Some("unpause") => std::process::exit(starlings_cli::estop_cmd::run(true, &argv[2..])),
        Some("security") => std::process::exit(starlings_cli::security_cmd::run(&argv[2..]).await),
        Some("device") => std::process::exit(starlings_cli::device_cmd::run(&argv[2..]).await),
        Some("voice") => std::process::exit(starlings_cli::voice_cmd::run(&argv[2..]).await),
        Some("login" | "logout" | "auth") => {
            std::process::exit(starlings_cli::auth::run(&argv).await)
        }
        Some("fallback") => std::process::exit(starlings_cli::fallback_cmd::run(&argv[2..]).await),
        Some("local") => std::process::exit(starlings_cli::local_cmd::run(&argv[2..]).await),
        Some("moa") => std::process::exit(starlings_cli::moa::run(&argv[2..]).await),
        Some("usage") => std::process::exit(starlings_cli::usage_cmd::run(&argv[2..]).await),
        Some("jobs") => std::process::exit(starlings_cli::gateway_cmd::run_jobs(&argv[2..]).await),
        Some("gateway") => {
            logging::init_logging_to_stderr();
            std::process::exit(starlings_cli::gateway_cmd::run_gateway(&argv[2..]).await)
        }
        _ => {}
    }
    // `acp --check` and `acp --setup` answer without a kernel.
    if argv.get(1).map(String::as_str) == Some("acp") {
        if let Some(status) = starlings_cli::acp::setup::run(&argv[2..]) {
            std::process::exit(status);
        }
    }
    // `flock` takes its own options and boots its own kernel.
    if argv.get(1).map(String::as_str) == Some("flock") {
        logging::init_logging_to_stderr();
        std::process::exit(flock_cmd::run(&argv).await);
    }
    // Help and argument errors are answered before any initialization. Falling
    // through to `AgentKernelImpl::from_config` created the data directory,
    // opened the database, and persisted a `cli-agent` row before failing on an
    // unreachable provider — durable side effects for a documentation request.
    if argv[1..]
        .iter()
        .any(|argument| matches!(argument.as_str(), "--help" | "-h"))
    {
        println!(
            "{USAGE}\n\nPER-RUN OPTIONS:\n{}\n\nMORE COMMANDS:\n{}",
            starlings_cli::run_flags::USAGE,
            starlings_cli::subcommands::USAGE
        );
        return;
    }
    let options = starlings_cli::run_flags::RunOptions::take(&mut argv).unwrap_or_else(|error| {
        eprintln!("starlings: {error}\n\n(starlings --help lists the options)");
        std::process::exit(2);
    });
    if let Some(unknown) = unrecognized_flag(&argv) {
        eprintln!(
            "starlings: unrecognized option '{unknown}'{}\n\n(starlings --help lists the options)",
            starlings_cli::subcommands::suggest_option(unknown)
        );
        std::process::exit(2);
    }
    if let Some(directory) = &options.in_dir {
        let directory = starlings_cli::subcommands::host_path(directory);
        if let Err(error) = std::env::set_current_dir(&directory) {
            eprintln!("starlings: --in {}: {error}", directory.display());
            std::process::exit(2);
        }
    }
    let output = output_format(&argv).unwrap_or_else(|error| {
        eprintln!("starlings: {error}\n\n{USAGE}");
        std::process::exit(2);
    });

    // `starlings acp` speaks the Agent Client Protocol on stdin/stdout, so
    // nothing else may be written to standard output.
    let acp = argv.get(1).map(String::as_str) == Some("acp");
    if acp && argv.len() > 2 && argv[2..].iter().any(|a| a != "--orchestrate") {
        eprintln!("starlings: `acp` takes no arguments other than --orchestrate\n\n{USAGE}");
        std::process::exit(2);
    }

    if output == OutputFormat::Json {
        let _ = JSON_OUTPUT.set(true);
    }

    // Install structured logging first so kernel init (persistence/auth) logs emit.
    // Standard output carries the answer (`-c`, pipe mode) or a protocol
    // (`acp`), so log lines always go to standard error.
    if let Some(Err(path)) = kernel::config::explicit_config_path() {
        fail(format!(
            "{} must be an absolute path, not {}",
            kernel::config::CONFIG_PATH_ENV,
            path.display()
        ));
    }
    // `[config_backend]`: refresh the cached remote configuration first.
    if !options.ignore_user_config {
        if let Some(note) =
            starlings_cli::remote_config::refresh_if_due(&kernel::config::config_file_path()).await
        {
            eprintln!("starlings: {}", inert(&note));
        }
    }
    let load = || {
        let mut config = if options.ignore_user_config {
            Config::default()
        } else {
            Config::try_load()
                .unwrap_or_else(|error| fail(format!("failed to load configuration: {error}")))
        };
        options.apply(&mut config);
        config
    };
    let mut config = load();
    logging::configure(&config.logging, &config.data_dir);
    starlings_cli::run_flags::apply_network(&config);
    starlings_cli::sessions_cmd::set_timezone(config.timezone.as_deref());
    // An interactive session (a terminal, no prompt given) can ask questions.
    let session_in_terminal = !acp
        && atty_is_terminal()
        && starlings_cli::session::headless_prompt(&argv, None).is_none();
    let config_path = kernel::config::config_file_path();
    if config.llm_provider.is_empty() && session_in_terminal && !options.ignore_user_config {
        // The first start: set up a provider before anything else.
        eprintln!("No configuration yet, so `starlings setup` runs first.\n");
        if let Err(error) = setup_cmd::first_run_setup().await {
            fail(format!("setup: {error}"));
        }
        config = load();
    }
    // No file, but a provider key in the environment: use it. A key setup
    // stored is added (in memory only).
    if let Some(note) = starlings_cli::providers::complete_for_run(&mut config) {
        eprintln!("\x1b[90m{note}\x1b[0m");
    }
    // A start with no usable provider gets instructions, before the data
    // directory, database and agent row exist.
    if let Some(guidance) =
        starlings_cli::first_run::missing_provider_guidance(&config, &config_path)
    {
        if acp {
            // An editor is offered `starlings setup` as an authentication
            // method instead (docs/ACP.md).
            eprintln!("starlings: no model provider is set up; the editor is asked to set one up");
        } else {
            if !session_in_terminal || options.ignore_user_config {
                eprintln!("starlings: {guidance}");
                std::process::exit(1);
            }
            eprintln!(
                "starlings: provider '{}' cannot be used: its key or address is missing.",
                config.llm_provider
            );
            if let Err(error) = setup_cmd::first_run_setup().await {
                fail(format!("setup: {error}"));
            }
            config = load();
            starlings_cli::credentials::hydrate(&mut config);
        }
    }
    // `-w/--worktree`: the session works in a git worktree of its own.
    if config.run.worktree {
        let name = options.worktree.clone().flatten();
        match starlings_cli::worktree_cmd::enter(name.as_deref()) {
            Ok(path) => eprintln!("\x1b[90mWorktree: {}\x1b[0m", path.display()),
            Err(error) => fail(format!("--worktree: {error}")),
        }
    }
    let images =
        starlings_cli::run_flags::load_images(&options.images).unwrap_or_else(|error| fail(error));
    profile.mark("configuration");
    // The chat owns the terminal: from here on log lines go to a file, so
    // the kernel's start-up notes do not land on its screen.
    let full_screen = session_in_terminal
        && !argv.iter().any(|argument| argument == "--plain")
        && config.display.interface != "plain"
        && unsafe { libc::isatty(1) != 0 }
        && std::env::var("TERM").map_or(true, |term| term != "dumb");
    if full_screen {
        let _ = std::fs::create_dir_all(&config.data_dir);
        logging::leave_terminal(&config.data_dir.join("starlings.log"));
    }
    // `--backend NAME`: where this run's commands go.
    if let Some(name) = flag_value(&argv, "--backend") {
        config.sandbox.isolation =
            kernel::run_backend::parse_isolation(&name).unwrap_or_else(|error| usage_error(&error));
    }
    // `--approvals MODE`: how this run's approval requests are answered.
    if let Some(mode) = flag_value(&argv, "--approvals") {
        config.approvals.mode = Some(
            mode.parse()
                .unwrap_or_else(|error: String| usage_error(&error)),
        );
    }
    // `--yolo` / `[run] yolo`: the same as `--approvals off`.
    if config.run.yolo {
        config.approvals.mode = Some(kernel::approvals::ApprovalMode::Off);
    }
    // Startup failures (unwritable data dir, corrupt DB, unreachable provider)
    // degrade to a clear message + non-zero exit rather than a panic backtrace.
    for problem in starlings_cli::extensions::prepare(&mut config) {
        eprintln!("starlings: {}", inert(&problem));
    }
    let kernel = match AgentKernelImpl::from_config(&config) {
        Ok(k) => Arc::new(k),
        Err(e) => fail(format!(
            "failed to initialize kernel: {e}\n  (is the data dir writable? {})",
            config.data_dir.display()
        )),
    };
    // Under the emergency stop a run that only exists to take a turn ends
    // here; an interactive session starts, and its turns are refused.
    if !session_in_terminal {
        if let Some(stop) = kernel::estop::engaged() {
            fail(stop.message());
        }
    }
    // Start the scheduler observer that publishes the CFS pick into procfs
    // `current_agent`. Fixed-epoch provider/cgroup quotas are durable and need
    // no background reset task. Held for the process lifetime.
    let _runtime = kernel.start_runtime();
    profile.mark("kernel");
    // MCP servers from `[mcp]`: stdio servers start only in the process
    // sandbox. One that cannot start is reported and its tools are absent.
    // Servers with a cached tool list start at their first call.
    kernel
        .mcp()
        .set_secret_store(starlings_cli::mcp::secret_store(&config.data_dir));
    for status in kernel.connect_mcp_servers().await {
        if let Some(error) = &status.last_error {
            eprintln!(
                "starlings: MCP server '{}' unavailable: {}",
                inert(&status.name),
                inert(error)
            );
        }
    }
    // `[mcp]` changes in the configuration file apply while this runs.
    let _mcp_watch = kernel::mcp::watch::spawn(
        &kernel,
        config_path.clone(),
        starlings_cli::extensions::reload_prepare(),
    );
    // Browser control is compiled in only with the `browser` feature; without
    // it the kernel answers "browser unavailable" and offers no browser tools.
    #[cfg(feature = "browser")]
    kernel.install_browser_driver(Arc::new(resources::cdp::ChromiumDriver::new()));
    profile.mark("mcp servers");
    register_providers(&kernel, &config);
    starlings_cli::providers::register_task_models(&kernel, &config);
    for note in starlings_cli::extensions::install(
        &kernel,
        &config,
        std::env::current_dir().ok().as_deref(),
    ) {
        eprintln!("\x1b[90m{}\x1b[0m", inert(&note));
    }
    // Reasoning effort for this run: the flag, else `[provider]
    // reasoning_effort` (already the kernel default).
    if let Some(effort) = reasoning_effort_flag(&argv) {
        kernel.set_reasoning_effort(Some(effort)).await;
    }
    // Project guidance from AGENTS.md / CLAUDE.md, from the repository root
    // down to this directory. Standard error says which files were used.
    let instructions_enabled = config.project_instructions.enabled
        && !argv
            .iter()
            .any(|argument| argument == "--no-project-instructions");
    for line in starlings_cli::session::load_project_instructions(
        &kernel,
        instructions_enabled,
        std::env::current_dir().ok().as_deref(),
        &config.project_instructions,
        starlings_cli::run_flags::prompt_notes(&config, "cli", None),
    )
    .await
    {
        eprintln!("\x1b[90m{}\x1b[0m", inert(&line));
    }
    // Desktop control likewise: the kernel only ever talks to the helper
    // process this launcher starts, and kills it to stop.
    #[cfg(feature = "desktop")]
    starlings_cli::providers::install_desktop_control(&kernel, &config);
    // Computer use runs the helper only in an isolated session of its own.
    starlings_cli::providers::install_computer_use(&kernel, &config);

    // The starter skill library, and curation of self-written skills by
    // disuse. Neither asks a model.
    if let Err(error) = kernel.maintain_skills() {
        eprintln!("starlings: skills were not maintained: {error}");
    }
    if acp {
        let hub_config = HubConfig::from_config(&config)
            .unwrap_or_else(|error| fail(format!("invalid [orchestrator] configuration: {error}")));
        let hub = ConversationHub::install(&kernel, hub_config);
        let settings = starlings_cli::acp::AcpConfig {
            provider: config.llm_provider.clone(),
            profile: config.permission_profile.clone(),
            orchestrate: argv.iter().any(|a| a == "--orchestrate") || config.orchestrator.enabled,
            config: config.clone(),
        };
        let served = starlings_cli::acp::serve(
            hub,
            Arc::clone(&kernel),
            settings,
            tokio::io::stdin(),
            tokio::io::stdout(),
        )
        .await;
        if let Err(error) = served {
            fail(format!("acp: {error}"));
        }
        return;
    }

    // Parse args
    let args = argv.clone();
    let conversation_id = args
        .iter()
        .position(|a| a == "--conversation")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let one_shot = args.iter().any(|a| a == "-c");
    let orchestrated = args.iter().any(|a| a == "--orchestrate") || config.orchestrator.enabled;

    // Piped input. With `-c` the command is complete on its own, so a
    // standard input that is not a terminal is read only if it is ready
    // (see `read_piped_input`): a script or agent that leaves an idle pipe
    // open no longer blocks the run.
    let piped_input = if atty_is_terminal() {
        None
    } else {
        read_piped_input(one_shot)
    };
    if output == OutputFormat::Json
        && starlings_cli::session::headless_prompt(&args, piped_input.as_deref()).is_none()
    {
        fail_with(
            None,
            2,
            "--output json needs a headless run: -c, a prompt argument or piped input",
        );
    }

    // The one runtime: the conversation hub `starlings-server` also serves.
    // This binary builds no executor of its own, so budgets, receipts,
    // memory, the syscall gate and telemetry are the kernel's `send_message`
    // path for every prompt typed here.
    let hub_config = HubConfig::from_config(&config)
        .unwrap_or_else(|error| fail(format!("invalid [orchestrator] configuration: {error}")));
    let hub = ConversationHub::install(&kernel, hub_config);

    // `--continue` / `--resume`: a conversation by recency, title or ID.
    let mut new_title = None;
    let mut resumed_by_option = false;
    let conversation_id = match conversation_id {
        Some(id) => Some(id),
        None if options.resume.is_some() || options.continue_.is_some() => {
            let saved = starlings_cli::sessions_cmd::entries(&kernel, &hub).await;
            let here = std::env::current_dir().ok();
            match starlings_cli::sessions_cmd::resolve(&saved, &options, &config, here.as_deref())
                .unwrap_or_else(|error| fail(error))
            {
                Some(starlings_cli::sessions_cmd::Resume::Thread(thread, directory)) => {
                    if let Some(directory) = directory {
                        if std::env::set_current_dir(&directory).is_ok() {
                            eprintln!("\x1b[90mWorking in {}\x1b[0m", directory.display());
                            starlings_cli::session::load_project_instructions(
                                &kernel,
                                instructions_enabled,
                                Some(&directory),
                                &config.project_instructions,
                                starlings_cli::run_flags::prompt_notes(&config, "cli", None),
                            )
                            .await;
                        }
                    }
                    resumed_by_option = true;
                    Some(thread.to_string())
                }
                Some(starlings_cli::sessions_cmd::Resume::Create(title)) => {
                    new_title = Some(title);
                    None
                }
                None => None,
            }
        }
        None => None,
    };

    // A conversation is a thread on a durable agent. `--conversation` names
    // one from an earlier run; otherwise a new agent is created.
    let thread = match conversation_id.as_deref() {
        Some(id) => {
            let agent: kernel::AgentId = id.parse().unwrap_or_else(|_| {
                fail(format!(
                    "'{id}' is not a conversation ID (use the ID printed by /id or at exit)"
                ))
            });
            let info = hub
                .start_thread(Some(agent), None)
                .await
                .unwrap_or_else(|e| fail(format!("failed to resume conversation {id}: {e}")));
            eprintln!("\x1b[90mResumed: {}\x1b[0m", info.thread_id);
            // The configured provider serves a resumed conversation, so a
            // model chosen since (`starlings model`) applies to it.
            if kernel.agent_manager.get_agent_provider(agent).as_deref()
                != Some(config.llm_provider.as_str())
            {
                if let Err(error) = kernel.set_agent_provider(agent, &config.llm_provider) {
                    eprintln!("\x1b[33mThe conversation keeps its provider: {error}\x1b[0m");
                }
            }
            // Fail fast when the provider is unreachable, before the first prompt.
            AgentConnector::connect(&*kernel.connector, agent, &config.llm_provider)
                .await
                .unwrap_or_else(|e| {
                    fail(format!(
                        "failed to connect to LLM provider '{}': {e}\n  (check the API key and provider settings in your config/env)",
                        config.llm_provider
                    ))
                });
            agent
        }
        // The agent works in the directory `starlings` was started in: the
        // kernel's sandbox defaults, with that directory as the workspace its
        // file tools and commands are confined to.
        None => commands::new_conversation(
            &kernel,
            &hub,
            &config,
            &config.llm_provider,
            std::env::current_dir().ok(),
        )
        .await
        .unwrap_or_else(|error| {
            fail(format!(
                "{error}\n  (check the API key and provider settings in your config/env)"
            ))
        }),
    };

    if let Err(error) = starlings_cli::subcommands::prepare_conversation(
        &kernel,
        &config,
        thread,
        conversation_id.is_none(),
        new_title.as_deref(),
        instructions_enabled,
    )
    .await
    {
        fail(error);
    }
    profile.mark("conversation");

    // Ctrl-C interrupts the running turn; at the prompt it exits.
    let interrupt = Arc::new(Notify::new());
    let in_turn = Arc::new(AtomicBool::new(false));
    {
        let interrupt = Arc::clone(&interrupt);
        let in_turn = Arc::clone(&in_turn);
        let kernel = Arc::clone(&kernel);
        tokio::spawn(async move {
            while tokio::signal::ctrl_c().await.is_ok() {
                if in_turn.load(Ordering::SeqCst) {
                    // A peripheral use in progress is revoked first; the
                    // next Ctrl-C interrupts the turn.
                    match starlings_cli::peripheral::revoke_active(&kernel) {
                        Some(text) => eprintln!("\n\x1b[33m{}\x1b[0m", inert(&text)),
                        None => interrupt.notify_one(),
                    }
                } else {
                    std::process::exit(130);
                }
            }
        });
    }
    // `--dry-run`: the model plans and inspects, but no changing tool runs.
    // The kernel applies it to every turn of this agent, so it holds on the
    // hub path as it did with a private executor.
    let dry_run = args.iter().any(|argument| argument == "--dry-run");
    kernel.set_dry_run(thread, dry_run);
    if dry_run {
        eprintln!("\x1b[90mDry run: changing tool calls are judged, not executed.\x1b[0m");
    }
    let mode = if orchestrated {
        TurnMode::Auto
    } else {
        TurnMode::Direct
    };

    // One-shot (`-c`) and pipe mode: headless. Nobody is here to answer, so
    // the client declares no capabilities: `ask_user` tells the model that
    // no user is available, a call that needs approval is refused by the
    // gate, and an orchestrated plan that needs approval ends the run with
    // exit status 3.
    let headless_prompt = starlings_cli::session::headless_prompt(&args, piped_input.as_deref());
    if let Some(prompt) = headless_prompt {
        in_turn.store(true, Ordering::SeqCst);
        let json = output == OutputFormat::Json;
        let mut stdout = io::stdout();
        let mut events = io::stdout();
        let mut terminal = Terminal {
            read_line: None,
            out: &mut stdout,
            progress: &mut io::stderr(),
            interrupt: Arc::clone(&interrupt),
            events: json.then_some(&mut events as &mut dyn Write),
            stream_text: None,
        };
        let started = std::time::Instant::now();
        let report = match starlings_cli::subcommands::run_budgeted_turn(
            &hub,
            thread,
            &prompt,
            mode,
            &mut terminal,
            images,
            &config.run,
        )
        .await
        {
            Ok(report) => report,
            Err(e) => fail_in(Some(thread), format!("run failed: {e}")),
        };
        profile.mark("turn");
        starlings_cli::subcommands::write_run_files(
            &kernel,
            &config,
            thread,
            &report,
            started.elapsed(),
            &profile,
        );
        if json {
            // The result line carries the stop reason and the exit status;
            // a failed turn is reported there, not as a startup error.
            println!("{}", report.result_event(thread));
            io::stdout().flush().ok();
            if report.outcome.stop_reason == StopReason::Failed {
                eprintln!(
                    "\x1b[31magent: run failed: {}\x1b[0m",
                    inert(report.error.as_deref().unwrap_or("the turn failed"))
                );
            }
        } else {
            if report.outcome.stop_reason == StopReason::Failed {
                fail(format!(
                    "run failed: {}",
                    report.error.as_deref().unwrap_or("the turn failed")
                ));
            }
            // Text for a person is made inert; a pipe gets the answer as is.
            if unsafe { libc::isatty(1) != 0 } {
                print!("{}", inert(&report.headless_text()));
            } else {
                print!("{}", report.headless_text());
            }
            io::stdout().flush().ok();
        }
        if report.outcome.stop_reason == StopReason::AwaitingApproval {
            eprintln!("\x1b[90mConversation: {thread}\x1b[0m");
        }
        // The process ends here: a background review still running would be
        // cut off, and spans still queued would never be sent.
        finish_background_reviews(&kernel).await;
        kernel.flush_telemetry().await;
        std::process::exit(report.exit_code());
    }
    // Interactive mode. An interactive user can approve desktop actions, so
    // the current session may be controlled; headless modes are limited to an
    // isolated one.
    kernel.set_desktop_attended(true);
    for line in starlings_cli::subcommands::session_start_lines(
        &kernel,
        &hub,
        &config,
        thread,
        resumed_by_option && !full_screen,
    )
    .await
    {
        eprintln!("\x1b[90m{}\x1b[0m", inert(&line));
    }
    let mut chat = Chat {
        kernel: Arc::clone(&kernel),
        hub: hub.clone(),
        config: config.clone(),
        thread,
        provider: kernel
            .agent_manager
            .get_agent_provider(thread)
            .unwrap_or_else(|| config.llm_provider.clone()),
        model: commands::configured_model(&config),
        orchestrated,
        dry_run,
        workspace: std::env::current_dir().ok(),
        voice: Default::default(),
        session: starlings_cli::slash::Session::persistent(&config, config_path.clone()),
    };
    chat.refresh_model();
    {
        use starlings_cli::slash::ext::{register, Feature};
        register(
            Feature::Voice,
            Arc::new(starlings_cli::voice_cmd::VoiceExtension {
                mode: Arc::clone(&chat.voice),
                voice: config.voice.clone(),
                data_dir: config.data_dir.clone(),
            }),
        );
        register(
            Feature::Browser,
            Arc::new(starlings_cli::browser_cmd::BrowserExtension),
        );
    }
    // A resumed orchestrated conversation shows a plan left waiting again.
    let continue_run = orchestrated && conversation_id.is_some();
    if full_screen {
        let options = starlings_cli::chat::Options {
            version: env!("CARGO_PKG_VERSION"),
            mode,
            history: Some(config.data_dir.join("input_history")),
            continue_run,
            theme: chat.session.theme(),
        };
        let chat = starlings_cli::chat::run_terminal(chat, options)
            .await
            .unwrap_or_else(|error| fail(format!("the terminal failed: {error}")));
        starlings_cli::sessions_cmd::auto_title(&kernel, &config, chat.thread).await;
        finish_background_reviews(&kernel).await;
        kernel.flush_telemetry().await;
        eprintln!(
            "\x1b[90mSaved. Continue with: starlings --continue (or --resume {})\x1b[0m",
            chat.thread
        );
        return;
    }

    eprintln!(
        "\x1b[36m⚡ Starlings\x1b[0m \x1b[90m({}, {}{})\x1b[0m",
        config.llm_provider,
        config.default_model,
        if orchestrated { ", orchestrated" } else { "" }
    );
    // The peripheral in-use indicator: shown when a use starts, during turns.
    {
        let kernel = Arc::clone(&kernel);
        let in_turn = Arc::clone(&in_turn);
        tokio::spawn(async move {
            let mut shown = Vec::new();
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let now = if in_turn.load(Ordering::SeqCst) {
                    starlings_cli::peripheral::in_use(&kernel)
                } else {
                    Vec::new()
                };
                for line in now.iter().filter(|line| !shown.contains(*line)) {
                    eprintln!("\x1b[33m{}\x1b[0m", inert(line));
                }
                shown = now;
            }
        });
    }
    eprintln!("\x1b[90mConversation: {thread} | /help for commands\x1b[0m");
    if orchestrated {
        eprintln!("\x1b[90mResearch runs; changes wait for your approval. /continue continues an interrupted run.\x1b[0m");
    }
    eprintln!();

    let mut read_line = |prompt: &str| {
        eprint!("\x1b[36m{prompt}\x1b[0m");
        io::stderr().flush().ok();
        let mut line = String::new();
        (io::stdin().lock().read_line(&mut line).unwrap_or(0) != 0).then_some(line)
    };
    let mut pending_input = continue_run.then(String::new);
    for line in starlings_cli::slash::startup(&chat).await {
        eprintln!("\x1b[90m{}\x1b[0m", inert(&line));
    }

    loop {
        let input = match pending_input.take() {
            Some(input) => input,
            None => {
                // Background work that ended, then work the session has by
                // itself: a queued prompt, a loop that is due.
                for notice in chat.session.take_notices() {
                    eprintln!("\x1b[90m{}\x1b[0m", inert(&notice));
                }
                if let Some(prompt) =
                    starlings_cli::slash::work::next(&chat.session, None, std::time::Instant::now())
                {
                    eprintln!("\x1b[36m❯ \x1b[0m{}", inert(&prompt));
                    pending_input = Some(prompt);
                    continue;
                }
                let Some(line) = read_line("❯ ") else { break };
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                let Some(outcome) = chat.run(&line).await else {
                    pending_input = Some(line);
                    continue;
                };
                for text in &outcome.lines {
                    eprintln!("\x1b[90m{}\x1b[0m", inert(text));
                }
                match outcome.effect {
                    Effect::None => {}
                    Effect::Exit => break,
                    Effect::Turn(input) => pending_input = Some(input),
                    Effect::Client(effect) => {
                        let (lines, prompt) = starlings_cli::slash::plain_effect(&chat, effect);
                        for text in &lines {
                            eprintln!("\x1b[90m{}\x1b[0m", inert(text));
                        }
                        pending_input = prompt;
                    }
                    Effect::Pick(sessions) => {
                        for (index, session) in sessions.iter().enumerate() {
                            eprintln!(
                                "\x1b[90m  {:>2}. {} — {} · {}{}\x1b[0m",
                                index + 1,
                                inert(&session.title.chars().take(70).collect::<String>()),
                                commands::when(&session.updated),
                                session.thread,
                                if session.current { " (current)" } else { "" }
                            );
                        }
                        eprintln!("\x1b[90m  /resume N switches to one\x1b[0m");
                    }
                    Effect::Switched { history, .. } => {
                        for (role, text) in history {
                            let first = text.lines().next().unwrap_or("");
                            let first: String = first.chars().take(100).collect();
                            eprintln!(
                                "\x1b[90m  {} {}\x1b[0m",
                                if role == "user" { "›" } else { " " },
                                inert(&first)
                            );
                        }
                    }
                }
                if let Some(draft) = chat.session.take_draft() {
                    eprintln!("\x1b[90m  the prompt was:\x1b[0m {}", inert(&draft));
                }
                continue;
            }
        };

        // What `!command`s printed, `@references` and attached images go
        // with the message.
        let (input, attached, notes) = starlings_cli::slash::prepare(&chat, &input).await;
        for note in &notes {
            eprintln!("\x1b[90m  {}\x1b[0m", inert(note));
        }
        let images: Vec<kernel::conversation::TurnImage> = attached
            .iter()
            .map(|image| {
                kernel::conversation::TurnImage::from_bytes(image.media_type.clone(), &image.bytes)
            })
            .collect();
        let images = kernel::conversation::turn_images(&images).unwrap_or_else(|error| {
            eprintln!(
                "\x1b[33m  images were not sent: {}\x1b[0m",
                inert(&error.message)
            );
            Vec::new()
        });

        in_turn.store(true, Ordering::SeqCst);
        let result = {
            let mut stdout = io::stdout();
            let mut terminal = Terminal {
                read_line: Some(&mut read_line),
                out: &mut io::stderr(),
                progress: &mut io::stderr(),
                interrupt: Arc::clone(&interrupt),
                events: None,
                stream_text: Some(&mut stdout),
            };
            starlings_cli::session::run_turn_images(
                &hub,
                chat.thread,
                &input,
                mode,
                &mut terminal,
                images,
            )
            .await
        };
        in_turn.store(false, Ordering::SeqCst);
        let ended = match result {
            Ok(report) => {
                print_turn(
                    &report,
                    config.display.show_usage,
                    config
                        .display
                        .show_cost
                        .then(|| commands::cost_text(chat.usage().1)),
                );
                starlings_cli::slash::work::TurnEnd {
                    reply: report.outcome.content.clone(),
                    stopped: report.outcome.stop_reason != StopReason::Completed,
                }
            }
            Err(e) => {
                eprintln!("\x1b[31m  Error: {}\x1b[0m\n", inert(&e.to_string()));
                starlings_cli::slash::work::TurnEnd {
                    reply: String::new(),
                    stopped: true,
                }
            }
        };
        // The goal goes on, the queue's next prompt runs.
        pending_input = starlings_cli::slash::work::next(
            &chat.session,
            Some(&ended),
            std::time::Instant::now(),
        );
        if let Some(prompt) = &pending_input {
            eprintln!("\x1b[36m❯ \x1b[0m{}", inert(prompt));
        }
    }
    starlings_cli::sessions_cmd::auto_title(&kernel, &config, chat.thread).await;
    finish_background_reviews(&kernel).await;
    kernel.flush_telemetry().await;
    eprintln!("\n\x1b[90mSaved: {}\x1b[0m", chat.thread);
}

/// Let a memory or skill review that is still running finish before the
/// process exits, for at most a minute.
async fn finish_background_reviews(kernel: &AgentKernelImpl) {
    if kernel.background_reviews_running() == 0 {
        return;
    }
    eprintln!("\x1b[90mSaving what this session taught…\x1b[0m");
    if !kernel
        .wait_for_background_reviews(std::time::Duration::from_secs(60))
        .await
    {
        eprintln!("\x1b[90mThe review did not finish in time; nothing was saved from it.\x1b[0m");
    }
}

/// Print the end of an interactive turn.
fn print_turn(report: &TurnReport, show_usage: bool, cost: Option<String>) {
    let out = &report.outcome;
    match out.stop_reason {
        StopReason::Failed => {
            eprintln!(
                "\x1b[31m  Error: {}\x1b[0m\n",
                inert(report.error.as_deref().unwrap_or("the turn failed"))
            );
            return;
        }
        StopReason::Interrupted if report.undecided => {
            eprintln!("\x1b[90m  The run is saved; /continue continues it.\x1b[0m\n");
            return;
        }
        StopReason::Interrupted => {
            eprintln!("\x1b[90m  Interrupted.\x1b[0m\n");
            return;
        }
        _ => {}
    }
    if !report.streamed {
        println!("\n\x1b[37m{}\x1b[0m", inert(out.content.trim_end()));
    }
    if !show_usage {
        eprintln!();
        return;
    }
    let cost = cost.unwrap_or_default();
    if out.usage.tool_calls > 0 {
        // No price is shown: the turn's usage carries tokens, and a figure
        // derived from a fixed rate would be wrong for almost every model.
        // `/usage` reports cost from the configured pricing.
        eprintln!(
            "\x1b[90m  [{} tools, {} tokens{cost}]\x1b[0m\n",
            out.usage.tool_calls, out.usage.total_tokens
        );
    } else {
        eprintln!(
            "\x1b[90m  [{} tokens{cost}]\x1b[0m\n",
            out.usage.total_tokens
        );
    }
}

/// Read a non-terminal standard input to its end. When `only_if_ready`,
/// first wait up to two seconds for it to have data or be closed, and leave
/// it unread if it has neither (a pipe a parent holds open and never
/// writes to). Where readiness cannot be checked, it is read.
fn read_piped_input(only_if_ready: bool) -> Option<String> {
    #[cfg(unix)]
    if only_if_ready {
        let mut poll = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd for standard input, a bounded timeout.
        let ready = unsafe { libc::poll(&mut poll, 1, 2_000) };
        if ready <= 0 {
            eprintln!(
                "\x1b[90mStandard input is not a terminal and had nothing to read; running the command alone.\x1b[0m"
            );
            return None;
        }
    }
    #[cfg(not(unix))]
    let _ = only_if_ready;
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf).ok();
    Some(buf)
}

fn atty_is_terminal() -> bool {
    unsafe { libc::isatty(0) != 0 }
}

/// Print a clean, user-facing startup error and exit non-zero.
///
/// Startup failures (config, persistence, provider) are operator errors, not
/// bugs — surface them as a readable message instead of a panic backtrace.
/// Returns `!` so it can stand in for any value at a `?`-less call site.
fn fail(msg: impl std::fmt::Display) -> ! {
    fail_with(None, 1, msg)
}

/// [`fail`] for an error that belongs to the conversation `thread`.
fn fail_in(thread: Option<kernel::AgentId>, msg: impl std::fmt::Display) -> ! {
    fail_with(thread, 1, msg)
}

/// Whether `--output json` was given: standard output then carries JSON
/// lines only, so a failure ends with a `result` line too.
static JSON_OUTPUT: OnceLock<bool> = OnceLock::new();

fn fail_with(thread: Option<kernel::AgentId>, code: i32, msg: impl std::fmt::Display) -> ! {
    tracing::error!("{msg}");
    eprintln!("\x1b[31magent: {}\x1b[0m", inert(&msg.to_string()));
    if JSON_OUTPUT.get().copied().unwrap_or(false) {
        println!("{}", failure_event(thread, code, &msg.to_string()));
        io::stdout().flush().ok();
    }
    std::process::exit(code);
}
