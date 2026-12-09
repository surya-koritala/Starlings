//! `starlings usage` and `starlings insights`: tokens, cost and activity
//! over days, from the usage the kernel records for every turn; the rate
//! limits the provider reported in its replies (kept by sessions in
//! `<data_dir>/rate_limits.json`); and, for providers with an account
//! endpoint, the account's credit or balance.

use std::collections::BTreeMap;
use std::time::Duration;

use adapters::rate_limits::{RateLimitSnapshot, Window};

use kernel::config::Config;
use kernel::context::{ModelUsageTotal, UsageRow};
use serde_json::{json, Value};
use starlings_i18n::t;

use crate::sessions_cmd::{in_zone, Entry, Store};

pub const USAGE: &str = "\
Usage:
  starlings usage [--days N] [--provider ID] [--model ID] [--account] [--json]
                                     Tokens and cost per model (default: 30 days) and
                                     the rate limits the provider last reported;
                                     --account also asks the provider for the account's
                                     credit or balance (openrouter, deepseek)
  starlings insights [--days N] [--source TAG] [--json]
                                     Activity over days: conversations, models, tools,
                                     busiest days and hours (default: 30 days)";

/// Usage of one model in the window.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelLine {
    pub total: ModelUsageTotal,
    pub tool_calls: u64,
    /// Cost and whether it is an estimate from list prices.
    pub cost: Option<(f64, bool)>,
}

/// Sum `rows` per provider and model, largest first.
pub fn by_model(rows: &[UsageRow]) -> Vec<ModelLine> {
    let mut models: BTreeMap<(String, String), ModelLine> = BTreeMap::new();
    for row in rows {
        let line = models
            .entry((row.provider.clone(), row.model.clone()))
            .or_insert_with(|| ModelLine {
                total: ModelUsageTotal {
                    provider: row.provider.clone(),
                    model: row.model.clone(),
                    ..ModelUsageTotal::default()
                },
                tool_calls: 0,
                cost: None,
            });
        line.total.turns += 1;
        line.total.tokens += row.tokens;
        line.total.input_tokens += row.input_tokens;
        line.total.output_tokens += row.output_tokens;
        line.total.cached_tokens += row.cached_tokens;
        line.total.cost_usd += row.cost_usd;
        line.tool_calls += row.tool_calls;
    }
    let mut lines: Vec<ModelLine> = models
        .into_values()
        .map(|mut line| {
            line.cost = crate::pricing::cost(std::slice::from_ref(&line.total));
            line
        })
        .collect();
    lines.sort_by_key(|line| std::cmp::Reverse(line.total.tokens));
    lines
}

fn total_cost(lines: &[ModelLine]) -> Option<(f64, bool)> {
    let costs: Vec<(f64, bool)> = lines.iter().filter_map(|line| line.cost).collect();
    (!costs.is_empty()).then(|| {
        (
            costs.iter().map(|(cost, _)| cost).sum(),
            costs.iter().any(|(_, estimated)| *estimated) || costs.len() < lines.len(),
        )
    })
}

fn name(line: &ModelLine) -> &str {
    if line.total.model.is_empty() {
        &line.total.provider
    } else {
        &line.total.model
    }
}

fn model_lines(lines: &[ModelLine]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            format!(
                "  {:<30} {}{}",
                name(line),
                t!(
                    "{turns} turn(s) {input} in ({cached} cached) {output} out {tools} tools",
                    turns = format!("{:>5}", line.total.turns),
                    input = format!("{:>11}", line.total.input_tokens),
                    cached = line.total.cached_tokens,
                    output = format!("{:>10}", line.total.output_tokens),
                    tools = format!("{:>6}", line.tool_calls)
                ),
                crate::commands::cost_text(line.cost)
            )
        })
        .collect()
}

fn model_json(line: &ModelLine) -> Value {
    json!({
        "provider": line.total.provider,
        "model": line.total.model,
        "turns": line.total.turns,
        "total_tokens": line.total.tokens,
        "input_tokens": line.total.input_tokens,
        "output_tokens": line.total.output_tokens,
        "cached_tokens": line.total.cached_tokens,
        "tool_calls": line.tool_calls,
        "cost_usd": line.cost.map(|(cost, _)| cost),
        "cost_is_estimate": line.cost.map(|(_, estimated)| estimated),
    })
}

