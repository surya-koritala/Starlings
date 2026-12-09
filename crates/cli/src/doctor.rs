//! `starlings doctor`: check what a run needs and say how to fix each
//! problem. Nothing is changed and no key is ever shown.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel::config::Config;
use kernel::process_sandbox::{backend_check, DefaultIsolation, BACKEND_NAME};
use serde::Serialize;

use crate::credentials;
use crate::providers::{known_provider, provider_from_config, provider_from_environment};

/// How long the provider has to list its models.
const LISTING_TIMEOUT: Duration = Duration::from_secs(15);

/// The outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Info,
    Warn,
    Fail,
}

/// One line of the report.
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

fn check(name: &'static str, status: Status, detail: impl Into<String>) -> Check {
    Check {
        name,
        status,
        detail: detail.into(),
        fix: None,
    }
}

impl Check {
    fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}

/// `text` with every occurrence of `secret` replaced, so an error that
/// quotes a request (a key in a URL, for example) never shows the key.
pub fn redact(text: &str, secret: Option<&str>) -> String {
    match secret.filter(|secret| secret.len() >= 4) {
        Some(secret) => text.replace(secret, "[key]"),
        None => text.to_string(),
    }
}

/// The fix for a provider error.
fn provider_fix(error: &str, provider: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("401") || lower.contains("403") || lower.contains("unauthorized") {
        format!("the key was refused: run `starlings setup --provider {provider}` with a valid key")
    } else if known_provider(provider).is_some_and(|known| known.key_optional) {
        "start the model server, or set its address with `starlings setup`".into()
    } else {
        "check the network connection (a proxy or firewall?) and the provider's status page".into()
    }
}

fn configuration(path: &Path) -> (Check, Option<Config>) {
    match Config::try_load_from(path) {
        Err(error) => (
            check("configuration", Status::Fail, error.to_string()).fix(
                "correct the setting named above, or move the file aside and run `starlings setup`",
            ),
            None,
        ),
        Ok(config) if !path.exists() => match provider_from_environment() {
            Some((known, variable)) => {
                let detail = format!(
                    "no file at {}; {} is used from {variable}",
                    path.display(),
                    known.name
                );
                let config = Config {
                    llm_provider: known.id.to_string(),
                    default_model: std::env::var("STARLINGS_MODEL")
                        .unwrap_or_else(|_| known.default_model.to_string()),
                    ..config
                };
                (
                    check("configuration", Status::Warn, detail)
                        .fix("run `starlings setup` to save the choice"),
                    Some(config),
                )
            }
            None => (
                check(
                    "configuration",
                    Status::Fail,
                    format!("no file at {}", path.display()),
                )
                .fix("run `starlings setup`"),
                Some(config),
            ),
        },
        Ok(config) => (
            check("configuration", Status::Ok, path.display().to_string()),
            Some(config),
        ),
    }
}

