//! What each provider last said about its rate limits, read from the
//! response headers of ordinary requests. Nothing is requested for it.
//!
//! Providers name these headers differently: `x-ratelimit-limit-requests`
//! and friends (OpenAI and the services compatible with it), and
//! `anthropic-ratelimit-requests-limit` and friends. Both are read into one
//! shape. A reset is kept as the provider wrote it.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// One limit: how much the window allows, how much is left and when it
/// resets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u64>,
    /// As the provider wrote it: a duration (`6m0s`) or a time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<String>,
}

impl Window {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// The latest limits one provider reported.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitSnapshot {
    #[serde(skip_serializing_if = "Window::is_empty")]
    pub requests: Window,
    #[serde(skip_serializing_if = "Window::is_empty")]
    pub tokens: Window,
    #[serde(skip_serializing_if = "Window::is_empty")]
    pub input_tokens: Window,
    #[serde(skip_serializing_if = "Window::is_empty")]
    pub output_tokens: Window,
    /// Seconds the provider asked to wait, on its latest rate-limit reply.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    /// Requests the provider answered with "too many requests".
    pub limited: u64,
    /// When the snapshot was taken (RFC 3339).
    pub at: String,
}

impl RateLimitSnapshot {
    /// True when the provider reported nothing.
    pub fn is_empty(&self) -> bool {
        self.requests.is_empty()
            && self.tokens.is_empty()
            && self.input_tokens.is_empty()
            && self.output_tokens.is_empty()
            && self.limited == 0
    }
}

fn store() -> &'static Mutex<BTreeMap<String, RateLimitSnapshot>> {
    static STORE: OnceLock<Mutex<BTreeMap<String, RateLimitSnapshot>>> = OnceLock::new();
    STORE.get_or_init(Mutex::default)
}

fn header<'a>(headers: &'a reqwest::header::HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

fn window(headers: &reqwest::header::HeaderMap, kind: &str) -> Window {
    let number = |names: [String; 2]| {
        names
            .iter()
            .find_map(|name| header(headers, name))
            .and_then(|value| value.parse().ok())
    };
    Window {
        limit: number([
            format!("x-ratelimit-limit-{kind}"),
            format!("anthropic-ratelimit-{kind}-limit"),
        ]),
        remaining: number([
            format!("x-ratelimit-remaining-{kind}"),
            format!("anthropic-ratelimit-{kind}-remaining"),
        ]),
        reset: [
            format!("x-ratelimit-reset-{kind}"),
            format!("anthropic-ratelimit-{kind}-reset"),
        ]
        .iter()
        .find_map(|name| header(headers, name))
        .map(|value| value.chars().take(64).collect()),
    }
}

/// The limits in `headers`, without the time and count.
pub fn parse(headers: &reqwest::header::HeaderMap) -> RateLimitSnapshot {
    RateLimitSnapshot {
        requests: window(headers, "requests"),
        tokens: window(headers, "tokens"),
        input_tokens: window(headers, "input-tokens"),
        output_tokens: window(headers, "output-tokens"),
        retry_after_secs: header(headers, "retry-after").and_then(|value| value.parse().ok()),
        limited: 0,
        at: String::new(),
    }
}

/// Note what a response of `provider` says about its limits.
pub fn record(provider: &str, status: reqwest::StatusCode, headers: &reqwest::header::HeaderMap) {
    let limited = status == reqwest::StatusCode::TOO_MANY_REQUESTS;
    let mut seen = parse(headers);
    if seen.is_empty() && !limited {
        return;
    }
    let mut all = store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let previous = all.get(provider);
    seen.limited = previous.map_or(0, |previous| previous.limited) + u64::from(limited);
    if let Some(previous) = previous {
        // A reply without the headers (an error page) keeps the last values.
        for (now, before) in [
            (&mut seen.requests, &previous.requests),
            (&mut seen.tokens, &previous.tokens),
            (&mut seen.input_tokens, &previous.input_tokens),
            (&mut seen.output_tokens, &previous.output_tokens),
        ] {
            if now.is_empty() {
                *now = before.clone();
            }
        }
    }
    seen.at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    all.insert(provider.to_string(), seen);
    persist(&all);
}

fn persistence() -> &'static Mutex<Option<(std::path::PathBuf, std::time::Instant)>> {
    static PATH: OnceLock<Mutex<Option<(std::path::PathBuf, std::time::Instant)>>> =
        OnceLock::new();
    PATH.get_or_init(Mutex::default)
}

/// Also keep the snapshots in `path` (JSON), written at most every few
/// seconds, so another process can show them.
pub fn persist_to(path: std::path::PathBuf) {
    let long_ago = std::time::Instant::now()
        .checked_sub(PERSIST_EVERY)
        .unwrap_or_else(std::time::Instant::now);
    *persistence()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((path, long_ago));
}

const PERSIST_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

fn persist(all: &BTreeMap<String, RateLimitSnapshot>) {
    let mut target = persistence()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((path, written)) = target.as_mut() else {
        return;
    };
    if written.elapsed() < PERSIST_EVERY {
        return;
    }
    *written = std::time::Instant::now();
    if let Ok(text) = serde_json::to_vec(all) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, text);
    }
}

/// The snapshots another process kept in `path`.
pub fn read_persisted(path: &std::path::Path) -> BTreeMap<String, RateLimitSnapshot> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// The latest snapshot of every provider that reported limits.
pub fn snapshots() -> BTreeMap<String, RateLimitSnapshot> {
    store()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderValue};

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn both_header_families_are_read_and_a_limited_reply_is_counted() {
        let openai = parse(&headers(&[
            ("x-ratelimit-limit-requests", "500"),
            ("x-ratelimit-remaining-requests", "499"),
            ("x-ratelimit-reset-requests", "120ms"),
            ("x-ratelimit-remaining-tokens", "29000"),
        ]));
        assert_eq!(openai.requests.limit, Some(500));
        assert_eq!(openai.requests.reset.as_deref(), Some("120ms"));
        assert_eq!(openai.tokens.remaining, Some(29_000));

        let anthropic = parse(&headers(&[
            ("anthropic-ratelimit-input-tokens-limit", "450000"),
            ("anthropic-ratelimit-input-tokens-remaining", "449000"),
            ("anthropic-ratelimit-output-tokens-remaining", "90000"),
        ]));
        assert_eq!(anthropic.input_tokens.limit, Some(450_000));
        assert_eq!(anthropic.output_tokens.remaining, Some(90_000));

        let provider = "rate-limit-test-provider";
        record(
            provider,
            reqwest::StatusCode::OK,
            &headers(&[("x-ratelimit-remaining-requests", "7")]),
        );
        record(
            provider,
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            &headers(&[("retry-after", "12")]),
        );
        let seen = &snapshots()[provider];
        assert_eq!(seen.requests.remaining, Some(7), "kept from the last reply");
        assert_eq!(seen.retry_after_secs, Some(12));
        assert_eq!(seen.limited, 1);
        // A reply that says nothing records nothing.
        record(
            "rate-limit-silent",
            reqwest::StatusCode::OK,
            &HeaderMap::new(),
        );
        assert!(!snapshots().contains_key("rate-limit-silent"));
    }
}
