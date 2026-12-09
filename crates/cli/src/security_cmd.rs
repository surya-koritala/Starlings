//! `starlings security audit`: settings that weaken this installation's
//! security, each with its fix. Reports only; nothing is changed.

use std::path::Path;

use kernel::approvals::ApprovalMode;
use kernel::config::Config;
use kernel::mcp::McpTransport;
use kernel::process_sandbox::DefaultIsolation;
use starlings_i18n::t;

const USAGE: &str = "\
starlings security audit [--fail-on high|medium|low] [--json] [--no-advisories]

Checks the configuration file, the data directory, approvals, the policy,
run backends and MCP servers, and lists what weakens security with a fix for
each. --fail-on exits with status 1 when a finding at that level or above is
found (for CI).";

/// How much a finding matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Low,
    Medium,
    High,
}

impl Severity {
    fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub area: &'static str,
    pub message: String,
    pub fix: String,
}

fn finding(severity: Severity, area: &'static str, message: String, fix: &str) -> Finding {
    Finding {
        severity,
        area,
        message,
        fix: fix.into(),
    }
}

/// Whether `url` is plain HTTP to another machine.
fn plain_http_elsewhere(url: &str) -> bool {
    url.starts_with("http://")
        && !["http://127.0.0.1", "http://localhost", "http://[::1]"]
            .iter()
            .any(|local| url.starts_with(local))
}

#[cfg(unix)]
fn mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions().mode())
}

#[cfg(not(unix))]
fn mode(_path: &Path) -> Option<u32> {
    None
}

/// Audit `config`, read from `config_path`.
pub fn audit(config: &Config, config_path: &Path) -> Vec<Finding> {
    use Severity::*;
    let mut found = Vec::new();
    let has_keys = config.api_keys.values().any(|key| !key.trim().is_empty());
    if let Some(mode) = mode(config_path) {
        if mode & 0o077 != 0 && has_keys {
            found.push(finding(
                High,
                "config",
                t!(
                    "{path} holds API keys and other users can read it (mode {mode})",
                    path = config_path.display(),
                    mode = format!("{:o}", mode & 0o777)
                ),
                t!("chmod 600 the file"),
            ));
        }
    }
    if has_keys {
        found.push(finding(
            Medium,
            "config",
            t!("API keys are stored in the configuration file in plain text").into(),
            t!("keep keys in the OS keychain (starlings setup) or set [provider] api_key_env, or [secrets] provider_key to a 1Password or Bitwarden reference"),
        ));
    }
    if let Some(mode) = mode(&config.data_dir) {
        if mode & 0o002 != 0 {
            found.push(finding(
                High,
                "data",
                t!(
                    "{path} is writable by every user",
                    path = config.data_dir.display()
                ),
                t!("chmod 700 the data directory"),
            ));
        }
    }
    if config.effective_approval_mode() == ApprovalMode::Off {
        found.push(finding(
            Medium,
            "approvals",
            t!("[approvals] mode = \"off\": every call a user may approve runs without asking")
                .into(),
            t!("use mode = \"smart\" or \"manual\" where a person or a screen should decide"),
        ));
    }
    for rule in &config.approvals.always_allow {
        if rule.argv.is_empty() && rule.path.is_none() {
            found.push(finding(
                Medium,
                "approvals",
                t!(
                    "an always_allow rule approves every {tool} call",
                    tool = rule.tool
                ),
                t!("give the rule argv or path"),
            ));
        }
        if rule.options.iter().any(|option| option == "escalation") {
            found.push(finding(
                Medium,
                "approvals",
                t!(
                    "an always_allow rule for {tool} {argv} also approves sandbox escalations",
                    tool = rule.tool,
                    argv = rule.argv.join(" ")
                ),
                t!("drop \"escalation\" from the rule's options"),
            ));
        }
    }
    if !config.mac_enforcing && config.policy_file.is_none() {
        found.push(finding(
            Medium,
            "policy",
            t!("mac_enforcing = false: the mandatory access control stage allows everything")
                .into(),
            t!("set mac_enforcing = true, or use a policy file"),
        ));
    }
    let sandbox = &config.sandbox;
    if sandbox
        .allowed_network_hosts
        .iter()
        .any(|host| host == "*" || host.starts_with("*."))
    {
        found.push(finding(
            Low,
            "sandbox",
            t!("commands may reach wildcard network hosts").into(),
            t!("list the hosts commands need in [sandbox] allowed_network_hosts"),
        ));
    }
    let backends = &sandbox.backends;
    if sandbox.isolation == DefaultIsolation::Docker {
        let docker = backends.docker.clone().unwrap_or_default();
        if docker.network == "host" {
            found.push(finding(
                Medium,
                "backend",
                t!("the Docker backend shares the host network").into(),
                t!("set [sandbox.docker] network = \"bridge\" or \"none\""),
            ));
        }
        if docker
            .run_args
            .iter()
            .any(|arg| arg == "--privileged" || arg.starts_with("--cap-add"))
        {
            found.push(finding(
                High,
                "backend",
                t!("the Docker backend's container is privileged or has added capabilities").into(),
                t!("remove --privileged / --cap-add from [sandbox.docker] run_args"),
            ));
        }
    }
    for (table, gateway) in [("device", &backends.device), ("gateway", &backends.gateway)] {
        if let Some(gateway) = gateway {
            if plain_http_elsewhere(&gateway.url) {
                found.push(finding(
                    High,
                    "backend",
                    t!(
                        "[sandbox.{table}] sends commands, files and its token over plain HTTP to {url}",
                        table = table,
                        url = gateway.url
                    ),
                    t!("use https, an SSH tunnel to 127.0.0.1, or a private network"),
                ));
            }
        }
    }
    if backends.remote.sync_modes {
        found.push(finding(
            Low,
            "backend",
            t!("[sandbox.remote] sync_modes: files fetched from a run backend may become executable")
                .into(),
            t!("turn sync_modes off unless you need it"),
        ));
    }
    for server in &config.mcp.servers {
        if server.transport == McpTransport::Http {
            if let Some(url) = server
                .url
                .as_deref()
                .filter(|url| plain_http_elsewhere(url))
            {
                found.push(finding(
                    High,
                    "mcp",
                    t!(
                        "MCP server '{name}' is reached over plain HTTP ({url})",
                        name = server.name,
                        url = url
                    ),
                    t!("use an https address"),
                ));
            }
        }
        let secret = |word: &str| {
            let word = word.to_ascii_lowercase();
            ["token=", "key=", "secret=", "password="]
                .iter()
                .any(|marker| word.contains(marker))
        };
        if server.args.iter().any(|arg| secret(arg)) {
            found.push(finding(
                Medium,
                "mcp",
                t!(
                    "MCP server '{name}' has a secret on its command line",
                    name = server.name
                ),
                t!("pass it through env (the variable's name) instead of args"),
            ));
        }
    }
    found.sort_by_key(|item| std::cmp::Reverse(item.severity));
    found
}

