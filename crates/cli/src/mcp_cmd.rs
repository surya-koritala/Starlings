//! `starlings mcp` — add, list, test and remove MCP servers, sign in to
//! HTTP servers with OAuth, and read their resources and prompts. Servers
//! started here run in the same native process sandbox as in a session; no
//! kernel or agent is created. Returns the process exit code (0 success,
//! 1 failure, 2 usage error).

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use kernel::config::Config;
use kernel::mcp::oauth::{start_login, LoginError, TokenSet, LOGIN_TIMEOUT};
use kernel::mcp::secrets::{McpSecretStore, ENV_KEY_PREFIX, OAUTH_KEY};
use kernel::mcp::{printable, McpConfig, McpManager, McpServerConfig, McpTestReport, McpTransport};
use kernel::tools::ApprovalPolicy;
use serde_json::{json, Value};
use starlings_cli::mcp::{
    allow_url, credential_keys, entries, import_entry, secret_store, server_name, ConfigFile,
};
use zeroize::Zeroizing;

const USAGE: &str = "\
Usage:
  starlings mcp add NAME [OPTIONS] -- COMMAND [ARG...]   Add a local (stdio) server
  starlings mcp add NAME [OPTIONS] URL                   Add a remote (Streamable HTTP) server
  starlings mcp add --preset PRESET [NAME] [OPTIONS] [-- ARG...]
                                                         Add a well-known server (starlings mcp presets)
  starlings mcp presets                                  The well-known servers
  starlings mcp add-json NAME JSON                       Add one entry of an mcpServers block
  starlings mcp import FILE|- [--yes]                    Add every server of an mcpServers block
                                                         (shows what each may reach; asks first)
  starlings mcp list                                     Servers, transport, network, sign-in, tools
  starlings mcp get NAME                                 One server's entry and state
  starlings mcp test NAME                                Start it, list its tools, time each phase
  starlings mcp remove NAME                              Remove it and its stored credentials
  starlings mcp enable|disable NAME
  starlings mcp configure NAME [--enable TOOL] [--disable TOOL] [--only TOOL,...] [--all]
                                                         Choose which of a server's tools are offered
                                                         (no option: pick on the terminal)
  starlings mcp scan [NAME] [--pin] [--fail-on info|low|medium|high]
                                                         Security scan of the entries and their tools
  starlings mcp login NAME [--no-browser|--paste|--device]
                                                         Sign in to an HTTP server with OAuth: in a
                                                         browser here, by pasting the redirect address
                                                         from a browser elsewhere, or with a device code
  starlings mcp logout NAME
  starlings mcp resources NAME | read NAME URI
  starlings mcp prompts NAME | prompt NAME PROMPT [KEY=VALUE...]

