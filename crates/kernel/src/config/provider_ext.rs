//! Configuration of named providers, provider sign-in, mixtures of agents,
//! the model catalog and local model files. The kernel only carries these
//! tables; the clients act on them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// `[providers.NAME]`: a provider of your own, selected with
/// `llm_provider = "NAME"`, `PROVIDER:MODEL` or a `[[fallback]]` entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NamedProvider {
    /// The built-in provider it is a configuration of. Empty means
    /// `openai-compatible`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// Endpoint address, including any `/v1` suffix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Environment variable that holds the key. Without one, the key
    /// `starlings auth add NAME` stored is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    /// Model used when none is named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `chat` or `responses`, as `[provider] api`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
    /// Extra request headers.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Extra request body fields.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_body: BTreeMap<String, serde_json::Value>,
    /// Capability values of its models.
    pub capabilities: crate::connector::CapabilityOverrides,
}

/// `[auth.providers.NAME]`: the OAuth endpoints of a sign-in provider,
/// replacing or adding to the built-in entries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OAuthProviderSettings {
    /// `pkce` (authorization code with PKCE), `device` (device flow),
    /// `user_code` (a device-style flow bound with PKCE) or `key_exchange`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow: Option<String>,
    /// The OAuth client id registered for this installation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Environment variable holding the client secret, for providers that
    /// issue one to installed applications.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret_env: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
    /// Device authorization endpoint (`device` flow).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_url: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    /// The `llm_provider` the token signs in to. Defaults to the entry's
    /// name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Fixed loopback port of the redirect address, for providers that
    /// register one. 0 or unset picks a free port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_port: Option<u16>,
    /// Bind the device flow with PKCE (a challenge with the device request,
    /// the verifier with each poll), for servers that require it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_pkce: Option<bool>,
    /// Path of the redirect address; `/callback` when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_path: Option<String>,
    /// Marks a sign-in with a consumer subscription account, which needs
    /// `[auth] subscription_sign_in = true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription: Option<bool>,
}

/// `[auth]`: provider sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthSettings {
    /// Allow sign-in with a consumer subscription account (a ChatGPT or
    /// Claude account and similar). Off by default: the provider's terms
    /// may not allow use from a third-party client, so turning this on is
    /// the operator's decision. See `docs/AUTH.md`.
    pub subscription_sign_in: bool,
    /// Use the sign-in another agent tool left on this machine. Off by
    /// default, for the same reason as `subscription_sign_in`, which it
    /// also needs.
    pub adopt_external_logins: bool,
    /// Refresh an access token this many seconds before it expires.
    pub refresh_margin_secs: u64,
    /// Open the sign-in page in the browser; when false the address is
    /// only printed.
    #[serde(default = "default_true")]
    pub open_browser: bool,
    /// Seconds to wait for the browser or device sign-in to finish. 0
    /// waits without limit.
    pub timeout_secs: u64,
    /// Sign-in providers by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, OAuthProviderSettings>,
}

impl Default for AuthSettings {
    fn default() -> Self {
        Self {
            subscription_sign_in: false,
            adopt_external_logins: false,
            refresh_margin_secs: 300,
            open_browser: true,
            timeout_secs: 0,
            providers: BTreeMap::new(),
        }
    }
}

/// `[moa.presets.NAME]`: the models of one mixture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MoaPreset {
    /// Models that each answer the prompt: `MODEL` of the configured
    /// provider or `PROVIDER:MODEL`.
    pub references: Vec<String>,
    /// Model that writes the final answer from theirs. Unset, the
    /// conversation's own model does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aggregator: Option<String>,
    /// System prompt of the reference models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_prompt: Option<String>,
    /// Instruction placed before the reference answers for the aggregator.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aggregator_prompt: Option<String>,
}

/// `[moa]`: mixtures of agents (`/moa`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MoaSettings {
    pub enabled: bool,
    /// Preset `/moa PROMPT` uses when none is named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_preset: Option<String>,
    /// What is removed from reference answers: nothing (`off`), from what
    /// is shown and saved (`display`), or also from what the aggregator
    /// reads (`full`). Removed: secrets, e-mail addresses, phone numbers.
    pub privacy_filter: String,
    /// Save each run under `<data_dir>/moa/`.
    pub save_traces: bool,
    /// Output-token limit of each reference answer. Unset, the provider's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_max_output_tokens: Option<u32>,
    /// Seconds one reference model may take. 0 is no limit.
    pub reference_timeout_secs: u64,
    /// Reference answers needed to go on; fewer ends the run.
    pub min_references: usize,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub presets: BTreeMap<String, MoaPreset>,
}

