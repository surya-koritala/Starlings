//! `starlings logs`, `dump`, `status`, `prompt-size` and `debug`: what is
//! set up and what happened, as text for a person or a bug report.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use kernel::config::{config_file_path, Config};
use serde_json::{json, Value};

/// The log file `[logging] file` writes: `<data_dir>/logs/starlings.log`.
pub fn log_file(data_dir: &Path) -> PathBuf {
    data_dir.join("logs").join("starlings.log")
}

const LEVELS: [&str; 5] = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];

/// The level of a log line (text or JSON format).
fn level_of(line: &str) -> Option<usize> {
    if line.starts_with('{') {
        let value: Value = serde_json::from_str(line).ok()?;
        let level = value["level"].as_str()?.to_ascii_uppercase();
        return LEVELS.iter().position(|known| *known == level);
    }
    line.split_whitespace()
        .take(3)
        .find_map(|word| LEVELS.iter().position(|known| *known == word))
}

fn time_of(line: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let stamp = if line.starts_with('{') {
        serde_json::from_str::<Value>(line).ok()?["timestamp"]
            .as_str()?
            .to_string()
    } else {
        line.split_whitespace().next()?.to_string()
    };
    chrono::DateTime::parse_from_rfc3339(&stamp)
        .ok()
        .map(|time| time.with_timezone(&chrono::Utc))
}

/// `90s`, `30m`, `2h` or `7d` as a duration.
pub fn parse_age(text: &str) -> Result<chrono::Duration, String> {
    let text = text.trim();
    let (number, unit) = text.split_at(text.len().saturating_sub(1));
    let number: i64 = number
        .parse()
        .map_err(|_| format!("'{text}' is not an age such as 30m, 2h or 7d"))?;
    match unit {
        "s" => Ok(chrono::Duration::seconds(number)),
        "m" => Ok(chrono::Duration::minutes(number)),
        "h" => Ok(chrono::Duration::hours(number)),
        "d" => Ok(chrono::Duration::days(number)),
        _ => Err(format!("'{text}' is not an age such as 30m, 2h or 7d")),
    }
}

/// Which log lines to show.
#[derive(Debug, Default, Clone)]
pub struct LogFilter {
    /// Index into the levels: lines at or above it pass.
    pub level: Option<usize>,
    pub since: Option<chrono::DateTime<chrono::Utc>>,
    /// Texts a line must contain (`--session`, `--component`).
    pub containing: Vec<String>,
}

impl LogFilter {
    pub fn passes(&self, line: &str) -> bool {
        if let Some(least) = self.level {
            // A continuation line (no level of its own) stays with its entry.
            if level_of(line).is_some_and(|level| level < least) {
                return false;
            }
        }
        if let Some(since) = self.since {
            if time_of(line).is_some_and(|time| time < since) {
                return false;
            }
        }
        self.containing
            .iter()
            .all(|text| line.contains(text.as_str()))
    }
}

/// The last `count` lines of `text` that pass `filter`.
pub fn tail<'a>(text: &'a str, filter: &LogFilter, count: usize) -> Vec<&'a str> {
    let mut lines: Vec<&str> = text.lines().filter(|line| filter.passes(line)).collect();
    let skip = lines.len().saturating_sub(count);
    lines.drain(..skip);
    lines
}

fn value_of<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|argument| argument == name)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
}

fn fail(error: impl std::fmt::Display) -> i32 {
    eprintln!("starlings: {error}");
    1
}

const LOGS_USAGE: &str = "\
Usage: starlings logs [-n N] [-f] [--level LEVEL] [--since AGE] [--session ID] [--component TEXT]

  -n N               Show the last N lines (default 50)
  -f                 Keep showing new lines
  --level LEVEL      trace, debug, info, warn or error: that level and above
  --since AGE        Only lines newer than 30m, 2h, 7d ...
  --session ID       Only lines naming this conversation
  --component TEXT   Only lines containing TEXT (a module or span name)
  --path             Print where the log file is

The file is written when [logging] file is on (the default); [logging] level,
max_bytes and max_files set how much is kept.";