/// The activity report of `starlings insights`.
#[derive(Debug, Clone, PartialEq)]
pub struct Insights {
    pub days: u32,
    pub conversations: usize,
    pub turns: u64,
    pub tokens: u64,
    pub tool_calls: u64,
    pub cost: Option<(f64, bool)>,
    pub active_days: usize,
    pub models: Vec<ModelLine>,
    /// Day (`YYYY-MM-DD` in the configured time zone) -> tokens.
    pub by_day: BTreeMap<String, u64>,
    /// Hour of the day -> turns.
    pub by_hour: BTreeMap<u32, u64>,
    pub by_source: BTreeMap<String, usize>,
    /// Tool name -> calls, most used first.
    pub tools: Vec<(String, u64)>,
    pub average_latency_ms: u64,
}

/// Build the report from usage rows, the conversations active in the window
/// and the tool calls counted in them.
pub fn insights(
    days: u32,
    rows: &[UsageRow],
    sessions: &[&Entry],
    tool_counts: BTreeMap<String, u64>,
) -> Insights {
    let mut by_day = BTreeMap::new();
    let mut by_hour = BTreeMap::new();
    for row in rows {
        if let Ok(time) = chrono::DateTime::parse_from_rfc3339(&row.timestamp) {
            use chrono::Timelike;
            let local = in_zone(time);
            *by_day
                .entry(local.format("%Y-%m-%d").to_string())
                .or_insert(0) += row.tokens;
            *by_hour.entry(local.hour()).or_insert(0) += 1;
        }
    }
    let mut by_source = BTreeMap::new();
    for session in sessions {
        *by_source.entry(session.source.clone()).or_insert(0) += 1;
    }
    let mut tools: Vec<(String, u64)> = tool_counts.into_iter().collect();
    tools.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
    let models = by_model(rows);
    let requests: u64 = rows.iter().map(|row| row.llm_requests.max(1)).sum();
    Insights {
        days,
        conversations: sessions.len(),
        turns: rows.len() as u64,
        tokens: rows.iter().map(|row| row.tokens).sum(),
        tool_calls: rows.iter().map(|row| row.tool_calls).sum(),
        cost: total_cost(&models),
        active_days: by_day.len(),
        models,
        by_day,
        by_hour,
        by_source,
        tools,
        average_latency_ms: rows
            .iter()
            .map(|row| row.provider_latency_ms)
            .sum::<u64>()
            .checked_div(requests)
            .unwrap_or(0),
    }
}

fn bar(value: u64, most: u64) -> String {
    let width = if most == 0 {
        0
    } else {
        (value * 30).div_ceil(most)
    };
    "█".repeat(width as usize)
}

