//! `starlings usage` and `starlings insights`: tokens, cost and activity
//! over days, from the usage the kernel records for every turn, and the
//! account limits a provider reports for its key.

use std::collections::BTreeMap;

use kernel::config::Config;
use kernel::context::{ModelUsageTotal, UsageRow};
use serde_json::{json, Value};

use crate::sessions_cmd::{in_zone, Entry, Store};

pub const USAGE: &str = "\
Usage:
  starlings usage [--days N] [--provider NAME] [--model ID] [--json]
                                     Tokens and cost per model (default: 30 days)
  starlings usage --account [--json] What the provider reports for the configured key:
                                     credit, limits and usage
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
                "  {:<30} {:>5} turn(s) {:>11} in ({} cached) {:>10} out {:>6} tools{}",
                name(line),
                line.total.turns,
                line.total.input_tokens,
                line.total.cached_tokens,
                line.total.output_tokens,
                line.tool_calls,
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
            format!("Last {} day(s)", self.days),
            format!(
                "  {} conversation(s), {} turn(s) on {} day(s)",
                self.conversations, self.turns, self.active_days
            ),
            format!(
                "  {} tokens, {} tool call(s){}",
                self.tokens,
                self.tool_calls,
                crate::commands::cost_text(self.cost)
            ),
        ];
        if self.average_latency_ms > 0 {
            lines.push(format!(
                "  {:.1} s per model request on average",
                self.average_latency_ms as f64 / 1000.0
            ));
        }
        if self.turns == 0 {
            lines.push("  No usage was recorded in this time.".into());
            return lines;
        }
        lines.push("Models".into());
        lines.extend(model_lines(&self.models));
        if !self.by_source.is_empty() {
            lines.push(format!(
                "Sources  {}",
                self.by_source
                    .iter()
                    .map(|(source, count)| format!("{source} {count}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.tools.is_empty() {
            lines.push("Tools".into());
            let most = self.tools[0].1;
            for (tool, calls) in self.tools.iter().take(12) {
                lines.push(format!("  {tool:<28} {calls:>6}  {}", bar(*calls, most)));
            }
        }
        lines.push("Days".into());
        let most = self.by_day.values().copied().max().unwrap_or(0);
        for (day, tokens) in &self.by_day {
            lines.push(format!("  {day} {tokens:>11}  {}", bar(*tokens, most)));
        }
        if let Some((hour, turns)) = self.by_hour.iter().max_by_key(|(_, turns)| **turns) {
            lines.push(format!("Busiest hour  {hour:02}:00 ({turns} turn(s))"));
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

/// What a provider reports about the account behind a key.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub provider: String,
    pub label: Option<String>,
    /// Spent so far, in USD.
    pub used_usd: Option<f64>,
    /// The key's spending limit, in USD; `None` is no limit.
    pub limit_usd: Option<f64>,
    pub remaining_usd: Option<f64>,
    /// Requests allowed per interval, as the provider words it.
    pub rate_limit: Option<String>,
}

/// Ask the configured provider about its key's account. Only providers
/// with such an endpoint answer; the others say so.
pub async fn account(config: &Config) -> Result<Account, String> {
    let provider = config.llm_provider.as_str();
    let key = config
        .get_api_key(provider)
        .map(str::to_string)
        .or_else(|| {
            crate::providers::known_provider(provider)
                .and_then(crate::providers::key_variable)
                .and_then(|variable| std::env::var(variable).ok())
        })
        .ok_or_else(|| format!("no key is configured for '{provider}'"))?;
    let base = config.provider.base_url.clone();
    let client = adapters::http::client();
    let get = |url: String| {
        let request = client
            .get(url)
            .bearer_auth(&key)
            .timeout(std::time::Duration::from_secs(20));
        async move {
            let response = request.send().await.map_err(|error| error.to_string())?;
            let status = response.status();
            if !status.is_success() {
                return Err(format!("the provider answered {status}"));
            }
            response
                .json::<Value>()
                .await
                .map_err(|error| error.to_string())
        }
    };
    match provider {
        "openrouter" => {
            let base = base.unwrap_or_else(|| "https://openrouter.ai/api/v1".into());
            let body = get(format!("{}/key", base.trim_end_matches('/'))).await?;
            let data = &body["data"];
            Ok(Account {
                provider: provider.into(),
                label: data["label"].as_str().map(str::to_string),
                used_usd: data["usage"].as_f64(),
                limit_usd: data["limit"].as_f64(),
                remaining_usd: data["limit_remaining"].as_f64(),
                rate_limit: data["rate_limit"]["requests"].as_u64().map(|requests| {
                    format!(
                        "{requests} requests per {}",
                        data["rate_limit"]["interval"].as_str().unwrap_or("interval")
                    )
                }),
            })
        }
        "deepseek" => {
            let base = base.unwrap_or_else(|| "https://api.deepseek.com".into());
            let body = get(format!("{}/user/balance", base.trim_end_matches('/'))).await?;
            let balance = body["balance_infos"]
                .as_array()
                .and_then(|infos| {
                    infos
                        .iter()
                        .find(|info| info["currency"] == "USD")
                        .or(infos.first())
                })
                .and_then(|info| info["total_balance"].as_str()?.parse::<f64>().ok());
            Ok(Account {
                provider: provider.into(),
                label: None,
                used_usd: None,
                limit_usd: None,
                remaining_usd: balance,
                rate_limit: None,
            })
        }
        other => Err(format!(
            "'{other}' has no account endpoint for an API key: its console shows credit and limits. `starlings usage` shows what this installation used."
        )),
    }
}

impl Account {
    pub fn render(&self) -> Vec<String> {
        let money =
            |value: Option<f64>| value.map_or("-".to_string(), |value| format!("${value:.2}"));
        let mut lines = vec![format!(
            "{}{}",
            self.provider,
            self.label
                .as_ref()
                .map(|label| format!(" ({label})"))
                .unwrap_or_default()
        )];
        lines.push(format!("  used       {}", money(self.used_usd)));
        lines.push(format!(
            "  limit      {}",
            self.limit_usd
                .map_or("none".to_string(), |limit| format!("${limit:.2}"))
        ));
        lines.push(format!("  remaining  {}", money(self.remaining_usd)));
        if let Some(rate) = &self.rate_limit {
            lines.push(format!("  rate       {rate}"));
        }
        lines
    }

    pub fn json(&self) -> Value {
        json!({
            "provider": self.provider,
            "label": self.label,
            "used_usd": self.used_usd,
            "limit_usd": self.limit_usd,
            "remaining_usd": self.remaining_usd,
            "rate_limit": self.rate_limit,
        })
    }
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
                .ok_or("--days needs a number above 0".to_string())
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
pub async fn run_usage(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("{USAGE}");
        return 0;
    }
    if flag("--account") {
        let mut config = match Config::try_load() {
            Ok(config) => config,
            Err(error) => return fail(error),
        };
        if let Some(provider) = value_of(args, "--provider") {
            config.llm_provider = provider.to_string();
        }
        crate::providers::complete_for_run(&mut config);
        return match account(&config).await {
            Ok(account) if flag("--json") => print(vec![account.json().to_string()]),
            Ok(account) => print(account.render()),
            Err(error) => fail(error),
        };
    }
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
        .filter(|row| value_of(args, "--provider").is_none_or(|provider| row.provider == provider))
        .filter(|row| value_of(args, "--model").is_none_or(|model| row.model == model))
        .collect();
    let models = by_model(&rows);
    let cost = total_cost(&models);
    let tokens: u64 = rows.iter().map(|row| row.tokens).sum();
    if flag("--json") {
        return print(vec![json!({
            "days": days,
            "turns": rows.len(),
            "total_tokens": tokens,
            "cost_usd": cost.map(|(cost, _)| cost),
            "cost_is_estimate": cost.map(|(_, estimated)| estimated),
            "models": models.iter().map(model_json).collect::<Vec<_>>(),
        })
        .to_string()]);
    }
    if rows.is_empty() {
        return print(vec![format!("No usage in the last {days} day(s).")]);
    }
    let mut lines = vec![format!("Last {days} day(s)")];
    lines.extend(model_lines(&models));
    lines.push(format!(
        "  total {tokens} tokens in {} turn(s){}",
        rows.len(),
        crate::commands::cost_text(cost)
    ));
    if cost.is_some_and(|(_, estimated)| estimated) {
        lines.push(
            "  ≈ is an estimate from list prices; configure [budgets] pricing for exact charges"
                .into(),
        );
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

    #[tokio::test]
    async fn an_account_is_read_from_the_providers_key_endpoint() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/key"))
            .and(header("authorization", "Bearer sk-or-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {
                "label": "sk-or-...abc", "usage": 12.5, "limit": 50.0, "limit_remaining": 37.5,
                "rate_limit": {"requests": 200, "interval": "10s"}
            }})))
            .mount(&server)
            .await;
        let mut config = Config {
            llm_provider: "openrouter".into(),
            ..Config::default()
        };
        config.provider.base_url = Some(server.uri());
        config.set_api_key("openrouter", "sk-or-test".into());
        let found = account(&config).await.unwrap();
        assert_eq!(found.remaining_usd, Some(37.5));
        assert_eq!(found.rate_limit.as_deref(), Some("200 requests per 10s"));
        assert!(found.render().join("\n").contains("remaining  $37.50"));

        config.llm_provider = "anthropic".into();
        config.set_api_key("anthropic", "sk-ant".into());
        assert!(account(&config)
            .await
            .unwrap_err()
            .contains("no account endpoint"));
    }
}