/// Run `starlings logs ...`.
pub fn logs(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("{LOGS_USAGE}");
        return 0;
    }
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let path = log_file(&config.data_dir);
    if flag("--path") {
        println!("{}", path.display());
        return 0;
    }
    let mut filter = LogFilter::default();
    if let Some(level) = value_of(args, "--level") {
        match LEVELS
            .iter()
            .position(|known| known.eq_ignore_ascii_case(level))
        {
            Some(level) => filter.level = Some(level),
            None => {
                return fail(format!(
                    "--level '{level}' is not trace, debug, info, warn or error"
                ))
            }
        }
    }
    if let Some(age) = value_of(args, "--since") {
        match parse_age(age) {
            Ok(age) => filter.since = Some(chrono::Utc::now() - age),
            Err(error) => return fail(error),
        }
    }
    for name in ["--session", "--component"] {
        filter
            .containing
            .extend(value_of(args, name).map(str::to_string));
    }
    let count = match value_of(args, "-n").map(str::parse::<usize>) {
        Some(Ok(count)) => count,
        Some(Err(_)) => return fail("-n needs a number"),
        None => 50,
    };
    let Ok(mut file) = std::fs::File::open(&path) else {
        println!(
            "No log file yet at {} ([logging] file = {}).",
            path.display(),
            config.logging.file
        );
        return 0;
    };
    // The newest rotated file fills in when the current one is short.
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    let mut shown: Vec<String> = tail(&text, &filter, count)
        .into_iter()
        .map(str::to_string)
        .collect();
    if shown.len() < count {
        let mut older = path.clone().into_os_string();
        older.push(".1");
        if let Ok(previous) = std::fs::read_to_string(PathBuf::from(older)) {
            let mut lines: Vec<String> = tail(&previous, &filter, count - shown.len())
                .into_iter()
                .map(str::to_string)
                .collect();
            lines.append(&mut shown);
            shown = lines;
        }
    }
    for line in &shown {
        println!("{line}");
    }
    if !flag("-f") {
        return 0;
    }
    let mut position = file.stream_position().unwrap_or(0);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let length = std::fs::metadata(&path).map_or(0, |metadata| metadata.len());
        if length < position {
            // Rotated: start again on the new file.
            match std::fs::File::open(&path) {
                Ok(fresh) => file = fresh,
                Err(_) => continue,
            }
            position = 0;
        }
        if length > position && file.seek(SeekFrom::Start(position)).is_ok() {
            let mut added = String::new();
            if file.read_to_string(&mut added).is_ok() {
                position += added.len() as u64;
                for line in added.lines().filter(|line| filter.passes(line)) {
                    println!("{line}");
                }
            }
        }
    }
}

fn mask(key: &str) -> String {
    let count = key.chars().count();
    if count <= 12 {
        "*".repeat(count)
    } else {
        format!(
            "{}…{}",
            key.chars().take(4).collect::<String>(),
            key.chars().skip(count - 4).collect::<String>()
        )
    }
}