fn sandbox(config: &Config) -> Check {
    if config.security_mode() == kernel::config::SecurityMode::Open {
        return check(
            "sandbox",
            Status::Info,
            "not used: open security mode runs commands on this machine (--guarded uses it)",
        );
    }
    let settings = config.sandbox.resolved(&config.data_dir);
    let backend = format!("{BACKEND_NAME} ({})", std::env::consts::OS);
    let fix = if cfg!(target_os = "linux") {
        "install bubblewrap (`apt install bubblewrap`, `dnf install bubblewrap`) and allow unprivileged user namespaces for it; see docs/SANDBOX.md"
    } else if cfg!(target_os = "macos") {
        "install starlings-sandbox-supervisor next to the starlings executable, or set [sandbox] supervisor_path; see docs/SANDBOX.md"
    } else {
        "see docs/SANDBOX.md"
    };
    if settings.isolation == DefaultIsolation::Ssh {
        return match settings.ssh.as_ref().map(|ssh| (ssh, ssh.validate())) {
            Some((ssh, Ok(()))) => check(
                "sandbox",
                Status::Ok,
                format!(
                    "commands run on {} over SSH, each with your approval; file tools stay in the local workspace",
                    ssh.host
                ),
            ),
            Some((_, Err(error))) => check("sandbox", Status::Fail, error)
                .fix("correct [sandbox.ssh]; see docs/SANDBOX.md"),
            None => check(
                "sandbox",
                Status::Fail,
                "isolation = \"ssh\" without [sandbox.ssh]: commands are refused",
            )
            .fix("add [sandbox.ssh] host and allowed_hosts; see docs/SANDBOX.md"),
        };
    }
    match (settings.isolation, backend_check(&settings)) {
        (DefaultIsolation::Filesystem | DefaultIsolation::Ssh, _) => check(
            "sandbox",
            Status::Info,
            "[sandbox] isolation = \"filesystem\": commands are refused and command tools are not offered",
        )
        .fix("remove `isolation` from [sandbox] to run commands in the process sandbox"),
        (_, Ok(())) => check(
            "sandbox",
            Status::Ok,
            format!(
                "{backend}: commands run in the process sandbox; outside a private workspace each needs your approval"
            ),
        ),
        (DefaultIsolation::Auto, Err(reason)) => check(
            "sandbox",
            Status::Warn,
            format!("{backend}: {reason}; commands are refused and command tools are not offered"),
        )
        .fix(fix),
        (DefaultIsolation::Process, Err(reason)) => {
            check("sandbox", Status::Fail, format!("{backend}: {reason}")).fix(fix)
        }
    }
}

/// The nearest existing directory at or above `path`.
fn existing_ancestor(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|candidate| candidate.is_dir())
        .map(Path::to_path_buf)
}

fn data_directory(config: &Config) -> Check {
    let path = &config.data_dir;
    let Some(existing) = existing_ancestor(path) else {
        return check(
            "data directory",
            Status::Fail,
            format!("{}: no parent directory exists", path.display()),
        )
        .fix("set data_dir to a directory you can write");
    };
    let probe = existing.join(format!(".starlings-doctor-{}", std::process::id()));
    let writable = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    match (writable, path.is_dir()) {
        (false, _) => check(
            "data directory",
            Status::Fail,
            format!("{} is not writable", existing.display()),
        )
        .fix("make it writable by your user, or set data_dir to another directory"),
        (true, true) => check("data directory", Status::Ok, path.display().to_string()),
        (true, false) => check(
            "data directory",
            Status::Ok,
            format!("{} (created on the first run)", path.display()),
        ),
    }
}

#[cfg(unix)]
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a valid C string and a zeroed statvfs written by the call.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(name.as_ptr(), &mut stat) == 0).then_some(stat)
    }?;
    // The field types differ between platforms.
    #[allow(clippy::unnecessary_cast)]
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(not(unix))]
fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

fn disk(config: &Config) -> Check {
    let Some(free) = existing_ancestor(&config.data_dir).and_then(|path| free_bytes(&path)) else {
        return check(
            "disk",
            Status::Info,
            "free space not checked on this platform",
        );
    };
    let gib = free as f64 / (1u64 << 30) as f64;
    let detail = format!("{gib:.1} GiB free for the data directory");
    if free < 100 << 20 {
        check("disk", Status::Fail, detail).fix("free some space or set data_dir on another disk")
    } else if free < 1 << 30 {
        check("disk", Status::Warn, detail)
            .fix("free some space: conversations and workspaces grow")
    } else {
        check("disk", Status::Ok, detail)
    }
}

/// The `PATH` a sandboxed MCP server is started with.
const SANDBOX_PATH: [&str; 6] = [
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

/// Where `program` is found: an absolute path, or a name in `directories`.
fn find_program<'a>(
    program: &str,
    directories: impl IntoIterator<Item = &'a Path>,
) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    directories
        .into_iter()
        .map(|directory| directory.join(program))
        .find(|candidate| candidate.is_file())
}