impl Insights {
    /// The report as text.
    pub fn render(&self) -> Vec<String> {
        let mut lines = vec![
            t!("Last {days} day(s)", days = self.days),
            format!(
                "  {}",
                t!(
                    "{conversations} conversation(s), {turns} turn(s) on {days} day(s)",
                    conversations = self.conversations,
                    turns = self.turns,
                    days = self.active_days
                )
            ),
            format!(
                "  {}{}",
                t!(
                    "{tokens} tokens, {calls} tool call(s)",
                    tokens = self.tokens,
                    calls = self.tool_calls
                ),
                crate::commands::cost_text(self.cost)
            ),
        ];
        if self.average_latency_ms > 0 {
            lines.push(format!(
                "  {}",
                t!(
                    "{seconds} s per model request on average",
                    seconds = format!("{:.1}", self.average_latency_ms as f64 / 1000.0)
                )
            ));
        }
        if self.turns == 0 {
            lines.push(format!("  {}", t!("No usage was recorded in this time.")));
            return lines;
        }
        lines.push(t!("Models").into());
        lines.extend(model_lines(&self.models));
        if !self.by_source.is_empty() {
            lines.push(format!(
                "{}  {}",
                t!("Sources"),
                self.by_source
                    .iter()
                    .map(|(source, count)| format!("{source} {count}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.tools.is_empty() {
            lines.push(t!("Tools").into());
            let most = self.tools[0].1;
            for (tool, calls) in self.tools.iter().take(12) {
                lines.push(format!("  {tool:<28} {calls:>6}  {}", bar(*calls, most)));
            }
        }
        lines.push(t!("Days").into());
        let most = self.by_day.values().copied().max().unwrap_or(0);
        for (day, tokens) in &self.by_day {
            lines.push(format!("  {day} {tokens:>11}  {}", bar(*tokens, most)));
        }
        if let Some((hour, turns)) = self.by_hour.iter().max_by_key(|(_, turns)| **turns) {
            lines.push(t!(
                "Busiest hour  {hour}:00 ({turns} turn(s))",
                hour = format!("{hour:02}"),
                turns = turns
            ));
        }
        lines
    }

    /// The report as JSON.
    pub fn json(&self) -> Value {
        json!({
            "days": self.days,
            "conversations": self.conversations,
            "turns": self.turns,
            "total_tokens": self.tokens,
            "tool_calls": self.tool_calls,
            "cost_usd": self.cost.map(|(cost, _)| cost),
            "cost_is_estimate": self.cost.map(|(_, estimated)| estimated),
            "active_days": self.active_days,
            "average_latency_ms": self.average_latency_ms,
            "models": self.models.iter().map(model_json).collect::<Vec<_>>(),
            "by_day": self.by_day,
            "by_hour": self.by_hour.iter().map(|(hour, turns)| (hour.to_string(), *turns)).collect::<BTreeMap<_, _>>(),
            "by_source": self.by_source,
            "tools": self.tools.iter().map(|(tool, calls)| json!({"tool": tool, "calls": calls})).collect::<Vec<_>>(),
        })
    }
}

/// Where sessions keep the rate limits they saw.
pub fn rate_limit_path(config: &Config) -> std::path::PathBuf {
    config.data_dir.join("rate_limits.json")
}

fn window_text(name: &str, window: &Window) -> Option<String> {
    let remaining = window.remaining?;
    let mut text = match window.limit {
        Some(limit) => t!(
            "{name} {remaining} of {limit} left",
            name = name,
            remaining = remaining,
            limit = limit
        ),
        None => t!(
            "{name} {remaining} left",
            name = name,
            remaining = remaining
        ),
    };
    if let Some(reset) = &window.reset {
        text.push_str(&format!(" ({})", t!("resets {reset}", reset = reset)));
    }
    Some(text)
}

/// One line per provider that reported limits.
pub fn rate_limit_lines(snapshots: &BTreeMap<String, RateLimitSnapshot>) -> Vec<String> {
    snapshots
        .iter()
        .map(|(provider, seen)| {
            let mut parts: Vec<String> = [
                window_text(t!("requests"), &seen.requests),
                window_text(t!("tokens"), &seen.tokens),
                window_text(t!("input tokens"), &seen.input_tokens),
                window_text(t!("output tokens"), &seen.output_tokens),
            ]
            .into_iter()
            .flatten()
            .collect();
            if seen.limited > 0 {
                parts.push(match seen.retry_after_secs {
                    Some(seconds) => t!(
                        "limited {count} time(s), last asked to wait {seconds} s",
                        count = seen.limited,
                        seconds = seconds
                    ),
                    None => t!("limited {count} time(s)", count = seen.limited),
                });
            }
            format!("  {provider}: {} [{}]", parts.join("; "), seen.at)
        })
        .collect()
}

/// The limits this process has seen, for `/usage` in a session.
pub fn session_rate_limit_lines() -> Vec<String> {
    let lines = rate_limit_lines(&adapters::rate_limits::snapshots());
    if lines.is_empty() {
        return lines;
    }
    std::iter::once(format!("  {}", t!("rate limits the provider reported:")))
        .chain(lines.into_iter().map(|line| format!("  {line}")))
        .collect()
}

async fn get_json(url: &str, key: &str) -> Result<serde_json::Value, String> {
    let response = adapters::http::client()
        .get(url)
        .bearer_auth(key)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| {
            t!(
                "cannot reach the provider: {error}",
                error = error.without_url()
            )
        })?;
    if !response.status().is_success() {
        return Err(t!(
            "the provider answered HTTP {status}",
            status = response.status()
        ));
    }
    response.json().await.map_err(|error| error.to_string())
}

/// The account's credit or balance, for providers with an account
/// endpoint. `Ok(None)` for the others.
pub async fn account(config: &Config) -> Result<Option<serde_json::Value>, String> {
    let provider = config.llm_provider.as_str();
    let default_base = match provider {
        "openrouter" => adapters::openai_compatible::OPENROUTER_BASE_URL,
        "deepseek" => "https://api.deepseek.com",
        _ => return Ok(None),
    };
    let key = crate::providers::configured_key(config)
        .ok_or_else(|| t!("no key for {provider}", provider = provider))?;
    let base = config.provider.base_url.as_deref().unwrap_or(default_base);
    let base = base.trim_end_matches('/');
    Ok(Some(match provider {
        "openrouter" => {
            let key_info = get_json(&format!("{base}/key"), &key).await?;
            let data = &key_info["data"];
            // Credits need a management scope on some keys; without it the
            // key's own usage is still shown.
            let credits = get_json(&format!("{base}/credits"), &key).await.ok();
            let credits = credits.as_ref().map(|credits| &credits["data"]);
            serde_json::json!({
                "provider": provider,
                "key_usage_usd": data["usage"],
                "key_limit_usd": data["limit"],
                "key_limit_remaining_usd": data["limit_remaining"],
                "free_tier": data["is_free_tier"],
                "total_credits_usd": credits.map(|credits| credits["total_credits"].clone()),
                "total_usage_usd": credits.map(|credits| credits["total_usage"].clone()),
            })
        }
        _ => {
            let balance = get_json(&format!("{base}/user/balance"), &key).await?;
            serde_json::json!({
                "provider": provider,
                "available": balance["is_available"],
                "balances": balance["balance_infos"],
            })
        }
    }))
}

fn account_lines(account: &serde_json::Value) -> Vec<String> {
    let money = |value: &serde_json::Value| value.as_f64().map(|value| format!("${value:.2}"));
    let mut lines = Vec::new();
    if let Some(usage) = money(&account["key_usage_usd"]) {
        lines.push(format!(
            "  {}",
            match (
                money(&account["key_limit_usd"]),
                money(&account["key_limit_remaining_usd"])
            ) {
                (Some(limit), Some(left)) => t!(
                    "this key has used {usage} of its {limit} limit ({left} left)",
                    usage = usage,
                    limit = limit,
                    left = left
                ),
                _ => t!(
                    "this key has used {usage} (no limit set on the key)",
                    usage = usage
                ),
            }
        ));
    }
    if let (Some(credits), Some(used)) = (
        account["total_credits_usd"].as_f64(),
        account["total_usage_usd"].as_f64(),
    ) {
        lines.push(format!(
            "  {}",
            t!(
                "account credit {credits}, used {used}, left {left}",
                credits = format!("${credits:.2}"),
                used = format!("${used:.2}"),
                left = format!("${:.2}", credits - used)
            )
        ));
    }
    for balance in account["balances"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  {}",
            t!(
                "balance {amount} {currency}",
                amount = balance["total_balance"].as_str().unwrap_or("?"),
                currency = balance["currency"].as_str().unwrap_or_default()
            )
        ));
    }
    if account["available"] == false {
        lines.push(format!(
            "  {}",
            t!("the account cannot make requests (no balance)")
        ));
    }
    lines
}

fn value_of<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|argument| argument == name)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
}