/// The setup as `key: value` pairs, without secrets unless `show_keys`
/// (then masked to their first and last four characters).
pub fn summary(config: &Config, show_keys: bool) -> Vec<(String, String)> {
    let mut hydrated = config.clone();
    let key_source = crate::credentials::key_source(config);
    crate::credentials::hydrate(&mut hydrated);
    let key = hydrated
        .get_api_key(&config.llm_provider)
        .filter(|key| !key.is_empty());
    let mut lines = vec![
        ("version".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        (
            "platform".into(),
            format!(
                "{} {}{}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                if crate::subcommands::is_wsl() {
                    " (WSL)"
                } else {
                    ""
                }
            ),
        ),
        ("profile".into(), kernel::config::active_profile()),
        (
            "configuration".into(),
            config_file_path().display().to_string(),
        ),
        (
            "data directory".into(),
            config.data_dir.display().to_string(),
        ),
        ("provider".into(), or_none(&config.llm_provider)),
        (
            "model".into(),
            or_none(&crate::commands::configured_model(config)),
        ),
        (
            "base url".into(),
            config
                .provider
                .base_url
                .clone()
                .unwrap_or_else(|| "(provider default)".into()),
        ),
        (
            "key".into(),
            match (key_source, key, show_keys) {
                (Some(source), Some(key), true) => format!("{} from {source}", mask(key)),
                (Some(source), _, _) => format!("set, from {source}"),
                (None, _, _) => "not set".into(),
            },
        ),
        (
            "fallback".into(),
            if config.fallback.is_empty() {
                "none".into()
            } else {
                config
                    .fallback
                    .iter()
                    .map(|entry| entry.provider.clone())
                    .collect::<Vec<_>>()
                    .join(" -> ")
            },
        ),
        (
            "permission profile".into(),
            config.permission_profile.clone(),
        ),
        (
            "orchestrator".into(),
            if config.orchestrator.enabled {
                "on"
            } else {
                "off"
            }
            .into(),
        ),
        (
            "mcp servers".into(),
            if config.mcp.servers.is_empty() {
                "none".into()
            } else {
                config
                    .mcp
                    .servers
                    .iter()
                    .map(|server| server.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        ("hooks".into(), config.hooks.len().to_string()),
        (
            "toolsets".into(),
            if config.run.toolsets.is_empty() {
                "all tools".into()
            } else {
                config.run.toolsets.join(", ")
            },
        ),
        (
            "skills".into(),
            if config.skills.enabled { "on" } else { "off" }.into(),
        ),
        (
            "web search".into(),
            match (&config.web_search, &config.web_search_url) {
                (Some(_), _) | (_, Some(_)) => "configured".into(),
                _ => "not configured".into(),
            },
        ),
        (
            "log file".into(),
            if config.logging.file {
                log_file(&config.data_dir).display().to_string()
            } else {
                "off".into()
            },
        ),
    ];
    let changed = crate::config_cmd::list(config, true, false).len();
    lines.push(("settings changed".into(), changed.to_string()));
    lines
}

fn or_none(text: &str) -> String {
    if text.is_empty() {
        "(none)".into()
    } else {
        text.to_string()
    }
}

fn render(lines: &[(String, String)]) -> String {
    lines
        .iter()
        .map(|(name, value)| format!("{name:<20} {value}\n"))
        .collect()
}

/// Run `starlings dump [--show-keys] [--json]`.
pub fn dump(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("Usage: starlings dump [--show-keys] [--json]\n\nThe setup as text, without secrets: version, platform, provider, model, where the key\ncomes from, MCP servers and paths. --show-keys adds the key's first and last four characters.");
        return 0;
    }
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let lines = summary(&config, flag("--show-keys"));
    if flag("--json") {
        let map: serde_json::Map<String, Value> = lines
            .into_iter()
            .map(|(name, value)| (name.replace(' ', "_"), Value::String(value)))
            .collect();
        println!("{}", serde_json::to_string_pretty(&map).unwrap_or_default());
    } else {
        print!("{}", render(&lines));
    }
    0
}

fn directory_bytes(path: &Path, depth: usize) -> u64 {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(metadata) if metadata.is_dir() && depth < 8 => {
                directory_bytes(&entry.path(), depth + 1)
            }
            Ok(metadata) => metadata.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Run `starlings status [--deep] [--full|--all] [--json]`.
pub async fn status(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("Usage: starlings status [--full] [--deep] [--json]\n\n  --full (--all)  Add every setup line of `starlings dump`\n  --deep          Also run the checks of `starlings doctor`");
        return 0;
    }
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    crate::sessions_cmd::set_timezone(config.timezone.as_deref());
    let all = summary(&config, false);
    let full = flag("--full") || flag("--all");
    let mut lines: Vec<(String, String)> = all
        .into_iter()
        .filter(|(name, _)| {
            full || matches!(
                name.as_str(),
                "version" | "profile" | "provider" | "model" | "key" | "data directory"
            )
        })
        .collect();
    // Conversations need the store; a first start has none yet.
    if config.data_dir.is_dir() {
        match crate::sessions_cmd::Store::open_with(config.clone()) {
            Ok(store) => {
                let entries = crate::sessions_cmd::entries(&store.kernel, &store.hub).await;
                lines.push(("conversations".into(), entries.len().to_string()));
                if let Some(latest) = entries.first() {
                    lines.push((
                        "latest".into(),
                        format!(
                            "{} · {}",
                            crate::commands::when(&latest.updated),
                            latest.title.chars().take(60).collect::<String>()
                        ),
                    ));
                }
                let (tokens, _) = store.kernel.context_manager.get_total_usage();
                lines.push(("tokens used".into(), tokens.to_string()));
            }
            Err(error) => lines.push(("conversations".into(), format!("unavailable: {error}"))),
        }
        lines.push((
            "data size".into(),
            format!(
                "{:.1} MiB",
                directory_bytes(&config.data_dir, 0) as f64 / 1_048_576.0
            ),
        ));
    } else {
        lines.push(("conversations".into(), "none yet".into()));
    }
    lines.push((
        "installed by".into(),
        match std::env::current_exe()
            .map_err(|error| error.to_string())
            .and_then(|exe| crate::installation::Installation::of(&exe))
        {
            Ok(installation) => format!("the installer, in {}", installation.prefix.display()),
            Err(_) => "another way (cargo, a package or a container)".into(),
        },
    ));
    let checks = if flag("--deep") {
        if flag("--json") {
            starlings_i18n::use_english();
        }
        crate::doctor::run(&config_file_path(), false).await
    } else {
        Vec::new()
    };
    if flag("--json") {
        let mut map: serde_json::Map<String, Value> = lines
            .into_iter()
            .map(|(name, value)| (name.replace(' ', "_"), Value::String(value)))
            .collect();
        if flag("--deep") {
            map.insert(
                "checks".into(),
                serde_json::to_value(&checks).unwrap_or_default(),
            );
        }
        println!("{}", serde_json::to_string_pretty(&map).unwrap_or_default());
    } else {
        print!("{}", starlings_tui::chat::sanitize_lines(&render(&lines)));
        if flag("--deep") {
            print!("\n{}", crate::doctor::render(&checks));
        }
    }
    i32::from(
        checks
            .iter()
            .any(|check| check.status == crate::doctor::Status::Fail),
    )
}

/// Bytes of what every request carries: the system prompt, the project
/// instruction files and the tool definitions.
pub fn prompt_breakdown(config: &Config, directory: Option<&Path>) -> Value {
    let system = config
        .agent
        .system_prompt
        .as_deref()
        .filter(|prompt| !prompt.trim().is_empty())
        .unwrap_or(kernel::execution::DEFAULT_SYSTEM_PROMPT);
    let instructions = directory
        .filter(|_| config.project_instructions.enabled)
        .and_then(|directory| {
            harness::instructions::load(directory, config.project_instructions.max_bytes)
        });
    let registry = kernel::tools::ToolRegistry::with_default_toolset();
    let core = registry.core_tool_names();
    let mut tools: Vec<(String, usize, bool)> = registry
        .definitions()
        .into_iter()
        .map(|tool| {
            let bytes =
                tool.name.len() + tool.description.len() + tool.parameters.to_string().len();
            let offered = core.contains(&tool.name);
            (tool.name, bytes, offered)
        })
        .collect();
    tools.sort_by_key(|tool| std::cmp::Reverse(tool.1));
    let offered: usize = tools.iter().filter(|tool| tool.2).map(|tool| tool.1).sum();
    let instruction_bytes = instructions.as_ref().map_or(0, |found| found.text.len());
    let total = system.len() + instruction_bytes + offered;
    let per_token = config.provider.context_bytes_per_token.max(1) as usize;
    json!({
        "system_prompt_bytes": system.len(),
        "project_instructions_bytes": instruction_bytes,
        "project_instruction_files": instructions.map(|found| found.files.iter().map(|file| json!({"path": file.path, "bytes": file.included_bytes})).collect::<Vec<_>>()).unwrap_or_default(),
        "tools_offered": tools.iter().filter(|tool| tool.2).count(),
        "tools_offered_bytes": offered,
        "tools_registered": tools.len(),
        "tools_registered_bytes": tools.iter().map(|tool| tool.1).sum::<usize>(),
        "total_bytes": total,
        "estimated_tokens": total / per_token,
        "tools": tools.iter().map(|(name, bytes, offered)| json!({"name": name, "bytes": bytes, "offered_by_default": offered})).collect::<Vec<_>>(),
    })
}

/// Run `starlings prompt-size [--json]`.
pub fn prompt_size(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("Usage: starlings prompt-size [--json]\n\nBytes of what every request to the model carries from this directory: the system\nprompt, the project instruction files and the definitions of the tools offered by\ndefault. Memory, skills and MCP tools are added per conversation and are not counted.");
        return 0;
    }
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let breakdown = prompt_breakdown(&config, std::env::current_dir().ok().as_deref());
    if flag("--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&breakdown).unwrap_or_default()
        );
        return 0;
    }
    println!(
        "system prompt          {:>8} bytes",
        breakdown["system_prompt_bytes"]
    );
    println!(
        "project instructions   {:>8} bytes",
        breakdown["project_instructions_bytes"]
    );
    for file in breakdown["project_instruction_files"]
        .as_array()
        .into_iter()
        .flatten()
    {
        println!(
            "  {:<20} {:>8}",
            file["path"].as_str().unwrap_or(""),
            file["bytes"]
        );
    }
    println!(
        "tools offered ({:>3})    {:>8} bytes",
        breakdown["tools_offered"], breakdown["tools_offered_bytes"]
    );
    for tool in breakdown["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|tool| tool["offered_by_default"] == true)
        .take(10)
    {
        println!(
            "  {:<20} {:>8}",
            tool["name"].as_str().unwrap_or(""),
            tool["bytes"]
        );
    }
    println!(
        "total                  {:>8} bytes (about {} tokens)",
        breakdown["total_bytes"], breakdown["estimated_tokens"]
    );
    println!(
        "every registered tool ({}) would be {} bytes; the rest are found with tool_search",
        breakdown["tools_registered"], breakdown["tools_registered_bytes"]
    );
    0
}

/// Text that looks like a credential, replaced by `[redacted]`.
pub fn redact_secrets(text: &str) -> String {
    fn secret(word: &str) -> Option<&str> {
        let body = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
        let prefixed = [
            "sk-", "sk_", "ghp_", "gho_", "xoxb-", "xoxp-", "AKIA", "AIza", "hf_", "gsk_",
        ]
        .iter()
        .any(|prefix| body.starts_with(prefix));
        (prefixed && body.len() >= 16).then_some(body)
    }
    let mut out = String::with_capacity(text.len());
    let mut bearer = false;
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        let rest = &piece[word.len()..];
        if bearer && !word.is_empty() {
            out.push_str("[redacted]");
            out.push_str(rest);
            bearer = false;
            continue;
        }
        bearer = word.eq_ignore_ascii_case("bearer");
        match secret(word) {
            Some(body) => out.push_str(&piece.replace(body, "[redacted]")),
            None => out.push_str(piece),
        }
    }
    out
}

