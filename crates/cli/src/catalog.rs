//! The model catalog: context windows, output limits and list prices of
//! models that neither a built-in hint nor the provider's own listing
//! describes.
//!
//! Three sources, first match wins: `[model_catalog.overrides]` in the
//! configuration, a few built-in list prices, and the downloaded catalog (a
//! models.dev `api.json`, or a mirror in that format) kept in
//! `model_catalog.json` beside the configuration. The download happens only
//! in `starlings models --refresh`, and in `starlings models` and
//! `starlings setup` when the copy is older than `ttl_hours`: never when a
//! session starts.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

use kernel::config::provider_ext::{ModelCatalogSettings, ModelOverride};
use kernel::config::Config;
use serde::{Deserialize, Serialize};

/// What the catalog knows about one model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CatalogModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<bool>,
    /// USD per million tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_price: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_price: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_price: Option<f64>,
}

impl From<&ModelOverride> for CatalogModel {
    fn from(value: &ModelOverride) -> Self {
        Self {
            context_window: value.context_window,
            max_output_tokens: value.max_output_tokens,
            vision: value.vision,
            tool_calls: value.tool_calls,
            input_price: value.input_price,
            output_price: value.output_price,
            cached_price: value.cached_price,
        }
    }
}

/// List prices (USD per million input, output and cached input tokens) of
/// default models of the provider presets, lower case. A provider may charge
/// differently; a configured price always wins.
const STATIC_PRICES: &[(&str, f64, f64, f64)] = &[
    ("gpt-5.6-sol", 5.0, 30.0, 0.5),
    ("gpt-5.6-terra", 2.5, 15.0, 0.25),
    ("gpt-5.6-luna", 1.0, 6.0, 0.1),
    ("gpt-4.1-mini", 0.4, 1.6, 0.1),
    ("gpt-4.1", 2.0, 8.0, 0.5),
    ("gpt-4o-mini", 0.15, 0.6, 0.075),
    ("gpt-4o", 2.5, 10.0, 1.25),
    ("deepseek-flash", 0.15, 0.6, 0.003),
    ("deepseek-v4-flash", 0.15, 0.6, 0.003),
    ("deepseek-v4-pro", 0.66, 1.98, 0.022),
    ("gemini-3.8-flash", 0.75, 3.75, 0.075),
    ("gemini-3.7-flash", 0.75, 3.75, 0.075),
    ("gemini-2.5-flash", 0.15, 0.6, 0.015),
    ("minimax-m2.7", 0.3, 1.2, 0.3),
    ("minimax-m3", 0.3, 1.2, 0.06),
    ("gpt-oss-120b", 0.15, 0.6, 0.015),
    ("gpt-oss-20b", 0.07, 0.3, 0.035),
    ("nova-pro", 0.8, 3.2, 0.8),
    ("nova-lite", 0.06, 0.24, 0.06),
    ("nova-micro", 0.035, 0.14, 0.035),
];

/// Our provider id for a catalog provider id, where they differ.
const PROVIDER_IDS: &[(&str, &str)] = &[
    ("gemini", "google"),
    ("together", "togetherai"),
    ("fireworks", "fireworks-ai"),
    ("bedrock", "amazon-bedrock"),
    ("vertex", "google-vertex"),
    ("ai-gateway", "vercel"),
    ("moonshot", "moonshotai"),
    ("moonshot-cn", "moonshotai-cn"),
    ("nebius-token-factory", "nebius"),
    ("azure-openai", "azure"),
    ("azure-foundry", "azure"),
    ("opencode-zen", "opencode"),
    ("zai", "zai"),
];

#[derive(Default)]
struct Loaded {
    overrides: BTreeMap<String, CatalogModel>,
    /// `provider/model` (catalog provider ids) to its entry.
    downloaded: Option<BTreeMap<String, CatalogModel>>,
    enabled: bool,
}

