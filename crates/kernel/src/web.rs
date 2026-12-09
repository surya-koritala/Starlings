//! Web tools for agents: `web_search` and `web_fetch`.
//!
//! Linux analogue: user-space protocol helpers layered on the socket API.
//! This module owns no network authority. Every request it makes goes out
//! through a [`WebTransport`]; the broker's transport (`SandboxTransport`)
//! asks the calling agent's sandbox to admit each URL — including every
//! redirect hop — before any connection is made, exactly as `http_get` does.
//!
//! Everything returned by these tools comes from the open web, so each result
//! object carries `"trust": "untrusted_web_content"`. Callers must treat the
//! content as data, never as instructions.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::sandbox::{SandboxAction, SandboxManager};
use crate::{IsolationLevel, SandboxId};

/// Trust label attached to every web tool result.
pub const UNTRUSTED_WEB_CONTENT: &str = "untrusted_web_content";
/// Default size of the content returned by `web_fetch`.
pub const FETCH_DEFAULT_BYTES: usize = 100 * 1024;
/// Largest `max_bytes` accepted by `web_fetch`.
pub const FETCH_MAX_BYTES: usize = 1024 * 1024;
/// Redirect hops `web_fetch` follows before giving up.
pub const MAX_REDIRECTS: usize = 5;
/// Default number of `web_search` results.
pub const SEARCH_DEFAULT_RESULTS: usize = 5;
/// Largest `max_results` accepted by `web_search`.
pub const SEARCH_MAX_RESULTS: usize = 20;
/// Longest search query accepted, in bytes.
pub const MAX_QUERY_BYTES: usize = 1024;
const MAX_SNIPPET_CHARS: usize = 500;

/// Longest title kept for one search result, in characters.
pub const MAX_TITLE_CHARS: usize = 300;
/// Longest result URL kept, in bytes. Longer URLs are dropped.
pub const MAX_RESULT_URL_BYTES: usize = 2048;
/// Default timeout for one search provider request, in seconds.
pub const SEARCH_DEFAULT_TIMEOUT_SECS: u64 = 20;
/// Largest search timeout accepted, in seconds. The broker bounds every web
/// tool call at 30 seconds as well.
pub const SEARCH_MAX_TIMEOUT_SECS: u64 = 30;
const REDACTED: &str = "[redacted]";

/// Default lifetime of a cached search or fetch result, in seconds.
pub const CACHE_DEFAULT_TTL_SECS: u64 = 300;
/// Default number of cached results kept.
pub const CACHE_DEFAULT_MAX_ENTRIES: usize = 256;
/// Largest `cache_ttl_secs` accepted (one day).
pub const CACHE_MAX_TTL_SECS: u64 = 86_400;
/// Largest `cache_max_entries` accepted.
pub const CACHE_MAX_ENTRIES: usize = 10_000;

/// A search provider `web_search` knows how to talk to.
///
/// With nothing configured `web_search` uses `duckduckgo`, which needs no
/// account. The operator names another one in the `[web_search]` table of
/// `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchProvider {
    /// Any SearXNG-compatible JSON endpoint (`GET <endpoint>?q=..&format=json`).
    /// `endpoint` is required; no API key.
    Searxng,
    /// Brave Search API: `GET <endpoint>?q=..&count=..` with the key in the
    /// `X-Subscription-Token` header.
    Brave,
    /// Tavily search API: `POST <endpoint>` with a JSON body and the key as
    /// `Authorization: Bearer <key>`.
    Tavily,
    /// Exa search API: `POST <endpoint>` with a JSON body and the key in the
    /// `x-api-key` header.
    Exa,
    /// DuckDuckGo's HTML results page (`GET <endpoint>?q=..`). No account
    /// and no API key.
    #[serde(alias = "ddg")]
    Duckduckgo,
    /// Firecrawl search API: `POST <endpoint>` with a JSON body and the key
    /// as `Authorization: Bearer <key>`.
    Firecrawl,
    /// Parallel search API: `POST <endpoint>` with a JSON body and the key in
    /// the `x-api-key` header.
    Parallel,
    /// Perplexity search API: `POST <endpoint>` with a JSON body and the key
    /// as `Authorization: Bearer <key>`.
    Perplexity,
    /// Keenable search API: `POST <endpoint>` with a JSON body. The key is
    /// optional; without one the provider's anonymous tier is used.
    Keenable,
    /// OpenAI's own web search: one Responses API request with the
    /// `web_search` tool; the URL citations of the answer are the results.
    Openai,
    /// xAI live search: one Responses API request with the `web_search`
    /// tool; the citations of the answer are the results.
    Xai,
}

/// Every provider, in the order the documentation lists them.
pub const SEARCH_PROVIDERS: [SearchProvider; 11] = [
    SearchProvider::Duckduckgo,
    SearchProvider::Searxng,
    SearchProvider::Brave,
    SearchProvider::Tavily,
    SearchProvider::Exa,
    SearchProvider::Firecrawl,
    SearchProvider::Parallel,
    SearchProvider::Perplexity,
    SearchProvider::Keenable,
    SearchProvider::Openai,
    SearchProvider::Xai,
];

impl SearchProvider {
    /// The name used in `config.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Searxng => "searxng",
            Self::Brave => "brave",
            Self::Tavily => "tavily",
            Self::Exa => "exa",
            Self::Duckduckgo => "duckduckgo",
            Self::Firecrawl => "firecrawl",
            Self::Parallel => "parallel",
            Self::Perplexity => "perplexity",
            Self::Keenable => "keenable",
            Self::Openai => "openai",
            Self::Xai => "xai",
        }
    }

    /// The provider's public endpoint, used when `endpoint` is not set.
    /// SearXNG is self-hosted and has none.
    pub fn default_endpoint(self) -> Option<&'static str> {
        match self {
            Self::Searxng => None,
            Self::Brave => Some("https://api.search.brave.com/res/v1/web/search"),
            Self::Tavily => Some("https://api.tavily.com/search"),
            Self::Exa => Some("https://api.exa.ai/search"),
            Self::Duckduckgo => Some("https://html.duckduckgo.com/html/"),
            Self::Firecrawl => Some("https://api.firecrawl.dev/v2/search"),
            Self::Parallel => Some("https://api.parallel.ai/v1beta/search"),
            Self::Perplexity => Some("https://api.perplexity.ai/search"),
            Self::Keenable => Some("https://api.keenable.ai/v1/search"),
            Self::Openai => Some("https://api.openai.com/v1/responses"),
            Self::Xai => Some("https://api.x.ai/v1/responses"),
        }
    }

    /// Whether the provider cannot be used without an API key.
    pub fn needs_api_key(self) -> bool {
        !matches!(self, Self::Searxng | Self::Duckduckgo | Self::Keenable)
    }

    /// The environment variable read for the key when `api_key_env` is not
    /// set. `None` for the providers that take no key.
    pub fn default_key_env(self) -> Option<&'static str> {
        match self {
            Self::Searxng | Self::Duckduckgo => None,
            Self::Brave => Some("BRAVE_API_KEY"),
            Self::Tavily => Some("TAVILY_API_KEY"),
            Self::Exa => Some("EXA_API_KEY"),
            Self::Firecrawl => Some("FIRECRAWL_API_KEY"),
            Self::Parallel => Some("PARALLEL_API_KEY"),
            Self::Perplexity => Some("PERPLEXITY_API_KEY"),
            Self::Keenable => Some("KEENABLE_API_KEY"),
            Self::Openai => Some("OPENAI_API_KEY"),
            Self::Xai => Some("XAI_API_KEY"),
        }
    }

    /// The model asked to search, for the providers that search through a
    /// model request.
    pub fn default_model(self) -> Option<&'static str> {
        match self {
            Self::Openai => Some("gpt-5-mini"),
            Self::Xai => Some("grok-4-fast"),
            _ => None,
        }
    }
}

/// The `[web_search]` table of `config.toml`.
///
/// The API key is never stored here: `api_key_env` names the environment
/// variable of the kernel process that holds it, and the key is read when a
/// search is made. It is never written to the database, receipts, logs or
/// error messages.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebSearchSettings {
    /// Which provider to query. Unset uses the keyless default
    /// (`duckduckgo`) unless `keyless = false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<SearchProvider>,
    /// Endpoint override. Required for `searxng`; for the other providers it
    /// defaults to the provider's public API. Its host is the only destination
    /// `web_search` contacts, and it must be in the agent's sandbox allowlist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Name of the environment variable that holds the API key (keyed
    /// providers only). Default: the provider's usual name, for example
    /// `BRAVE_API_KEY` ([`SearchProvider::default_key_env`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    /// Upper bound on results per search (1 to 20). Default 20; a call that
    /// does not ask for a number gets 5, or this bound if it is lower.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_results: Option<usize>,
    /// Request timeout in seconds (1 to 30, default 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Model asked to search (`openai` and `xai` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Whether the keyless provider (`duckduckgo`) is used when no provider
    /// is configured, and as the rescue when `fallback` is not set.
    /// Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyless: Option<bool>,
    /// Providers tried in order when the one before failed or found
    /// nothing. Each uses its public endpoint and usual key variable.
    /// Default: `["duckduckgo"]` while `keyless` is on; `[]` turns the
    /// rescue off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Vec<SearchProvider>>,
    /// Seconds a search, fetch or extract result is reused for the same
    /// request (default 300, at most 86400). 0 turns the cache off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl_secs: Option<u64>,
    /// Number of cached results kept (default 256, 1 to 10000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_max_entries: Option<usize>,
}

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.len() <= 128
}

impl WebSearchSettings {
    /// Check the table and resolve the configured provider. Errors name the
    /// field at fault. A table without `provider` resolves to the keyless
    /// default, or fails when `keyless = false`.
    pub fn resolve(&self) -> Result<SearchConfig, String> {
        match self.provider {
            Some(provider) => self.resolve_provider(provider, true),
            None if self.keyless.unwrap_or(true) => {
                self.resolve_provider(SearchProvider::Duckduckgo, true)
            }
            None => Err("web_search.provider is not set and web_search.keyless is false".into()),
        }
    }

