//! `starlings gateway` and `starlings jobs`.

use std::io::{self, IsTerminal};
use std::sync::Arc;
use std::time::Duration;

use gateway::config::{
    self as gateway_config, ChatPlatform, EmailPlatform, GatewayConfig, PLATFORMS,
};
use gateway::jobs::{self, JobCommand};
use gateway::state::State;
use gateway::{Gateway, Secrets};
use harness_server::{ConversationHub, HubConfig};
use kernel::config::Config;
use kernel::AgentKernelImpl;
use starlings_i18n::t;

use crate::credentials;
use crate::setup::Prompter;

pub const GATEWAY_USAGE: &str = "\
Usage:
  starlings gateway [run]             Connect the configured chat platforms and run
                                      scheduled jobs until stopped
  starlings gateway setup <PLATFORM>  Store a platform's token, turn it on and print a
                                      pairing code (telegram, discord, slack, email)
  starlings gateway pair <PLATFORM>   Print a new one-time pairing code
  starlings gateway status            What is set up, paired and running
  starlings gateway proxy start|status|providers
                                      An OpenAI-compatible endpoint over your signed-in
                                      providers (starlings gateway proxy --help)

Each chat or channel is a conversation. Send `/pair <code>` to the bot to become its
owner: only the owner and the users in allowed_users (gateway.toml) can talk to it,
and only the owner can answer approvals. See docs/GATEWAY.md.";

pub const JOBS_USAGE: &str = "\
Usage:
  starlings jobs add <SCHEDULE> <PROMPT> [--deliver <PLATFORM>:<CHAT>]
  starlings jobs list
  starlings jobs remove <ID>
  starlings jobs pause <ID>
  starlings jobs resume <ID>
  starlings jobs run-now <ID>

