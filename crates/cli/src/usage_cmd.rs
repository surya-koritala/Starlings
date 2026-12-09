//! `starlings usage`: what the provider says about this account. Rate
//! limits come from the headers of ordinary requests (kept by sessions in
//! `<data_dir>/rate_limits.json`); credit and balance come from the
//! provider's account endpoint, for the providers that publish one.

use std::collections::BTreeMap;
use std::time::Duration;

use adapters::rate_limits::{RateLimitSnapshot, Window};
use kernel::config::Config;

pub const USAGE: &str = "\
Usage:
  starlings usage [--provider ID] [--json]

Show the provider's latest rate limits (as its replies to your sessions reported
them) and, where the provider has an account endpoint (openrouter, deepseek), the
account's credit or balance. Tokens and cost of a conversation are in /cost.";

/// Where sessions keep the rate limits they saw.
pub fn rate_limit_path(config: &Config) -> std::path::PathBuf {
    config.data_dir.join("rate_limits.json")
}

fn window_text(name: &str, window: &Window) -> Option<String> {
    let remaining = window.remaining?;
    let mut text = match window.limit {
        Some(limit) => format!("{name} {remaining} of {limit} left"),
        None => format!("{name} {remaining} left"),
    };
    if let Some(reset) = &window.reset {
        text.push_str(&format!(" (resets {reset})"));
    }
    Some(text)
}

/// One line per provider that reported limits.
pub fn rate_limit_lines(snapshots: &BTreeMap<String, RateLimitSnapshot>) -> Vec<String> {
    snapshots
        .iter()
        .map(|(provider, seen)| {
            let mut parts: Vec<String> = [
                window_text("requests", &seen.requests),
                window_text("tokens", &seen.tokens),
                window_text("input tokens", &seen.input_tokens),
                window_text("output tokens", &seen.output_tokens),
            ]
            .into_iter()
            .flatten()
            .collect();
            if seen.limited > 0 {
                parts.push(format!(
                    "limited {} time(s){}",
                    seen.limited,
                    seen.retry_after_secs
                        .map(|seconds| format!(", last asked to wait {seconds} s"))
                        .unwrap_or_default()
                ));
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
    std::iter::once("  rate limits the provider reported:".to_string())
        .chain(lines.into_iter().map(|line| format!("  {line}")))
        .collect()
}

async fn get_json(url: &str, key: &str) -> Result<serde_json::Value, String> {
    let response = reqwest::Client::new()
        .get(url)
        .bearer_auth(key)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| format!("cannot reach the provider: {}", error.without_url()))?;
    if !response.status().is_success() {
        return Err(format!("the provider answered HTTP {}", response.status()));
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
    let key =
        crate::providers::configured_key(config).ok_or_else(|| format!("no key for {provider}"))?;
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
            "  this key has used {usage}{}",
            match (
                money(&account["key_limit_usd"]),
                money(&account["key_limit_remaining_usd"])
            ) {
                (Some(limit), Some(left)) => format!(" of its {limit} limit ({left} left)"),
                _ => " (no limit set on the key)".into(),
            }
        ));
    }
    if let (Some(credits), Some(used)) = (
        account["total_credits_usd"].as_f64(),
        account["total_usage_usd"].as_f64(),
    ) {
        lines.push(format!(
            "  account credit ${credits:.2}, used ${used:.2}, left ${:.2}",
            credits - used
        ));
    }
    for balance in account["balances"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  balance {} {}",
            balance["total_balance"].as_str().unwrap_or("?"),
            balance["currency"].as_str().unwrap_or_default()
        ));
    }
    if account["available"] == false {
        lines.push("  the account cannot make requests (no balance)".into());
    }
    lines
}

/// `starlings usage ...`. Returns the exit status.
pub async fn run(args: &[String]) -> i32 {
    let mut json = false;
    let mut provider = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => json = true,
            "--provider" => {
                index += 1;
                provider = args.get(index).cloned();
                if provider.is_none() {
                    eprintln!("starlings usage: --provider needs an id\n\n{USAGE}");
                    return 2;
                }
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            other => {
                eprintln!("starlings usage: unknown argument '{other}'\n\n{USAGE}");
                return 2;
            }
        }
        index += 1;
    }
    let mut config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings usage: {error}");
            return 1;
        }
    };
    if let Some(provider) = &provider {
        if *provider != config.llm_provider {
            config.llm_provider = provider.clone();
            config.provider = kernel::config::ProviderSettings::default();
        }
    }
    crate::providers::complete_for_run(&mut config);
    let mut limits = adapters::rate_limits::read_persisted(&rate_limit_path(&config));
    if provider.is_some() {
        limits.retain(|id, _| *id == config.llm_provider);
    }
    let account = account(&config).await;
    if json {
        let value = serde_json::json!({
            "provider": config.llm_provider,
            "rate_limits": limits,
            "account": account.as_ref().ok().cloned().flatten(),
            "account_error": account.as_ref().err(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
        return 0;
    }
    println!("Provider {}", config.llm_provider);
    match &account {
        Ok(Some(account)) => account_lines(account)
            .iter()
            .for_each(|line| println!("{line}")),
        Ok(None) => {
            println!("  this provider publishes no account endpoint; its console shows the balance")
        }
        Err(error) => println!("  account: {error}"),
    }
    let lines = rate_limit_lines(&limits);
    if lines.is_empty() {
        println!(
            "Rate limits: none reported yet (they come from the provider's replies to a session)."
        );
    } else {
        println!("Rate limits the provider last reported:");
        lines.iter().for_each(|line| println!("{line}"));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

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
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/key"))
            .and(header("authorization", "Bearer or-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {"usage": 1.25, "limit": 10.0, "limit_remaining": 8.75, "is_free_tier": false}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/credits"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {"total_credits": 20.0, "total_usage": 4.5}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/user/balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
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