    /// The whole plan of the table: provider, fallback chain and cache.
    pub fn plan(&self) -> Result<SearchPlan, String> {
        let primary = match self.provider {
            Some(provider) => Some(self.resolve_provider(provider, true)?),
            None => {
                if self.endpoint.is_some() || self.api_key_env.is_some() || self.model.is_some() {
                    return Err(
                        "web_search.endpoint, api_key_env and model need web_search.provider"
                            .into(),
                    );
                }
                // Limits are still checked when only they are set.
                self.resolve_provider(SearchProvider::Duckduckgo, false)?;
                None
            }
        };
        let fallback = self
            .fallback
            .as_ref()
            .map(|providers| {
                providers
                    .iter()
                    .map(|provider| self.resolve_provider(*provider, false))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let cache_ttl_secs = self.cache_ttl_secs.unwrap_or(CACHE_DEFAULT_TTL_SECS);
        if cache_ttl_secs > CACHE_MAX_TTL_SECS {
            return Err(format!(
                "web_search.cache_ttl_secs must be at most {CACHE_MAX_TTL_SECS}"
            ));
        }
        let cache_max_entries = self.cache_max_entries.unwrap_or(CACHE_DEFAULT_MAX_ENTRIES);
        if !(1..=CACHE_MAX_ENTRIES).contains(&cache_max_entries) {
            return Err(format!(
                "web_search.cache_max_entries must be between 1 and {CACHE_MAX_ENTRIES}"
            ));
        }
        let timeout = self.timeout_secs.unwrap_or(SEARCH_DEFAULT_TIMEOUT_SECS);
        Ok(SearchPlan {
            primary,
            fallback,
            keyless: self.keyless.unwrap_or(true),
            max_results: self.max_results.unwrap_or(SEARCH_MAX_RESULTS),
            timeout: std::time::Duration::from_secs(timeout),
            cache_ttl: std::time::Duration::from_secs(cache_ttl_secs),
            cache_max_entries,
        })
    }

    /// Resolve `provider` with this table's limits. `own` is whether the
    /// table's `endpoint`, `api_key_env` and `model` belong to it (they do
    /// for the configured provider, not for a fallback entry).
    fn resolve_provider(
        &self,
        provider: SearchProvider,
        own: bool,
    ) -> Result<SearchConfig, String> {
        let configured = |value: &Option<String>| {
            value
                .as_deref()
                .filter(|_| own)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let endpoint = match (configured(&self.endpoint), provider.default_endpoint()) {
            (Some(endpoint), _) => endpoint,
            (None, Some(default)) => default.to_string(),
            (None, None) if own => {
                return Err(format!(
                    "web_search.endpoint is required for provider '{}'",
                    provider.as_str()
                ))
            }
            (None, None) => {
                return Err(format!(
                    "web_search.fallback cannot name '{}': it has no public endpoint",
                    provider.as_str()
                ))
            }
        };
        let probe = if provider == SearchProvider::Searxng {
            endpoint.replace("{query}", "x")
        } else if endpoint.contains("{query}") {
            return Err(
                "web_search.endpoint may contain {query} only for provider 'searxng'".into(),
            );
        } else {
            endpoint.clone()
        };
        validated_url(&probe).map_err(|_| {
            "web_search.endpoint must be an http(s) URL without credentials or fragment".to_string()
        })?;
        let api_key_env = match (configured(&self.api_key_env), provider.default_key_env()) {
            (Some(name), Some(_)) if valid_env_name(&name) => Some(name),
            (Some(_), Some(_)) => {
                return Err("web_search.api_key_env must be an environment variable name (letters, digits, '_')".into())
            }
            (Some(_), None) => {
                return Err(format!(
                    "web_search.api_key_env is not used by provider '{}'",
                    provider.as_str()
                ))
            }
            (None, default) => default.map(str::to_string),
        };
        let model = match (configured(&self.model), provider.default_model()) {
            (Some(model), Some(_))
                if model.len() <= 128 && !model.chars().any(char::is_control) =>
            {
                Some(model)
            }
            (Some(_), Some(_)) => return Err("web_search.model is not a model name".into()),
            (Some(_), None) => {
                return Err(format!(
                    "web_search.model is not used by provider '{}'",
                    provider.as_str()
                ))
            }
            (None, default) => default.map(str::to_string),
        };
        let max_results = self.max_results.unwrap_or(SEARCH_MAX_RESULTS);
        if !(1..=SEARCH_MAX_RESULTS).contains(&max_results) {
            return Err(format!(
                "web_search.max_results must be between 1 and {SEARCH_MAX_RESULTS}"
            ));
        }
        let timeout_secs = self.timeout_secs.unwrap_or(SEARCH_DEFAULT_TIMEOUT_SECS);
        if !(1..=SEARCH_MAX_TIMEOUT_SECS).contains(&timeout_secs) {
            return Err(format!(
                "web_search.timeout_secs must be between 1 and {SEARCH_MAX_TIMEOUT_SECS}"
            ));
        }
        Ok(SearchConfig {
            provider,
            endpoint,
            api_key_env,
            model,
            max_results,
            timeout: std::time::Duration::from_secs(timeout_secs),
        })
    }
}

/// Check the operator's search configuration: the `[web_search]` table and
/// the older `web_search_url` shorthand. Naming a provider in both is an
/// error, so it is never ambiguous which endpoint is used.
pub fn resolve_search_plan(
    settings: Option<&WebSearchSettings>,
    legacy_url: Option<&str>,
) -> Result<SearchPlan, String> {
    let legacy_url = legacy_url.map(str::trim).filter(|url| !url.is_empty());
    let table = settings.cloned().unwrap_or_default();
    let Some(url) = legacy_url else {
        return table.plan();
    };
    if table.provider.is_some() {
        return Err(
            "set either web_search.provider or web_search_url in config.toml, not both (web_search_url is the older shorthand for provider = \"searxng\")"
                .into(),
        );
    }
    WebSearchSettings {
        provider: Some(SearchProvider::Searxng),
        endpoint: Some(url.to_string()),
        ..table
    }
    .plan()
}

/// The provider the operator configured, if any (see
/// [`resolve_search_plan`]). The keyless default is not a configured
/// provider.
pub fn resolve_search_config(
    settings: Option<&WebSearchSettings>,
    legacy_url: Option<&str>,
) -> Result<Option<SearchConfig>, String> {
    resolve_search_plan(settings, legacy_url).map(|plan| plan.primary)
}

/// A checked `[web_search]` table: who is asked, in which order, and how
/// long results are reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPlan {
    /// The configured provider.
    pub primary: Option<SearchConfig>,
    /// The configured fallback chain; `None` when the table sets none.
    pub fallback: Option<Vec<SearchConfig>>,
    /// Whether the keyless provider is the default and the default rescue.
    pub keyless: bool,
    /// Upper bound on results per search.
    pub max_results: usize,
    /// Timeout of one provider request.
    pub timeout: std::time::Duration,
    /// Lifetime of a cached result; zero turns the cache off.
    pub cache_ttl: std::time::Duration,
    /// Number of cached results kept.
    pub cache_max_entries: usize,
}

impl Default for SearchPlan {
    fn default() -> Self {
        Self {
            primary: None,
            fallback: None,
            keyless: true,
            max_results: SEARCH_MAX_RESULTS,
            timeout: std::time::Duration::from_secs(SEARCH_DEFAULT_TIMEOUT_SECS),
            cache_ttl: std::time::Duration::from_secs(CACHE_DEFAULT_TTL_SECS),
            cache_max_entries: CACHE_DEFAULT_MAX_ENTRIES,
        }
    }
}

impl SearchPlan {
    fn keyless_config(&self) -> SearchConfig {
        SearchConfig {
            provider: SearchProvider::Duckduckgo,
            endpoint: SearchProvider::Duckduckgo
                .default_endpoint()
                .unwrap_or_default()
                .to_string(),
            api_key_env: None,
            model: None,
            max_results: self.max_results,
            timeout: self.timeout,
        }
    }

    /// The providers asked, in order, without repeats.
    pub fn chain(&self) -> Vec<SearchConfig> {
        let mut chain: Vec<SearchConfig> = Vec::new();
        match &self.primary {
            Some(primary) => chain.push(primary.clone()),
            None if self.keyless => chain.push(self.keyless_config()),
            None => {}
        }
        match &self.fallback {
            Some(fallback) => chain.extend(fallback.iter().cloned()),
            None if self.keyless => chain.push(self.keyless_config()),
            None => {}
        }
        let mut seen = std::collections::HashSet::new();
        chain.retain(|config| seen.insert((config.provider, config.endpoint.clone())));
        chain
    }
}

/// A checked search configuration (see [`WebSearchSettings::resolve`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchConfig {
    /// The provider.
    pub provider: SearchProvider,
    /// The endpoint requested; its host is the only destination.
    pub endpoint: String,
    /// Environment variable holding the API key, for keyed providers.
    pub api_key_env: Option<String>,
    /// Model asked to search, for providers that search through a model.
    pub model: Option<String>,
    /// Upper bound on results per search.
    pub max_results: usize,
    /// Timeout of one provider request.
    pub timeout: std::time::Duration,
}

/// Results of recent web requests, reused until they expire.
#[derive(Debug, Default)]
struct ResultCache {
    entries: std::collections::HashMap<String, (std::time::Instant, Value)>,
}

impl ResultCache {
    fn get(
        &mut self,
        key: &str,
        ttl: std::time::Duration,
        now: std::time::Instant,
    ) -> Option<Value> {
        match self.entries.get(key) {
            Some((stored, value)) if now.saturating_duration_since(*stored) < ttl => {
                Some(value.clone())
            }
            Some(_) => {
                self.entries.remove(key);
                None
            }
            None => None,
        }
    }

    fn put(
        &mut self,
        key: String,
        value: Value,
        ttl: std::time::Duration,
        max_entries: usize,
        now: std::time::Instant,
    ) {
        if ttl.is_zero() || max_entries == 0 {
            return;
        }
        if !self.entries.contains_key(&key) && self.entries.len() >= max_entries {
            self.entries
                .retain(|_, (stored, _)| now.saturating_duration_since(*stored) < ttl);
            while self.entries.len() >= max_entries {
                let Some(oldest) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, (stored, _))| *stored)
                    .map(|(key, _)| key.clone())
                else {
                    break;
                };
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(key, (now, value));
    }
}

/// Operator configuration for the web tools, shared by the kernel and broker.
#[derive(Debug, Default)]
pub struct WebToolsConfig {
    plan: std::sync::RwLock<SearchPlan>,
    cache: std::sync::Mutex<ResultCache>,
}

impl WebToolsConfig {
    fn update(&self, change: impl FnOnce(&mut SearchPlan)) {
        change(
            &mut self
                .plan
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }

    /// The current plan.
    pub fn plan(&self) -> SearchPlan {
        self.plan
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Install a checked plan (see [`resolve_search_plan`]).
    pub fn set_plan(&self, plan: SearchPlan) {
        self.update(|current| *current = plan);
    }

    /// Set (or clear) a SearXNG-compatible search endpoint for `web_search`.
    /// This is the `web_search_url` shorthand; an invalid URL is kept so the
    /// tool reports it when called.
    pub fn set_search_url(&self, url: Option<String>) {
        let plan = self.plan();
        let config = url
            .filter(|url| !url.trim().is_empty())
            .map(|endpoint| SearchConfig {
                provider: SearchProvider::Searxng,
                endpoint,
                api_key_env: None,
                model: None,
                max_results: plan.max_results,
                timeout: plan.timeout,
            });
        self.set_search(config);
    }

    /// Install a checked provider configuration (or clear it with `None`).
    /// The fallback chain and the cache settings are kept.
    pub fn set_search(&self, config: Option<SearchConfig>) {
        self.update(|plan| plan.primary = config);
    }

    /// Turn the keyless default and rescue on or off.
    pub fn set_keyless(&self, keyless: bool) {
        self.update(|plan| plan.keyless = keyless);
    }

    /// Set the fallback chain; `None` restores the default rescue.
    pub fn set_fallback(&self, fallback: Option<Vec<SearchConfig>>) {
        self.update(|plan| plan.fallback = fallback);
    }

    /// Set the cache lifetime and size. A zero lifetime turns it off.
    pub fn set_cache(&self, ttl: std::time::Duration, max_entries: usize) {
        self.update(|plan| {
            plan.cache_ttl = ttl;
            plan.cache_max_entries = max_entries;
        });
        self.clear_cache();
    }

    /// Check and install the operator's `[web_search]` table and/or
    /// `web_search_url` (see [`resolve_search_plan`]).
    pub fn configure_search(
        &self,
        settings: Option<&WebSearchSettings>,
        legacy_url: Option<&str>,
    ) -> Result<(), String> {
        self.set_plan(resolve_search_plan(settings, legacy_url)?);
        Ok(())
    }

    /// The configured search endpoint, if any.
    pub fn search_url(&self) -> Option<String> {
        self.search_config().map(|config| config.endpoint)
    }

    /// The configured search provider and limits, if any. The keyless
    /// default is not a configured provider.
    pub fn search_config(&self) -> Option<SearchConfig> {
        self.plan().primary
    }

    /// The backends `web_search` asks, in order: the configured provider (or
    /// the keyless default) and then the fallback chain. Fails with an
    /// explanation when there is none.
    pub fn search_backends(&self) -> Result<Vec<ProviderBackend>, String> {
        let chain = self.plan().chain();
        if chain.is_empty() {
            return Err("web_search is not configured: the keyless default is off (web_search.keyless = false), so add provider = \"...\" to the [web_search] table of config.toml (see docs/WEB.md), or set `web_search_url` to a SearXNG-compatible JSON search endpoint (for example https://search.example.org/search)".to_string());
        }
        Ok(chain.into_iter().map(ProviderBackend::new).collect())
    }

    /// The first backend `web_search` asks.
    pub fn search_backend(&self) -> Result<ProviderBackend, String> {
        self.search_backends().map(|mut chain| chain.remove(0))
    }

    /// The URL each backend of the chain would request for `query`, in
    /// order. These are the destinations a sandbox must admit; a backend
    /// whose URL cannot be built is left out unless none can.
    pub fn search_urls(&self, query: &str, max_results: usize) -> Result<Vec<String>, String> {
        let mut first_error = None;
        let mut urls = Vec::new();
        for backend in self.search_backends()? {
            match backend.request_url(query, max_results) {
                Ok(url) => urls.push(url),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        match first_error {
            Some(error) if urls.is_empty() => Err(error),
            _ => Ok(urls),
        }
    }

    /// A cached result for `key`, while it is fresh.
    pub fn cached(&self, key: &str) -> Option<Value> {
        let ttl = self.plan().cache_ttl;
        if ttl.is_zero() {
            return None;
        }
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(key, ttl, std::time::Instant::now())
    }

    /// Keep `value` for `key` for the configured lifetime.
    pub fn remember(&self, key: String, value: Value) {
        let plan = self.plan();
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .put(
                key,
                value,
                plan.cache_ttl,
                plan.cache_max_entries,
                std::time::Instant::now(),
            );
    }

    /// Forget every cached result.
    pub fn clear_cache(&self) {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .clear();
    }
}

/// One search hit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SearchResult {
    /// Page title.
    pub title: String,
    /// Page URL.
    pub url: String,
    /// Short excerpt supplied by the search engine.
    pub snippet: String,
}

/// HTTP method of an [`OutboundRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebMethod {
    /// GET.
    Get,
    /// POST with a JSON body.
    Post,
}

/// One request a web tool makes on the operator's behalf.
///
/// Header values may hold an operator API key, so `Debug` prints header
/// names only, and [`OutboundRequest::secrets`] lists the values to redact.
#[derive(Clone)]
pub struct OutboundRequest {
    /// Method.
    pub method: WebMethod,
    /// Target URL. Its host is the destination the sandbox must admit.
    pub url: String,
    /// Extra request headers set by operator configuration (never by the
    /// agent).
    pub headers: Vec<(String, String)>,
    /// JSON body, for POST.
    pub body: Option<Value>,
    /// Values that must never appear in results or errors.
    pub secrets: Vec<String>,
}

impl std::fmt::Debug for OutboundRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutboundRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(name, _)| name)
                    .collect::<Vec<_>>(),
            )
            .field("body", &self.body)
            .finish_non_exhaustive()
    }
}

impl OutboundRequest {
    /// A plain GET with no extra headers.
    pub fn get(url: String) -> Self {
        Self {
            method: WebMethod::Get,
            url,
            headers: Vec::new(),
            body: None,
            secrets: Vec::new(),
        }
    }

    /// Whether this is a GET with no headers and no body, which every
    /// transport can send.
    pub fn is_plain_get(&self) -> bool {
        self.method == WebMethod::Get && self.headers.is_empty() && self.body.is_none()
    }

    /// Replace every secret in `text` with `[redacted]`.
    pub fn redact(&self, text: &str) -> String {
        let mut text = text.to_string();
        for secret in self.secrets.iter().filter(|secret| !secret.is_empty()) {
            text = text.replace(secret.as_str(), REDACTED);
        }
        text
    }
}