SCHEDULE is a cron expression (\"0 9 * * 1-5\"), an interval (\"every 30m\", \"2h\"),
a day and time (\"every monday at 9am\", \"weekdays at 18:00\") or a time
(\"in 45m\", \"at 2026-12-24 09:00\"). Jobs run while `starlings gateway` runs; each
run is a headless turn and its answer goes to --deliver (e.g. telegram:123456).";

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings: {message}");
    1
}

fn load_config() -> Result<Config, String> {
    if let Some(Err(path)) = kernel::config::explicit_config_path() {
        return Err(t!(
            "{variable} must be an absolute path, not {path}",
            variable = kernel::config::CONFIG_PATH_ENV,
            path = path.display()
        ));
    }
    Config::try_load().map_err(|error| t!("failed to load configuration: {error}", error = error))
}

/// The stored secrets of the configured platforms.
fn secrets(config: &GatewayConfig) -> Secrets {
    config
        .enabled()
        .into_iter()
        .flat_map(|platform| gateway_config::secret_names(platform).iter())
        .filter_map(|name| credentials::load(name).map(|(value, _)| (name.to_string(), value)))
        .collect()
}

/// A kernel with the configured providers, MCP servers and the hub: the
/// runtime `starlings` itself uses.
pub(crate) async fn boot(
    config: &Config,
) -> Result<
    (
        Arc<AgentKernelImpl>,
        ConversationHub,
        kernel::runtime::KernelRuntime,
    ),
    String,
> {
    let mut config = config.clone();
    for problem in crate::extensions::prepare(&mut config) {
        eprintln!("starlings: {problem}");
    }
    let config = &config;
    let kernel = Arc::new(AgentKernelImpl::from_config(config).map_err(|error| error.to_string())?);
    let runtime = kernel.start_runtime();
    kernel
        .mcp()
        .set_secret_store(crate::mcp::secret_store(&config.data_dir));
    for status in kernel.connect_mcp_servers().await {
        if let Some(error) = &status.last_error {
            eprintln!(
                "starlings: {}",
                t!(
                    "MCP server '{name}' unavailable: {error}",
                    name = status.name,
                    error = error
                )
            );
        }
    }
    crate::providers::register_providers(&kernel, config);
    crate::providers::register_auxiliary_model(&kernel, config);
    for note in crate::extensions::install(&kernel, config, None) {
        eprintln!("starlings: {note}");
    }
    if let Err(error) = kernel.maintain_skills() {
        eprintln!(
            "starlings: {}",
            t!("skills were not maintained: {error}", error = error)
        );
    }
    let hub = ConversationHub::install(&kernel, HubConfig::from_config(config)?);
    // `[mcp]` and `[[hooks]]` changes in the file apply while this runs.
    drop(kernel::mcp::watch::spawn(
        &kernel,
        kernel::config::config_file_path(),
        crate::extensions::reload_prepare(),
    ));
    Ok((kernel, hub, runtime))
}

/// A configuration with a usable provider, for runs.
pub(crate) fn run_config() -> Result<Config, String> {
    let mut config = load_config()?;
    crate::providers::complete_for_run(&mut config);
    if let Some(guidance) =
        crate::first_run::missing_provider_guidance(&config, &kernel::config::config_file_path())
    {
        return Err(guidance);
    }
    Ok(config)
}

pub(crate) async fn gateway_for(
    config: &Config,
    kernel: Arc<AgentKernelImpl>,
    hub: ConversationHub,
) -> Result<(Arc<Gateway>, Vec<String>), String> {
    let settings = GatewayConfig::load(&gateway_config::path())?;
    let (mut platforms, mut problems) = gateway::platforms(&settings, &secrets(&settings));
    let taken: Vec<&'static str> = platforms.iter().map(|platform| platform.name()).collect();
    let (added, refused) = crate::extensions::platforms(&kernel, &taken);
    platforms.extend(added);
    problems.extend(refused);
    let gateway = Gateway::new(
        kernel,
        hub,
        settings,
        config.llm_provider.clone(),
        config.permission_profile.clone(),
        &config.data_dir,
        platforms,
    );
    gateway.set_injection_scan(config.security.injection_scan);
    Ok((gateway, problems))
}

/// `starlings gateway …`.
pub async fn run_gateway(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None | Some("run") => serve().await,
        Some("setup") => match args.get(1) {
            Some(platform) => setup(platform).await,
            None => fail(t!(
                "gateway setup needs a platform: {platforms}",
                platforms = PLATFORMS.join(", ")
            )),
        },
        Some("pair") => match args.get(1) {
            Some(platform) => pair(platform),
            None => fail(t!(
                "gateway pair needs a platform: {platforms}",
                platforms = PLATFORMS.join(", ")
            )),
        },
        Some("status") => status().await,
        Some("proxy") => crate::gateway_proxy::run(&args[1..]).await,
        Some("-h" | "--help" | "help") => {
            println!("{GATEWAY_USAGE}");
            0
        }
        Some(other) => {
            eprintln!(
                "starlings gateway: {}\n\n{GATEWAY_USAGE}",
                t!("unknown command '{command}'", command = other)
            );
            2
        }
    }
}

async fn serve() -> i32 {
    if let Some(note) =
        crate::remote_config::refresh_if_due(&kernel::config::config_file_path()).await
    {
        eprintln!("starlings gateway: {note}");
    }
    let config = match run_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let (kernel, hub, _runtime) = match boot(&config).await {
        Ok(booted) => booted,
        Err(error) => return fail(t!("failed to start: {error}", error = error)),
    };
    let (gateway, problems) = match gateway_for(&config, Arc::clone(&kernel), hub.clone()).await {
        Ok(built) => built,
        Err(error) => return fail(error),
    };
    for problem in &problems {
        eprintln!("starlings gateway: {problem}");
    }
    let settings = GatewayConfig::load(&gateway_config::path()).unwrap_or_default();
    let running: Vec<&str> = settings
        .enabled()
        .into_iter()
        .filter(|name| !problems.iter().any(|p| p.starts_with(name)))
        .collect();
    let state = State::load(&gateway::state::path(&config.data_dir)).unwrap_or_default();
    eprintln!(
        "starlings gateway: {}",
        t!(
            "profile {profile}, platforms: {platforms}; scheduled jobs run here. Ctrl-C stops.",
            profile = kernel::config::active_profile(),
            platforms = if running.is_empty() {
                t!("none (jobs only)").to_string()
            } else {
                running.join(", ")
            }
        )
    );
    for name in &running {
        if !state.owners.contains_key(*name) {
            eprintln!(
                "starlings gateway: {}",
                t!(
                    "{name} has no owner yet: run `starlings gateway pair {name}`",
                    name = name
                )
            );
        }
    }
    let scheduler = {
        let gateway = Arc::clone(&gateway);
        tokio::spawn(async move { gateway.schedule(Duration::from_secs(1)).await })
    };
    // Plugin idle tasks and automatic plugin updates, once a minute.
    let _plugin_timer = tokio::spawn(crate::extensions::plugin_timer(
        Arc::clone(&kernel),
        Duration::from_secs(60),
    ));
    // The HTTP API in the same process, when `[api_server] enabled = true`.
    match crate::api_server::ApiSettings::load(&kernel::config::config_file_path()) {
        Ok(api) if api.enabled => {
            match crate::serve_cmd::start(
                Arc::clone(&kernel),
                hub.clone(),
                &config,
                kernel::config::config_file_path(),
                api,
                Some(Arc::clone(&gateway)),
            )
            .await
            {
                Ok((server, address)) => crate::serve_cmd::announce(&server, address),
                Err(error) => eprintln!(
                    "starlings gateway: {}",
                    t!("API server is off: {error}", error = error)
                ),
            }
        }
        Ok(_) => {}
        Err(error) => eprintln!(
            "starlings gateway: {}",
            t!("API server is off: {error}", error = error)
        ),
    }
    tokio::select! {
        _ = gateway.run() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    scheduler.abort();
    0
}

/// Whether `platform` is an enabled plugin's platform (`plugin:<name>`).
fn plugin_platform(platform: &str) -> bool {
    platform
        .strip_prefix(plugins::PLUGIN_PREFIX)
        .is_some_and(|name| {
            plugins::PluginSettings::load()
                .map(|settings| settings.store())
                .and_then(|store| Ok((store.get(name)?, store.manifest(name)?)))
                .is_ok_and(|(plugin, manifest)| plugin.enabled && manifest.platform.is_some())
        })
}

fn pair(platform: &str) -> i32 {
    if !PLATFORMS.contains(&platform) && !plugin_platform(platform) {
        return fail(t!(
            "unknown platform '{platform}': {platforms}, or plugin:NAME for an enabled plugin's platform",
            platform = platform,
            platforms = PLATFORMS.join(", ")
        ));
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    match State::update(&gateway::state::path(&config.data_dir), |state| {
        state.issue_code(platform, chrono::Utc::now())
    }) {
        Ok(code) => {
            println!(
                "{}\n\n  /pair {code}\n\n{}",
                t!(
                    "Send this to the bot on {platform} within an hour, from the account that will own it:",
                    platform = platform
                ),
                t!("That account can then talk to the agent and answer its approvals.")
            );
            0
        }
        Err(error) => fail(error),
    }
}

async fn setup(platform: &str) -> i32 {
    if !PLATFORMS.contains(&platform) {
        return fail(t!(
            "unknown platform '{platform}': {platforms}",
            platform = platform,
            platforms = PLATFORMS.join(", ")
        ));
    }
    let path = gateway_config::path();
    let mut settings = match GatewayConfig::load(&path) {
        Ok(settings) => settings,
        Err(error) => return fail(error),
    };
    let result = {
        let stdin = io::stdin();
        let terminal = stdin.is_terminal();
        let mut input = stdin.lock();
        let mut out = io::stdout();
        let mut prompter = Prompter::new(&mut input, &mut out, terminal);
        setup_platform(platform, &mut settings, &mut prompter).await
    };
    let secrets = match result {
        Ok(secrets) => secrets,
        Err(error) => return fail(error),
    };
    for (name, value) in &secrets {
        match credentials::store(name, value) {
            Ok(location) => println!(
                "{}",
                t!(
                    "Kept the {name} secret in {location}.",
                    name = name,
                    location = location
                )
            ),
            Err(error) => return fail(t!("cannot keep the secret: {error}", error = error)),
        }
    }
    if let Err(error) = settings.save(&path) {
        return fail(error);
    }
    println!(
        "{}",
        t!(
            "Turned on {platform} in {path}.",
            platform = platform,
            path = path.display()
        )
    );
    pair(platform)
}

/// Ask for a platform's secrets, check them, and turn it on.
async fn setup_platform(
    platform: &str,
    settings: &mut GatewayConfig,
    prompter: &mut Prompter<'_>,
) -> Result<Vec<(String, String)>, String> {
    let names = gateway_config::secret_names(platform);
    let chat = |slot: &mut Option<ChatPlatform>| {
        let entry = slot.get_or_insert_with(ChatPlatform::default);
        entry.enabled = true;
        entry.api_base.clone()
    };
    match platform {
        "telegram" => {
            prompter.say(t!(
                "Create a bot with @BotFather in Telegram and paste the token it gives you."
            ));
            let token = prompter.secret(t!("Bot token"))?;
            let base = chat(&mut settings.telegram);
            let name = gateway::telegram::Telegram::new(token.clone(), base)
                .whoami()
                .await?;
            prompter.say(t!("The token belongs to @{name}.", name = name));
            Ok(vec![(names[0].into(), token)])
        }
        "discord" => {
            prompter.say(t!("In the Discord developer portal, create an application with a bot, turn on the Message Content intent, invite it to your server, and paste the bot token."));
            let token = prompter.secret(t!("Bot token"))?;
            let base = chat(&mut settings.discord);
            let name = gateway::discord::Discord::new(token.clone(), base)
                .whoami()
                .await?;
            prompter.say(t!("The token belongs to {name}.", name = name));
            Ok(vec![(names[0].into(), token)])
        }
        "slack" => {
            prompter.say(t!("Create a Slack app with Socket Mode on, an app-level token (connections:write), a bot token (chat:write, channels:history, im:history, files:read) and the message events, then paste both tokens."));
            let bot = prompter.secret(t!("Bot token (xoxb-…)"))?;
            let app = prompter.secret(t!("App-level token (xapp-…)"))?;
            let base = chat(&mut settings.slack);
            let name = gateway::slack::Slack::new(bot.clone(), app.clone(), base)
                .whoami()
                .await?;
            prompter.say(t!("The token belongs to {name}.", name = name));
            Ok(vec![(names[0].into(), bot), (names[1].into(), app)])
        }
        _ => {
            let mut email = settings
                .email
                .clone()
                .unwrap_or_else(EmailPlatform::with_defaults);
            email.enabled = true;
            email.address = prompter.ask(t!("The agent's email address"), &email.address)?;
            email.imap_host = prompter.ask(t!("IMAP server (port 993, TLS)"), &email.imap_host)?;
            email.smtp_host = prompter.ask(t!("SMTP server (port 465, TLS)"), &email.smtp_host)?;
            email.authserv_id = prompter.ask(
                t!("Your mail server's name in Authentication-Results headers (see a received mail's source; e.g. mx.google.com)"),
                &email.authserv_id,
            )?;
            if email.authserv_id.trim().is_empty() {
                return Err(
                    t!("the server name is needed: without it no mail can be trusted").into(),
                );
            }
            let password =
                prompter.secret(t!("Password (an app password where the provider has them)"))?;
            gateway::email::Email::new(email.clone(), password.clone())
                .check()
                .await?;
            prompter.say(t!("Logged in to IMAP and SMTP."));
            settings.email = Some(email);
            Ok(vec![(names[0].into(), password)])
        }
    }
}

async fn status() -> i32 {
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let settings = match GatewayConfig::load(&gateway_config::path()) {
        Ok(settings) => settings,
        Err(error) => return fail(error),
    };
    let state = State::load(&gateway::state::path(&config.data_dir)).unwrap_or_default();
    println!(
        "{}",
        t!(
            "Profile: {profile}",
            profile = kernel::config::active_profile()
        )
    );
    println!(
        "{}",
        t!("Settings: {path}", path = gateway_config::path().display())
    );
    let enabled = settings.enabled();
    for platform in PLATFORMS {
        let stored = gateway_config::secret_names(platform)
            .iter()
            .all(|name| credentials::load(name).is_some());
        let line = match (enabled.contains(&platform), stored) {
            (false, _) => t!("not set up").to_string(),
            (true, false) => t!(
                "on, but no stored token (starlings gateway setup {platform})",
                platform = platform
            ),
            (true, true) => t!(
                "on; owner {owner}; {users} other allowed user(s); {chats} chat(s)",
                owner = state
                    .owners
                    .get(platform)
                    .map_or(t!("not paired").to_string(), |owner| owner.clone()),
                users = settings.allowed_users(platform).len(),
                chats = state
                    .threads
                    .keys()
                    .filter(|key| key.starts_with(&format!("{platform}:")))
                    .count()
            ),
        };
        println!("  {platform:<9} {line}");
    }
    match jobs_command(&config, JobCommand::List, Duration::from_secs(2)).await {
        Ok((text, running)) => {
            println!(
                "{}",
                if running {
                    t!("Gateway: running")
                } else {
                    t!("Gateway: not running")
                }
            );
            println!("{}\n{}", t!("Jobs:"), indent(&text));
        }
        Err(error) => println!("{} {error}", t!("Jobs:")),
    }
    0
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Apply a job command to the profile's database, or hand it to the
/// running gateway that owns it. The flag says whether a gateway answered.
async fn jobs_command(
    config: &Config,
    command: JobCommand,
    wait: Duration,
) -> Result<(String, bool), String> {
    match AgentKernelImpl::from_config(config) {
        Ok(kernel) => {
            if matches!(command, JobCommand::RunNow { .. }) {
                drop(kernel);
                return run_now(config, command).await.map(|text| (text, false));
            }
            jobs::apply(&kernel, command, None)
                .await
                .map(|text| (text, false))
        }
        Err(error) if error.to_string().contains("already owned") => {
            let spool = config.data_dir.join("gateway").join("spool");
            match jobs::through_spool(&spool, &command, wait).await {
                Some(result) => result.map(|text| (text, true)),
                None => Err(t!("the database is in use by another Starlings process and no gateway answered; stop it or try again").into()),
            }
        }
        Err(error) => Err(t!("cannot open the database: {error}", error = error)),
    }
}

/// `jobs run-now` with no gateway running: run it here and deliver.
async fn run_now(config: &Config, command: JobCommand) -> Result<String, String> {
    let JobCommand::RunNow { id } = command else {
        unreachable!()
    };
    let mut config = config.clone();
    crate::providers::complete_for_run(&mut config);
    let (kernel, hub, _runtime) = boot(&config).await?;
    let (gateway, _) = gateway_for(&config, Arc::clone(&kernel), hub).await?;
    let now = chrono::Utc::now();
    let stale = now - chrono::Duration::hours(6);
    let store = &kernel.context_manager;
    store
        .scheduled_job(&id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| t!("no job '{id}'", id = id))?;
    if !store
        .claim_scheduled_run_now(
            &id,
            &kernel::timers::rfc3339(now),
            &kernel::timers::rfc3339(stale),
        )
        .map_err(|e| e.to_string())?
    {
        return Err(t!("job {id} is already running", id = id));
    }
    gateway.run_job(&id).await;
    let job = store
        .scheduled_job(&id)
        .map_err(|e| e.to_string())?
        .ok_or(t!("the job disappeared"))?;
    Ok(format!(
        "{}\n{}",
        t!(
            "Job {id}: {status}",
            id = id,
            status = job.last_status.unwrap_or_default()
        ),
        job.last_output.unwrap_or_default()
    ))
}

/// `starlings jobs …`.
pub async fn run_jobs(args: &[String]) -> i32 {
    let id = |index: usize| args.get(index).cloned();
    let command = match args.first().map(String::as_str) {
        Some("add") => {
            let mut deliver = None;
            let mut positional = Vec::new();
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--deliver" => {
                        deliver = args.get(index + 1).cloned();
                        index += 1;
                    }
                    value => positional.push(value.to_string()),
                }
                index += 1;
            }
            match positional.as_slice() {
                [schedule, prompt] => JobCommand::Add {
                    schedule: schedule.clone(),
                    prompt: prompt.clone(),
                    deliver,
                },
                _ => {
                    eprintln!(
                        "starlings jobs add: {}\n\n{JOBS_USAGE}",
                        t!("give a schedule and a prompt, each quoted")
                    );
                    return 2;
                }
            }
        }
        Some("list" | "ls") | None => JobCommand::List,
        Some(verb @ ("remove" | "rm" | "pause" | "resume" | "run-now" | "run")) => {
            let Some(id) = id(1) else {
                eprintln!(
                    "starlings jobs {verb}: {}",
                    t!("give the job id (starlings jobs list)")
                );
                return 2;
            };
            match verb {
                "remove" | "rm" => JobCommand::Remove { id },
                "pause" => JobCommand::Pause { id },
                "resume" => JobCommand::Resume { id },
                _ => JobCommand::RunNow { id },
            }
        }
        Some("-h" | "--help" | "help") => {
            println!("{JOBS_USAGE}");
            return 0;
        }
        Some(other) => {
            eprintln!(
                "starlings jobs: {}\n\n{JOBS_USAGE}",
                t!("unknown command '{command}'", command = other)
            );
            return 2;
        }
    };
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    match jobs_command(&config, command, Duration::from_secs(5)).await {
        Ok((text, _)) => {
            println!("{text}");
            0
        }
        Err(error) => fail(error),
    }
}