/// The repository's security advisories (GitHub's advisory API).
pub const DEFAULT_ADVISORIES_URL: &str =
    "https://api.github.com/repos/surya-koritala/Starlings/security-advisories";

/// The advisories of the feed at `url` whose vulnerable range covers
/// `version`.
pub async fn advisory_findings(url: &str, version: &str) -> Result<Vec<Finding>, String> {
    let version = semver::Version::parse(version).map_err(|error| error.to_string())?;
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("starlings/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| error.to_string())?
        .get(url)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{url} answered {}", response.status()));
    }
    let feed: Vec<serde_json::Value> = response.json().await.map_err(|error| error.to_string())?;
    let mut found = Vec::new();
    for advisory in &feed {
        if advisory["withdrawn_at"].is_string() {
            continue;
        }
        let affected = advisory["vulnerabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|vulnerability| {
                vulnerability["vulnerable_version_range"]
                    .as_str()
                    .and_then(|range| semver::VersionReq::parse(range).ok())
                    .is_some_and(|range| range.matches(&version))
            });
        let Some(affected) = affected else {
            continue;
        };
        let severity = match advisory["severity"].as_str().unwrap_or_default() {
            "critical" | "high" => Severity::High,
            "medium" | "moderate" => Severity::Medium,
            _ => Severity::Low,
        };
        let id = advisory["ghsa_id"].as_str().unwrap_or("advisory");
        found.push(finding(
            severity,
            "advisory",
            format!(
                "{id}: {} (this is {version}; affected {})",
                advisory["summary"].as_str().unwrap_or("security advisory"),
                affected["vulnerable_version_range"].as_str().unwrap_or("")
            ),
            &match affected["patched_versions"]
                .as_str()
                .filter(|text| !text.is_empty())
            {
                Some(patched) => format!("update to {patched} (starlings update)"),
                None => "see the advisory; no fixed release yet".into(),
            },
        ));
    }
    Ok(found)
}