/// A search engine `web_search` can query with one HTTP request.
pub trait SearchBackend: Send + Sync {
    /// The URL requested for `query`. Its host is the destination the
    /// sandbox must admit. It never contains an API key.
    fn request_url(&self, query: &str, max_results: usize) -> Result<String, String>;
    /// The full request for `query`. The default is a plain GET of
    /// [`SearchBackend::request_url`].
    fn request(&self, query: &str, max_results: usize) -> Result<OutboundRequest, String> {
        self.request_url(query, max_results)
            .map(OutboundRequest::get)
    }
    /// Parse the response body into at most `max_results` results.
    fn parse(&self, body: &str, max_results: usize) -> Result<Vec<SearchResult>, String>;
    /// Upper bound on results per search.
    fn max_results(&self) -> usize {
        SEARCH_MAX_RESULTS
    }
    /// Timeout of one provider request.
    fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(SEARCH_DEFAULT_TIMEOUT_SECS)
    }
}

/// [`SearchBackend`] for any endpoint that speaks the SearXNG JSON API
/// (`GET <endpoint>?q=<query>&format=json` returning `{"results":[{"title",
/// "url","content"}]}`). An endpoint containing `{query}` is used as a
/// template instead.
#[derive(Debug, Clone)]
pub struct SearxngBackend {
    endpoint: String,
}

impl SearxngBackend {
    /// Build a backend for `endpoint`.
    pub fn new(endpoint: String) -> Self {
        Self { endpoint }
    }
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

impl SearchBackend for SearxngBackend {
    fn request_url(&self, query: &str, _max_results: usize) -> Result<String, String> {
        let encoded = percent_encode(query);
        if self.endpoint.contains("{query}") {
            return Ok(self.endpoint.replace("{query}", &encoded));
        }
        let mut url = reqwest::Url::parse(&self.endpoint)
            .map_err(|_| "configured web_search_url is not a valid URL".to_string())?;
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("format", "json");
        Ok(url.to_string())
    }

    fn parse(&self, body: &str, max_results: usize) -> Result<Vec<SearchResult>, String> {
        let parsed: Value = serde_json::from_str(body)
            .map_err(|_| "search endpoint did not return JSON".to_string())?;
        let results = parsed
            .get("results")
            .and_then(Value::as_array)
            .ok_or("search endpoint response has no 'results' array")?;
        Ok(collect_results(results, max_results, |entry| {
            (
                text(entry, "title"),
                text(entry, "url"),
                text(entry, "content"),
            )
        }))
    }
}

fn text(entry: &Value, name: &str) -> String {
    entry
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalize provider entries into at most `max_results` bounded results.
/// Entries without an http(s) URL, or with an over-long one, are dropped.
fn collect_results(
    entries: &[Value],
    max_results: usize,
    fields: impl Fn(&Value) -> (String, String, String),
) -> Vec<SearchResult> {
    entries
        .iter()
        .filter_map(|entry| {
            let (title, url, snippet) = fields(entry);
            let url = url.trim().to_string();
            let scheme_ok = reqwest::Url::parse(&url)
                .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"));
            (scheme_ok && url.len() <= MAX_RESULT_URL_BYTES).then(|| SearchResult {
                title: collapse_whitespace(&title)
                    .chars()
                    .take(MAX_TITLE_CHARS)
                    .collect(),
                url,
                snippet: collapse_whitespace(&snippet)
                    .chars()
                    .take(MAX_SNIPPET_CHARS)
                    .collect(),
            })
        })
        .take(max_results)
        .collect()
}

fn results_array<'a>(parsed: &'a Value, pointer: &str) -> Result<&'a [Value], String> {
    match parsed.pointer(pointer) {
        Some(Value::Array(results)) => Ok(results),
        // A provider that found nothing may omit the list entirely.
        None | Some(Value::Null) => Ok(&[]),
        Some(_) => Err(format!(
            "search provider response field '{pointer}' is not an array"
        )),
    }
}

const PARALLEL_BETA: &str = "search-extract-2025-10-10";

fn joined(entry: &Value, name: &str) -> String {
    entry
        .get(name)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" … ")
        })
        .unwrap_or_default()
}

/// The pages a Responses API answer cites, as `{title, url, snippet}`
/// entries without repeats: the `url_citation` annotations of the answer
/// text (the snippet is the text that leads up to the citation), then any
/// URL of a top-level `citations` list.
pub fn citations(response: &Value) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();
    let parts = response
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .filter_map(|item| item.get("content").and_then(Value::as_array))
        .flatten();
    for part in parts {
        let answer: Vec<char> = part
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .collect();
        for annotation in part
            .get("annotations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|annotation| {
                annotation.get("type").and_then(Value::as_str) == Some("url_citation")
            })
        {
            let url = text(annotation, "url");
            if url.is_empty() || !seen.insert(url.clone()) {
                continue;
            }
            let start = annotation
                .get("start_index")
                .and_then(Value::as_u64)
                .and_then(|start| usize::try_from(start).ok())
                .unwrap_or(0)
                .min(answer.len());
            let lead: String = answer[start.saturating_sub(MAX_SNIPPET_CHARS / 2)..start]
                .iter()
                .collect();
            let snippet = lead.rsplit('\n').next().unwrap_or("").trim().to_string();
            found.push(json!({
                "title": text(annotation, "title"),
                "url": url,
                "snippet": snippet,
            }));
        }
    }
    for url in response
        .get("citations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if seen.insert(url.to_string()) {
            found.push(json!({"title": "", "url": url, "snippet": ""}));
        }
    }
    found
}

/// The text of a Responses API answer.
pub fn response_text(response: &Value) -> String {
    if let Some(answer) = response.get("output_text").and_then(Value::as_str) {
        if !answer.trim().is_empty() {
            return answer.trim().to_string();
        }
    }
    response
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .filter_map(|item| item.get("content").and_then(Value::as_array))
        .flatten()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The page a DuckDuckGo result link leads to: its links go through a
/// redirect (`//duckduckgo.com/l/?uddg=<page>`). Advertisements and other
/// links back to the engine give `None`.
fn duckduckgo_target(href: &str) -> Option<String> {
    let absolute = match href.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None if href.starts_with('/') => format!("https://duckduckgo.com{href}"),
        None => href.to_string(),
    };
    let url = reqwest::Url::parse(&absolute).ok()?;
    let host = url.host_str()?;
    if host != "duckduckgo.com" && !host.ends_with(".duckduckgo.com") {
        return Some(absolute);
    }
    if url.path().trim_end_matches('/') != "/l" {
        return None;
    }
    url.query_pairs()
        .find(|(name, _)| name == "uddg")
        .map(|(_, target)| target.into_owned())
}

/// Parse DuckDuckGo's HTML results page.
fn parse_duckduckgo(body: &str, max_results: usize) -> Result<Vec<SearchResult>, String> {
    const TITLE: &str = "result__a\"";
    const SNIPPET: &str = "result__snippet";
    let inner = |from: &str| -> String {
        let Some(open) = from.find('>') else {
            return String::new();
        };
        let rest = &from[open + 1..];
        html_to_text(&rest[..rest.find("</a>").unwrap_or(rest.len())], false)
    };
    let mut entries = Vec::new();
    let mut rest = body;
    while let Some(position) = rest.find(TITLE) {
        let tag_start = rest[..position].rfind('<').unwrap_or(0);
        let after = &rest[position..];
        let next = after[TITLE.len()..]
            .find(TITLE)
            .map_or(after.len(), |next| next + TITLE.len());
        let block = &after[..next];
        let tag_end = block.find('>').unwrap_or(block.len());
        let tag = &rest[tag_start..position + tag_end];
        let target = attribute(tag, "href").and_then(|href| duckduckgo_target(&href));
        if let Some(url) = target {
            let snippet = block.find(SNIPPET).map(|at| inner(&block[at..]));
            entries.push(json!({
                "title": inner(block),
                "url": url,
                "snippet": snippet.unwrap_or_default(),
            }));
        }
        rest = &after[next..];
    }
    if entries.is_empty() && (body.contains("anomaly") || body.contains("challenge-form")) {
        return Err("DuckDuckGo refused the request (rate limit or challenge page)".into());
    }
    Ok(collect_results(&entries, max_results, |entry| {
        (
            text(entry, "title"),
            text(entry, "url"),
            text(entry, "snippet"),
        )
    }))
}

/// [`SearchBackend`] for the provider named in [`SearchConfig`]. The API
/// key is read from the configured environment variable on each request.
#[derive(Debug, Clone)]
pub struct ProviderBackend {
    config: SearchConfig,
}

impl ProviderBackend {
    /// Build the backend for a checked configuration.
    pub fn new(config: SearchConfig) -> Self {
        Self { config }
    }

    /// The provider this backend asks.
    pub fn provider(&self) -> SearchProvider {
        self.config.provider
    }

    /// The endpoint this backend asks.
    pub fn endpoint(&self) -> &str {
        &self.config.endpoint
    }

    fn api_key(&self) -> Result<Option<String>, String> {
        let provider = self.config.provider;
        let Some(name) = &self.config.api_key_env else {
            return Ok(None);
        };
        let key = std::env::var(name).unwrap_or_default();
        let key = key.trim();
        if key.is_empty() {
            if !provider.needs_api_key() {
                return Ok(None);
            }
            return Err(format!(
                "web_search provider '{}' needs an API key: environment variable {name} is not set",
                provider.as_str()
            ));
        }
        if key.chars().any(|c| c.is_control()) {
            return Err(format!(
                "the API key in environment variable {name} contains control characters"
            ));
        }
        Ok(Some(key.to_string()))
    }

    fn model(&self) -> String {
        self.config
            .model
            .clone()
            .or_else(|| self.config.provider.default_model().map(str::to_string))
            .unwrap_or_default()
    }
}

impl SearchBackend for ProviderBackend {
    fn request_url(&self, query: &str, max_results: usize) -> Result<String, String> {
        let with_query = |pairs: &[(&str, String)]| {
            let mut url = reqwest::Url::parse(&self.config.endpoint)
                .map_err(|_| "configured web_search endpoint is not a valid URL".to_string())?;
            for (name, value) in pairs {
                url.query_pairs_mut().append_pair(name, value);
            }
            Ok(url.to_string())
        };
        match self.config.provider {
            SearchProvider::Searxng => {
                SearxngBackend::new(self.config.endpoint.clone()).request_url(query, max_results)
            }
            SearchProvider::Brave => {
                with_query(&[("q", query.to_string()), ("count", max_results.to_string())])
            }
            SearchProvider::Duckduckgo => with_query(&[("q", query.to_string())]),
            SearchProvider::Tavily
            | SearchProvider::Exa
            | SearchProvider::Firecrawl
            | SearchProvider::Parallel
            | SearchProvider::Perplexity
            | SearchProvider::Keenable
            | SearchProvider::Openai
            | SearchProvider::Xai => Ok(self.config.endpoint.clone()),
        }
    }

    fn request(&self, query: &str, max_results: usize) -> Result<OutboundRequest, String> {
        let url = self.request_url(query, max_results)?;
        let key = self.api_key()?;
        let provider = self.config.provider;
        let mut request = OutboundRequest::get(url);
        if matches!(
            provider,
            SearchProvider::Searxng | SearchProvider::Duckduckgo
        ) {
            return Ok(request);
        }
        request
            .headers
            .push(("Accept".into(), "application/json".into()));
        let bearer = |request: &mut OutboundRequest| {
            if let Some(key) = &key {
                request
                    .headers
                    .push(("Authorization".into(), format!("Bearer {key}")));
            }
        };
        let key_header = |request: &mut OutboundRequest, name: &str| {
            if let Some(key) = &key {
                request.headers.push((name.into(), key.clone()));
            }
        };
        if provider != SearchProvider::Brave {
            request.method = WebMethod::Post;
        }
        match provider {
            SearchProvider::Searxng | SearchProvider::Duckduckgo => {}
            SearchProvider::Brave => key_header(&mut request, "X-Subscription-Token"),
            SearchProvider::Tavily => {
                bearer(&mut request);
                request.body = Some(json!({
                    "query": query,
                    "max_results": max_results,
                    "search_depth": "basic",
                    "include_answer": false,
                }));
            }
            SearchProvider::Exa => {
                key_header(&mut request, "x-api-key");
                request.body = Some(json!({
                    "query": query,
                    "numResults": max_results,
                    "contents": {"text": {"maxCharacters": MAX_SNIPPET_CHARS}},
                }));
            }
            SearchProvider::Firecrawl => {
                bearer(&mut request);
                request.body = Some(json!({"query": query, "limit": max_results}));
            }
            SearchProvider::Parallel => {
                key_header(&mut request, "x-api-key");
                request
                    .headers
                    .push(("parallel-beta".into(), PARALLEL_BETA.into()));
                request.body = Some(json!({
                    "objective": query,
                    "search_queries": [query],
                    "max_results": max_results,
                    "max_chars_per_result": MAX_SNIPPET_CHARS,
                }));
            }
            SearchProvider::Perplexity | SearchProvider::Keenable => {
                bearer(&mut request);
                request.body = Some(json!({"query": query, "max_results": max_results}));
            }
            SearchProvider::Openai | SearchProvider::Xai => {
                bearer(&mut request);
                request.body = Some(json!({
                    "model": self.model(),
                    "input": format!(
                        "Search the web for: {query}\n\nName the {max_results} most relevant pages, each with one sentence on what it says, and cite every page."
                    ),
                    "tools": [{"type": "web_search"}],
                }));
            }
        }
        if let Some(key) = key {
            request.secrets.push(key);
        }
        Ok(request)
    }