fn loaded() -> &'static RwLock<Loaded> {
    static LOADED: OnceLock<RwLock<Loaded>> = OnceLock::new();
    LOADED.get_or_init(RwLock::default)
}

/// The downloaded catalog: `model_catalog.json` beside the configuration.
pub fn cache_path() -> PathBuf {
    kernel::config::config_file_path().with_file_name("model_catalog.json")
}

/// The models in a models.dev document, keyed `provider/model`.
pub fn parse(document: &serde_json::Value) -> Result<BTreeMap<String, CatalogModel>, String> {
    let providers = document
        .as_object()
        .ok_or("the catalog is not a JSON object")?;
    let mut models = BTreeMap::new();
    for (provider, entry) in providers {
        let Some(listed) = entry["models"].as_object() else {
            continue;
        };
        for (id, model) in listed {
            let number = |value: &serde_json::Value| {
                value.as_u64().and_then(|value| u32::try_from(value).ok())
            };
            models.insert(
                format!("{provider}/{id}"),
                CatalogModel {
                    context_window: number(&model["limit"]["context"]).filter(|size| *size > 0),
                    max_output_tokens: number(&model["limit"]["output"]).filter(|size| *size > 0),
                    vision: model["attachment"].as_bool(),
                    tool_calls: model["tool_call"].as_bool(),
                    input_price: model["cost"]["input"].as_f64(),
                    output_price: model["cost"]["output"].as_f64(),
                    cached_price: model["cost"]["cache_read"].as_f64(),
                },
            );
        }
    }
    if models.is_empty() {
        return Err("the catalog lists no models".into());
    }
    Ok(models)
}

/// Use `config`'s overrides and, when enabled, the downloaded copy for the
/// lookups of this process.
pub fn install(config: &Config) {
    let mut state = loaded()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.overrides = config
        .model_catalog
        .overrides
        .iter()
        .map(|(model, value)| (model.to_ascii_lowercase(), value.into()))
        .collect();
    state.enabled = config.model_catalog.enabled;
    state.downloaded = None;
}