OPTIONS (add):
  --env NAME[=VALUE]         Pass NAME to a stdio server; a VALUE is kept in the credential
                             store, not the configuration file (repeatable)
  --allow-host HOST          Network a stdio server may reach through its egress proxy
                             (repeatable; an HTTP server's own host is added for you)
  --allow-port PORT          Ports for the allowed hosts (default 80 and 443)
  --readonly-path PATH       Host path a stdio server may read (its runtime, its packages)
  --memory-mb N              Memory budget of a stdio server (default 1024)
  --bearer-token-env NAME[=VALUE]
                             Send a bearer token from NAME (a VALUE is stored)
  --oauth                    Sign in with OAuth (discovered from the server)
  --client-id ID             A client registered by hand (default: registered automatically)
  --client-secret-env NAME   Variable holding that client's secret
  --scope SCOPE              OAuth scope to ask for (repeatable)
  --callback-port PORT       Fixed loopback port for the OAuth redirect
  --approval none|user|administrator
                             Approval each changing tool needs (default user)
  --trust-read-only-hints    Treat tools the server marks read-only as read-only
  --group GROUP              Only agents in this namespace group see the tools
  --sse                      The URL speaks the older HTTP+SSE transport (also tried
                             automatically when a server refuses Streamable HTTP)
  --tool TOOL                Offer only this tool (repeatable); --exclude-tool TOOL hides one
  --no-sampling              Do not let the server ask the model for completions
  --sampling-provider NAME   Model provider for its sampling requests
  --sampling-max-tokens N    Output limit of one sampling request
  --no-elicitation           Do not let the server ask the user questions
  --disabled                 Save it without starting it
  --replace                  Replace an entry of the same name
  --no-test                  Do not start the server after adding it

COMMON OPTIONS:
  --config FILE              Edit this configuration file instead of the default
  --json                     Machine-readable output (list, get, test, resources, prompts)

A stdio server runs in the native process sandbox (bubblewrap on Linux, Seatbelt on macOS,
an AppContainer on Windows) with a private directory and no network unless --allow-host is
given. Every tool call from an agent passes the syscall gate. See docs/MCP.md.";

#[path = "connectors_cmd.rs"]
mod connectors;
#[path = "mcp_extra.rs"]
mod extra;

/// `starlings connectors ...`.
pub async fn run_connectors(argv: &[String]) -> i32 {
    connectors::run(argv).await
}

struct Context {
    path: PathBuf,
    config: Config,
    store: Arc<dyn McpSecretStore>,
}

impl Context {
    fn load(path: Option<PathBuf>) -> Result<Self, String> {
        let path = path.unwrap_or_else(kernel::config::config_file_path);
        let config = Config::try_load_from(&path).map_err(|error| error.to_string())?;
        let store = secret_store(&config.data_dir);
        Ok(Self {
            path,
            config,
            store,
        })
    }

    fn file(&self) -> Result<ConfigFile, String> {
        ConfigFile::open(&self.path)
    }

    /// A manager of its own for `servers` (namespace groups do not apply
    /// outside a kernel).
    fn manager(&self, servers: Vec<McpServerConfig>) -> Result<Arc<McpManager>, String> {
        let manager = McpManager::standalone(
            self.config.sandbox.resolved(&self.config.data_dir),
            self.config.data_dir.join("mcp"),
        );
        manager.set_secret_store(self.store.clone());
        let servers = servers
            .into_iter()
            .map(|mut server| {
                server.group = None;
                server.enabled = true;
                server
            })
            .collect();
        manager.configure(
            McpConfig {
                servers,
                ..self.config.mcp.clone()
            },
            |_| None,
        )?;
        Ok(manager)
    }
}

fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Ask a yes/no question on the terminal; Enter takes `default`.
fn confirm(question: &str, default: bool) -> bool {
    eprint!("{question} {} ", if default { "[Y/n]" } else { "[y/N]" });
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    match answer.trim().to_ascii_lowercase().as_str() {
        "" => default,
        answer => matches!(answer, "y" | "yes"),
    }
}

fn open_browser(url: &str) -> bool {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

fn describe(server: &McpServerConfig) -> String {
    match server.transport {
        McpTransport::Stdio => {
            let mut line = format!("stdio: {}", server.command.as_deref().unwrap_or(""));
            for argument in &server.args {
                line.push(' ');
                line.push_str(argument);
            }
            line
        }
        McpTransport::Http => format!("http: {}", server.url.as_deref().unwrap_or("")),
        McpTransport::Sse => format!("sse: {}", server.url.as_deref().unwrap_or("")),
    }
}

fn network(server: &McpServerConfig) -> String {
    match (server.transport, server.allowed_hosts.is_empty()) {
        (McpTransport::Stdio, true) => "none".into(),
        _ => server.allowed_hosts.join(","),
    }
}

/// Whether credentials for `variable` are present for `server`.
fn has_value(store: &dyn McpSecretStore, server: &str, variable: &str) -> bool {
    std::env::var_os(variable).is_some()
        || store
            .load(server, &format!("{ENV_KEY_PREFIX}{variable}"))
            .is_ok_and(|value| value.is_some())
}

fn auth(store: &dyn McpSecretStore, server: &McpServerConfig) -> String {
    match (&server.oauth, &server.bearer_token_env) {
        (Some(_), _) => {
            match TokenSet::load(store, &server.name, server.url.as_deref().unwrap_or("")) {
                Ok(Some(tokens)) if tokens.fresh() || tokens.refresh_token.is_some() => {
                    "oauth: signed in".into()
                }
                Ok(Some(_)) => "oauth: expired, sign in again".into(),
                Ok(None) => "oauth: not signed in".into(),
                Err(error) => error,
            }
        }
        (None, Some(variable)) if has_value(store, &server.name, variable) => {
            format!("bearer: {variable}")
        }
        (None, Some(variable)) => format!("bearer: {variable} (not set)"),
        (None, None) => "-".into(),
    }
}

/// JSON for a terminal. `serde_json` escapes C0 controls; DEL and C1
/// controls (which can start escape sequences) are escaped here too, so the
/// text stays exact for a program and inert on a terminal.
fn print_json(value: &impl serde::Serialize) -> i32 {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            let text: String = text
                .chars()
                .map(|character| match character {
                    '\u{7f}'..='\u{9f}' => format!("\\u{:04x}", character as u32),
                    character => character.to_string(),
                })
                .collect();
            println!("{text}");
            0
        }
        Err(error) => fail(error.to_string()),
    }
}

/// Every message may carry text from a server: it is printed inert.
fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings mcp: {}", printable(&message.to_string()));
    1
}