fn mcp(config: &Config) -> Vec<Check> {
    use kernel::mcp::McpTransport;
    if let Err(error) = config.mcp.validate() {
        return vec![
            check("mcp", Status::Fail, error).fix("correct [[mcp.servers]]; see docs/MCP.md")
        ];
    }
    if config.mcp.servers.is_empty() {
        return vec![check("mcp", Status::Ok, "no servers configured")];
    }
    config
        .mcp
        .servers
        .iter()
        .map(|server| {
            let name = &server.name;
            match server.transport {
                McpTransport::Stdio => {
                    let command = server.command.as_deref().unwrap_or_default();
                    let sandbox = SANDBOX_PATH.iter().map(Path::new);
                    let user_path = std::env::var_os("PATH")
                        .map(|search| std::env::split_paths(&search).collect::<Vec<_>>())
                        .unwrap_or_default();
                    if !cfg!(target_os = "linux") {
                        check(
                            "mcp",
                            Status::Warn,
                            format!("'{name}': stdio servers start only in the Linux process sandbox; its tools are absent here"),
                        )
                        .fix("use an http server, or run Starlings on Linux; see docs/MCP.md")
                    } else if let Err(reason) = backend_check(&config.sandbox.resolved(&config.data_dir)) {
                        check("mcp", Status::Warn, format!("'{name}' will not start: {reason}"))
                            .fix("make the process sandbox work (see the sandbox line)")
                    } else if find_program(command, sandbox).is_none() {
                        let fix = match find_program(command, user_path.iter().map(PathBuf::as_path)) {
                            Some(found) => format!(
                                "the sandbox searches only {}: set `command = \"{}\"`",
                                SANDBOX_PATH.join(":"),
                                found.display()
                            ),
                            None => "install it, or give its absolute path in `command`".into(),
                        };
                        check("mcp", Status::Fail, format!("'{name}': `{command}` was not found"))
                            .fix(fix)
                    } else {
                        check("mcp", Status::Ok, format!("'{name}': stdio, `{command}`"))
                    }
                }
                McpTransport::Http => {
                    let url = server.url.as_deref().unwrap_or_default();
                    let host = url
                        .split("://")
                        .nth(1)
                        .and_then(|rest| rest.split(['/', ':', '?']).next())
                        .unwrap_or_default();
                    if !server.allowed_hosts.iter().any(|allowed| allowed == host) {
                        check(
                            "mcp",
                            Status::Fail,
                            format!("'{name}': {host} is not in allowed_hosts, so {url} cannot be reached"),
                        )
                        .fix(format!("add \"{host}\" to allowed_hosts of '{name}'"))
                    } else if let Some(variable) = server
                        .bearer_token_env
                        .as_deref()
                        .filter(|variable| std::env::var(variable).is_err())
                    {
                        check("mcp", Status::Fail, format!("'{name}': {variable} is not set"))
                            .fix(format!("export {variable} with the server's token"))
                    } else {
                        check("mcp", Status::Ok, format!("'{name}': http, {url}"))
                    }
                }
            }
        })
        .collect()
}

fn git() -> Check {
    match std::process::Command::new("git").arg("--version").output() {
        Ok(output) if output.status.success() => check(
            "git",
            Status::Ok,
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ),
        _ => check(
            "git",
            Status::Warn,
            "git was not found: the git tools are not offered",
        )
        .fix("install git"),
    }
}