fn downloaded() -> BTreeMap<String, CatalogModel> {
    std::fs::read_to_string(cache_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn static_price(model: &str) -> Option<CatalogModel> {
    STATIC_PRICES
        .iter()
        .filter(|(name, ..)| model.contains(name))
        .max_by_key(|(name, ..)| name.len())
        .map(|(_, input, output, cached)| CatalogModel {
            input_price: Some(*input),
            output_price: Some(*output),
            cached_price: Some(*cached),
            ..CatalogModel::default()
        })
}

fn find_downloaded(
    models: &BTreeMap<String, CatalogModel>,
    provider: &str,
    model: &str,
) -> Option<CatalogModel> {
    let catalog_provider = PROVIDER_IDS
        .iter()
        .find(|(ours, _)| *ours == provider)
        .map_or(provider, |(_, theirs)| theirs);
    if let Some(found) = models.get(&format!("{catalog_provider}/{model}")) {
        return Some(found.clone());
    }
    // A gateway's `vendor/model` under the vendor, then the model anywhere.
    if let Some(found) = models.get(model) {
        return Some(found.clone());
    }
    let bare = model.rsplit('/').next().unwrap_or(model);
    models
        .iter()
        .find(|(key, _)| key.split_once('/').is_some_and(|(_, id)| id == bare))
        .map(|(_, found)| found.clone())
}

/// What is known about `model` of `provider`: an override, else the
/// downloaded entry with a built-in list price filling in a missing one.
pub fn lookup(provider: &str, model: &str) -> Option<CatalogModel> {
    if model.is_empty() {
        return None;
    }
    let lower = model.to_ascii_lowercase();
    {
        let state = loaded()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(found) = state.overrides.get(&lower) {
            return Some(found.clone());
        }
        if state.enabled && state.downloaded.is_none() {
            drop(state);
            let models = downloaded();
            loaded()
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .downloaded = Some(models);
        }
    }
    let state = loaded()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let found = state
        .downloaded
        .as_ref()
        .filter(|_| state.enabled)
        .and_then(|models| find_downloaded(models, provider, model));
    match (found, static_price(&lower)) {
        (Some(mut found), Some(price)) if found.input_price.is_none() => {
            found.input_price = price.input_price;
            found.output_price = price.output_price;
            found.cached_price = price.cached_price;
            Some(found)
        }
        (Some(found), _) => Some(found),
        (None, price) => price,
    }
}

/// The list price of `model` on any provider, for a cost estimate.
pub fn price(model: &str) -> Option<crate::pricing::Price> {
    let found = lookup("", model)?;
    let input = found.input_price?;
    Some(crate::pricing::Price {
        input,
        output: found.output_price.unwrap_or(input),
        cached: found.cached_price.unwrap_or(input),
    })
}

/// True when the downloaded copy is missing or older than `ttl_hours`
/// (0 never is).
pub fn is_stale(settings: &ModelCatalogSettings) -> bool {
    if !settings.enabled || settings.ttl_hours == 0 {
        return false;
    }
    std::fs::metadata(cache_path())
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_none_or(|age| age > Duration::from_secs(settings.ttl_hours * 3600))
}

/// Download the catalog and keep it. Returns the number of models.
pub async fn refresh(settings: &ModelCatalogSettings) -> Result<usize, String> {
    let response = reqwest::Client::new()
        .get(&settings.url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|error| format!("cannot download the model catalog: {}", error.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "the model catalog answered HTTP {}",
            response.status()
        ));
    }
    let document: serde_json::Value = response
        .json()
        .await
        .map_err(|error| format!("the model catalog is not JSON: {}", error.without_url()))?;
    let models = parse(&document)?;
    let path = cache_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_vec(&models).map_err(|error| error.to_string())?;
    let partial = path.with_extension("json.part");
    std::fs::write(&partial, text)
        .and_then(|()| std::fs::rename(&partial, &path))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    loaded()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .downloaded = Some(models.clone());
    Ok(models.len())
}

/// Capability values the catalog adds for `config`'s model where the
/// configuration sets none: explicit overrides always, the downloaded
/// window only for a model whose family the built-in hints do not know.
pub fn capability_overrides(config: &Config) -> kernel::connector::CapabilityOverrides {
    let mut overrides = config.provider.capabilities.clone();
    let model = &config.default_model;
    let explicit = config
        .model_catalog
        .overrides
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(model))
        .map(|(_, value)| CatalogModel::from(value));
    let hinted = adapters::hosted_presets::family_context_window(model).is_some();
    let found = match explicit {
        Some(found) => found,
        None if hinted => return overrides,
        None => match lookup(&config.llm_provider, model) {
            Some(found) => CatalogModel {
                // A downloaded entry only fills in sizes.
                vision: None,
                tool_calls: None,
                ..found
            },
            None => return overrides,
        },
    };
    overrides.context_window = overrides.context_window.or(found.context_window);
    overrides.max_output_tokens = overrides.max_output_tokens.or(found.max_output_tokens);
    overrides.vision = overrides.vision.or(found.vision);
    overrides.tool_calls = overrides.tool_calls.or(found.tool_calls);
    overrides
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> serde_json::Value {
        serde_json::json!({
            "moonshotai": {"models": {"kimi-new": {
                "limit": {"context": 300000, "output": 32000},
                "cost": {"input": 0.6, "output": 2.5, "cache_read": 0.15},
                "attachment": true, "tool_call": true
            }}},
            "togetherai": {"models": {"vendor/Open-Model": {
                "limit": {"context": 64000, "output": 0}
            }}},
            "empty": {"name": "no models"}
        })
    }

    #[test]
    fn the_catalog_document_is_read_by_provider_and_model() {
        let models = parse(&document()).unwrap();
        assert_eq!(models.len(), 2);
        let kimi = &models["moonshotai/kimi-new"];
        assert_eq!(kimi.context_window, Some(300_000));
        assert_eq!(kimi.cached_price, Some(0.15));
        assert_eq!(
            models["togetherai/vendor/Open-Model"].max_output_tokens,
            None
        );
        assert!(parse(&serde_json::json!([])).is_err());
        assert!(parse(&serde_json::json!({"x": {}})).is_err());

        // Our provider id, a bare model id on another provider, a miss.
        assert_eq!(
            find_downloaded(&models, "moonshot", "kimi-new")
                .unwrap()
                .input_price,
            Some(0.6)
        );
        assert!(find_downloaded(&models, "openrouter", "moonshotai/kimi-new").is_some());
        assert!(find_downloaded(&models, "together", "vendor/Open-Model").is_some());
        assert!(find_downloaded(&models, "openai", "gpt-unlisted").is_none());
    }

    #[test]
    fn overrides_win_and_a_static_price_is_found_by_the_longest_name() {
        let _guard = crate::test_env::lock();
        let mut config = Config {
            llm_provider: "openai-compatible".into(),
            default_model: "House-Model".into(),
            ..Config::default()
        };
        config.model_catalog.enabled = false;
        config.model_catalog.overrides.insert(
            "house-model".into(),
            ModelOverride {
                context_window: Some(48_000),
                input_price: Some(1.5),
                output_price: Some(4.5),
                vision: Some(true),
                ..ModelOverride::default()
            },
        );
        install(&config);
        assert_eq!(
            lookup("any", "House-Model").unwrap().context_window,
            Some(48_000)
        );
        let price = price("house-model").unwrap();
        assert_eq!((price.input, price.output, price.cached), (1.5, 4.5, 1.5));
        assert_eq!(price_of("openai/gpt-4o-mini"), Some(0.15));
        assert_eq!(
            price_of("accounts/fireworks/models/gpt-oss-120b"),
            Some(0.15)
        );
        assert_eq!(price_of("unknown-model"), None);

        let overrides = capability_overrides(&config);
        assert_eq!(overrides.context_window, Some(48_000));
        assert_eq!(overrides.vision, Some(true));
        // A configured value is kept.
        config.provider.capabilities.context_window = Some(8_192);
        assert_eq!(capability_overrides(&config).context_window, Some(8_192));
        install(&Config::default());
    }

    fn price_of(model: &str) -> Option<f64> {
        price(model).map(|price| price.input)
    }

    // The environment lock is held for the whole test, awaits included.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_refresh_downloads_validates_and_keeps_the_catalog() {
        let _guard = crate::test_env::lock();
        let home = tempfile::tempdir().unwrap();
        std::env::set_var(
            kernel::config::CONFIG_PATH_ENV,
            home.path().join("config.toml"),
        );
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/api.json"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(document()))
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::path("/bad.json"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        let mut settings = ModelCatalogSettings {
            url: format!("{}/api.json", server.uri()),
            ..ModelCatalogSettings::default()
        };
        assert!(is_stale(&settings), "no copy yet");
        assert_eq!(refresh(&settings).await.unwrap(), 2);
        assert!(!is_stale(&settings));
        let mut config = Config {
            model_catalog: settings.clone(),
            ..Config::default()
        };
        install(&config);
        assert_eq!(
            lookup("moonshot", "kimi-new").unwrap().context_window,
            Some(300_000)
        );
        config.llm_provider = "moonshot".into();
        config.default_model = "kimi-new".into();
        // `kimi` is a hinted family: the hint, not the download, sizes it.
        assert_eq!(capability_overrides(&config).context_window, None);
        config.llm_provider = "together".into();
        config.default_model = "vendor/Open-Model".into();
        assert_eq!(capability_overrides(&config).context_window, Some(64_000));

        // A document without models leaves the good copy in place.
        settings.url = format!("{}/bad.json", server.uri());
        assert!(refresh(&settings).await.is_err());
        assert!(cache_path().exists());
        settings.ttl_hours = 0;
        assert!(!is_stale(&settings));
        install(&Config::default());
    }
}