fn print_report(server: &McpServerConfig, report: &McpTestReport) {
    use std::fmt::Write as _;
    let mut text = String::new();
    let _ = writeln!(text, "MCP server '{}' ({})", server.name, describe(server));
    let ms = |value: Option<f64>| value.map_or("-".to_string(), |ms| format!("{ms:.1} ms"));
    if let Some(name) = &report.server {
        let _ = writeln!(
            text,
            "  connected   {name}, protocol {}",
            report.protocol_version.as_deref().unwrap_or("?")
        );
        let _ = writeln!(
            text,
            "  timings     start {} · tools/list {} · ping {}",
            ms(report.start_ms),
            ms(report.list_ms),
            ms(report.ping_ms)
        );
        let _ = writeln!(text, "  tools ({}):", report.tools.len());
        for (tool, description) in &report.tools {
            // One line per tool: a description's own line breaks are spaces.
            let description: String = description
                .replace(['\n', '\t'], " ")
                .chars()
                .take(80)
                .collect();
            let _ = writeln!(text, "    {tool:<40} {description}");
        }
        for reason in &report.skipped {
            let _ = writeln!(text, "    not offered: {reason}");
        }
        if report.resources.is_some() || report.prompts.is_some() {
            let _ = writeln!(
                text,
                "  resources {} · prompts {}",
                report.resources.map_or("-".into(), |n| n.to_string()),
                report.prompts.map_or("-".into(), |n| n.to_string())
            );
        }
    }
    if let Some(error) = &report.error {
        let _ = writeln!(text, "  FAILED      {error}");
    }
    print!("{}", printable(&text));
}

/// Start `server` in its sandbox and report. When a remote server asks
/// for a sign-in and the terminal is interactive, offer one.
async fn test_server(
    context: &Context,
    server: &McpServerConfig,
    json: bool,
) -> (bool, McpTestReport) {
    let manager = match context.manager(vec![server.clone()]) {
        Ok(manager) => manager,
        Err(error) => {
            let report = McpTestReport {
                name: server.name.clone(),
                error: Some(error),
                ..Default::default()
            };
            return (false, report);
        }
    };
    let report = manager.test(&server.name).await;
    manager.shutdown().await;
    if json {
        print_json(&report);
    } else {
        print_report(server, &report);
    }
    (report.ok, report)
}

fn needs_sign_in(report: &McpTestReport) -> bool {
    report.error.as_deref().is_some_and(|error| {
        error.contains("authorization failed") || error.contains("needs a sign-in")
    })
}

/// How `login` gets the operator's approval.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SignIn {
    /// Open the browser here and wait for the loopback redirect.
    Browser,
    /// Print the link and wait for the loopback redirect.
    Link,
    /// Print the link and read the pasted redirect address.
    Paste,
    /// The device flow: a page on any device and a short code.
    Device,
}

async fn login(context: &Context, name: &str, mode: SignIn) -> i32 {
    let browser = mode == SignIn::Browser;
    let mut file = match context.file() {
        Ok(file) => file,
        Err(error) => return fail(error),
    };
    let mut server = match file.server(name) {
        Ok(server) => server,
        Err(error) => return fail(error),
    };
    if !server.transport.is_remote() {
        return fail(format!(
            "'{name}' is a stdio server; only HTTP servers sign in"
        ));
    }
    if server.bearer_token_env.is_some() {
        return fail(format!(
            "'{name}' sends a bearer token from {}; remove bearer_token_env to sign in with OAuth",
            server.bearer_token_env.as_deref().unwrap_or_default()
        ));
    }
    if server.oauth.is_none() {
        server.oauth = Some(Default::default());
        if let Err(error) = file.upsert(&server).and_then(|_| file.save()) {
            return fail(error);
        }
    }
    let secret = server
        .oauth
        .as_ref()
        .and_then(|oauth| oauth.client_secret_env.as_deref())
        .and_then(|variable| {
            std::env::var(variable)
                .ok()
                .map(Zeroizing::new)
                .or_else(|| {
                    context
                        .store
                        .load(name, &format!("{ENV_KEY_PREFIX}{variable}"))
                        .ok()
                        .flatten()
                })
        });
    // The server names the hosts of its sign-in; each one not yet on its
    // allow-list is contacted only once the operator adds it.
    let settings = context.config.sandbox.resolved(&context.config.data_dir);
    if mode == SignIn::Device {
        let secret = secret.as_deref().map(String::as_str);
        return extra::device_login(context, &mut file, server, secret).await;
    }
    let pending = loop {
        match start_login(&server, &settings, secret.as_deref().map(String::as_str)).await {
            Ok(pending) => break pending,
            Err(LoginError::HostNotAllowed(host))
                if interactive()
                    && confirm(
                        &format!(
                            "The sign-in of '{name}' uses {host}, which is not on its allowed_hosts. Allow {host} for this server?"
                        ),
                        false,
                    ) =>
            {
                server.allowed_hosts.push(host);
                if let Err(error) = file.upsert(&server).and_then(|_| file.save()) {
                    return fail(error);
                }
            }
            Err(LoginError::HostNotAllowed(host)) => {
                return fail(format!(
                    "the sign-in of '{name}' uses {host}, which is not on its allowed_hosts; add it (`starlings mcp get {name}` shows the entry) and sign in again"
                ))
            }
            Err(error) => return fail(format!("sign-in to '{name}' could not start: {error}")),
        }
    };
    eprintln!(
        "Sign in to MCP server '{name}' in your browser:\n\n  {}\n",
        printable(pending.url())
    );
    if mode == SignIn::Paste {
        eprintln!(
            "Open the link in any browser. After you approve, it is sent to an address starting with {}",
            pending.redirect_uri()
        );
    } else if browser && open_browser(pending.url()) {
        eprintln!(
            "(Opened in your browser. Waiting up to {} seconds for it to come back to {}.)",
            LOGIN_TIMEOUT.as_secs(),
            pending.redirect_uri()
        );
    } else {
        eprintln!(
            "Open the link on this machine (the browser must reach {}); waiting up to {} seconds.",
            pending.redirect_uri(),
            LOGIN_TIMEOUT.as_secs()
        );
    }
    let finished = if mode == SignIn::Paste {
        eprintln!("That page may fail to load; paste its whole address (or the code) here:");
        let mut pasted = String::new();
        if std::io::stdin().read_line(&mut pasted).is_err() {
            return fail("nothing could be read from standard input");
        }
        pending.finish_with_redirect(&pasted).await
    } else {
        pending.finish(LOGIN_TIMEOUT).await
    };
    match finished {
        Ok(tokens) => {
            match tokens.save(context.store.as_ref(), name) {
                Ok(()) => {
                    let expiry = tokens
                    .expires_at
                    .map(|at| at - chrono::Utc::now().timestamp())
                    .map_or(String::new(), |seconds| {
                        format!("; the access token lasts {} minutes and is refreshed automatically", seconds / 60)
                    });
                    println!("Signed in to '{name}'{expiry}.");
                    0
                }
                Err(error) => fail(format!("the sign-in could not be stored: {error}")),
            }
        }
        Err(error) => fail(format!("sign-in to '{name}' failed: {error}")),
    }
}