/// The redacted report of `starlings debug share`: setup, checks and the
/// newest log lines.
pub async fn debug_report(config: &Config) -> String {
    let checks = crate::doctor::run(&config_file_path(), false).await;
    let log = std::fs::read_to_string(log_file(&config.data_dir)).unwrap_or_default();
    let home = dirs::home_dir().map(|home| home.to_string_lossy().into_owned());
    let mut report = format!(
        "Starlings debug report, {}\n\n== Setup ==\n{}\n== Checks ==\n{}\n== Log (last 200 lines) ==\n{}\n",
        chrono::Utc::now().to_rfc3339(),
        render(&summary(config, false)),
        crate::doctor::render(&checks),
        tail(&log, &LogFilter::default(), 200).join("\n")
    );
    let mut hydrated = config.clone();
    crate::credentials::hydrate(&mut hydrated);
    for key in hydrated.api_keys.values().filter(|key| key.len() >= 4) {
        report = report.replace(key.as_str(), "[redacted]");
    }
    if let Some(home) = home.filter(|home| home.len() > 1) {
        report = report.replace(&home, "~");
    }
    redact_secrets(&report)
}

fn shared_file(config: &Config) -> PathBuf {
    config.data_dir.join("debug").join("shared.json")
}

/// Upload `report` to `url`; the answer is the report's address (a JSON
/// `url` field, or the body itself).
pub async fn upload(url: &str, report: &str) -> Result<String, String> {
    let response = adapters::http::client()
        .post(url)
        .header("content-type", "text/plain; charset=utf-8")
        .timeout(std::time::Duration::from_secs(30))
        .body(report.to_string())
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let body = response.text().await.map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(format!("{url} answered {status}"));
    }
    let address = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| value["url"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    if address.starts_with("http://") || address.starts_with("https://") {
        Ok(address)
    } else {
        Err(format!("{url} did not answer with the report's address"))
    }
}