/// Run every check. `call` also makes one short model call.
pub async fn run(config_path: &Path, call: bool) -> Vec<Check> {
    let mut checks = vec![check(
        "version",
        Status::Info,
        format!(
            "starlings {} on {} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    )];
    let (configuration, config) = configuration(config_path);
    checks.push(configuration);
    let Some(mut config) = config else {
        return checks;
    };
    let key_source = credentials::key_source(&config);
    credentials::hydrate(&mut config);
    let secret = config
        .get_api_key(&config.llm_provider)
        .map(str::to_string)
        .or_else(|| {
            known_provider(&config.llm_provider)
                .and_then(crate::providers::key_variable)
                .and_then(|variable| std::env::var(variable).ok())
        });
    let provider = config.llm_provider.clone();
    let known = known_provider(&provider);
    match known {
        _ if provider.is_empty() => checks.push(
            check("provider", Status::Fail, "no provider is configured")
                .fix("run `starlings setup`"),
        ),
        None if provider != "on-device" => checks.push(
            check(
                "provider",
                Status::Fail,
                format!("unknown provider '{provider}'"),
            )
            .fix("run `starlings model` to choose one"),
        ),
        _ if config.default_model.is_empty() => checks.push(
            check(
                "provider",
                Status::Fail,
                format!("{provider}: no default_model"),
            )
            .fix("run `starlings model` to choose one"),
        ),
        _ => checks.push(check(
            "provider",
            Status::Ok,
            format!(
                "{} ({provider}), model {}",
                known.map_or(provider.as_str(), |known| known.name),
                config.default_model
            ),
        )),
    }
    if let Some(known) = known {
        if known.key_env.is_empty() {
            checks.push(check("api key", Status::Ok, "not needed"));
        } else {
            match key_source {
                Some(source) => checks.push(check(
                    "api key",
                    Status::Ok,
                    format!("from {source} (not shown)"),
                )),
                None if known.key_optional => {
                    checks.push(check("api key", Status::Ok, "none (the server needs none)"))
                }
                None => checks.push(
                    check(
                        "api key",
                        Status::Fail,
                        format!("no key for {}", known.name),
                    )
                    .fix(format!(
                        "run `starlings setup --provider {}`, or export {}",
                        known.id, known.key_env[0]
                    )),
                ),
            }
        }
        let pool = crate::providers::pool_keys(&config).len();
        if !config.provider.api_key_envs.is_empty() {
            checks.push(check(
                "key pool",
                if pool > 0 { Status::Ok } else { Status::Warn },
                format!(
                    "{} keys ({} of {} api_key_envs set); a rate-limited key cools down and the next one serves",
                    pool + 1,
                    pool,
                    config.provider.api_key_envs.len()
                ),
            ));
        }
        for (index, entry) in config.fallback.iter().enumerate() {
            let mut fallback = config.clone();
            if entry.provider != config.llm_provider {
                fallback.provider = kernel::config::ProviderSettings::default();
            }
            fallback.llm_provider = entry.provider.clone();
            fallback.default_model = entry.model.clone().unwrap_or_default();
            if entry.base_url.is_some() {
                fallback.provider.base_url = entry.base_url.clone();
            }
            let name = format!(
                "{}{}",
                entry.provider,
                entry
                    .model
                    .as_deref()
                    .map(|model| format!(" {model}"))
                    .unwrap_or_default()
            );
            checks.push(match provider_from_config(&fallback) {
                Some(_) => check("fallback", Status::Ok, format!("{}: {name}", index + 1)),
                None => check(
                    "fallback",
                    Status::Warn,
                    format!("{}: {name} cannot be set up and is skipped", index + 1),
                )
                .fix(format!(
                    "run `starlings setup --provider {}` or export its key",
                    entry.provider
                )),
            });
        }
        if provider_from_config(&config).is_none() && !provider.is_empty() {
            checks.push(
                check(
                    "provider setup",
                    Status::Fail,
                    format!(
                        "{provider} cannot be set up: a key, address, region or project is missing"
                    ),
                )
                .fix("see docs/PROVIDERS.md for what it needs"),
            );
        }
        if let Some(adapter) = provider_from_config(&config) {
            let started = Instant::now();
            let listing = tokio::time::timeout(LISTING_TIMEOUT, adapter.list_models()).await;
            let elapsed = started.elapsed().as_millis();
            match listing {
                Ok(Ok(models)) => {
                    checks.push(check(
                        "reachable",
                        Status::Ok,
                        format!("answered in {elapsed} ms, {} models listed", models.len()),
                    ));
                    match models.iter().find(|model| model.id == config.default_model) {
                        Some(model) => checks.push(check(
                            "model",
                            Status::Ok,
                            match model.context_window {
                                Some(window) => {
                                    format!("{} is listed, {window}-token context", model.id)
                                }
                                None => format!("{} is listed", model.id),
                            },
                        )),
                        None if !models.is_empty() => checks.push(
                            check(
                                "model",
                                Status::Warn,
                                format!("{} is not in the provider's list", config.default_model),
                            )
                            .fix("run `starlings model` to pick a listed one"),
                        ),
                        None => {}
                    }
                }
                Ok(Err(kernel::ConnectorError::Unsupported(_))) => checks.push(check(
                    "reachable",
                    Status::Info,
                    "the provider has no model listing; `--call` makes a test call",
                )),
                Ok(Err(error)) => {
                    let error = redact(&error.to_string(), secret.as_deref());
                    let fix = provider_fix(&error, &provider);
                    checks.push(check("reachable", Status::Fail, error).fix(fix));
                }
                Err(_) => checks.push(
                    check(
                        "reachable",
                        Status::Fail,
                        format!("no answer within {} s", LISTING_TIMEOUT.as_secs()),
                    )
                    .fix(provider_fix("", &provider)),
                ),
            }
            if call {
                match crate::setup::test_call(&config).await {
                    Ok((elapsed, _)) => checks.push(check(
                        "test call",
                        Status::Ok,
                        format!(
                            "{} answered in {:.1} s",
                            config.default_model,
                            elapsed.as_secs_f64()
                        ),
                    )),
                    Err(error) => {
                        let error = redact(&error, secret.as_deref());
                        let fix = provider_fix(&error, &provider);
                        checks.push(check("test call", Status::Fail, error).fix(fix));
                    }
                }
            }
        }
    }
    checks.push(check(
        "security mode",
        Status::Info,
        crate::security_mode::describe(&config),
    ));
    checks.push(sandbox(&config));
    checks.push(data_directory(&config));
    checks.push(disk(&config));
    checks.extend(mcp(&config));
    checks.push(git());
    checks
}

/// The report as aligned text.
pub fn render(checks: &[Check]) -> String {
    let mut out = String::from("Starlings doctor\n\n");
    for item in checks {
        let label = match item.status {
            Status::Ok => "ok  ",
            Status::Info => "info",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        out.push_str(&format!("  {label}  {:<15} {}\n", item.name, item.detail));
        if let Some(fix) = &item.fix {
            out.push_str(&format!("        {:<15} fix: {fix}\n", ""));
        }
    }
    let failing = checks
        .iter()
        .filter(|item| item.status == Status::Fail)
        .count();
    let warnings = checks
        .iter()
        .filter(|item| item.status == Status::Warn)
        .count();
    out.push_str(&match (failing, warnings) {
        (0, 0) => "\nEverything needed for a run is in place.\n".to_string(),
        (0, warnings) => format!("\nReady to run; {warnings} warning(s) above.\n"),
        (failing, _) => {
            format!("\n{failing} problem(s) to fix before a run; each has its fix above.\n")
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_quoted_in_an_error_is_redacted() {
        let error = "error sending request for url (https://x.test/models?key=AIzaSECRET123)";
        assert_eq!(
            redact(error, Some("AIzaSECRET123")),
            "error sending request for url (https://x.test/models?key=[key])"
        );
        assert_eq!(redact(error, None), error);
    }

    #[test]
    fn the_report_ends_with_the_number_of_problems() {
        let checks = vec![
            check("provider", Status::Ok, "fine"),
            check("api key", Status::Fail, "no key").fix("run `starlings setup`"),
        ];
        let text = render(&checks);
        assert!(text.contains("FAIL  api key"), "{text}");
        assert!(text.contains("fix: run `starlings setup`"), "{text}");
        assert!(text.contains("1 problem(s)"), "{text}");
        assert!(render(&checks[..1]).contains("Everything needed"));
    }

    #[test]
    fn an_http_mcp_server_outside_its_allow_list_is_reported_with_its_fix() {
        let config = Config::from_toml(
            "llm_provider = \"local\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/x\"\n[api_keys]\n\
             [[mcp.servers]]\nname = \"docs\"\ntransport = \"http\"\nurl = \"https://mcp.example.test/mcp\"\n",
        )
        .unwrap();
        let checks = mcp(&config);
        assert_eq!(checks[0].status, Status::Fail);
        assert!(checks[0]
            .fix
            .as_deref()
            .unwrap()
            .contains("mcp.example.test"));
    }
}