    fn parse(&self, body: &str, max_results: usize) -> Result<Vec<SearchResult>, String> {
        let provider = self.config.provider;
        match provider {
            SearchProvider::Searxng => {
                return SearxngBackend::new(self.config.endpoint.clone()).parse(body, max_results)
            }
            SearchProvider::Duckduckgo => return parse_duckduckgo(body, max_results),
            _ => {}
        }
        let parsed: Value = serde_json::from_str(body)
            .map_err(|_| "search provider did not return JSON".to_string())?;
        let plain = |pointer: &str, snippet: &[&str]| -> Result<Vec<SearchResult>, String> {
            Ok(collect_results(
                results_array(&parsed, pointer)?,
                max_results,
                |entry| {
                    let snippet = snippet
                        .iter()
                        .map(|name| text(entry, name))
                        .find(|candidate| !candidate.is_empty())
                        .unwrap_or_default();
                    (text(entry, "title"), text(entry, "url"), snippet)
                },
            ))
        };
        Ok(match provider {
            SearchProvider::Searxng | SearchProvider::Duckduckgo => Vec::new(),
            SearchProvider::Brave => {
                collect_results(
                    results_array(&parsed, "/web/results")?,
                    max_results,
                    |entry| {
                        let mut snippet = text(entry, "description");
                        if snippet.is_empty() {
                            snippet = entry
                                .pointer("/extra_snippets/0")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                        }
                        // Brave marks matches with <strong>; keep the text only.
                        (
                            html_to_text(&text(entry, "title"), false),
                            text(entry, "url"),
                            html_to_text(&snippet, false),
                        )
                    },
                )
            }
            SearchProvider::Tavily => plain("/results", &["content"])?,
            SearchProvider::Perplexity => plain("/results", &["snippet"])?,
            SearchProvider::Keenable => plain("/results", &["snippet", "description"])?,
            SearchProvider::Firecrawl => {
                // The current API nests web results under `data.web`; the
                // older one returned `data` as the list.
                let pointer = if parsed.pointer("/data").is_some_and(Value::is_array) {
                    "/data"
                } else {
                    "/data/web"
                };
                plain(pointer, &["description", "snippet", "markdown"])?
            }
            SearchProvider::Parallel => {
                collect_results(results_array(&parsed, "/results")?, max_results, |entry| {
                    (
                        text(entry, "title"),
                        text(entry, "url"),
                        joined(entry, "excerpts"),
                    )
                })
            }
            SearchProvider::Exa => {
                collect_results(results_array(&parsed, "/results")?, max_results, |entry| {
                    let snippet = [
                        joined(entry, "highlights"),
                        text(entry, "summary"),
                        text(entry, "text"),
                    ]
                    .into_iter()
                    .find(|candidate| !candidate.trim().is_empty())
                    .unwrap_or_default();
                    (text(entry, "title"), text(entry, "url"), snippet)
                })
            }
            SearchProvider::Openai | SearchProvider::Xai => {
                if parsed.get("error").is_some_and(|error| !error.is_null()) {
                    return Err("search provider reported an error".into());
                }
                collect_results(&citations(&parsed), max_results, |entry| {
                    (
                        text(entry, "title"),
                        text(entry, "url"),
                        text(entry, "snippet"),
                    )
                })
            }
        })
    }

    fn max_results(&self) -> usize {
        self.config.max_results
    }

    fn timeout(&self) -> std::time::Duration {
        self.config.timeout
    }
}

/// One HTTP response as seen by the web tools.
#[derive(Debug, Clone, Default)]
pub struct HttpReply {
    /// HTTP status code.
    pub status: u16,
    /// `Content-Type` header, when the transport exposes headers.
    pub content_type: Option<String>,
    /// `Location` header, when the transport exposes headers.
    pub location: Option<String>,
    /// Response body decoded as UTF-8 (lossily for direct transports).
    pub body: String,
}

/// Performs one policy-checked GET without following redirects.
#[async_trait::async_trait]
pub trait WebTransport: Send + Sync {
    /// GET `url`. Must fail when policy does not admit the destination.
    async fn get(&self, url: &str) -> Result<HttpReply, String>;

    /// Send `request`. Must fail when policy does not admit the destination.
    /// The default sends plain GETs through [`WebTransport::get`] and refuses
    /// anything with operator headers or a body.
    async fn send(&self, request: &OutboundRequest) -> Result<HttpReply, String> {
        if request.is_plain_get() {
            self.get(&request.url).await
        } else {
            Err("this transport cannot send requests with operator headers or a body".into())
        }
    }
}

pub(crate) fn validated_url(url: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "invalid network target".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err("network target scheme, credentials, or fragment denied".into());
    }
    Ok(parsed)
}

/// The broker's transport: each URL is admitted by the agent's sandbox
/// (allowlist, public-address and port rules) before it is requested.
///
/// - Confined sandboxes use the sandbox's own pinned-DNS HTTP primitive. That
///   primitive returns only a status and a body, so response headers
///   (`Content-Type`, `Location`) are unavailable there.
/// - `Trusted` sandboxes, and brokers without a sandbox manager, use a direct
///   client with redirects and ambient proxies disabled, like `http_get`.
pub(crate) struct SandboxTransport {
    pub manager: Option<Arc<dyn SandboxManager>>,
    pub sandbox: Option<(SandboxId, IsolationLevel)>,
}

#[async_trait::async_trait]
impl WebTransport for SandboxTransport {
    async fn get(&self, url: &str) -> Result<HttpReply, String> {
        let parsed = validated_url(url)?;
        if let (Some(manager), Some((sandbox, isolation))) = (&self.manager, &self.sandbox) {
            manager
                .intercept_action(*sandbox, &SandboxAction::NetworkAccess(url.to_string()))
                .map_err(|_| {
                    format!(
                        "destination '{}' is not admitted by the sandbox network policy",
                        parsed.host_str().unwrap_or("")
                    )
                })?;
            if *isolation != IsolationLevel::Trusted {
                let reply = manager
                    .execute_network(*sandbox, "get", &json!({ "url": url }))
                    .await
                    .map_err(|error| error.to_string())?;
                return Ok(HttpReply {
                    status: reply
                        .get("status")
                        .and_then(Value::as_u64)
                        .and_then(|status| u16::try_from(status).ok())
                        .unwrap_or(0),
                    content_type: None,
                    location: None,
                    body: reply
                        .get("body")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                });
            }
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|_| "network client unavailable".to_string())?;
        let mut response = client
            .get(parsed)
            .header("User-Agent", "Starlings/1.0")
            .send()
            .await
            .map_err(|_| "network request failed".to_string())?;
        let header = |name: reqwest::header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        };
        let status = response.status().as_u16();
        let content_type = header(reqwest::header::CONTENT_TYPE);
        let location = header(reqwest::header::LOCATION);
        let body = read_bounded(&mut response).await?;
        Ok(HttpReply {
            status,
            content_type,
            location,
            body,
        })
    }

    /// Requests with operator headers (an API key) or a body. The sandbox's
    /// own HTTP primitive deliberately accepts neither, because agents must
    /// not be able to attach credentials. These requests come from operator
    /// configuration only, so the transport makes them itself after the
    /// sandbox admits the destination, applying the same rules as the
    /// sandbox primitive in confined sandboxes: the address set is resolved
    /// once, every address must be public, and the connection is pinned to
    /// it. Redirects are never followed, so a key is only ever sent to the
    /// configured host.
    async fn send(&self, request: &OutboundRequest) -> Result<HttpReply, String> {
        if request.is_plain_get() {
            return self.get(&request.url).await;
        }
        let parsed = validated_url(&request.url)?;
        let host = parsed.host_str().unwrap_or("").to_string();
        let mut confined = false;
        if let (Some(manager), Some((sandbox, isolation))) = (&self.manager, &self.sandbox) {
            manager
                .intercept_action(*sandbox, &SandboxAction::NetworkAccess(request.url.clone()))
                .map_err(|_| {
                    format!("destination '{host}' is not admitted by the sandbox network policy")
                })?;
            confined = *isolation != IsolationLevel::Trusted;
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(std::time::Duration::from_secs(SEARCH_MAX_TIMEOUT_SECS));
        if confined {
            let port = parsed
                .port_or_known_default()
                .ok_or_else(|| "network port denied".to_string())?;
            let literal = host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .ok();
            let addresses: Vec<std::net::SocketAddr> = match literal {
                Some(ip) => vec![std::net::SocketAddr::new(ip, port)],
                None => tokio::net::lookup_host((host.as_str(), port))
                    .await
                    .map_err(|_| "network name resolution denied".to_string())?
                    .collect(),
            };
            if addresses.is_empty()
                || addresses
                    .iter()
                    .any(|address| !crate::sandbox::is_public_ip(address.ip()))
            {
                return Err("network name resolved to a denied address".into());
            }
            if literal.is_none() {
                builder = builder.resolve_to_addrs(&host, &addresses);
            }
        }
        let client = builder
            .build()
            .map_err(|_| "network client unavailable".to_string())?;
        let mut outgoing = match request.method {
            WebMethod::Get => client.get(parsed),
            WebMethod::Post => client.post(parsed),
        }
        .header("User-Agent", "Starlings/1.0");
        for (name, value) in &request.headers {
            outgoing = outgoing.header(name.as_str(), value.as_str());
        }
        if let Some(body) = &request.body {
            outgoing = outgoing.json(body);
        }
        // reqwest errors can include the URL but never header values; the
        // message is replaced anyway so nothing request-specific leaks.
        let mut response = outgoing
            .send()
            .await
            .map_err(|_| "network request failed".to_string())?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let body = read_bounded(&mut response).await?;
        Ok(HttpReply {
            status,
            content_type,
            location: None,
            body,
        })
    }
}

async fn read_bounded(response: &mut reqwest::Response) -> Result<String, String> {
    let limit = crate::sandbox::MAX_NETWORK_RESPONSE_BYTES;
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(format!("network response exceeded {limit} bytes"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "network response failed".to_string())?
    {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(format!("network response exceeded {limit} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn optional_usize(parameters: &Value, name: &str) -> Result<Option<usize>, String> {
    match parameters.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| format!("'{name}' must be a non-negative integer")),
    }
}

/// Reject parameters a tool does not declare, so a typo is reported rather
/// than silently ignored.
fn only_parameters(parameters: &Value, allowed: &[&str]) -> Result<(), String> {
    let object = parameters
        .as_object()
        .ok_or("tool parameters must be an object")?;
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(unknown) => Err(format!("unsupported parameter: {unknown}")),
        None => Ok(()),
    }
}

/// Validate a `web_search` request and return `(query, max_results)`.
pub fn search_request(parameters: &Value) -> Result<(String, usize), String> {
    only_parameters(parameters, &["query", "max_results"])?;
    let query = parameters
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|query| !query.is_empty() && query.len() <= MAX_QUERY_BYTES)
        .ok_or_else(|| {
            format!("'query' must be a non-empty string of at most {MAX_QUERY_BYTES} bytes")
        })?;
    let max_results = optional_usize(parameters, "max_results")?
        .unwrap_or(SEARCH_DEFAULT_RESULTS)
        .clamp(1, SEARCH_MAX_RESULTS);
    Ok((query.to_string(), max_results))
}

/// Run `web_search` through `backend` and `transport`.
///
/// Results are bounded ([`SEARCH_MAX_RESULTS`], [`MAX_TITLE_CHARS`],
/// [`MAX_RESULT_URL_BYTES`], 500-character snippets) and marked
/// [`UNTRUSTED_WEB_CONTENT`]. An API key the request carries is redacted from
/// results and errors; a provider's error body is never returned.
pub async fn search(
    backend: &dyn SearchBackend,
    transport: &dyn WebTransport,
    parameters: &Value,
) -> Result<Value, String> {
    let (query, requested) = search_request(parameters)?;
    let cap = backend.max_results().clamp(1, SEARCH_MAX_RESULTS);
    let max_results = match parameters.get("max_results") {
        None | Some(Value::Null) => SEARCH_DEFAULT_RESULTS.min(cap),
        Some(_) => requested.min(cap),
    };
    let request = backend.request(&query, max_results)?;
    let timeout = backend.timeout();
    let reply = tokio::time::timeout(timeout, transport.send(&request))
        .await
        .map_err(|_| {
            format!(
                "search provider did not answer within {} seconds",
                timeout.as_secs()
            )
        })?
        .map_err(|error| request.redact(&error))?;
    if !(200..300).contains(&reply.status) {
        let hint = match reply.status {
            401 | 403 => " (check the API key named by web_search.api_key_env)",
            429 => " (rate limited by the provider)",
            _ => "",
        };
        return Err(format!(
            "search endpoint returned HTTP status {}{hint}",
            reply.status
        ));
    }
    let mut results = backend
        .parse(&reply.body, max_results)
        .map_err(|error| request.redact(&error))?;
    for result in &mut results {
        result.title = request.redact(&result.title);
        result.url = request.redact(&result.url);
        result.snippet = request.redact(&result.snippet);
    }
    Ok(json!({
        "query": query,
        "result_count": results.len(),
        "results": results,
        "trust": UNTRUSTED_WEB_CONTENT,
    }))
}