/// Save `server` (and `secrets`), then start it unless told not to. A
/// server that does not start is kept, disabled, with the reason printed.
async fn save_and_test(
    context: &Context,
    mut server: McpServerConfig,
    secrets: Vec<(String, Zeroizing<String>)>,
    replace: bool,
    test: bool,
) -> i32 {
    let mut file = match context.file() {
        Ok(file) => file,
        Err(error) => return fail(error),
    };
    if !replace && file.server(&server.name).is_ok() {
        return fail(format!(
            "an MCP server called '{}' already exists; use --replace to change it",
            server.name
        ));
    }
    for (key, value) in &secrets {
        if let Err(error) = context.store.store(&server.name, key, value) {
            return fail(format!("{key} could not be stored: {error}"));
        }
    }
    if let Err(error) = file.upsert(&server).and_then(|_| file.save()) {
        return fail(error);
    }
    println!(
        "Added MCP server '{}' to {}.",
        server.name,
        file.path().display()
    );
    if !secrets.is_empty() {
        println!(
            "  {} value(s) kept in {}.",
            secrets.len(),
            context.store.location()
        );
    }
    if !test || !server.enabled {
        return 0;
    }
    if server.oauth.is_some()
        && TokenSet::load(
            context.store.as_ref(),
            &server.name,
            server.url.as_deref().unwrap_or(""),
        )
        .ok()
        .flatten()
        .is_none()
    {
        if !interactive() {
            println!(
                "  Sign in before first use: starlings mcp login {}",
                server.name
            );
            return 0;
        }
        let status = login(context, &server.name, SignIn::Browser).await;
        if status != 0 {
            return status;
        }
        server = file_server(context, &server.name).unwrap_or(server);
    }
    let (mut ok, mut report) = test_server(context, &server, false).await;
    if !ok
        && needs_sign_in(&report)
        && server.transport.is_remote()
        && server.oauth.is_none()
        && server.bearer_token_env.is_none()
        && interactive()
        && confirm(
            "The server asks for a sign-in. Sign in with OAuth now?",
            true,
        )
        && login(context, &server.name, SignIn::Browser).await == 0
    {
        server = file_server(context, &server.name).unwrap_or(server);
        (ok, report) = test_server(context, &server, false).await;
    }
    if ok {
        return 0;
    }
    server.enabled = false;
    let saved = context.file().and_then(|mut file| {
        file.upsert(&server)
            .map(|_| file)
            .and_then(|file| file.save())
    });
    if let Err(error) = saved {
        return fail(error);
    }
    eprintln!(
        "starlings mcp: '{}' did not start, so it was saved disabled. Fix the cause, then `starlings mcp test {}` and `starlings mcp enable {}`.",
        server.name, server.name, server.name
    );
    if needs_sign_in(&report) {
        eprintln!("  It needs a sign-in: starlings mcp login {}", server.name);
    }
    1
}

fn file_server(context: &Context, name: &str) -> Option<McpServerConfig> {
    context.file().ok()?.server(name).ok()
}

/// What `add` parsed from its arguments.
struct AddRequest {
    server: McpServerConfig,
    secrets: Vec<(String, Zeroizing<String>)>,
    replace: bool,
    test: bool,
}

/// `NAME[=VALUE]` of `--env` and `--bearer-token-env`.
fn name_and_value(text: &str) -> (String, Option<Zeroizing<String>>) {
    match text.split_once('=') {
        Some((name, value)) => (name.to_string(), Some(Zeroizing::new(value.to_string()))),
        None => (text.to_string(), None),
    }
}