/// Run `starlings security ARGS`; returns the exit status.
pub async fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("audit") => {}
        Some("-h" | "--help" | "help") | None => {
            println!("{USAGE}");
            return 0;
        }
        Some(other) => {
            eprintln!(
                "starlings security: {}\n\n{USAGE}",
                t!("unknown command '{command}'", command = other)
            );
            return 2;
        }
    }
    let mut fail_on = None;
    let mut json = false;
    let mut advisories = true;
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--json" => {
                json = true;
                starlings_i18n::use_english();
            }
            "--no-advisories" => advisories = false,
            "--fail-on" => match rest.next().and_then(|level| Severity::parse(level)) {
                Some(level) => fail_on = Some(level),
                None => {
                    eprintln!(
                        "starlings security audit: {}",
                        t!("--fail-on needs high, medium or low")
                    );
                    return 2;
                }
            },
            other => {
                eprintln!(
                    "starlings security audit: {}\n\n{USAGE}",
                    t!("unknown option '{option}'", option = other)
                );
                return 2;
            }
        }
    }
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings security audit: {error}");
            return 1;
        }
    };
    let mut found = audit(&config, &kernel::config::config_file_path());
    let url = config
        .security
        .advisories_url
        .clone()
        .unwrap_or_else(|| DEFAULT_ADVISORIES_URL.to_string());
    if advisories && !url.trim().is_empty() {
        match advisory_findings(&url, env!("CARGO_PKG_VERSION")).await {
            Ok(more) => found.extend(more),
            Err(error) => found.push(finding(
                Severity::Low,
                "advisory",
                format!("the advisory feed could not be checked: {error}"),
                "check the network, or set [security] advisories_url (\"\" turns the check off)",
            )),
        }
        found.sort_by_key(|item| std::cmp::Reverse(item.severity));
    }
    if json {
        let items: Vec<_> = found
            .iter()
            .map(|item| {
                serde_json::json!({
                    "severity": item.severity.name(),
                    "area": item.area,
                    "message": item.message,
                    "fix": item.fix,
                })
            })
            .collect();
        println!("{}", serde_json::json!({ "findings": items }));
    } else if found.is_empty() {
        println!("{}", t!("No findings."));
    } else {
        for item in &found {
            println!(
                "{:<6} {:<9} {}\n                 {}",
                item.severity.name().to_uppercase(),
                item.area,
                item.message,
                t!("fix: {fix}", fix = item.fix)
            );
        }
    }
    let failed = fail_on.is_some_and(|level| found.iter().any(|item| item.severity >= level));
    i32::from(failed)
}

/// What `[approvals]` would do with `tool(arguments)` when it needs approval.
pub fn approval_outcome(
    settings: &kernel::approvals::ApprovalSettings,
    tool: &str,
    arguments: &serde_json::Value,
) -> String {
    let workspace = std::env::current_dir()
        .ok()
        .map(|dir| harness_server::approval_workspace_key(&dir));
    let digest = kernel::conversation::arguments_digest(&arguments.to_string());
    let facts = kernel::approvals::CallFacts {
        tool,
        arguments,
        digest: &digest,
        workspace: workspace.as_deref(),
    };
    if let Some(rule) = settings.allowed(&facts) {
        return t!(
            "approved without asking by the always rule {rule}",
            rule = rule.describe()
        );
    }
    match settings.mode() {
        ApprovalMode::Manual => t!("put to you (mode manual)").into(),
        ApprovalMode::Smart => {
            t!("screened by the approval model; uncertain calls are put to you").into()
        }
        ApprovalMode::Off => t!("approved without asking (mode off)").into(),
    }
}