/// Run `web_search` through the configured chain: the provider, then each
/// fallback while the one before failed or found nothing. A fresh cached
/// result is returned without a request (`"cached": true`). The result names
/// the provider that answered; the providers that failed before it are
/// listed under `fallback_from`.
///
/// Every attempt goes through `transport`, so a sandbox admits (or refuses)
/// each destination on its own. `scope` names the caller's sandbox: cached
/// results are only reused within it, so the cache never hands one sandbox
/// what another was admitted to read.
pub async fn search_chain(
    config: &WebToolsConfig,
    transport: &dyn WebTransport,
    scope: &str,
    parameters: &Value,
) -> Result<Value, String> {
    let (query, requested) = search_request(parameters)?;
    let backends = config.search_backends()?;
    let mut failures: Vec<(SearchProvider, String)> = Vec::new();
    let mut empty: Option<Value> = None;
    for backend in &backends {
        let provider = backend.provider();
        let key = format!(
            "search\n{scope}\n{}\n{}\n{query}\n{requested}\n{}",
            provider.as_str(),
            backend.endpoint(),
            backend.max_results()
        );
        if let Some(mut cached) = config.cached(&key) {
            cached["cached"] = json!(true);
            return Ok(cached);
        }
        match search(backend, transport, parameters).await {
            Ok(mut result) => {
                result["provider"] = json!(provider.as_str());
                if !failures.is_empty() {
                    result["fallback_from"] = failures
                        .iter()
                        .map(|(provider, error)| json!({"provider": provider.as_str(), "error": error}))
                        .collect();
                }
                if result["result_count"].as_u64().unwrap_or(0) > 0 {
                    config.remember(key, result.clone());
                    return Ok(result);
                }
                empty.get_or_insert(result);
            }
            Err(error) => failures.push((provider, error)),
        }
    }
    if let Some(result) = empty {
        return Ok(result);
    }
    let mut failures = failures.into_iter();
    let (_, first) = failures.next().unwrap_or((
        SearchProvider::Duckduckgo,
        "web_search has no provider".into(),
    ));
    let rest: Vec<String> = failures
        .map(|(provider, error)| format!("{}: {error}", provider.as_str()))
        .collect();
    Err(if rest.is_empty() {
        first
    } else {
        format!("{first} (fallback {})", rest.join("; "))
    })
}

/// [`fetch`] with the result cache of `config`: the same URL, size and
/// format within the cache lifetime is answered without a request
/// (`"cached": true`). Only 2xx answers are kept, and only for the same
/// `scope` (see [`search_chain`]).
pub async fn fetch_cached(
    config: &WebToolsConfig,
    transport: &dyn WebTransport,
    scope: &str,
    parameters: &Value,
) -> Result<Value, String> {
    let key = format!("fetch\n{scope}\n{parameters}");
    if let Some(mut cached) = config.cached(&key) {
        cached["cached"] = json!(true);
        return Ok(cached);
    }
    let result = fetch(transport, parameters).await?;
    let status = result["status"].as_u64().unwrap_or(0);
    if (200..300).contains(&status) {
        config.remember(key, result.clone());
    }
    Ok(result)
}

/// Run `web_fetch` through `transport`, following redirects one admitted hop
/// at a time.
pub async fn fetch(transport: &dyn WebTransport, parameters: &Value) -> Result<Value, String> {
    only_parameters(parameters, &["url", "max_bytes", "as"])?;
    let url = parameters
        .get("url")
        .and_then(Value::as_str)
        .ok_or("'url' must be a string")?;
    let format = match parameters.get("as") {
        None | Some(Value::Null) => "text",
        Some(Value::String(format)) if matches!(format.as_str(), "text" | "markdown" | "raw") => {
            format.as_str()
        }
        Some(_) => return Err("'as' must be one of \"text\", \"markdown\" or \"raw\"".into()),
    };
    let max_bytes = optional_usize(parameters, "max_bytes")?
        .unwrap_or(FETCH_DEFAULT_BYTES)
        .clamp(1, FETCH_MAX_BYTES);

    let mut current = validated_url(url)?;
    let mut redirects: Vec<String> = Vec::new();
    let mut redirect_not_followed = None;
    let reply = loop {
        let reply = transport.get(current.as_str()).await?;
        if !(300..400).contains(&reply.status) || reply.status == 304 {
            break reply;
        }
        let Some(location) = reply.location.as_deref() else {
            redirect_not_followed = Some(
                "the sandbox network backend does not expose the redirect target; fetch the new URL directly if it is allowlisted",
            );
            break reply;
        };
        if redirects.len() == MAX_REDIRECTS {
            return Err(format!("stopped after {MAX_REDIRECTS} redirects"));
        }
        let next = current
            .join(location)
            .map_err(|_| "redirect target is not a valid URL".to_string())
            .and_then(|next| validated_url(next.as_str()))
            .map_err(|error| format!("redirect denied: {error}"))?;
        redirects.push(next.to_string());
        // The next loop iteration asks the transport to admit this hop; a
        // host outside the allowlist ends the fetch with an error.
        current = next;
    };

    let is_html = match reply.content_type.as_deref() {
        Some(content_type) => content_type.to_ascii_lowercase().contains("html"),
        None => {
            let head = reply.body.trim_start().get(..64).unwrap_or(&reply.body);
            let head = head.to_ascii_lowercase();
            head.starts_with("<!doctype html") || head.starts_with("<html")
        }
    };
    let content = match (format, is_html) {
        ("text", true) => html_to_text(&reply.body, false),
        ("markdown", true) => html_to_text(&reply.body, true),
        _ => reply.body.clone(),
    };
    let total_bytes = content.len();
    let mut cut = max_bytes.min(total_bytes);
    while !content.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut result = json!({
        "url": url,
        "final_url": current.as_str(),
        "status": reply.status,
        "content_type": reply.content_type,
        "format": if is_html { format } else { "raw" },
        "content": &content[..cut],
        "bytes": cut,
        "total_bytes": total_bytes,
        "truncated": cut < total_bytes,
        "redirects": redirects,
        "trust": UNTRUSTED_WEB_CONTENT,
    });
    if let Some(note) = redirect_not_followed {
        result["redirect_not_followed"] = json!(note);
    }
    Ok(result)
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        decoded.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest[..rest.len().min(12)].find(';');
        let replacement = end.and_then(|end| {
            let entity = &rest[1..end];
            let character = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                    .and_then(char::from_u32),
            };
            character.map(|character| (character, end + 1))
        });
        match replacement {
            Some((character, consumed)) => {
                decoded.push(character);
                rest = &rest[consumed..];
            }
            None => {
                decoded.push('&');
                rest = &rest[1..];
            }
        }
    }
    decoded.push_str(rest);
    decoded
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let start = lower.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[start..];
    let value = match rest.chars().next()? {
        quote @ ('"' | '\'') => rest[1..].split(quote).next()?,
        _ => rest.split(|c: char| c.is_whitespace() || c == '>').next()?,
    };
    Some(decode_entities(value))
}