fn parse_add(args: &[String]) -> Result<AddRequest, String> {
    let name = args.first().ok_or("add needs a NAME")?;
    let normalized = server_name(name)
        .filter(|normalized| normalized == name)
        .ok_or_else(|| {
            format!(
                "'{name}' is not a valid name: use 1-32 lower-case letters, digits, '-' or '_'{}",
                server_name(name).map_or(String::new(), |good| format!(" (for example '{good}')"))
            )
        })?;
    let mut server = McpServerConfig {
        name: normalized,
        ..Default::default()
    };
    let mut secrets = Vec::new();
    let (mut replace, mut test, mut oauth, mut sse) = (false, true, false, false);
    let mut oauth_config = kernel::mcp::McpOAuthConfig::default();
    let mut index = 1;
    let value = |index: &mut usize, flag: &str| -> Result<String, String> {
        *index += 1;
        args.get(*index)
            .cloned()
            .ok_or_else(|| format!("{flag} needs a value"))
    };
    let number = |text: String, flag: &str| -> Result<u64, String> {
        text.parse()
            .map_err(|_| format!("{flag} needs a number, not '{text}'"))
    };
    while index < args.len() {
        let argument = args[index].as_str();
        match argument {
            "--" => {
                let command = args
                    .get(index + 1)
                    .ok_or("`--` must be followed by the server's command")?;
                server.transport = McpTransport::Stdio;
                server.command = Some(command.clone());
                server.args = args[index + 2..].to_vec();
                break;
            }
            "--env" => {
                let (variable, secret) = name_and_value(&value(&mut index, argument)?);
                if let Some(secret) = secret {
                    secrets.push((format!("{ENV_KEY_PREFIX}{variable}"), secret));
                }
                server.env.push(variable);
            }
            "--bearer-token-env" => {
                let (variable, secret) = name_and_value(&value(&mut index, argument)?);
                if let Some(secret) = secret {
                    secrets.push((format!("{ENV_KEY_PREFIX}{variable}"), secret));
                }
                server.bearer_token_env = Some(variable);
            }
            "--allow-host" => server
                .allowed_hosts
                .push(value(&mut index, argument)?.to_ascii_lowercase()),
            "--allow-port" => {
                let port = number(value(&mut index, argument)?, argument)?;
                server
                    .allowed_ports
                    .push(u16::try_from(port).map_err(|_| "--allow-port needs a port number")?);
            }
            "--readonly-path" => server
                .readonly_paths
                .push(PathBuf::from(value(&mut index, argument)?)),
            "--memory-mb" => {
                server.memory_mb = Some(number(value(&mut index, argument)?, argument)?)
            }
            "--approval" => {
                server.approval = match value(&mut index, argument)?.as_str() {
                    "none" => ApprovalPolicy::None,
                    "user" => ApprovalPolicy::User,
                    "administrator" => ApprovalPolicy::Administrator,
                    other => {
                        return Err(format!(
                            "--approval takes none, user or administrator, not '{other}'"
                        ))
                    }
                }
            }
            "--trust-read-only-hints" => server.trust_read_only_hints = true,
            "--group" => server.group = Some(value(&mut index, argument)?),
            "--oauth" => oauth = true,
            "--client-id" => {
                oauth = true;
                oauth_config.client_id = Some(value(&mut index, argument)?);
            }
            "--client-secret-env" => {
                oauth = true;
                let (variable, secret) = name_and_value(&value(&mut index, argument)?);
                if let Some(secret) = secret {
                    secrets.push((format!("{ENV_KEY_PREFIX}{variable}"), secret));
                }
                oauth_config.client_secret_env = Some(variable);
            }
            "--scope" => {
                oauth = true;
                oauth_config.scopes.push(value(&mut index, argument)?);
            }
            "--callback-port" => {
                oauth = true;
                let port = number(value(&mut index, argument)?, argument)?;
                oauth_config.callback_port =
                    Some(u16::try_from(port).map_err(|_| "--callback-port needs a port number")?);
            }
            "--sse" => sse = true,
            "--no-sampling" => server.sampling = false,
            "--sampling-provider" => server.sampling_provider = Some(value(&mut index, argument)?),
            "--sampling-max-tokens" => {
                let tokens = number(value(&mut index, argument)?, argument)?;
                server.sampling_max_tokens = Some(u32::try_from(tokens).unwrap_or(u32::MAX));
            }
            "--no-elicitation" => server.elicitation = false,
            "--tool" => server.tools.push(value(&mut index, argument)?),
            "--exclude-tool" => server.exclude_tools.push(value(&mut index, argument)?),
            "--disabled" => server.enabled = false,
            "--replace" => replace = true,
            "--no-test" => test = false,
            url if url.starts_with("https://") || url.starts_with("http://") => {
                if server.url.is_some() {
                    return Err("give one URL".into());
                }
                server.transport = McpTransport::Http;
                server.url = Some(url.to_string());
            }
            other => {
                return Err(format!(
                    "unexpected '{other}': give a URL, or `--` followed by the server's command"
                ))
            }
        }
        index += 1;
    }
    if server.command.is_none() && server.url.is_none() {
        return Err(
            "give a URL (remote server), or `--` followed by the command (local server)".into(),
        );
    }
    if server.command.is_some() && server.url.is_some() {
        return Err("give either a URL or a command, not both".into());
    }
    if oauth {
        server.oauth = Some(oauth_config);
    }
    if sse {
        if server.url.is_none() {
            return Err("--sse goes with a URL".into());
        }
        server.transport = McpTransport::Sse;
    }
    if server.transport.is_remote() {
        allow_url(&mut server)?;
    }
    server.validate()?;
    Ok(AddRequest {
        server,
        secrets,
        replace,
        test,
    })
}