/// Run `starlings approvals test TOOL [JSON]`; returns the exit status.
pub fn run_approvals(args: &[String]) -> i32 {
    let (Some("test"), Some(tool)) = (args.first().map(String::as_str), args.get(1)) else {
        println!("starlings approvals test TOOL ['{{\"command\":\"git\",\"args\":[\"status\"]}}']\n\nShows what [approvals] does with that call when it needs approval (docs/APPROVALS.md).\n\nstarlings approvals suggest [--min N] [--days D] [--apply]\n\nAlways-allow rules for calls you approved again and again.");
        return i32::from(!matches!(
            args.first().map(String::as_str),
            Some("-h" | "--help" | "help") | None
        ));
    };
    let arguments = match args.get(2).map(|text| serde_json::from_str(text)) {
        None => serde_json::json!({}),
        Some(Ok(value)) => value,
        Some(Err(error)) => {
            eprintln!(
                "starlings approvals test: {}",
                t!("the arguments are not JSON: {error}", error = error)
            );
            return 2;
        }
    };
    match Config::try_load() {
        Ok(config) => {
            println!(
                "{}",
                approval_outcome(&config.effective_approvals(), tool, &arguments)
            );
            0
        }
        Err(error) => {
            eprintln!("starlings approvals test: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn advisories_that_cover_this_version_are_findings() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"ghsa_id": "GHSA-aaaa", "summary": "sandbox escape", "severity": "critical",
                 "vulnerabilities": [{"vulnerable_version_range": ">= 0.3.0, < 0.4.2", "patched_versions": "0.4.2"}]},
                {"ghsa_id": "GHSA-bbbb", "summary": "old bug", "severity": "high",
                 "vulnerabilities": [{"vulnerable_version_range": "< 0.2.0", "patched_versions": "0.2.0"}]},
                {"ghsa_id": "GHSA-cccc", "summary": "withdrawn", "severity": "high", "withdrawn_at": "2026-01-01T00:00:00Z",
                 "vulnerabilities": [{"vulnerable_version_range": ">= 0.1.0", "patched_versions": ""}]}
            ])))
            .mount(&server)
            .await;
        let found = advisory_findings(&server.uri(), "0.4.1").await.unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].severity, Severity::High);
        assert!(found[0].message.contains("GHSA-aaaa") && found[0].fix.contains("0.4.2"));
        assert!(advisory_findings(&server.uri(), "0.4.2")
            .await
            .unwrap()
            .is_empty());
        let missing = MockServer::start().await;
        assert!(advisory_findings(&missing.uri(), "0.4.1").await.is_err());
    }

    #[test]
    fn approval_test_names_the_rule_or_the_mode() {
        let mut settings = kernel::approvals::ApprovalSettings::default();
        settings.always_allow.push(kernel::approvals::AllowRule {
            tool: "run_command".into(),
            argv: vec!["git".into(), "status".into()],
            ..Default::default()
        });
        let status = serde_json::json!({"command": "git", "args": ["status"]});
        assert!(approval_outcome(&settings, "run_command", &status).contains("git status"));
        let push = serde_json::json!({"command": "git", "args": ["push"]});
        assert!(approval_outcome(&settings, "run_command", &push).contains("manual"));
    }

    #[test]
    fn a_default_configuration_has_no_high_findings() {
        let config = Config::default();
        let found = audit(&config, Path::new("/nonexistent/config.toml"));
        assert!(
            found.iter().all(|item| item.severity < Severity::High),
            "{found:?}"
        );
    }

    #[test]
    fn weakening_settings_are_found_with_a_fix_and_sorted_by_severity() {
        let mut config = Config::default();
        config.approvals.mode = Some(ApprovalMode::Off);
        config
            .approvals
            .always_allow
            .push(kernel::approvals::AllowRule {
                tool: "run_command".into(),
                ..Default::default()
            });
        config.sandbox.isolation = DefaultIsolation::Device;
        config.sandbox.backends.device = Some(kernel::run_backend::gateway::GatewaySettings {
            url: "http://10.0.0.5:7878".into(),
            token_env: "T".into(),
            allow_http: true,
        });
        let found = audit(&config, Path::new("/nonexistent/config.toml"));
        assert_eq!(found[0].severity, Severity::High);
        assert!(found[0].message.contains("plain HTTP"), "{found:?}");
        assert!(found
            .iter()
            .any(|item| item.message.contains("mode = \"off\"")));
        assert!(found
            .iter()
            .any(|item| item.message.contains("every run_command call")));
        assert!(found.iter().all(|item| !item.fix.is_empty()));
    }
}