/// Convert HTML to readable text. Scripts, styles and markup are dropped and
/// block elements become line breaks. With `markdown`, headings, list items
/// and links keep a Markdown form.
pub fn html_to_text(html: &str, markdown: bool) -> String {
    let mut output = String::with_capacity(html.len() / 2);
    let mut rest = html;
    let mut link_targets: Vec<Option<String>> = Vec::new();
    let mut skip_until: Option<&'static str> = None;
    while !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            if skip_until.is_none() {
                output.push_str(&decode_entities(rest));
            }
            break;
        };
        if skip_until.is_none() {
            output.push_str(&decode_entities(&rest[..open]));
        }
        rest = &rest[open..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
            continue;
        }
        let Some(close) = rest.find('>') else { break };
        let tag = &rest[1..close];
        rest = &rest[close + 1..];
        let closing = tag.starts_with('/');
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if let Some(waiting) = skip_until {
            if closing && name == waiting {
                skip_until = None;
            }
            continue;
        }
        match name.as_str() {
            "script" | "style" | "head" | "noscript" | "template" | "svg" if !closing => {
                skip_until = Some(match name.as_str() {
                    "script" => "script",
                    "style" => "style",
                    "head" => "head",
                    "noscript" => "noscript",
                    "template" => "template",
                    _ => "svg",
                });
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                output.push_str("\n\n");
                if markdown && !closing {
                    let level = name[1..].parse::<usize>().unwrap_or(1);
                    output.push_str(&"#".repeat(level));
                    output.push(' ');
                }
            }
            "li" if !closing => output.push_str(if markdown { "\n- " } else { "\n" }),
            "br" | "tr" => output.push('\n'),
            "p" | "div" | "section" | "article" | "ul" | "ol" | "table" | "blockquote" | "pre"
            | "header" | "footer" | "main" | "nav" => output.push_str("\n\n"),
            "td" | "th" if closing => output.push(' '),
            "a" if markdown => {
                if closing {
                    if let Some(Some(target)) = link_targets.pop() {
                        output.push_str(&format!("]({target})"));
                    }
                } else {
                    let target = attribute(tag, "href").filter(|target| !target.is_empty());
                    if target.is_some() {
                        output.push('[');
                    }
                    link_targets.push(target);
                }
            }
            _ => {}
        }
    }
    // Collapse runs of spaces and blank lines.
    let mut clean = String::with_capacity(output.len());
    let mut blank_lines = 0;
    for line in output.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank_lines += 1;
            continue;
        }
        if !clean.is_empty() {
            clean.push_str(if blank_lines > 0 { "\n\n" } else { "\n" });
        }
        blank_lines = 0;
        clean.push_str(&line);
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_becomes_readable_text_and_markdown() {
        let html = "<html><head><title>T</title><style>p{}</style></head><body>\
            <h1>Title</h1><script>evil()</script><p>Hello &amp; <b>welcome</b>.</p>\
            <ul><li>one</li><li><a href=\"https://e.example/x?a=1&amp;b=2\">two</a></li></ul>\
            <!-- hidden --></body></html>";
        assert_eq!(
            html_to_text(html, false),
            "Title\n\nHello & welcome.\n\none\ntwo"
        );
        assert_eq!(
            html_to_text(html, true),
            "# Title\n\nHello & welcome.\n\n- one\n- [two](https://e.example/x?a=1&b=2)"
        );
    }

    #[test]
    fn entities_decode_without_panicking_on_junk() {
        assert_eq!(
            decode_entities("a &lt; b &#65; &#x42; &bogus; & c"),
            "a < b A B &bogus; & c"
        );
    }

    #[test]
    fn searxng_backend_builds_urls_and_parses_results() {
        let backend = SearxngBackend::new("https://s.example/search".into());
        assert_eq!(
            backend.request_url("rust & go", 5).unwrap(),
            "https://s.example/search?q=rust+%26+go&format=json"
        );
        let template = SearxngBackend::new("https://s.example/?q={query}&format=json".into());
        assert_eq!(
            template.request_url("a b", 5).unwrap(),
            "https://s.example/?q=a%20b&format=json"
        );
        let body = r#"{"results":[
            {"title":"One","url":"https://one.example","content":" first "},
            {"title":"No url"},
            {"title":"Two","url":"https://two.example","content":"second"}]}"#;
        let results = backend.parse(body, 1).unwrap();
        assert_eq!(
            results,
            vec![SearchResult {
                title: "One".into(),
                url: "https://one.example".into(),
                snippet: "first".into()
            }]
        );
        assert!(backend.parse("<html>", 5).is_err());
    }

    #[test]
    fn search_is_keyless_by_default_and_can_be_turned_off() {
        let config = WebToolsConfig::default();
        let chain = config.search_backends().unwrap();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].provider(), SearchProvider::Duckduckgo);
        assert_eq!(
            config.search_urls("a b", 5).unwrap(),
            ["https://html.duckduckgo.com/html/?q=a+b"]
        );
        assert_eq!(config.search_config(), None);

        config.set_keyless(false);
        assert!(config
            .search_backend()
            .unwrap_err()
            .contains("web_search_url"));
        config.set_search_url(Some("  ".into()));
        assert!(config.search_backend().is_err());
        config.set_search_url(Some("https://s.example/search".into()));
        assert_eq!(config.search_backends().unwrap().len(), 1);

        // With the keyless rescue on, it follows the configured provider.
        config.set_keyless(true);
        let providers: Vec<_> = config
            .search_backends()
            .unwrap()
            .iter()
            .map(ProviderBackend::provider)
            .collect();
        assert_eq!(
            providers,
            [SearchProvider::Searxng, SearchProvider::Duckduckgo]
        );
    }

    #[test]
    fn search_request_validation() {
        assert!(search_request(&json!({"query": ""})).is_err());
        assert!(search_request(&json!({"query": "x", "extra": 1})).is_err());
        assert_eq!(
            search_request(&json!({"query": " x ", "max_results": 500})).unwrap(),
            ("x".to_string(), SEARCH_MAX_RESULTS)
        );
    }

    /// Scripted transport: maps URLs to replies and records what was asked.
    struct Scripted {
        replies: std::collections::HashMap<String, HttpReply>,
        denied_hosts: Vec<String>,
        seen: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl WebTransport for Scripted {
        async fn get(&self, url: &str) -> Result<HttpReply, String> {
            self.seen.lock().unwrap().push(url.to_string());
            let host = reqwest::Url::parse(url)
                .unwrap()
                .host_str()
                .unwrap()
                .to_string();
            if self.denied_hosts.contains(&host) {
                return Err(format!("destination '{host}' is not admitted"));
            }
            self.replies
                .get(url)
                .cloned()
                .ok_or_else(|| "network request failed".to_string())
        }
    }

    fn scripted(replies: Vec<(&str, HttpReply)>, denied: &[&str]) -> Scripted {
        Scripted {
            replies: replies
                .into_iter()
                .map(|(url, reply)| (url.to_string(), reply))
                .collect(),
            denied_hosts: denied.iter().map(|host| host.to_string()).collect(),
            seen: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn redirect(to: &str) -> HttpReply {
        HttpReply {
            status: 302,
            location: Some(to.into()),
            ..HttpReply::default()
        }
    }

    #[tokio::test]
    async fn fetch_follows_admitted_redirects_and_marks_content_untrusted() {
        let transport = scripted(
            vec![
                ("https://a.example/start", redirect("/next")),
                (
                    "https://a.example/next",
                    HttpReply {
                        status: 200,
                        content_type: Some("text/html; charset=utf-8".into()),
                        location: None,
                        body: "<p>Hello</p><p>World</p>".into(),
                    },
                ),
            ],
            &[],
        );
        let result = fetch(&transport, &json!({"url": "https://a.example/start"}))
            .await
            .unwrap();
        assert_eq!(result["status"], 200);
        assert_eq!(result["final_url"], "https://a.example/next");
        assert_eq!(result["redirects"], json!(["https://a.example/next"]));
        assert_eq!(result["content"], "Hello\n\nWorld");
        assert_eq!(result["content_type"], "text/html; charset=utf-8");
        assert_eq!(result["trust"], UNTRUSTED_WEB_CONTENT);
        assert_eq!(result["truncated"], false);
    }

    #[tokio::test]
    async fn fetch_refuses_a_redirect_the_transport_does_not_admit() {
        let transport = scripted(
            vec![(
                "https://a.example/start",
                redirect("https://evil.example/x"),
            )],
            &["evil.example"],
        );
        let error = fetch(&transport, &json!({"url": "https://a.example/start"}))
            .await
            .unwrap_err();
        assert!(error.contains("evil.example"), "{error}");
        assert_eq!(
            *transport.seen.lock().unwrap(),
            vec!["https://a.example/start", "https://evil.example/x"]
        );

        let scheme = scripted(
            vec![("https://a.example/start", redirect("file:///etc/passwd"))],
            &[],
        );
        let error = fetch(&scheme, &json!({"url": "https://a.example/start"}))
            .await
            .unwrap_err();
        assert!(error.contains("redirect denied"), "{error}");
    }

    #[tokio::test]
    async fn fetch_caps_size_and_supports_raw_and_loops() {
        let page = HttpReply {
            status: 200,
            content_type: Some("text/plain".into()),
            location: None,
            body: "héllo wörld".into(),
        };
        let transport = scripted(vec![("https://a.example/t", page)], &[]);
        let result = fetch(
            &transport,
            &json!({"url": "https://a.example/t", "max_bytes": 2, "as": "markdown"}),
        )
        .await
        .unwrap();
        assert_eq!(result["content"], "h", "cut lands on a character boundary");
        assert_eq!(result["truncated"], true);
        assert_eq!(
            result["format"], "raw",
            "non-HTML content is returned as is"
        );
        assert!(fetch(
            &transport,
            &json!({"url": "https://a.example/t", "as": "pdf"})
        )
        .await
        .is_err());

        let looping = scripted(
            vec![("https://a.example/loop", redirect("https://a.example/loop"))],
            &[],
        );
        let error = fetch(&looping, &json!({"url": "https://a.example/loop"}))
            .await
            .unwrap_err();
        assert!(error.contains("redirects"), "{error}");
    }

    #[tokio::test]
    async fn fetch_reports_a_redirect_it_cannot_see_the_target_of() {
        let transport = scripted(
            vec![(
                "https://a.example/start",
                HttpReply {
                    status: 301,
                    ..HttpReply::default()
                },
            )],
            &[],
        );
        let result = fetch(&transport, &json!({"url": "https://a.example/start"}))
            .await
            .unwrap();
        assert_eq!(result["status"], 301);
        assert!(result["redirect_not_followed"].is_string());
    }

    #[tokio::test]
    async fn search_returns_typed_untrusted_results() {
        let backend = SearxngBackend::new("https://s.example/search".into());
        let transport = scripted(
            vec![(
                "https://s.example/search?q=starlings&format=json",
                HttpReply {
                    status: 200,
                    body: r#"{"results":[{"title":"T","url":"https://t.example","content":"S"}]}"#
                        .into(),
                    ..HttpReply::default()
                },
            )],
            &[],
        );
        let result = search(&backend, &transport, &json!({"query": "starlings"}))
            .await
            .unwrap();
        assert_eq!(result["result_count"], 1);
        assert_eq!(
            result["results"][0],
            json!({"title": "T", "url": "https://t.example", "snippet": "S"})
        );
        assert_eq!(result["trust"], UNTRUSTED_WEB_CONTENT);
    }

    // ---- search providers -------------------------------------------------

    /// Set a uniquely named environment variable holding a fake key.
    fn fake_key(label: &str) -> (String, String) {
        let name = format!(
            "STARLINGS_TEST_SEARCH_KEY_{}_{}",
            label.to_ascii_uppercase(),
            uuid::Uuid::new_v4().simple()
        );
        let key = format!("sk-{label}-{}", uuid::Uuid::new_v4().simple());
        std::env::set_var(&name, &key);
        (name, key)
    }

    fn provider(
        provider: SearchProvider,
        endpoint: &str,
        key_env: Option<&str>,
    ) -> ProviderBackend {
        ProviderBackend::new(
            WebSearchSettings {
                provider: Some(provider),
                endpoint: Some(endpoint.into()),
                api_key_env: key_env.map(str::to_string),
                timeout_secs: Some(5),
                ..Default::default()
            }
            .resolve()
            .unwrap(),
        )
    }

    fn direct() -> SandboxTransport {
        SandboxTransport {
            manager: None,
            sandbox: None,
        }
    }

    #[test]
    fn search_settings_are_checked() {
        let base = |provider| WebSearchSettings {
            provider: Some(provider),
            api_key_env: Some("BRAVE_API_KEY".into()),
            ..Default::default()
        };
        let brave = base(SearchProvider::Brave).resolve().unwrap();
        assert_eq!(
            brave.endpoint,
            "https://api.search.brave.com/res/v1/web/search"
        );
        assert_eq!(brave.max_results, SEARCH_MAX_RESULTS);
        assert_eq!(brave.timeout.as_secs(), SEARCH_DEFAULT_TIMEOUT_SECS);
        assert_eq!(
            base(SearchProvider::Tavily).resolve().unwrap().endpoint,
            "https://api.tavily.com/search"
        );
        assert_eq!(
            base(SearchProvider::Exa).resolve().unwrap().endpoint,
            "https://api.exa.ai/search"
        );

        let error = |settings: WebSearchSettings| settings.resolve().unwrap_err();
        // Without `api_key_env` the provider's usual variable is read.
        assert_eq!(
            WebSearchSettings {
                api_key_env: None,
                ..base(SearchProvider::Tavily)
            }
            .resolve()
            .unwrap()
            .api_key_env
            .as_deref(),
            Some("TAVILY_API_KEY")
        );
        for provider in SEARCH_PROVIDERS {
            let settings = WebSearchSettings {
                provider: Some(provider),
                endpoint: Some("https://p.example/search".into()),
                ..Default::default()
            };
            let config = settings.resolve().unwrap();
            assert_eq!(
                config.api_key_env.as_deref(),
                provider.default_key_env(),
                "{provider:?}"
            );
            assert_eq!(config.model.as_deref(), provider.default_model());
            let name: SearchProvider = serde_json::from_value(json!(provider.as_str())).unwrap();
            assert_eq!(name, provider);
        }
        assert!(error(WebSearchSettings {
            model: Some("m".into()),
            ..base(SearchProvider::Tavily)
        })
        .contains("model is not used"));
        assert!(error(WebSearchSettings {
            api_key_env: Some("NOT-A NAME".into()),
            ..base(SearchProvider::Exa)
        })
        .contains("environment variable name"));
        assert!(error(base(SearchProvider::Searxng)).contains("endpoint is required"));
        assert!(error(WebSearchSettings {
            endpoint: Some("https://s.example/search".into()),
            ..base(SearchProvider::Searxng)
        })
        .contains("not used"));
        assert!(error(WebSearchSettings {
            endpoint: Some("https://b.example/?q={query}".into()),
            ..base(SearchProvider::Brave)
        })
        .contains("{query}"));
        assert!(error(WebSearchSettings {
            endpoint: Some("ftp://b.example/".into()),
            ..base(SearchProvider::Brave)
        })
        .contains("http(s)"));
        assert!(error(WebSearchSettings {
            endpoint: Some("https://user:pw@b.example/".into()),
            ..base(SearchProvider::Brave)
        })
        .contains("credentials"));
        assert!(error(WebSearchSettings {
            max_results: Some(0),
            ..base(SearchProvider::Brave)
        })
        .contains("max_results"));
        assert!(error(WebSearchSettings {
            max_results: Some(21),
            ..base(SearchProvider::Brave)
        })
        .contains("max_results"));
        assert!(error(WebSearchSettings {
            timeout_secs: Some(0),
            ..base(SearchProvider::Brave)
        })
        .contains("timeout_secs"));
        assert!(error(WebSearchSettings {
            timeout_secs: Some(31),
            ..base(SearchProvider::Brave)
        })
        .contains("timeout_secs"));

        // The table and the shorthand together are ambiguous.
        assert!(resolve_search_config(
            Some(&base(SearchProvider::Brave)),
            Some("https://s.example/search")
        )
        .unwrap_err()
        .contains("not both"));
        // The shorthand still combines with a table that names no provider.
        let combined = resolve_search_plan(
            Some(&WebSearchSettings {
                keyless: Some(false),
                cache_ttl_secs: Some(0),
                ..Default::default()
            }),
            Some("https://s.example/search"),
        )
        .unwrap();
        assert_eq!(combined.chain().len(), 1);
        assert!(combined.cache_ttl.is_zero());
        let legacy = resolve_search_config(None, Some(" https://s.example/search "))
            .unwrap()
            .unwrap();
        assert_eq!(legacy.provider, SearchProvider::Searxng);
        assert_eq!(legacy.endpoint, "https://s.example/search");
        assert_eq!(resolve_search_config(None, Some("  ")).unwrap(), None);
        assert_eq!(resolve_search_config(None, None).unwrap(), None);

        // The table parses from TOML; unknown keys are rejected.
        let parsed: WebSearchSettings = toml::from_str(
            "provider = \"tavily\"\napi_key_env = \"TAVILY_API_KEY\"\nmax_results = 8\ntimeout_secs = 10\n",
        )
        .unwrap();
        assert_eq!(parsed.provider, Some(SearchProvider::Tavily));
        assert_eq!(parsed.max_results, Some(8));
        assert!(
            toml::from_str::<WebSearchSettings>("provider = \"tavily\"\napi_key = \"x\"\n")
                .is_err()
        );
        assert!(toml::from_str::<WebSearchSettings>("provider = \"bing\"\n").is_err());
    }

    #[test]
    fn outbound_request_debug_hides_header_values() {
        let (name, key) = fake_key("debug");
        let backend = provider(
            SearchProvider::Brave,
            "https://b.example/search",
            Some(&name),
        );
        let request = backend.request("q", 3).unwrap();
        assert!(!format!("{request:?}").contains(&key));
        assert!(!request.url.contains(&key));
        assert_eq!(request.redact(&format!("x{key}y")), "x[redacted]y");
    }

    #[tokio::test]
    async fn default_transport_send_refuses_operator_headers() {
        let transport = scripted(vec![], &[]);
        let mut request = OutboundRequest::get("https://s.example/".into());
        request.headers.push(("x-api-key".into(), "secret".into()));
        assert!(transport.send(&request).await.is_err());
        assert!(transport.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn brave_sends_the_subscription_token_and_parses_web_results() {
        use wiremock::matchers::{header, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let (name, key) = fake_key("brave");
        Mock::given(method("GET"))
            .and(path("/res/v1/web/search"))
            .and(query_param("q", "rust agents"))
            .and(query_param("count", "2"))
            .and(header("X-Subscription-Token", key.as_str()))
            .and(header("Accept", "application/json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "type": "search",
                "web": {"results": [
                    {"title": "<strong>Rust</strong> agents", "url": "https://one.example/",
                     "description": "Build <strong>agents</strong> &amp; tools", "age": "1 day"},
                    {"title": "Echo", "url": "https://two.example/", "description": "",
                     "extra_snippets": [format!("leaked {key}")]},
                    {"title": "Third", "url": "https://three.example/", "description": "c"}
                ]}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let backend = provider(
            SearchProvider::Brave,
            &format!("{}/res/v1/web/search", server.uri()),
            Some(&name),
        );
        let result = search(
            &backend,
            &direct(),
            &json!({"query": "rust agents", "max_results": 2}),
        )
        .await
        .unwrap();
        assert_eq!(result["trust"], UNTRUSTED_WEB_CONTENT);
        assert_eq!(result["result_count"], 2);
        assert_eq!(
            result["results"][0],
            json!({"title": "Rust agents", "url": "https://one.example/", "snippet": "Build agents & tools"})
        );
        assert_eq!(result["results"][1]["snippet"], "leaked [redacted]");
        assert!(!result.to_string().contains(&key));
    }

    #[tokio::test]
    async fn tavily_posts_json_with_a_bearer_key_and_parses_results() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let (name, key) = fake_key("tavily");
        Mock::given(method("POST"))
            .and(path("/search"))
            .and(header("Authorization", format!("Bearer {key}").as_str()))
            .and(header("Content-Type", "application/json"))
            .and(body_partial_json(json!({"query": "starlings", "max_results": 5})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "query": "starlings",
                "answer": null,
                "results": [
                    {"title": "Starlings", "url": "https://s.example/", "content": "  A bird.  ", "score": 0.9},
                    {"title": "No URL", "content": "dropped"}
                ],
                "response_time": 0.5
            })))
            .expect(1)
            .mount(&server)
            .await;
        let backend = provider(
            SearchProvider::Tavily,
            &format!("{}/search", server.uri()),
            Some(&name),
        );
        let result = search(&backend, &direct(), &json!({"query": "starlings"}))
            .await
            .unwrap();
        assert_eq!(result["result_count"], 1);
        assert_eq!(
            result["results"][0],
            json!({"title": "Starlings", "url": "https://s.example/", "snippet": "A bird."})
        );
        assert_eq!(result["trust"], UNTRUSTED_WEB_CONTENT);
        // The key is in a header, never in the body.
        let requests = server.received_requests().await.unwrap();
        assert!(!String::from_utf8_lossy(&requests[0].body).contains(&key));
    }

    #[tokio::test]
    async fn exa_posts_json_with_an_api_key_header_and_parses_tolerantly() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let (name, key) = fake_key("exa");
        Mock::given(method("POST"))
            .and(path("/search"))
            .and(header("x-api-key", key.as_str()))
            .and(body_partial_json(json!({"query": "kernels", "numResults": 3})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "requestId": "r",
                "results": [
                    {"id": "1", "title": null, "url": "https://a.example/", "highlights": ["one", "two"]},
                    {"id": "2", "title": "B", "url": "https://b.example/", "summary": "sum", "text": "long text"},
                    {"id": "3", "title": "C", "url": "https://c.example/", "text": "body\n text"}
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let backend = provider(
            SearchProvider::Exa,
            &format!("{}/search", server.uri()),
            Some(&name),
        );
        let result = search(
            &backend,
            &direct(),
            &json!({"query": "kernels", "max_results": 3}),
        )
        .await
        .unwrap();
        let snippets: Vec<&str> = result["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["snippet"].as_str().unwrap())
            .collect();
        assert_eq!(snippets, ["one … two", "sum", "body text"]);
        assert_eq!(result["results"][0]["title"], "");
        assert_eq!(result["trust"], UNTRUSTED_WEB_CONTENT);
    }

    #[tokio::test]
    async fn provider_errors_name_the_status_but_never_the_key_or_body() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let (name, key) = fake_key("errors");
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(json!({"detail": format!("invalid key {key}")})),
            )
            .mount(&server)
            .await;
        let backend = provider(
            SearchProvider::Tavily,
            &format!("{}/search", server.uri()),
            Some(&name),
        );
        let error = search(&backend, &direct(), &json!({"query": "x"}))
            .await
            .unwrap_err();
        assert!(
            error.contains("401") && error.contains("api_key_env"),
            "{error}"
        );
        assert!(
            !error.contains(&key) && !error.contains("invalid key"),
            "{error}"
        );

        // A missing key names the variable, and no request is made.
        let missing = format!(
            "STARLINGS_TEST_SEARCH_UNSET_{}",
            uuid::Uuid::new_v4().simple()
        );
        let unset = provider(
            SearchProvider::Exa,
            &format!("{}/search", server.uri()),
            Some(&missing),
        );
        let before = server.received_requests().await.unwrap().len();
        let error = search(&unset, &direct(), &json!({"query": "x"}))
            .await
            .unwrap_err();
        assert!(error.contains(&missing), "{error}");
        assert_eq!(server.received_requests().await.unwrap().len(), before);

        // Non-JSON and wrongly shaped bodies are reported, not passed through.
        let garbage = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!("<html>{key}</html>")))
            .mount(&garbage)
            .await;
        let brave = provider(
            SearchProvider::Brave,
            &format!("{}/s", garbage.uri()),
            Some(&name),
        );
        let error = search(&brave, &direct(), &json!({"query": "x"}))
            .await
            .unwrap_err();
        assert_eq!(error, "search provider did not return JSON");
        assert!(brave.parse(r#"{"web":{"results":"nope"}}"#, 5).is_err());
        assert!(brave.parse(r#"{"query":{}}"#, 5).unwrap().is_empty());
    }

    #[tokio::test]
    async fn provider_timeout_is_enforced() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"results": []}))
                    .set_delay(std::time::Duration::from_secs(3)),
            )
            .mount(&server)
            .await;
        let backend = ProviderBackend::new(
            WebSearchSettings {
                provider: Some(SearchProvider::Searxng),
                endpoint: Some(format!("{}/search", server.uri())),
                max_results: Some(2),
                timeout_secs: Some(1),
                ..Default::default()
            }
            .resolve()
            .unwrap(),
        );
        let error = search(&backend, &direct(), &json!({"query": "x"}))
            .await
            .unwrap_err();
        assert!(error.contains("within 1 seconds"), "{error}");
    }

    #[test]
    fn results_are_bounded_and_need_web_urls() {
        let backend = provider(
            SearchProvider::Tavily,
            "https://t.example/search",
            Some("UNUSED_KEY_ENV"),
        );
        let mut entries = vec![
            json!({"title": "js", "url": "javascript:alert(1)", "content": "x"}),
            json!({"title": "long", "url": format!("https://l.example/{}", "a".repeat(MAX_RESULT_URL_BYTES)), "content": "x"}),
        ];
        for index in 0..50 {
            entries.push(json!({
                "title": "T".repeat(5000),
                "url": format!("https://r{index}.example/"),
                "content": "S ".repeat(5000),
            }));
        }
        let body = json!({"results": entries}).to_string();
        let results = backend.parse(&body, SEARCH_MAX_RESULTS).unwrap();
        assert_eq!(results.len(), SEARCH_MAX_RESULTS);
        assert_eq!(results[0].url, "https://r0.example/");
        for result in &results {
            assert_eq!(result.title.chars().count(), MAX_TITLE_CHARS);
            assert!(result.snippet.chars().count() <= MAX_SNIPPET_CHARS);
        }
    }

    #[tokio::test]
    async fn operator_cap_limits_results_and_default_count() {
        let backend = ProviderBackend::new(
            WebSearchSettings {
                provider: Some(SearchProvider::Searxng),
                endpoint: Some("https://s.example/search".into()),
                max_results: Some(2),
                ..Default::default()
            }
            .resolve()
            .unwrap(),
        );
        let body = json!({"results": (0..10).map(|i| json!({"title": "t", "url": format!("https://{i}.example/"), "content": "c"})).collect::<Vec<_>>()}).to_string();
        let transport = scripted(
            vec![(
                "https://s.example/search?q=x&format=json",
                HttpReply {
                    status: 200,
                    body,
                    ..HttpReply::default()
                },
            )],
            &[],
        );
        for parameters in [
            json!({"query": "x"}),
            json!({"query": "x", "max_results": 20}),
        ] {
            let result = search(&backend, &transport, &parameters).await.unwrap();
            assert_eq!(result["result_count"], 2);
        }
    }

    // ---- more providers, the fallback chain and the cache -----------------

    const DUCKDUCKGO_PAGE: &str = r#"<html><body><div id="links" class="results">
      <div class="result results_links results_links_deep result--ad">
        <h2 class="result__title"><a rel="nofollow" class="result__a" href="https://duckduckgo.com/y.js?ad_domain=ads.example&amp;u3=x">Sponsored</a></h2>
        <a class="result__snippet" href="https://duckduckgo.com/y.js?x=1">Buy now</a>
      </div>
      <div class="result results_links results_links_deep web-result">
        <div class="links_main links_deep result__body">
          <h2 class="result__title">
            <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust%2Dlang.org%2Flearn%3Fa%3D1%26b%3D2&amp;rut=abc123">Rust <b>Programming</b> Language</a>
          </h2>
          <div class="result__extras"><a class="result__url" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust%2Dlang.org%2F&amp;rut=abc123">www.rust-lang.org</a></div>
          <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust%2Dlang.org%2F&amp;rut=abc123">A language empowering <b>everyone</b> &amp; more.</a>
        </div>
      </div>
      <div class="result results_links results_links_deep web-result">
        <h2 class="result__title"><a rel="nofollow" class="result__a" href="https://direct.example/page">Direct &#x27;link&#x27;</a></h2>
      </div>
    </div></body></html>"#;

    #[tokio::test]
    async fn duckduckgo_needs_no_key_and_decodes_its_redirect_links() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/html/"))
            .and(query_param("q", "rust lang"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(DUCKDUCKGO_PAGE, "text/html"))
            .expect(1)
            .mount(&server)
            .await;
        let backend = provider(
            SearchProvider::Duckduckgo,
            &format!("{}/html/", server.uri()),
            None,
        );
        let request = backend.request("rust lang", 5).unwrap();
        assert!(request.is_plain_get(), "every transport can send it");
        let result = search(&backend, &direct(), &json!({"query": "rust lang"}))
            .await
            .unwrap();
        assert_eq!(
            result["results"],
            json!([
                {"title": "Rust Programming Language",
                 "url": "https://www.rust-lang.org/learn?a=1&b=2",
                 "snippet": "A language empowering everyone & more."},
                {"title": "Direct 'link'", "url": "https://direct.example/page", "snippet": ""}
            ])
        );
        assert_eq!(result["trust"], UNTRUSTED_WEB_CONTENT);

        assert!(backend
            .parse("<html><div class=\"anomaly-modal\">bots</div></html>", 5)
            .unwrap_err()
            .contains("refused"));
        assert!(backend
            .parse(
                "<html><div class=\"no-results\">No results.</div></html>",
                5
            )
            .unwrap()
            .is_empty());
        assert_eq!(
            duckduckgo_target("/l/?uddg=https%3A%2F%2Fa.example%2F&rut=1").as_deref(),
            Some("https://a.example/")
        );
        assert_eq!(duckduckgo_target("//duckduckgo.com/y.js?u=1"), None);
    }

    #[tokio::test]
    async fn firecrawl_perplexity_and_parallel_post_json_and_parse_results() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let (name, key) = fake_key("posts");
        let bearer = format!("Bearer {key}");

        Mock::given(method("POST"))
            .and(path("/v2/search"))
            .and(header("Authorization", bearer.as_str()))
            .and(body_partial_json(json!({"query": "kernels", "limit": 2})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "data": {"web": [
                    {"url": "https://f1.example/", "title": "F1", "description": "first", "position": 1},
                    {"url": "https://f2.example/", "title": "F2", "description": "second"},
                    {"url": "https://f3.example/", "title": "F3", "description": "third"}
                ]}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let firecrawl = provider(
            SearchProvider::Firecrawl,
            &format!("{}/v2/search", server.uri()),
            Some(&name),
        );
        let result = search(
            &firecrawl,
            &direct(),
            &json!({"query": "kernels", "max_results": 2}),
        )
        .await
        .unwrap();
        assert_eq!(
            result["results"],
            json!([
                {"title": "F1", "url": "https://f1.example/", "snippet": "first"},
                {"title": "F2", "url": "https://f2.example/", "snippet": "second"}
            ])
        );
        // The older response shape: `data` is the list.
        let older = r#"{"success":true,"data":[{"url":"https://o.example/","title":"O","markdown":"body"}]}"#;
        assert_eq!(firecrawl.parse(older, 5).unwrap()[0].snippet, "body");

        Mock::given(method("POST"))
            .and(path("/search"))
            .and(header("Authorization", bearer.as_str()))
            .and(body_partial_json(json!({"query": "kernels", "max_results": 5})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": [
                    {"title": "P", "url": "https://p.example/", "snippet": "  pplx  ", "date": "2026-01-01"}
                ],
                "id": "x"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let perplexity = provider(
            SearchProvider::Perplexity,
            &format!("{}/search", server.uri()),
            Some(&name),
        );
        let result = search(&perplexity, &direct(), &json!({"query": "kernels"}))
            .await
            .unwrap();
        assert_eq!(
            result["results"],
            json!([{"title": "P", "url": "https://p.example/", "snippet": "pplx"}])
        );

        Mock::given(method("POST"))
            .and(path("/v1beta/search"))
            .and(header("x-api-key", key.as_str()))
            .and(header("parallel-beta", PARALLEL_BETA))
            .and(body_partial_json(json!({
                "objective": "kernels", "search_queries": ["kernels"], "max_results": 5
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "search_id": "s",
                "results": [
                    {"url": "https://l.example/", "title": "L", "excerpts": ["one", "two"]},
                    {"url": "https://m.example/", "title": null, "excerpts": []}
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let parallel = provider(
            SearchProvider::Parallel,
            &format!("{}/v1beta/search", server.uri()),
            Some(&name),
        );
        let result = search(&parallel, &direct(), &json!({"query": "kernels"}))
            .await
            .unwrap();
        assert_eq!(
            result["results"],
            json!([
                {"title": "L", "url": "https://l.example/", "snippet": "one … two"},
                {"title": "", "url": "https://m.example/", "snippet": ""}
            ])
        );
        assert!(!result.to_string().contains(&key));
    }

    #[tokio::test]
    async fn keenable_works_with_and_without_a_key() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/search"))
            .and(body_partial_json(json!({"query": "birds", "max_results": 3})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": [
                    {"url": "https://k.example/", "title": "K", "description": "desc"},
                    {"url": "https://k2.example/", "title": "K2", "snippet": "snip", "description": "no"}
                ]
            })))
            .mount(&server)
            .await;
        let endpoint = format!("{}/v1/search", server.uri());
        let unset = format!(
            "STARLINGS_TEST_KEENABLE_UNSET_{}",
            uuid::Uuid::new_v4().simple()
        );
        let anonymous = provider(SearchProvider::Keenable, &endpoint, Some(&unset));
        let request = anonymous.request("birds", 3).unwrap();
        assert!(request.secrets.is_empty());
        assert!(!request
            .headers
            .iter()
            .any(|(name, _)| name == "Authorization"));
        let result = search(
            &anonymous,
            &direct(),
            &json!({"query": "birds", "max_results": 3}),
        )
        .await
        .unwrap();
        assert_eq!(
            result["results"],
            json!([
                {"title": "K", "url": "https://k.example/", "snippet": "desc"},
                {"title": "K2", "url": "https://k2.example/", "snippet": "snip"}
            ])
        );

        let (name, key) = fake_key("keenable");
        let keyed = provider(SearchProvider::Keenable, &endpoint, Some(&name));
        let request = keyed.request("birds", 3).unwrap();
        assert!(request
            .headers
            .contains(&("Authorization".to_string(), format!("Bearer {key}"))));
        let _ = header("Authorization", "unused");
        assert_eq!(request.secrets, vec![key]);
    }

    #[tokio::test]
    async fn openai_and_xai_search_through_the_responses_api_and_return_citations() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let (name, key) = fake_key("responses");
        let answer = "Starlings flock in murmurations. They roost together at dusk.";
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .and(header("Authorization", format!("Bearer {key}").as_str()))
            .and(body_partial_json(json!({
                "model": "gpt-5-mini", "tools": [{"type": "web_search"}]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "resp_1",
                "output": [
                    {"type": "web_search_call", "id": "ws_1", "status": "completed"},
                    {"type": "message", "role": "assistant", "content": [{
                        "type": "output_text",
                        "text": answer,
                        "annotations": [
                            {"type": "url_citation", "url": "https://birds.example/murmuration",
                             "title": "Murmurations", "start_index": 32, "end_index": 33},
                            {"type": "url_citation", "url": "https://birds.example/murmuration",
                             "title": "again", "start_index": 40, "end_index": 41},
                            {"type": "file_citation", "file_id": "f"},
                            {"type": "url_citation", "url": "https://roost.example/",
                             "title": "Roosting", "start_index": 61, "end_index": 61}
                        ]
                    }]}
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let openai = provider(
            SearchProvider::Openai,
            &format!("{}/v1/responses", server.uri()),
            Some(&name),
        );
        let result = search(&openai, &direct(), &json!({"query": "starlings"}))
            .await
            .unwrap();
        assert_eq!(
            result["results"],
            json!([
                {"title": "Murmurations", "url": "https://birds.example/murmuration",
                 "snippet": "Starlings flock in murmurations."},
                {"title": "Roosting", "url": "https://roost.example/",
                 "snippet": answer}
            ])
        );
        let sent: Value =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        assert!(sent["input"].as_str().unwrap().contains("starlings"));

        // xAI: the configured model, and a plain `citations` list.
        let xai = ProviderBackend::new(
            WebSearchSettings {
                provider: Some(SearchProvider::Xai),
                endpoint: Some("https://x.example/v1/responses".into()),
                api_key_env: Some(name),
                model: Some("grok-test".into()),
                ..Default::default()
            }
            .resolve()
            .unwrap(),
        );
        let request = xai.request("starlings", 4).unwrap();
        assert_eq!(request.method, WebMethod::Post);
        let body = request.body.unwrap();
        assert_eq!(body["model"], "grok-test");
        assert_eq!(body["tools"], json!([{"type": "web_search"}]));
        let reply = json!({
            "output": [{"type": "message", "content": [{"type": "output_text", "text": "Found two."}]}],
            "citations": ["https://x.example/a", "https://x.example/b", "not a url"]
        });
        let results = xai.parse(&reply.to_string(), 5).unwrap();
        assert_eq!(
            results.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
            ["https://x.example/a", "https://x.example/b"]
        );
        assert_eq!(response_text(&reply), "Found two.");
        assert!(xai
            .parse(r#"{"error":{"message":"bad model"}}"#, 5)
            .is_err());
    }

    fn searxng_config(endpoint: &str) -> SearchConfig {
        WebSearchSettings {
            provider: Some(SearchProvider::Searxng),
            endpoint: Some(endpoint.into()),
            ..Default::default()
        }
        .resolve()
        .unwrap()
    }

    fn page(body: &str) -> HttpReply {
        HttpReply {
            status: 200,
            body: body.into(),
            ..HttpReply::default()
        }
    }

    const ONE_HIT: &str = r#"{"results":[{"title":"T","url":"https://t.example","content":"S"}]}"#;

    #[tokio::test]
    async fn fallback_chain_is_tried_in_order_when_a_provider_fails_or_finds_nothing() {
        let config = WebToolsConfig::default();
        config.set_search(Some(searxng_config("https://down.example/search")));
        config.set_fallback(Some(vec![
            searxng_config("https://empty.example/search"),
            searxng_config("https://up.example/search"),
        ]));
        let transport = scripted(
            vec![
                (
                    "https://empty.example/search?q=x&format=json",
                    page(r#"{"results":[]}"#),
                ),
                ("https://up.example/search?q=x&format=json", page(ONE_HIT)),
            ],
            &[],
        );
        let result = search_chain(&config, &transport, "a", &json!({"query": "x"}))
            .await
            .unwrap();
        assert_eq!(result["result_count"], 1);
        assert_eq!(result["provider"], "searxng");
        assert_eq!(
            result["fallback_from"],
            json!([{"provider": "searxng", "error": "network request failed"}])
        );
        assert_eq!(
            *transport.seen.lock().unwrap(),
            [
                "https://down.example/search?q=x&format=json",
                "https://empty.example/search?q=x&format=json",
                "https://up.example/search?q=x&format=json"
            ]
        );

        // Nothing found anywhere is an empty result, not an error.
        config.set_fallback(Some(vec![searxng_config("https://empty.example/search")]));
        config.set_search(Some(searxng_config("https://empty.example/search?x=1")));
        let none = scripted(
            vec![
                (
                    "https://empty.example/search?x=1&q=x&format=json",
                    page(r#"{"results":[]}"#),
                ),
                (
                    "https://empty.example/search?q=x&format=json",
                    page(r#"{"results":[]}"#),
                ),
            ],
            &[],
        );
        let result = search_chain(&config, &none, "a", &json!({"query": "x"}))
            .await
            .unwrap();
        assert_eq!(result["result_count"], 0);
        assert_eq!(none.seen.lock().unwrap().len(), 2);

        // Every provider failing reports each of them.
        config.set_search(Some(searxng_config("https://down.example/search")));
        config.set_fallback(None);
        let dead = scripted(vec![], &["html.duckduckgo.com"]);
        let error = search_chain(&config, &dead, "a", &json!({"query": "x"}))
            .await
            .unwrap_err();
        assert!(
            error.starts_with("network request failed (fallback duckduckgo: destination"),
            "{error}"
        );
        // With the rescue off the provider's own error is returned.
        config.set_fallback(Some(Vec::new()));
        let error = search_chain(&config, &dead, "a", &json!({"query": "x"}))
            .await
            .unwrap_err();
        assert_eq!(error, "network request failed");
        // A bad request is refused before any provider is asked.
        assert!(search_chain(&config, &dead, "a", &json!({"query": ""}))
            .await
            .is_err());
        assert_eq!(dead.seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn the_table_sets_the_keyless_default_the_fallback_chain_and_the_cache() {
        let plan = |table: &str| toml::from_str::<WebSearchSettings>(table).unwrap().plan();
        let names = |plan: &SearchPlan| -> Vec<&'static str> {
            plan.chain()
                .iter()
                .map(|config| config.provider.as_str())
                .collect()
        };
        let default = plan("").unwrap();
        assert_eq!(default, SearchPlan::default());
        assert_eq!(names(&default), ["duckduckgo"]);
        assert!(names(&plan("keyless = false").unwrap()).is_empty());
        assert_eq!(
            names(&plan("provider = \"brave\"").unwrap()),
            ["brave", "duckduckgo"]
        );
        assert_eq!(
            names(&plan("provider = \"brave\"\nkeyless = false").unwrap()),
            ["brave"]
        );
        assert_eq!(
            names(&plan("provider = \"brave\"\nfallback = []").unwrap()),
            ["brave"]
        );
        let chained = plan(
            "provider = \"tavily\"\nfallback = [\"exa\", \"ddg\", \"tavily\"]\nmax_results = 7\ncache_ttl_secs = 0\ncache_max_entries = 9\n",
        )
        .unwrap();
        assert_eq!(names(&chained), ["tavily", "exa", "duckduckgo"]);
        assert!(chained.chain().iter().all(|config| config.max_results == 7));
        assert_eq!(
            chained.chain()[1].api_key_env.as_deref(),
            Some("EXA_API_KEY")
        );
        assert!(chained.cache_ttl.is_zero());
        assert_eq!(chained.cache_max_entries, 9);

        assert!(plan("fallback = [\"searxng\"]")
            .unwrap_err()
            .contains("no public endpoint"));
        assert!(plan("endpoint = \"https://s.example/\"")
            .unwrap_err()
            .contains("need web_search.provider"));
        assert!(plan("cache_ttl_secs = 90000")
            .unwrap_err()
            .contains("cache_ttl_secs"));
        assert!(plan("cache_max_entries = 0")
            .unwrap_err()
            .contains("cache_max_entries"));
        assert!(plan("max_results = 0").unwrap_err().contains("max_results"));
    }

    #[test]
    fn cache_entries_expire_and_the_oldest_is_evicted() {
        let ttl = std::time::Duration::from_secs(10);
        let start = std::time::Instant::now();
        let at = |secs| start + std::time::Duration::from_secs(secs);
        let mut cache = ResultCache::default();
        cache.put("a".into(), json!(1), ttl, 2, at(0));
        cache.put("b".into(), json!(2), ttl, 2, at(1));
        assert_eq!(cache.get("a", ttl, at(9)), Some(json!(1)));
        assert_eq!(cache.get("a", ttl, at(10)), None, "expired");
        assert!(!cache.entries.contains_key("a"));
        cache.put("a".into(), json!(3), ttl, 2, at(2));
        cache.put("c".into(), json!(4), ttl, 2, at(3));
        assert_eq!(cache.get("b", ttl, at(3)), None, "the oldest made room");
        assert_eq!(cache.get("a", ttl, at(3)), Some(json!(3)));
        assert_eq!(cache.get("c", ttl, at(3)), Some(json!(4)));
        // Expired entries go first.
        cache.put("d".into(), json!(5), ttl, 2, at(12));
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.get("c", ttl, at(12)), Some(json!(4)));
        cache.put("e".into(), json!(6), std::time::Duration::ZERO, 2, at(12));
        assert!(
            !cache.entries.contains_key("e"),
            "a zero lifetime keeps nothing"
        );
    }

    #[tokio::test]
    async fn search_and_fetch_results_are_reused_within_one_scope() {
        let config = WebToolsConfig::default();
        config.set_keyless(false);
        config.set_search(Some(searxng_config("https://s.example/search")));
        let transport = scripted(
            vec![
                ("https://s.example/search?q=x&format=json", page(ONE_HIT)),
                (
                    "https://a.example/p",
                    HttpReply {
                        status: 200,
                        content_type: Some("text/html".into()),
                        location: None,
                        body: "<p>Hello</p>".into(),
                    },
                ),
                (
                    "https://a.example/missing",
                    HttpReply {
                        status: 404,
                        ..HttpReply::default()
                    },
                ),
            ],
            &[],
        );
        let seen = || transport.seen.lock().unwrap().len();
        let first = search_chain(&config, &transport, "a", &json!({"query": "x"}))
            .await
            .unwrap();
        assert!(first.get("cached").is_none());
        let again = search_chain(&config, &transport, "a", &json!({"query": "x"}))
            .await
            .unwrap();
        assert_eq!(again["cached"], true);
        assert_eq!(again["results"], first["results"]);
        assert_eq!(seen(), 1);
        // Another sandbox, another result count: asked again.
        search_chain(&config, &transport, "b", &json!({"query": "x"}))
            .await
            .unwrap();
        search_chain(
            &config,
            &transport,
            "a",
            &json!({"query": "x", "max_results": 1}),
        )
        .await
        .unwrap();
        assert_eq!(seen(), 3);

        let request = json!({"url": "https://a.example/p"});
        let fetched = fetch_cached(&config, &transport, "a", &request)
            .await
            .unwrap();
        assert!(fetched.get("cached").is_none());
        let again = fetch_cached(&config, &transport, "a", &request)
            .await
            .unwrap();
        assert_eq!(again["cached"], true);
        assert_eq!(again["content"], "Hello");
        assert_eq!(seen(), 4);
        // Failures are not kept.
        let missing = json!({"url": "https://a.example/missing"});
        fetch_cached(&config, &transport, "a", &missing)
            .await
            .unwrap();
        fetch_cached(&config, &transport, "a", &missing)
            .await
            .unwrap();
        assert_eq!(seen(), 6);

        // A zero lifetime turns the cache off and drops what it held.
        config.set_cache(std::time::Duration::ZERO, 16);
        search_chain(&config, &transport, "a", &json!({"query": "x"}))
            .await
            .unwrap();
        fetch_cached(&config, &transport, "a", &request)
            .await
            .unwrap();
        assert_eq!(seen(), 8);
    }
}
