//! `starlings doctor`: check what a run needs and say how to fix each
//! problem. Nothing is changed and no key is ever shown.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel::config::Config;
use kernel::process_sandbox::{backend_check, DefaultIsolation, BACKEND_NAME};
use serde::Serialize;
use starlings_i18n::t;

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
        t!(
            "the key was refused: run `starlings setup --provider {provider}` with a valid key",
            provider = provider
        )
    } else if known_provider(provider).is_some_and(|known| known.key_optional) {
        t!("start the model server, or set its address with `starlings setup`").into()
    } else {
        t!("check the network connection (a proxy or firewall?) and the provider's status page")
            .into()
    }
}

fn configuration(path: &Path) -> (Check, Option<Config>) {
    match Config::try_load_from(path) {
        Err(error) => (
            check("configuration", Status::Fail, error.to_string()).fix(t!(
                "correct the setting named above, or move the file aside and run `starlings setup`"
            )),
            None,
        ),
        Ok(config) if !path.exists() => match provider_from_environment() {
            Some((known, variable)) => {
                let detail = t!(
                    "no file at {path}; {provider} is used from {variable}",
                    path = path.display(),
                    provider = known.name,
                    variable = variable
                );
                let config = Config {
                    llm_provider: known.id.to_string(),
                    default_model: std::env::var("STARLINGS_MODEL")
                        .unwrap_or_else(|_| known.default_model.to_string()),
                    ..config
                };
                (
                    check("configuration", Status::Warn, detail)
                        .fix(t!("run `starlings setup` to save the choice")),
                    Some(config),
                )
            }
            None => (
                check(
                    "configuration",
                    Status::Fail,
                    t!("no file at {path}", path = path.display()),
                )
                .fix(t!("run `starlings setup`")),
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
            t!("not used: open security mode runs commands on this machine (--guarded uses it)"),
        );
    }
    let settings = config.sandbox.resolved(&config.data_dir);
    let backend = format!("{BACKEND_NAME} ({})", std::env::consts::OS);
    let fix = if cfg!(target_os = "linux") {
        t!("install bubblewrap (`apt install bubblewrap`, `dnf install bubblewrap`) and allow unprivileged user namespaces for it; see docs/SANDBOX.md")
    } else if cfg!(target_os = "macos") {
        t!("install starlings-sandbox-supervisor next to the starlings executable, or set [sandbox] supervisor_path; see docs/SANDBOX.md")
    } else {
        t!("see docs/SANDBOX.md")
    };
    if kernel::run_backend::is_run_backend(settings.isolation) {
        return match kernel::run_backend::check(&settings) {
            Ok(place) => check(
                "sandbox",
                Status::Ok,
                t!(
                    "{place}; the workspace is synced with it around each command",
                    place = place
                ),
            ),
            Err(error) => check(
                "sandbox",
                Status::Fail,
                t!("{error}: commands are refused", error = error),
            )
            .fix(t!(
                "correct the backend's [sandbox] table; see docs/SANDBOX.md"
            )),
        };
    }
    match (settings.isolation, backend_check(&settings)) {
        (DefaultIsolation::Filesystem, _) => check(
            "sandbox",
            Status::Info,
            t!("[sandbox] isolation = \"filesystem\": commands are refused and command tools are not offered"),
        )
        .fix(t!("remove `isolation` from [sandbox] to run commands in the process sandbox")),
        (_, Ok(())) => check(
            "sandbox",
            Status::Ok,
            t!(
                "{backend}: commands run in the process sandbox; outside a private workspace each needs your approval",
                backend = backend
            ),
        ),
        (DefaultIsolation::Auto, Err(reason)) => check(
            "sandbox",
            Status::Warn,
            t!("{backend}: {reason}; commands are refused and command tools are not offered", backend = backend, reason = reason),
        )
        .fix(fix),
        (_, Err(reason)) => check("sandbox", Status::Fail, format!("{backend}: {reason}")).fix(fix),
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
            t!("{path}: no parent directory exists", path = path.display()),
        )
        .fix(t!("set data_dir to a directory you can write"));
    };
    let probe = existing.join(format!(".starlings-doctor-{}", std::process::id()));
    let writable = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    match (writable, path.is_dir()) {
        (false, _) => check(
            "data directory",
            Status::Fail,
            t!("{path} is not writable", path = existing.display()),
        )
        .fix(t!(
            "make it writable by your user, or set data_dir to another directory"
        )),
        (true, true) => check("data directory", Status::Ok, path.display().to_string()),
        (true, false) => check(
            "data directory",
            Status::Ok,
            t!("{path} (created on the first run)", path = path.display()),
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
            t!("free space not checked on this platform"),
        );
    };
    let gib = free as f64 / (1u64 << 30) as f64;
    let detail = t!(
        "{gib} GiB free for the data directory",
        gib = format!("{gib:.1}")
    );
    if free < 100 << 20 {
        check("disk", Status::Fail, detail)
            .fix(t!("free some space or set data_dir on another disk"))
    } else if free < 1 << 30 {
        check("disk", Status::Warn, detail)
            .fix(t!("free some space: conversations and workspaces grow"))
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
            check("mcp", Status::Fail, error).fix(t!("correct [[mcp.servers]]; see docs/MCP.md"))
        ];
    }
    if config.mcp.servers.is_empty() {
        return vec![check("mcp", Status::Ok, t!("no servers configured"))];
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
                            t!("'{name}': stdio servers start only in the Linux process sandbox; its tools are absent here", name = name),
                        )
                        .fix(t!("use an http server, or run Starlings on Linux; see docs/MCP.md"))
                    } else if let Err(reason) = backend_check(&config.sandbox.resolved(&config.data_dir)) {
                        check("mcp", Status::Warn, t!("'{name}' will not start: {reason}", name = name, reason = reason))
                            .fix(t!("make the process sandbox work (see the sandbox line)"))
                    } else if find_program(command, sandbox).is_none() {
                        let fix = match find_program(command, user_path.iter().map(PathBuf::as_path)) {
                            Some(found) => t!(
                                "the sandbox searches only {path}: set `command = \"{found}\"`",
                                path = SANDBOX_PATH.join(":"),
                                found = found.display()
                            ),
                            None => t!("install it, or give its absolute path in `command`").into(),
                        };
                        check("mcp", Status::Fail, t!("'{name}': `{command}` was not found", name = name, command = command))
                            .fix(fix)
                    } else {
                        check("mcp", Status::Ok, format!("'{name}': stdio, `{command}`"))
                    }
                }
                McpTransport::Http | McpTransport::Sse => {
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
                            t!("'{name}': {host} is not in allowed_hosts, so {url} cannot be reached", name = name, host = host, url = url),
                        )
                        .fix(t!("add \"{host}\" to allowed_hosts of '{name}'", host = host, name = name))
                    } else if let Some(variable) = server
                        .bearer_token_env
                        .as_deref()
                        .filter(|variable| std::env::var(variable).is_err())
                    {
                        check("mcp", Status::Fail, t!("'{name}': {variable} is not set", name = name, variable = variable))
                            .fix(t!("export {variable} with the server's token", variable = variable))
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
            t!("git was not found: the git tools are not offered"),
        )
        .fix(t!("install git")),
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
    let key_source = credentials::key_source(&config)
        .or_else(|| crate::auth::sign_in_source(&config, &config.llm_provider));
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
            check("provider", Status::Fail, t!("no provider is configured"))
                .fix(t!("run `starlings setup`")),
        ),
        None if provider != "on-device" && !config.providers.contains_key(&provider) => checks
            .push(
                check(
                    "provider",
                    Status::Fail,
                    t!("unknown provider '{provider}'", provider = provider),
                )
                .fix(t!("run `starlings model` to choose one")),
            ),
        _ if config.default_model.is_empty() => checks.push(
            check(
                "provider",
                Status::Fail,
                t!("{provider}: no default_model", provider = provider),
            )
            .fix(t!("run `starlings model` to choose one")),
        ),
        _ => checks.push(check(
            "provider",
            Status::Ok,
            t!(
                "{name} ({provider}), model {model}",
                name = known.map_or(provider.as_str(), |known| known.name),
                provider = provider,
                model = config.default_model
            ),
        )),
    }
    if let Some(known) = known {
        if known.key_env.is_empty() {
            checks.push(check("api key", Status::Ok, t!("not needed")));
        } else {
            match key_source {
                Some(source) => checks.push(check(
                    "api key",
                    Status::Ok,
                    t!("from {source} (not shown)", source = source),
                )),
                None if known.key_optional => checks.push(check(
                    "api key",
                    Status::Ok,
                    t!("none (the server needs none)"),
                )),
                None => checks.push(
                    check(
                        "api key",
                        Status::Fail,
                        t!("no key for {provider}", provider = known.name),
                    )
                    .fix(t!(
                        "run `starlings setup --provider {provider}`, or export {variable}",
                        provider = known.id,
                        variable = known.key_env[0]
                    )),
                ),
            }
        }
        let pool = crate::providers::pool_keys(&config).len();
        if !config.provider.api_key_envs.is_empty() {
            checks.push(check(
                "key pool",
                if pool > 0 { Status::Ok } else { Status::Warn },
                t!(
                    "{keys} keys ({set} of {total} api_key_envs set); a rate-limited key cools down and the next one serves",
                    keys = pool + 1,
                    set = pool,
                    total = config.provider.api_key_envs.len()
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
                    t!(
                        "{number}: {name} cannot be set up and is skipped",
                        number = index + 1,
                        name = name
                    ),
                )
                .fix(t!(
                    "run `starlings setup --provider {provider}` or export its key",
                    provider = entry.provider
                )),
            });
        }
        if provider_from_config(&config).is_none() && !provider.is_empty() {
            checks.push(
                check(
                    "provider setup",
                    Status::Fail,
                    t!(
                        "{provider} cannot be set up: a key, address, region or project is missing",
                        provider = provider
                    ),
                )
                .fix(t!("see docs/PROVIDERS.md for what it needs")),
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
                        t!(
                            "answered in {elapsed} ms, {count} models listed",
                            elapsed = elapsed,
                            count = models.len()
                        ),
                    ));
                    match models.iter().find(|model| model.id == config.default_model) {
                        Some(model) => checks.push(check(
                            "model",
                            Status::Ok,
                            match model.context_window {
                                Some(window) => {
                                    t!(
                                        "{model} is listed, {window}-token context",
                                        model = model.id,
                                        window = window
                                    )
                                }
                                None => t!("{model} is listed", model = model.id),
                            },
                        )),
                        None if !models.is_empty() => checks.push(
                            check(
                                "model",
                                Status::Warn,
                                t!(
                                    "{model} is not in the provider's list",
                                    model = config.default_model
                                ),
                            )
                            .fix(t!("run `starlings model` to pick a listed one")),
                        ),
                        None => {}
                    }
                }
                Ok(Err(kernel::ConnectorError::Unsupported(_))) => checks.push(check(
                    "reachable",
                    Status::Info,
                    t!("the provider has no model listing; `--call` makes a test call"),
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
                        t!(
                            "no answer within {seconds} s",
                            seconds = LISTING_TIMEOUT.as_secs()
                        ),
                    )
                    .fix(provider_fix("", &provider)),
                ),
            }
            if call {
                match crate::setup::test_call(&config).await {
                    Ok((elapsed, _)) => checks.push(check(
                        "test call",
                        Status::Ok,
                        t!(
                            "{model} answered in {seconds} s",
                            model = config.default_model,
                            seconds = format!("{:.1}", elapsed.as_secs_f64())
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
    let mut out = format!("{}\n\n", t!("Starlings doctor"));
    for item in checks {
        let label = match item.status {
            Status::Ok => "ok  ",
            Status::Info => "info",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        out.push_str(&format!("  {label}  {:<15} {}\n", item.name, item.detail));
        if let Some(fix) = &item.fix {
            out.push_str(&format!(
                "        {:<15} {}\n",
                "",
                t!("fix: {fix}", fix = fix)
            ));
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
        (0, 0) => format!("\n{}\n", t!("Everything needed for a run is in place.")),
        (0, warnings) => format!(
            "\n{}\n",
            t!(
                "Ready to run; {warnings} warning(s) above.",
                warnings = warnings
            )
        ),
        (failing, _) => format!(
            "\n{}\n",
            t!(
                "{failing} problem(s) to fix before a run; each has its fix above.",
                failing = failing
            )
        ),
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