/// Run `starlings debug share|delete`.
pub async fn debug(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let directory = config.data_dir.join("debug");
    let listed: Vec<Value> = std::fs::read_to_string(shared_file(&config))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("share") => {
            let report = debug_report(&config).await;
            if flag("--print") {
                print!("{report}");
                return 0;
            }
            if let Err(error) = std::fs::create_dir_all(&directory) {
                return fail(error);
            }
            let path = directory.join(format!(
                "report-{}.txt",
                chrono::Utc::now().format("%Y%m%d-%H%M%S")
            ));
            if let Err(error) = kernel::config::write_owner_only_atomic(&path, report.as_bytes()) {
                return fail(error);
            }
            println!(
                "Report (keys and home directory removed): {}",
                path.display()
            );
            let url = value_of(args, "--url")
                .map(str::to_string)
                .or(config.debug.share_url.clone());
            let Some(url) = url.filter(|_| !flag("--local")) else {
                println!(
                    "It was not uploaded: set [debug] share_url (or pass --url) to upload reports."
                );
                return 0;
            };
            match upload(&url, &report).await {
                Ok(address) => {
                    let mut listed = listed;
                    listed.push(json!({"url": address, "file": path, "shared_at": chrono::Utc::now().to_rfc3339()}));
                    let _ = std::fs::write(
                        shared_file(&config),
                        serde_json::to_string_pretty(&listed).unwrap_or_default(),
                    );
                    println!("Shared: {address}\nRemove it with: starlings debug delete {address}");
                    0
                }
                Err(error) => fail(format!("the report was not uploaded: {error}")),
            }
        }
        Some("delete") => {
            let target = args
                .get(1)
                .map(String::as_str)
                .filter(|target| !target.starts_with('-'));
            let (gone, kept): (Vec<Value>, Vec<Value>) = listed
                .into_iter()
                .partition(|entry| target.is_none_or(|target| entry["url"] == target));
            for entry in &gone {
                if let Some(url) = entry["url"].as_str() {
                    match adapters::http::client()
                        .delete(url)
                        .timeout(std::time::Duration::from_secs(30))
                        .send()
                        .await
                    {
                        Ok(response) if response.status().is_success() => println!("Deleted {url}"),
                        Ok(response) => println!(
                            "{url}: the server answered {} (it may not support deleting)",
                            response.status()
                        ),
                        Err(error) => println!("{url}: {error}"),
                    }
                }
                if let Some(file) = entry["file"].as_str() {
                    let _ = std::fs::remove_file(file);
                }
            }
            if target.is_none() {
                // Local reports that were never uploaded go too.
                for entry in std::fs::read_dir(&directory)
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    if entry.file_name().to_string_lossy().starts_with("report-") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
            let _ = std::fs::write(
                shared_file(&config),
                serde_json::to_string_pretty(&kept).unwrap_or_default(),
            );
            println!("Removed {} shared report(s).", gone.len());
            0
        }
        _ => {
            println!("Usage:\n  starlings debug share [--local] [--url URL] [--print]\n                                 Write a report with keys and the home directory removed;\n                                 upload it when [debug] share_url or --url names a server\n  starlings debug delete [URL]   Delete an uploaded report (all reports without URL)");
            i32::from(!(flag("--help") || flag("-h"))) * 2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "2026-12-09T10:00:00.000000Z  INFO kernel started\n\
2026-12-09T10:00:01.000000Z DEBUG gate: call admitted agent=abc\n\
2026-12-09T10:05:00.000000Z  WARN provider slow agent=abc\n\
    continued detail\n\
2026-12-09T11:00:00.000000Z ERROR turn failed agent=def\n";

    #[test]
    fn log_lines_filter_by_level_age_and_text() {
        let all = LogFilter::default();
        assert_eq!(tail(LOG, &all, 2).len(), 2);
        let warn = LogFilter {
            level: Some(3),
            ..LogFilter::default()
        };
        let lines = tail(LOG, &warn, 50);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[1].contains("continued detail"));
        let recent = LogFilter {
            since: Some("2026-12-09T10:30:00Z".parse().unwrap()),
            ..LogFilter::default()
        };
        assert_eq!(
            tail(LOG, &recent, 50)
                .iter()
                .filter(|line| line.contains("Z "))
                .count(),
            1
        );
        let session = LogFilter {
            containing: vec!["agent=abc".into()],
            ..LogFilter::default()
        };
        assert_eq!(tail(LOG, &session, 50).len(), 2);
        assert_eq!(parse_age("2h").unwrap(), chrono::Duration::hours(2));
        assert!(parse_age("soon").is_err());
    }

    #[test]
    fn credentials_are_removed_from_reports() {
        let text = "key sk-ant-REDACTEDabcdefghijklmnop used; Authorization: Bearer abc.def.ghi ok; path /tmp/sk-short";
        let redacted = redact_secrets(text);
        assert!(!redacted.contains("abcdefghijklmnop"), "{redacted}");
        assert!(!redacted.contains("abc.def.ghi"), "{redacted}");
        assert!(redacted.contains("used;") && redacted.contains("ok;"));
        assert!(redacted.contains("/tmp/sk-short"));
    }

    #[test]
    fn the_prompt_breakdown_counts_the_default_tools() {
        let breakdown = prompt_breakdown(&Config::default(), None);
        assert!(breakdown["tools_offered"].as_u64().unwrap() > 0);
        assert!(
            breakdown["tools_registered"].as_u64().unwrap()
                >= breakdown["tools_offered"].as_u64().unwrap()
        );
        assert_eq!(
            breakdown["system_prompt_bytes"].as_u64().unwrap() as usize,
            kernel::execution::DEFAULT_SYSTEM_PROMPT.len()
        );
        assert_eq!(breakdown["project_instructions_bytes"], 0);
    }

    #[test]
    fn a_dump_says_where_the_key_comes_from_without_the_key() {
        let mut config = Config {
            llm_provider: "anthropic".into(),
            default_model: "m".into(),
            ..Config::default()
        };
        config.set_api_key("anthropic", "sk-ant-secret-value-123456".into());
        let text = render(&summary(&config, false));
        assert!(text.contains("set, from the configuration file"), "{text}");
        assert!(!text.contains("secret-value"));
        let shown = render(&summary(&config, true));
        assert!(shown.contains("sk-a…3456"), "{shown}");
    }

    #[tokio::test]
    async fn a_report_is_uploaded_and_its_address_returned() {
        use wiremock::matchers::{body_string_contains, method};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_string_contains("Starlings debug report"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"url": "https://paste.example/abc"})),
            )
            .mount(&server)
            .await;
        assert_eq!(
            upload(&server.uri(), "Starlings debug report, now")
                .await
                .unwrap(),
            "https://paste.example/abc"
        );
        assert!(upload(&server.uri(), "something else").await.is_err());
    }
}