fn days(args: &[String]) -> Result<u32, String> {
    value_of(args, "--days")
        .map(|days| {
            days.parse::<u32>()
                .ok()
                .filter(|days| *days > 0)
                .ok_or(t!("--days needs a number above 0").to_string())
        })
        .transpose()
        .map(|days| days.unwrap_or(30))
}

fn since(days: u32) -> String {
    (chrono::Utc::now() - chrono::Duration::days(i64::from(days))).to_rfc3339()
}

fn print(lines: Vec<String>) -> i32 {
    for line in lines {
        println!("{}", starlings_tui::chat::sanitize_lines(&line));
    }
    0
}

fn fail(error: impl std::fmt::Display) -> i32 {
    eprintln!("starlings: {error}");
    1
}

/// Run `starlings usage ...`; returns the exit code.
pub async fn run(args: &[String]) -> i32 {
    run_usage(args).await
}

/// Run `starlings usage ...`; returns the exit code.
pub async fn run_usage(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("{USAGE}");
        return 0;
    }
    if flag("--json") {
        starlings_i18n::use_english();
    }
    let provider = value_of(args, "--provider");
    let (days, store) = match days(args).and_then(|days| Ok((days, Store::open()?))) {
        Ok(found) => found,
        Err(error) => return fail(error),
    };
    crate::sessions_cmd::set_timezone(store.config.timezone.as_deref());
    let rows: Vec<UsageRow> = store
        .kernel
        .context_manager
        .usage_since(&since(days))
        .into_iter()
        .filter(|row| provider.is_none_or(|provider| row.provider == provider))
        .filter(|row| value_of(args, "--model").is_none_or(|model| row.model == model))
        .collect();
    let models = by_model(&rows);
    let cost = total_cost(&models);
    let tokens: u64 = rows.iter().map(|row| row.tokens).sum();
    let mut limits = adapters::rate_limits::read_persisted(&rate_limit_path(&store.config));
    if let Some(provider) = provider {
        limits.retain(|id, _| id.as_str() == provider);
    }
    let account = if flag("--account") {
        let mut config = store.config.clone();
        if let Some(provider) = provider.filter(|provider| *provider != config.llm_provider) {
            config.llm_provider = provider.to_string();
            config.provider = kernel::config::ProviderSettings::default();
        }
        crate::providers::complete_for_run(&mut config);
        Some((config.llm_provider.clone(), account(&config).await))
    } else {
        None
    };
    if flag("--json") {
        let mut document = json!({
            "days": days,
            "turns": rows.len(),
            "total_tokens": tokens,
            "cost_usd": cost.map(|(cost, _)| cost),
            "cost_is_estimate": cost.map(|(_, estimated)| estimated),
            "models": models.iter().map(model_json).collect::<Vec<_>>(),
            "rate_limits": limits,
        });
        if let Some((provider, account)) = &account {
            document["provider"] = json!(provider);
            document["account"] = json!(account.as_ref().ok().cloned().flatten());
            document["account_error"] = json!(account.as_ref().err());
        }
        return print(vec![document.to_string()]);
    }
    let mut lines = Vec::new();
    if rows.is_empty() {
        lines.push(t!("No usage in the last {days} day(s).", days = days));
    } else {
        lines.push(t!("Last {days} day(s)", days = days));
        lines.extend(model_lines(&models));
        lines.push(format!(
            "  {}{}",
            t!(
                "total {tokens} tokens in {turns} turn(s)",
                tokens = tokens,
                turns = rows.len()
            ),
            crate::commands::cost_text(cost)
        ));
        if cost.is_some_and(|(_, estimated)| estimated) {
            lines.push(format!(
                "  {}",
                t!("≈ is an estimate from list prices; configure [budgets] pricing for exact charges")
            ));
        }
    }
    let limit_lines = rate_limit_lines(&limits);
    if !limit_lines.is_empty() {
        lines.push(t!("Rate limits the provider last reported:").into());
        lines.extend(limit_lines);
    }
    if let Some((provider, account)) = account {
        lines.push(t!("Account ({provider})", provider = provider));
        match account {
            Ok(Some(account)) => lines.extend(account_lines(&account)),
            Ok(None) => lines.push(format!(
                "  {}",
                t!("this provider publishes no account endpoint; its console shows the balance")
            )),
            Err(error) => return fail(t!("account: {error}", error = error)),
        }
    }
    print(lines)
}