impl Default for MoaSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            default_preset: None,
            privacy_filter: "off".into(),
            save_traces: true,
            reference_max_output_tokens: None,
            reference_timeout_secs: 0,
            min_references: 1,
            presets: BTreeMap::new(),
        }
    }
}

impl MoaSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(
            self.privacy_filter.as_str(),
            "" | "off" | "display" | "full"
        ) {
            return Err("[moa] privacy_filter must be off, display or full".into());
        }
        for (name, preset) in &self.presets {
            if preset
                .references
                .iter()
                .all(|model| model.trim().is_empty())
            {
                return Err(format!(
                    "[moa.presets.{name}] needs at least one reference model"
                ));
            }
        }
        Ok(())
    }
}

/// `[model_catalog.overrides."MODEL"]`: what you know about a model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<bool>,
    /// USD per million input tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_price: Option<f64>,
    /// USD per million output tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_price: Option<f64>,
    /// USD per million cached input tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_price: Option<f64>,
}

/// `[model_catalog]`: context windows, limits and list prices of models
/// the built-in hints and the provider's own listing do not describe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelCatalogSettings {
    /// Use the downloaded catalog. `starlings models --refresh` downloads
    /// it; nothing is downloaded when a session starts.
    pub enabled: bool,
    /// Where the catalog is downloaded from (a models.dev `api.json`, or a
    /// mirror in the same format).
    pub url: String,
    /// Hours after which `starlings models` and `starlings setup` download
    /// it again. 0 never does on its own.
    pub ttl_hours: u64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, ModelOverride>,
}

/// The public model catalog.
pub const DEFAULT_MODEL_CATALOG_URL: &str = "https://models.dev/api.json";

impl Default for ModelCatalogSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            url: DEFAULT_MODEL_CATALOG_URL.into(),
            ttl_hours: 24,
            overrides: BTreeMap::new(),
        }
    }
}

/// `[local_models]`: model files `starlings local` downloads and serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocalModelSettings {
    /// Where model files are kept. Unset, `<data_dir>/models`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Model hub files are downloaded from.
    pub hub_url: String,
    /// Program that serves a model file with an OpenAI-compatible API, and
    /// its leading arguments. `starlings local run` adds the model and port.
    pub server_command: Vec<String>,
    /// Port the server listens on.
    pub port: u16,
    /// Context size the server is started with. 0 leaves it to the server.
    pub context_size: u32,
}

impl Default for LocalModelSettings {
    fn default() -> Self {
        Self {
            dir: None,
            hub_url: "https://huggingface.co".into(),
            server_command: vec!["llama-server".into()],
            port: 8080,
            context_size: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrouter_response_cache_and_coding_score_floor() {
        let routing: crate::config::OpenRouterRouting = toml::from_str(
            "response_cache = true\nresponse_cache_ttl = 300\nmin_coding_score = 0.65\n",
        )
        .unwrap();
        assert_eq!(
            routing.request_headers(),
            vec![
                ("X-OpenRouter-Cache".to_string(), "true".to_string()),
                ("X-OpenRouter-Cache-TTL".to_string(), "300".to_string()),
            ]
        );
        assert_eq!(
            routing.request_fields()["plugins"],
            serde_json::json!([{"id": "pareto-router", "min_coding_score": 0.65}])
        );
        assert!(crate::config::OpenRouterRouting::default()
            .request_headers()
            .is_empty());
    }

    #[test]
    fn subscription_sign_in_and_external_logins_are_off_by_default() {
        let auth = AuthSettings::default();
        assert!(!auth.subscription_sign_in);
        assert!(!auth.adopt_external_logins);
        assert!(MoaSettings::default().enabled);
        assert!(ModelCatalogSettings::default().enabled);
    }

    #[test]
    fn the_tables_parse_and_a_preset_without_references_is_refused() {
        let moa: MoaSettings = toml::from_str(
            "default_preset = \"pair\"\nprivacy_filter = \"display\"\n\
             [presets.pair]\nreferences = [\"a\", \"groq:b\"]\naggregator = \"c\"\n",
        )
        .unwrap();
        assert_eq!(moa.presets["pair"].references.len(), 2);
        moa.validate().unwrap();
        let empty: MoaSettings = toml::from_str("[presets.none]\nreferences = []\n").unwrap();
        assert!(empty.validate().is_err());
        let named: NamedProvider = toml::from_str(
            "base_url = \"https://models.example.test/v1\"\nmodel = \"m\"\n\
             [headers]\nx-team = \"a\"\n[extra_body]\ntop_k = 4\n",
        )
        .unwrap();
        assert_eq!(named.headers["x-team"], "a");
        assert_eq!(named.extra_body["top_k"], 4);
    }
}