/// One line saying what an imported entry will be allowed to do.
fn summary(imported: &starlings_cli::mcp::Imported) -> String {
    let server = &imported.server;
    let mut line = format!("  {:<20} {}", server.name, describe(server));
    if !server.allowed_hosts.is_empty() {
        line.push_str(&format!(
            "\n  {:<20} network: {}",
            "",
            server.allowed_hosts.join(", ")
        ));
    }
    if !server.env.is_empty() {
        line.push_str(&format!(
            "\n  {:<20} environment: {}",
            "",
            server.env.join(", ")
        ));
    }
    if let Some(variable) = &server.bearer_token_env {
        line.push_str(&format!("\n  {:<20} bearer token from: {variable}", ""));
    }
    if !imported.secrets.is_empty() {
        line.push_str(&format!(
            "\n  {:<20} values to store: {}",
            "",
            imported
                .secrets
                .iter()
                .map(|(key, _)| key.trim_start_matches(ENV_KEY_PREFIX))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    line
}

/// Import an `mcpServers` block. The file decides which hosts a server
/// reaches and which variables it receives, so nothing is saved or started
/// before the operator has seen the list and said yes (`--yes`).
async fn import(context: &Context, source: &str, replace: bool, test: bool, yes: bool) -> i32 {
    let text = if source == "-" {
        let mut text = String::new();
        if let Err(error) = std::io::stdin().read_to_string(&mut text) {
            return fail(error);
        }
        text
    } else {
        match std::fs::read_to_string(source) {
            Ok(text) => text,
            Err(error) => return fail(format!("{source} could not be read: {error}")),
        }
    };
    let document: Value = match serde_json::from_str(&text) {
        Ok(document) => document,
        Err(error) => return fail(format!("{source} is not JSON: {error}")),
    };
    let entries = match entries(&document) {
        Ok(entries) => entries,
        Err(error) => return fail(error),
    };
    let mut status = 0;
    let mut accepted = Vec::new();
    for (raw, entry) in entries {
        match import_entry(&raw, &entry) {
            Ok(imported) => accepted.push(imported),
            Err(error) => {
                eprintln!(
                    "starlings mcp: skipped {}",
                    printable(&format!("{raw}: {error}"))
                );
                status = 1;
            }
        }
    }
    if accepted.is_empty() {
        return status.max(1);
    }
    println!("From {source}:");
    for imported in &accepted {
        println!("{}", printable(&summary(imported)));
    }
    let question = format!(
        "Add {} server(s){}?",
        accepted.len(),
        if test {
            " and start each once to check it"
        } else {
            ""
        }
    );
    if !yes {
        if !interactive() {
            return fail("nothing was imported: check the list above, then run again with --yes");
        }
        if !confirm(&question, false) {
            println!("Nothing was imported.");
            return status;
        }
    }
    for imported in accepted {
        let code = save_and_test(context, imported.server, imported.secrets, replace, test).await;
        for note in &imported.notes {
            println!("  note: {}", printable(note));
        }
        status = status.max(code);
    }
    status
}

/// Pull `flag VALUE` out of `args`.
fn take_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    let end = args
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(args.len());
    let Some(index) = args[..end].iter().position(|argument| argument == flag) else {
        return Ok(None);
    };
    if index + 1 >= end {
        return Err(format!("{flag} needs a value"));
    }
    args.remove(index);
    Ok(Some(args.remove(index)))
}

/// Pull `flag` out of `args`.
fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let end = args
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(args.len());
    match args[..end].iter().position(|argument| argument == flag) {
        Some(index) => {
            args.remove(index);
            true
        }
        None => false,
    }
}

/// Run `starlings mcp ...`; `argv` is the whole process argument list.
pub async fn run(argv: &[String]) -> i32 {
    let mut args: Vec<String> = argv.iter().skip(2).cloned().collect();
    let parsed = (|| {
        let config = take_option(&mut args, "--config")?;
        Ok::<_, String>((config.map(PathBuf::from), take_flag(&mut args, "--json")))
    })();
    let (config, json) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("starlings mcp: {error}\n\n{USAGE}");
            return 2;
        }
    };
    let command = args.first().cloned().unwrap_or_default();
    if matches!(command.as_str(), "" | "help" | "--help" | "-h") {
        println!("{USAGE}");
        return 0;
    }
    let context = match Context::load(config) {
        Ok(context) => context,
        Err(error) => return fail(error),
    };
    let rest = &args[1..];
    let arity = |count: usize| {
        if rest.len() == count {
            Ok(())
        } else {
            Err(format!("`{command}` takes {count} argument(s)"))
        }
    };
    let usage_error = |error: String| {
        eprintln!("starlings mcp: {error}\n\n{USAGE}");
        2
    };
    let configured = |name: &str| context.file().and_then(|file| file.server(name));
    match command.as_str() {
        "add" if rest.iter().any(|argument| argument == "--preset") => {
            match extra::parse_preset(rest) {
                Ok(request) => {
                    save_and_test(
                        &context,
                        request.server,
                        request.secrets,
                        request.replace,
                        request.test,
                    )
                    .await
                }
                Err(error) => usage_error(error),
            }
        }
        "presets" => extra::presets(json),
        "configure" | "tools" => match extra::configure(&context, rest, json).await {
            Ok(code) => code,
            Err(error) => usage_error(error),
        },
        "scan" => match extra::scan(&context, rest, json) {
            Ok(code) => code,
            Err(error) => usage_error(error),
        },
        "add" => match parse_add(rest) {
            Ok(request) => {
                save_and_test(
                    &context,
                    request.server,
                    request.secrets,
                    request.replace,
                    request.test,
                )
                .await
            }
            Err(error) => usage_error(error),
        },
        "add-json" => {
            let mut rest = rest.to_vec();
            let replace = take_flag(&mut rest, "--replace");
            let test = !take_flag(&mut rest, "--no-test");
            if rest.len() != 2 {
                return usage_error("add-json takes NAME and a JSON object".into());
            }
            let entry: Value = match serde_json::from_str(&rest[1]) {
                Ok(entry) => entry,
                Err(error) => return fail(format!("the entry is not JSON: {error}")),
            };
            match import_entry(&rest[0], &entry) {
                Ok(imported) => {
                    for note in &imported.notes {
                        println!("note: {}", printable(note));
                    }
                    save_and_test(&context, imported.server, imported.secrets, replace, test).await
                }
                Err(error) => fail(error),
            }
        }
        "import" => {
            let mut rest = rest.to_vec();
            let replace = take_flag(&mut rest, "--replace");
            let test = !take_flag(&mut rest, "--no-test");
            let yes = take_flag(&mut rest, "--yes");
            match rest.as_slice() {
                [source] => import(&context, source, replace, test, yes).await,
                _ => usage_error("import takes one FILE, or - for standard input".into()),
            }
        }
        "list" | "ls" => {
            if let Err(error) = arity(0) {
                return usage_error(error);
            }
            let servers = match context.file().and_then(|file| file.mcp()) {
                Ok(mcp) => mcp.servers,
                Err(error) => return fail(error),
            };
            let manager = match context.manager(Vec::new()) {
                Ok(manager) => manager,
                Err(error) => return fail(error),
            };
            let rows: Vec<Value> = servers
                .iter()
                .map(|server| {
                    json!({
                        "name": server.name,
                        "transport": describe(server),
                        "network": network(server),
                        "auth": auth(context.store.as_ref(), server),
                        "cached_tools": manager.cached_tool_count(server),
                        "enabled": server.enabled,
                    })
                })
                .collect();
            if json {
                return print_json(&rows);
            }
            if rows.is_empty() {
                println!(
                    "No MCP servers. Add one with `starlings mcp add` (see `starlings mcp help`)."
                );
                return 0;
            }
            println!(
                "{:<20} {:<9} {:<26} {:<24} {:>5}  TARGET",
                "NAME", "STATE", "NETWORK", "AUTH", "TOOLS"
            );
            for (server, row) in servers.iter().zip(&rows) {
                let tools = row["cached_tools"]
                    .as_u64()
                    .map_or("-".into(), |n| n.to_string());
                let target: String = printable(&describe(server)).chars().take(70).collect();
                println!(
                    "{:<20} {:<9} {:<26} {:<24} {:>5}  {target}",
                    server.name,
                    if server.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    },
                    network(server).chars().take(26).collect::<String>(),
                    printable(&auth(context.store.as_ref(), server)),
                    tools
                );
            }
            0
        }
        "get" => {
            if let Err(error) = arity(1) {
                return usage_error(error);
            }
            let server = match configured(&rest[0]) {
                Ok(server) => server,
                Err(error) => return fail(error),
            };
            let cached = context
                .manager(Vec::new())
                .ok()
                .and_then(|manager| manager.cached_tool_count(&server));
            if json {
                return print_json(
                    &json!({"server": server, "auth": auth(context.store.as_ref(), &server),
                    "cached_tools": cached, "credentials": context.store.location()}),
                );
            }
            print!("{}", toml::to_string(&server).unwrap_or_default());
            println!(
                "# auth: {}",
                printable(&auth(context.store.as_ref(), &server))
            );
            println!(
                "# cached tools: {}",
                cached.map_or("none (starts at boot)".into(), |n| n.to_string())
            );
            println!("# credentials: {}", context.store.location());
            0
        }
        "test" => {
            if let Err(error) = arity(1) {
                return usage_error(error);
            }
            match configured(&rest[0]) {
                Ok(server) => {
                    let (ok, report) = test_server(&context, &server, json).await;
                    if !ok && needs_sign_in(&report) && !json {
                        eprintln!("  Sign in with: starlings mcp login {}", server.name);
                    }
                    i32::from(!ok)
                }
                Err(error) => fail(error),
            }
        }
        "remove" | "rm" => {
            if let Err(error) = arity(1) {
                return usage_error(error);
            }
            let name = &rest[0];
            let mut file = match context.file() {
                Ok(file) => file,
                Err(error) => return fail(error),
            };
            let server = match file.server(name) {
                Ok(server) => server,
                Err(error) => return fail(error),
            };
            if let Err(error) = file.remove(name).and_then(|_| file.save()) {
                return fail(error);
            }
            for key in credential_keys(&server) {
                let _ = context.store.delete(name, &key);
            }
            if let Ok(manager) = context.manager(Vec::new()) {
                manager.forget(name);
            }
            println!(
                "Removed MCP server '{name}' and its stored credentials. Its directory {} was kept.",
                context.config.data_dir.join("mcp").join(name).display()
            );
            0
        }
        "enable" | "disable" => {
            if let Err(error) = arity(1) {
                return usage_error(error);
            }
            let enabled = command == "enable";
            let result = context.file().and_then(|mut file| {
                let mut server = file.server(&rest[0])?;
                server.enabled = enabled;
                file.upsert(&server)?;
                file.save()
            });
            match result {
                Ok(()) => {
                    println!("MCP server '{}' {command}d.", rest[0]);
                    0
                }
                Err(error) => fail(error),
            }
        }
        "login" | "reauth" => {
            let mut rest = rest.to_vec();
            let mode = if take_flag(&mut rest, "--device") {
                SignIn::Device
            } else if take_flag(&mut rest, "--paste") {
                SignIn::Paste
            } else if take_flag(&mut rest, "--no-browser") {
                SignIn::Link
            } else {
                SignIn::Browser
            };
            match rest.as_slice() {
                [name] => login(&context, name, mode).await,
                _ => usage_error("login takes one server NAME".into()),
            }
        }
        "logout" => {
            if let Err(error) = arity(1) {
                return usage_error(error);
            }
            match context.store.delete(&rest[0], OAUTH_KEY) {
                Ok(true) => {
                    println!("Signed out of '{}'.", rest[0]);
                    0
                }
                Ok(false) => {
                    println!("'{}' had no stored sign-in.", rest[0]);
                    0
                }
                Err(error) => fail(error),
            }
        }
        "resources" | "read" | "prompts" | "prompt" => {
            let Some(name) = rest.first() else {
                return usage_error(format!("{command} needs a server NAME"));
            };
            let server = match configured(name) {
                Ok(server) => server,
                Err(error) => return fail(error),
            };
            let manager = match context.manager(vec![server]) {
                Ok(manager) => manager,
                Err(error) => return fail(error),
            };
            let outcome = match (command.as_str(), &rest[1..]) {
                ("resources", []) => manager.list_resources(name).await,
                ("read", [uri]) => manager.read_resource(name, uri).await,
                ("prompts", []) => manager.list_prompts(name).await,
                ("prompt", [prompt, values @ ..]) => {
                    let mut arguments = serde_json::Map::new();
                    for pair in values {
                        let Some((key, value)) = pair.split_once('=') else {
                            manager.shutdown().await;
                            return usage_error(format!(
                                "prompt arguments are KEY=VALUE, not '{pair}'"
                            ));
                        };
                        arguments.insert(key.to_string(), Value::String(value.to_string()));
                    }
                    manager.get_prompt(name, prompt, &arguments).await
                }
                _ => {
                    manager.shutdown().await;
                    return usage_error(format!("wrong arguments for `{command}`"));
                }
            };
            manager.shutdown().await;
            match outcome {
                Ok(value) if json => print_json(&value),
                Ok(value) if command == "read" => {
                    println!(
                        "{}",
                        printable(value["content"].as_str().unwrap_or_default())
                    );
                    0
                }
                Ok(value) if command == "prompt" => {
                    for message in value["messages"].as_array().into_iter().flatten() {
                        println!(
                            "{}",
                            printable(&format!(
                                "[{}]\n{}\n",
                                message["role"].as_str().unwrap_or("?"),
                                message["text"].as_str().unwrap_or_default()
                            ))
                        );
                    }
                    0
                }
                Ok(value) => print_json(&value),
                Err(error) => fail(error),
            }
        }
        other => usage_error(format!("unknown command '{other}'")),
    }
}