/// Run `starlings insights ...`; returns the exit code.
pub async fn run_insights(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("{USAGE}");
        return 0;
    }
    if flag("--json") {
        starlings_i18n::use_english();
    }
    let (days, store) = match days(args).and_then(|days| Ok((days, Store::open()?))) {
        Ok(found) => found,
        Err(error) => return fail(error),
    };
    crate::sessions_cmd::set_timezone(store.config.timezone.as_deref());
    let since = since(days);
    let source = value_of(args, "--source");
    let all = crate::sessions_cmd::entries(&store.kernel, &store.hub).await;
    let sessions: Vec<&Entry> = all
        .iter()
        .filter(|entry| entry.updated >= since)
        .filter(|entry| source.is_none_or(|source| entry.source == source))
        .collect();
    let agents: std::collections::BTreeSet<String> = sessions
        .iter()
        .map(|entry| entry.thread.to_string())
        .collect();
    let rows: Vec<UsageRow> = store
        .kernel
        .context_manager
        .usage_since(&since)
        .into_iter()
        .filter(|row| source.is_none() || agents.contains(&row.agent_id))
        .collect();
    let mut tools = BTreeMap::new();
    for entry in &sessions {
        for message in crate::sessions_cmd::messages(&store.kernel, entry) {
            for call in message.tool_calls.iter().flatten() {
                *tools.entry(call.name.clone()).or_insert(0) += 1;
            }
        }
    }
    let report = insights(days, &rows, &sessions, tools);
    if flag("--json") {
        print(vec![report.json().to_string()])
    } else {
        print(report.render())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(day: u32, model: &str, tokens: u64, tools: u64) -> UsageRow {
        UsageRow {
            timestamp: format!("2026-12-{day:02}T10:00:00+00:00"),
            agent_id: "a".into(),
            provider: "anthropic".into(),
            model: model.into(),
            tokens,
            input_tokens: tokens / 2,
            output_tokens: tokens / 2,
            llm_requests: 2,
            tool_calls: tools,
            provider_latency_ms: 3000,
            ..UsageRow::default()
        }
    }

    #[test]
    fn usage_is_summed_per_model_largest_first() {
        let rows = [
            row(1, "small", 100, 1),
            row(1, "large", 1000, 0),
            row(2, "small", 300, 2),
        ];
        let models = by_model(&rows);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].total.model, "large");
        assert_eq!(models[1].total.tokens, 400);
        assert_eq!(models[1].total.turns, 2);
        assert_eq!(models[1].tool_calls, 3);
    }

    #[test]
    fn insights_count_days_tools_and_sources() {
        let rows = [row(1, "m", 100, 1), row(1, "m", 50, 0), row(3, "m", 900, 2)];
        let tools = BTreeMap::from([("read_file".to_string(), 5), ("grep".to_string(), 9)]);
        let report = insights(7, &rows, &[], tools);
        assert_eq!(
            (report.turns, report.tokens, report.tool_calls),
            (3, 1050, 3)
        );
        assert_eq!(report.active_days, 2);
        assert_eq!(report.tools[0], ("grep".to_string(), 9));
        assert_eq!(report.average_latency_ms, 1500);
        let text = report.render().join("\n");
        assert!(text.contains("3 turn(s) on 2 day(s)"), "{text}");
        assert!(text.contains("grep"), "{text}");
        assert_eq!(report.json()["tools"][0]["tool"], "grep");
        assert!(insights(7, &[], &[], BTreeMap::new())
            .render()
            .join("\n")
            .contains("No usage was recorded"));
    }

    #[test]
    fn limits_are_shown_per_provider_with_what_was_reported() {
        let mut snapshots = BTreeMap::new();
        snapshots.insert(
            "openai".to_string(),
            RateLimitSnapshot {
                requests: Window {
                    limit: Some(500),
                    remaining: Some(498),
                    reset: Some("120ms".into()),
                },
                tokens: Window {
                    remaining: Some(29_000),
                    ..Window::default()
                },
                limited: 2,
                retry_after_secs: Some(7),
                at: "2026-12-09T10:00:00Z".into(),
                ..RateLimitSnapshot::default()
            },
        );
        let lines = rate_limit_lines(&snapshots);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("requests 498 of 500 left (resets 120ms)"),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("tokens 29000 left"));
        assert!(lines[0].contains("limited 2 time(s), last asked to wait 7 s"));
        assert!(rate_limit_lines(&BTreeMap::new()).is_empty());
    }

    #[tokio::test]
    async fn the_account_endpoints_are_read_with_the_key_and_others_have_none() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/key"))
            .and(header("authorization", "Bearer or-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"usage": 1.25, "limit": 10.0, "limit_remaining": 8.75, "is_free_tier": false}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/credits"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"total_credits": 20.0, "total_usage": 4.5}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user/balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_available": true,
                "balance_infos": [{"currency": "USD", "total_balance": "3.10"}]
            })))
            .mount(&server)
            .await;
        let mut config = Config {
            llm_provider: "openrouter".into(),
            ..Config::default()
        };
        config.provider.base_url = Some(server.uri());
        config.set_api_key("openrouter", "or-key".into());
        let openrouter = account(&config).await.unwrap().unwrap();
        let lines = account_lines(&openrouter).join("\n");
        assert!(
            lines.contains("used $1.25 of its $10.00 limit ($8.75 left)"),
            "{lines}"
        );
        assert!(
            lines.contains("account credit $20.00, used $4.50, left $15.50"),
            "{lines}"
        );

        config.llm_provider = "deepseek".into();
        config.set_api_key("deepseek", "ds-key".into());
        let deepseek = account(&config).await.unwrap().unwrap();
        assert_eq!(account_lines(&deepseek), vec!["  balance 3.10 USD"]);

        config.llm_provider = "anthropic".into();
        assert_eq!(account(&config).await.unwrap(), None);
    }
}
