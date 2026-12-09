//! LLM provider registration shared by the interactive `starlings` CLI and the
//! `starlings-server` syscall daemon. Reads `config.llm_provider` (and the matching
//! API-key/env vars) and registers the corresponding `LlmProviderAdapter` with
//! the kernel connector, so `SendMessage` syscalls reach a real backend.

use std::sync::Arc;

use adapters::anthropic::{AnthropicAdapter, BedrockAuth, VertexToken};
use adapters::azure_openai::AzureOpenAiAdapter;
use adapters::deepseek::DeepseekAdapter;
use adapters::gemini::GeminiAdapter;
use adapters::groq::GroqAdapter;
use adapters::huggingface::HuggingFaceAdapter;
use adapters::local::LocalLlmAdapter;
use adapters::openai::OpenAiAdapter;
use adapters::openai_compatible::{hosted_preset, OpenAiCompatibleAdapter};
use adapters::vllm::VllmAdapter;
use kernel::config::Config;
use kernel::connector::LlmProviderAdapter;
use kernel::AgentKernelImpl;

/// Register the LLM provider selected by `config.llm_provider` with the kernel,
/// together with its `[provider]` tool-offering settings and capability
/// overrides. A no-op for an unknown provider or a missing API key, so a
/// keyless boot still serves the non-LLM syscalls.
pub fn register_providers(kernel: &AgentKernelImpl, config: &Config) {
    let Some(adapter) = provider_from_config(config) else {
        return;
    };
    let id = adapter.id().clone();
    crate::catalog::install(config);
    adapters::rate_limits::persist_to(crate::usage_cmd::rate_limit_path(config));
    kernel
        .connector
        .set_tool_settings(&id, config.provider.tool_settings());
    kernel
        .connector
        .set_capability_overrides(&id, crate::catalog::capability_overrides(config));
    if kernel.register_provider(adapter).is_ok() {
        report_tool_tier(kernel, &id);
        register_fallbacks(kernel, config, &id);
    }
}

/// Id under which the `index`-th (from 1) `[[fallback]]` entry is
/// registered.
pub fn fallback_id(index: usize) -> String {
    format!("fallback-{index}")
}

/// Register the `[[fallback]]` chain behind `primary`: each entry backs up
/// the one before it. An entry that cannot be built (no key) is skipped
/// with a warning. Returns the ids registered, in order.
pub fn register_fallbacks(
    kernel: &AgentKernelImpl,
    config: &Config,
    primary: &kernel::ProviderId,
) -> Vec<String> {
    let mut previous = primary.clone();
    let mut chain = Vec::new();
    for (index, entry) in config.fallback.iter().enumerate() {
        let id = fallback_id(index + 1);
        match register_role_provider(
            kernel,
            config,
            &id,
            Some(&entry.provider),
            Some(entry.model.as_deref().unwrap_or("")),
            entry.base_url.as_deref(),
        ) {
            Ok(id) => {
                kernel.connector.set_backup(&previous, &id);
                previous = id.clone();
                chain.push(id);
            }
            Err(error) => tracing::warn!(fallback = index + 1, %error, "fallback skipped"),
        }
    }
    chain
}

/// `config` serving `[[fallback]]` entry `entry`: another provider keeps
/// none of the configured one's settings.
pub fn fallback_config(config: &Config, entry: &kernel::config::FallbackSettings) -> Config {
    let mut fallback = config.clone();
    if entry.provider != config.llm_provider {
        fallback.provider = kernel::config::ProviderSettings::default();
    }
    fallback.llm_provider = entry.provider.clone();
    fallback.default_model = entry.model.clone().unwrap_or_default();
    if entry.base_url.is_some() {
        fallback.provider.base_url = entry.base_url.clone();
    }
    crate::credentials::hydrate(&mut fallback);
    fallback
}

/// Register the provider for one role of a flock (`id`, for example
/// `flock-lead`): `provider` serving `model` at `base_url`, each defaulting to
/// the configured one. Returns the provider id agents of that role run on:
/// the configured provider's own when nothing differs.
pub fn register_role_provider(
    kernel: &AgentKernelImpl,
    config: &Config,
    id: &str,
    provider: Option<&str>,
    model: Option<&str>,
    base_url: Option<&str>,
) -> Result<String, String> {
    if provider.is_none() && model.is_none() && base_url.is_none() {
        return Ok(config.llm_provider.clone());
    }
    let role = config_for_model(config, provider, model, base_url);
    let adapter = provider_from_config(&role).ok_or_else(|| {
        format!(
            "provider '{}' for {id} could not be set up: check its API key or endpoint (docs/PROVIDERS.md)",
            role.llm_provider
        )
    })?;
    let id: kernel::ProviderId = id.to_string();
    kernel
        .connector
        .set_tool_settings(&id, role.provider.tool_settings());
    kernel
        .register_provider(Arc::new(RenamedAdapter {
            id: id.clone(),
            inner: adapter,
        }))
        .map_err(|error| error.to_string())?;
    Ok(id)
}

/// `config` serving `model` of `provider` at `base_url`, each defaulting
/// to the configured one. Another provider keeps only the tool-offering
/// settings: the configured provider's describe its own endpoint and keys.
pub fn config_for_model(
    config: &Config,
    provider: Option<&str>,
    model: Option<&str>,
    base_url: Option<&str>,
) -> Config {
    let mut role = config.clone();
    role.fallback.clear();
    if let Some(provider) = provider.filter(|provider| *provider != config.llm_provider) {
        role.llm_provider = provider.to_string();
        // The configured provider's settings describe its own endpoint,
        // keys and model.
        role.provider = kernel::config::ProviderSettings {
            tool_mode: role.provider.tool_mode,
            max_offered_tools: role.provider.max_offered_tools,
            core_tools: role.provider.core_tools.clone(),
            context_bytes_per_token: role.provider.context_bytes_per_token,
            prompt_caching: role.provider.prompt_caching,
            ..Default::default()
        };
        role.default_model = String::new();
    }
    if let Some(model) = model.filter(|model| !model.is_empty()) {
        role.default_model = model.to_string();
    }
    if let Some(base_url) = base_url {
        role.provider.base_url = Some(base_url.to_string());
    }
    role
}

/// Register the smaller model named by `[models] auxiliary` as provider
/// [`AUXILIARY_PROVIDER_ID`](kernel::config::AUXILIARY_PROVIDER_ID): the
/// configured provider, its endpoint and key, serving that model. The
/// kernel then serves budget-stop summaries from it, and the orchestrator
/// its triage. A no-op without an auxiliary model or when the provider
/// cannot be built; the main model then serves everything.
pub fn register_auxiliary_model(kernel: &AgentKernelImpl, config: &Config) {
    let Some(spec) = config.models.auxiliary() else {
        return;
    };
    if let (Some(_), _) = split_model_spec(spec) {
        // Another provider: registered as a role under the auxiliary id.
        if let Some(id) = register_task_model(kernel, config, "auxiliary") {
            kernel.set_auxiliary_provider(Some(id));
        }
        return;
    }
    let model = spec;
    let mut auxiliary = config.clone();
    auxiliary.default_model = model.to_string();
    // The main model's capability overrides describe the main model.
    auxiliary.provider.capabilities = kernel::connector::CapabilityOverrides::default();
    let Some(adapter) = provider_from_config(&auxiliary) else {
        tracing::warn!(
            provider = %config.llm_provider,
            "the auxiliary model could not be set up; the main model serves everything"
        );
        return;
    };
    let id: kernel::ProviderId = kernel::config::AUXILIARY_PROVIDER_ID.to_string();
    kernel
        .connector
        .set_tool_settings(&id, config.provider.tool_settings());
    if kernel
        .register_provider(Arc::new(RenamedAdapter {
            id: id.clone(),
            inner: adapter,
        }))
        .is_ok()
    {
        kernel.set_auxiliary_provider(Some(id));
    }
}

/// Split a `[models]` value into its provider (when it names a known one
/// before a colon) and model. `qwen3:8b` is a model; `groq:llama-3.3-70b`
/// names the provider.
pub fn split_model_spec(spec: &str) -> (Option<&str>, &str) {
    match spec.split_once(':') {
        Some((provider, model)) if known_provider(provider).is_some() => (Some(provider), model),
        _ => (None, spec),
    }
}

/// [`split_model_spec`] that also knows the `[providers.NAME]` of `config`.
pub fn split_model_spec_in<'a>(config: &Config, spec: &'a str) -> (Option<&'a str>, &'a str) {
    match spec.split_once(':') {
        Some((provider, model)) if config.providers.contains_key(provider) => {
            (Some(provider), model)
        }
        _ => split_model_spec(spec),
    }
}

/// Register the model `[models]` names for `task` under the id `task`
/// (`compaction`, `subagent`, ...). `None` when none is named or it cannot
/// be built (then the agent's own model serves, with a warning).
pub fn register_task_model(
    kernel: &AgentKernelImpl,
    config: &Config,
    task: &str,
) -> Option<kernel::ProviderId> {
    let spec = config.models.task(task)?;
    let (provider, model) = split_model_spec_in(config, spec);
    match register_role_provider(kernel, config, task, provider, Some(model), None) {
        Ok(id) => Some(id),
        Err(error) => {
            tracing::warn!(task, %error, "the model for this task could not be set up; the main model serves it");
            None
        }
    }
}

/// Register every per-task model of `[models]` and route its task to it:
/// the auxiliary model (memory and skill reviews, triage, budget-stop
/// summaries), compaction summaries and sub-agents. Flock roles are read by
/// `starlings flock run`.
pub fn register_task_models(kernel: &AgentKernelImpl, config: &Config) {
    register_auxiliary_model(kernel, config);
    kernel.set_compaction_provider(register_task_model(kernel, config, "compaction"));
    kernel.set_subagent_provider(register_task_model(kernel, config, "subagent"));
    // The other tasks are looked up by name where they run; the approval
    // screen and the orchestrator find theirs by id.
    for task in [
        "review", "title", "approval", "triage", "verifier", "mcp", "vision",
    ] {
        let provider = register_task_model(kernel, config, task);
        match task {
            "mcp" if provider.is_some() => kernel.set_default_sampling_provider(provider.clone()),
            "vision" => kernel.connector.set_vision_provider(provider.clone()),
            _ => {}
        }
        kernel.set_task_provider(task, provider);
    }
}

/// A provider registered under another id, so a second model (or a second
/// provider) can be selected by provider id.
struct RenamedAdapter {
    id: kernel::ProviderId,
    inner: Arc<dyn LlmProviderAdapter>,
}

#[async_trait::async_trait]
impl LlmProviderAdapter for RenamedAdapter {
    fn id(&self) -> &kernel::ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn provider_type(&self) -> kernel::connector::ProviderType {
        self.inner.provider_type()
    }
    async fn is_available(&self) -> bool {
        self.inner.is_available().await
    }
    async fn create_session(
        &self,
    ) -> Result<Box<dyn kernel::connector::LlmSession>, kernel::ConnectorError> {
        self.inner.create_session().await
    }
    fn max_provider_attempts(&self) -> u32 {
        self.inner.max_provider_attempts()
    }
    fn capabilities(&self) -> kernel::connector::ProviderCapabilities {
        self.inner.capabilities()
    }
    async fn list_models(
        &self,
    ) -> Result<Vec<kernel::connector::ModelInfo>, kernel::ConnectorError> {
        self.inner.list_models().await
    }
    async fn unavailability_hint(&self) -> Option<String> {
        self.inner.unavailability_hint().await
    }
    fn sends_image_attachments(&self) -> bool {
        self.inner.sends_image_attachments()
    }
    async fn model_info(&self, model_id: &str) -> kernel::connector::ModelInfo {
        self.inner.model_info(model_id).await
    }
    fn translate_to_provider(&self, msg: &kernel::connector::StandardMessage) -> serde_json::Value {
        self.inner.translate_to_provider(msg)
    }
    fn translate_from_provider(
        &self,
        value: &serde_json::Value,
    ) -> Option<kernel::connector::StandardMessage> {
        self.inner.translate_from_provider(value)
    }
}

/// Wire desktop control into a kernel built from `config`: the launcher of
/// the separate helper process (the only driver the kernel talks to, and
/// what the kill switch kills) and the vision model behind `ui_locate`.
///
/// The helper is found through `[desktop] helper`, then
/// `STARLINGS_DESKTOP_HELPER`, then beside the running executable. With
/// none of them the desktop tools report that no helper was found.
pub fn install_desktop_control(kernel: &AgentKernelImpl, config: &Config) {
    kernel.install_desktop_driver(Arc::new(kernel::desktop::helper::HelperLauncher::new(
        config.desktop.resolved_helper(),
    )));
    register_desktop_grounding(kernel, config);
}

/// Wire computer use into a kernel built from `config`: its display driver
/// starts the same helper as desktop control, but only ever in a fresh
/// isolated session. `[computer_use] enabled` (applied by the kernel)
/// decides whether the tools are offered.
pub fn install_computer_use(kernel: &AgentKernelImpl, config: &Config) {
    kernel.install_computer_use_driver(Arc::new(kernel::computer_use::HelperDisplayDriver::new(
        config.desktop.resolved_helper(),
    )));
}

/// Environment variable holding the API key of the `[desktop.grounding]`
/// endpoint, when it needs one.
pub const DESKTOP_GROUNDING_KEY_ENV: &str = "STARLINGS_DESKTOP_GROUNDING_API_KEY";

/// Register the vision model behind `ui_locate` when `[desktop.grounding]`
/// names its own endpoint: any OpenAI-compatible server (a local vLLM or
/// llama.cpp serving a UI-grounding model, or a hosted one), registered
/// under the provider id from `provider`. With no `base_url` the id must be
/// a provider that is already registered. Requests still go through the
/// kernel connector, so budgets, rate limits and receipts apply.
pub fn register_desktop_grounding(kernel: &AgentKernelImpl, config: &Config) {
    let grounding = &config.desktop.grounding;
    let (Some(provider), Some(url)) = (
        grounding.provider.as_deref().filter(|id| !id.is_empty()),
        grounding.base_url.as_deref().filter(|url| !url.is_empty()),
    ) else {
        return;
    };
    use kernel::connector::AgentConnector;
    let id: kernel::ProviderId = provider.to_string();
    if kernel
        .connector
        .list_providers()
        .iter()
        .any(|registered| registered.id == id)
    {
        return;
    }
    let model = grounding.model.clone().unwrap_or_default();
    let mut adapter = OpenAiCompatibleAdapter::new(url, model)
        .with_id(provider)
        .with_name("Desktop grounding");
    if let Some(key) = std::env::var(DESKTOP_GROUNDING_KEY_ENV)
        .ok()
        .filter(|key| !key.is_empty())
    {
        adapter = adapter.with_api_key(key);
    }
    // A grounding model is a vision model by definition.
    kernel.connector.set_capability_overrides(
        &id,
        kernel::connector::CapabilityOverrides {
            vision: Some(true),
            ..kernel::connector::CapabilityOverrides::default()
        },
    );
    let _ = kernel.register_provider(Arc::new(adapter));
}

/// First non-empty value among the configured key slot and the named
/// environment variables.
fn api_key(config: &Config, slot: &str, variables: &[&str]) -> Option<String> {
    config
        .get_api_key(slot)
        .map(str::to_string)
        .or_else(|| {
            config
                .provider
                .api_key_env
                .as_deref()
                .and_then(|name| std::env::var(name).ok())
        })
        .or_else(|| variables.iter().find_map(|name| std::env::var(name).ok()))
        .filter(|key| !key.is_empty())
}

/// `[provider] base_url`, else the named environment variable.
fn base_url(config: &Config, variable: &str) -> Option<String> {
    config
        .provider
        .base_url
        .clone()
        .or_else(|| std::env::var(variable).ok())
        .filter(|url| !url.is_empty())
}

/// Apply the settings every OpenAI-compatible preset shares.
fn configure_compatible(
    adapter: OpenAiCompatibleAdapter,
    config: &Config,
    base_url_variable: &str,
) -> OpenAiCompatibleAdapter {
    let extra = extra_body(config, adapter.extra_body().clone());
    let adapter = adapter
        .with_overrides(config.provider.capabilities.clone())
        .with_headers(headers(config))
        .with_extra_body(extra);
    match base_url(config, base_url_variable) {
        Some(url) => adapter.with_base_url(url),
        None => adapter,
    }
}

/// `id` as an environment variable prefix: `ai-gateway` is `AI_GATEWAY`.
fn env_name(id: &str) -> String {
    id.to_ascii_uppercase().replace('-', "_")
}

/// The configured model, or the provider's default when none is set.
fn model(config: &Config) -> String {
    if config.default_model.is_empty() {
        known_provider(&config.llm_provider)
            .map(|known| known.default_model.to_string())
            .unwrap_or_default()
    } else {
        config.default_model.clone()
    }
}

/// Where a local Ollama server listens by default.
pub const OLLAMA_DEFAULT_URL: &str = "http://localhost:11434";
/// Where LM Studio's server listens by default.
pub const LMSTUDIO_DEFAULT_URL: &str = "http://127.0.0.1:1234/v1";

/// A provider `starlings setup` offers, with where its key comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownProvider {
    /// The `llm_provider` value.
    pub id: &'static str,
    /// Name shown to the user.
    pub name: &'static str,
    /// Environment variables read for the API key, in order.
    pub key_env: &'static [&'static str],
    /// Whether it works without a key (a server on this machine).
    pub key_optional: bool,
    /// Address of a server on this machine, probed by `starlings setup`.
    pub local_url: Option<&'static str>,
    /// Model used when none is configured.
    pub default_model: &'static str,
    /// Offered in the setup menu; the others are chosen with `--provider`.
    pub listed: bool,
}

const fn hosted(
    id: &'static str,
    name: &'static str,
    key_env: &'static [&'static str],
    default_model: &'static str,
    listed: bool,
) -> KnownProvider {
    KnownProvider {
        id,
        name,
        key_env,
        key_optional: false,
        local_url: None,
        default_model,
        listed,
    }
}

const fn local(
    id: &'static str,
    name: &'static str,
    key_env: &'static [&'static str],
    local_url: Option<&'static str>,
) -> KnownProvider {
    KnownProvider {
        id,
        name,
        key_env,
        key_optional: true,
        local_url,
        default_model: "",
        listed: true,
    }
}

/// Providers in the order `starlings setup` offers them: the built-in ones,
/// then every further hosted preset of the adapters. A key found in the
/// environment is looked for in this order too.
pub static KNOWN_PROVIDERS: std::sync::LazyLock<Vec<KnownProvider>> =
    std::sync::LazyLock::new(|| {
        let mut all = BASE_PROVIDERS.to_vec();
        for preset in adapters::openai_compatible::all_hosted_presets() {
            if !all.iter().any(|known| known.id == preset.id) {
                all.push(hosted(
                    preset.id,
                    preset.name,
                    preset.key_env,
                    preset.default_model,
                    false,
                ));
            }
        }
        all
    });

const BASE_PROVIDERS: &[KnownProvider] = &[
    hosted(
        "anthropic",
        "Anthropic (Claude)",
        &["ANTHROPIC_API_KEY"],
        "claude-opus-5-5",
        true,
    ),
    hosted("openai", "OpenAI", &["OPENAI_API_KEY"], "gpt-5", true),
    hosted(
        "openrouter",
        "OpenRouter",
        &["OPENROUTER_API_KEY"],
        "openrouter/auto",
        true,
    ),
    hosted(
        "gemini",
        "Google Gemini",
        &["GEMINI_API_KEY"],
        "gemini-flash-latest",
        true,
    ),
    local("local", "Ollama", &[], Some(OLLAMA_DEFAULT_URL)),
    local(
        "lmstudio",
        "LM Studio",
        &["LMSTUDIO_API_KEY"],
        Some(LMSTUDIO_DEFAULT_URL),
    ),
    local(
        "vllm",
        "vLLM",
        &["VLLM_API_KEY"],
        Some("http://localhost:8000/v1"),
    ),
    local(
        "llamacpp",
        "llama.cpp server",
        &["LLAMACPP_API_KEY"],
        Some("http://127.0.0.1:8080/v1"),
    ),
    local(
        "openai-compatible",
        "Another OpenAI-compatible server",
        &["OPENAI_COMPATIBLE_API_KEY"],
        None,
    ),
    hosted(
        "groq",
        "Groq",
        &["GROQ_API_KEY"],
        "llama-3.3-70b-versatile",
        false,
    ),
    hosted(
        "deepseek",
        "DeepSeek",
        &["DEEPSEEK_API_KEY"],
        "deepseek-chat",
        false,
    ),
    hosted(
        "huggingface",
        "Hugging Face",
        &["HUGGINGFACE_API_KEY", "HF_API_KEY"],
        "",
        false,
    ),
    hosted(
        "azure-openai",
        "Azure OpenAI",
        &["AZURE_OPENAI_API_KEY"],
        "gpt-4o",
        false,
    ),
    hosted(
        "mistral",
        "Mistral AI",
        &["MISTRAL_API_KEY"],
        "mistral-medium-latest",
        false,
    ),
    hosted("xai", "xAI (Grok)", &["XAI_API_KEY"], "grok-4", false),
    hosted(
        "together",
        "Together AI",
        &["TOGETHER_API_KEY"],
        "meta-llama/Llama-3.3-70B-Instruct-Turbo",
        false,
    ),
    hosted(
        "fireworks",
        "Fireworks AI",
        &["FIREWORKS_API_KEY"],
        "accounts/fireworks/models/llama-v3p3-70b-instruct",
        false,
    ),
    hosted(
        "cerebras",
        "Cerebras",
        &["CEREBRAS_API_KEY"],
        "gpt-oss-120b",
        false,
    ),
    hosted(
        "perplexity",
        "Perplexity",
        &["PERPLEXITY_API_KEY", "PPLX_API_KEY"],
        "sonar-pro",
        false,
    ),
    // AWS and Google Cloud credentials also come from their own tooling, so
    // a missing key is not an error here and they are never picked from the
    // environment alone.
    KnownProvider {
        key_optional: true,
        ..hosted(
            "bedrock",
            "Claude on Amazon Bedrock",
            &["AWS_BEARER_TOKEN_BEDROCK"],
            "global.anthropic.claude-sonnet-4-5-20250929-v1:0",
            false,
        )
    },
    KnownProvider {
        key_optional: true,
        ..hosted(
            "vertex",
            "Claude on Google Vertex AI",
            &["GOOGLE_VERTEX_ACCESS_TOKEN"],
            "claude-sonnet-4-5@20250929",
            false,
        )
    },
    KnownProvider {
        listed: false,
        ..local("glyd", "Glyd", &["GLYD_API_KEY"], None)
    },
    hosted(
        "azure-foundry",
        "Microsoft Foundry",
        &["AZURE_FOUNDRY_API_KEY"],
        "",
        false,
    ),
    // A ChatGPT account through `starlings login openai-codex`, which is
    // off unless `[auth] subscription_sign_in = true` (docs/AUTH.md).
    hosted(
        "openai-codex",
        "ChatGPT account (sign-in)",
        &[],
        "gpt-6-sol",
        false,
    ),
    KnownProvider {
        listed: false,
        ..local(
            crate::acp_backend::PROVIDER_ID,
            "An external ACP agent",
            &[],
            None,
        )
    },
];

/// The catalog entry for `id`.
pub fn known_provider(id: &str) -> Option<&'static KnownProvider> {
    KNOWN_PROVIDERS.iter().find(|known| known.id == id)
}

/// The first environment variable among `known`'s key variables that holds
/// a value, by name.
pub fn key_variable(known: &KnownProvider) -> Option<&'static str> {
    known
        .key_env
        .iter()
        .copied()
        .find(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()))
}

/// The first hosted provider whose key is in the environment, for a start
/// with no configuration file. Azure also needs its endpoint.
pub fn provider_from_environment() -> Option<(&'static KnownProvider, &'static str)> {
    KNOWN_PROVIDERS
        .iter()
        .filter(|known| !known.key_optional)
        .filter(|known| {
            known.id != "azure-openai" || std::env::var("AZURE_OPENAI_ENDPOINT").is_ok()
        })
        .find_map(|known| key_variable(known).map(|variable| (known, variable)))
}

/// What a run uses beyond the configuration file: with no provider
/// configured, the first hosted provider whose key is in the environment
/// (with `STARLINGS_MODEL`, else its default model); then the key
/// `starlings setup` stored, when neither the file nor the environment gives
/// one. Returns a note saying which provider the environment chose. Never
/// save `config` afterwards: it may hold the stored key.
pub fn complete_for_run(config: &mut Config) -> Option<String> {
    let mut note = None;
    if config.llm_provider.is_empty() {
        if let Some((known, variable)) = provider_from_environment() {
            config.llm_provider = known.id.to_string();
            config.default_model = std::env::var("STARLINGS_MODEL")
                .ok()
                .filter(|model| !model.is_empty())
                .unwrap_or_else(|| known.default_model.to_string());
            note = Some(format!(
                "Using {} ({}) from {variable}; `starlings setup` saves a configuration.",
                known.name, config.default_model
            ));
        }
    }
    crate::credentials::hydrate(config);
    note
}

/// Build the adapter selected by `config.llm_provider` without registering
/// it. `None` for an unknown provider or one whose required key or endpoint
/// is missing.
pub fn provider_from_config(config: &Config) -> Option<Arc<dyn LlmProviderAdapter>> {
    let Some(named) = config.providers.get(&config.llm_provider) else {
        return pooled_adapter(config);
    };
    let name = config.llm_provider.clone();
    let inner = pooled_adapter(&resolve_named(config, &name, named))?;
    Some(Arc::new(RenamedAdapter { id: name, inner }))
}

/// `config` with its `[providers.NAME]` entry `named` applied: the built-in
/// provider it configures, its address, key, model and request extras.
fn resolve_named(
    config: &Config,
    name: &str,
    named: &kernel::config::provider_ext::NamedProvider,
) -> Config {
    let mut resolved = config.clone();
    let kind = if named.kind.is_empty() {
        "openai-compatible"
    } else {
        named.kind.as_str()
    };
    resolved.llm_provider = kind.to_string();
    if let Some(key) = config.get_api_key(name).map(str::to_string) {
        resolved.set_api_key(kind, key);
    }
    if named.api_key_env.is_some() {
        resolved.provider.api_key_env = named.api_key_env.clone();
    }
    if named.base_url.is_some() {
        resolved.provider.base_url = named.base_url.clone();
    }
    if resolved.default_model.is_empty() {
        resolved.default_model = named.model.clone().unwrap_or_default();
    }
    if named.api.is_some() {
        resolved.provider.api = named.api.clone();
    }
    resolved.provider.headers.extend(named.headers.clone());
    resolved
        .provider
        .extra_body
        .extend(named.extra_body.clone());
    let caps = &mut resolved.provider.capabilities;
    let own = &named.capabilities;
    caps.context_window = caps.context_window.or(own.context_window);
    caps.max_output_tokens = caps.max_output_tokens.or(own.max_output_tokens);
    caps.vision = caps.vision.or(own.vision);
    caps.tool_calls = caps.tool_calls.or(own.tool_calls);
    resolved
}

/// The adapter of `config`, as a credential pool when it has more keys.
fn pooled_adapter(config: &Config) -> Option<Arc<dyn LlmProviderAdapter>> {
    let first = adapter_from_config(config)?;
    let extra = pool_keys(config);
    if extra.is_empty() {
        return Some(first);
    }
    let mut members = vec![first];
    for key in extra {
        let mut keyed = config.clone();
        keyed.set_api_key(&config.llm_provider, key);
        keyed.provider.api_key_env = None;
        members.extend(adapter_from_config(&keyed));
    }
    let strategy = match config.provider.pool_strategy.as_deref().map(str::parse) {
        Some(Ok(strategy)) => strategy,
        Some(Err(error)) => {
            tracing::warn!(%error, "the key pool picks keys in order");
            Default::default()
        }
        None => Default::default(),
    };
    Some(Arc::new(
        adapters::credential_pool::CredentialPool::new(members).with_strategy(strategy),
    ))
}

/// The key `config`'s provider uses, from the configuration, the
/// environment or a sign-in already put into `config`.
pub fn configured_key(config: &Config) -> Option<String> {
    match known_provider(&config.llm_provider) {
        Some(known) => api_key(config, known.id, known.key_env),
        None => api_key(config, &config.llm_provider, &[]),
    }
}

/// The further keys of a credential pool (`[provider] api_key_envs`), in
/// order, without empty values or the key already in use.
pub fn pool_keys(config: &Config) -> Vec<String> {
    let first = configured_key(config);
    let mut keys: Vec<String> = Vec::new();
    let stored = crate::auth::stored_pool(&config.llm_provider)
        .into_iter()
        .map(|pooled| pooled.key);
    let from_env = config
        .provider
        .api_key_envs
        .iter()
        .filter_map(|name| std::env::var(name).ok());
    for key in from_env.chain(stored) {
        if !key.trim().is_empty() && Some(&key) != first.as_ref() && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// `[provider] headers` as a list.
fn headers(config: &Config) -> Vec<(String, String)> {
    config
        .provider
        .headers
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// `[provider] extra_body` over `base`, with `service_tier` when set.
fn extra_body(
    config: &Config,
    mut base: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    for (name, value) in &config.provider.extra_body {
        base.insert(name.clone(), value.clone());
    }
    if let Some(tier) = config.provider.service_tier.as_deref() {
        base.insert("service_tier".into(), tier.into());
    }
    base
}

/// Whether `config` asks for the Responses API.
fn wants_responses(config: &Config) -> bool {
    match config.provider.api.as_deref() {
        Some("responses") => true,
        Some("chat") => false,
        _ => adapters::hosted_presets::RESPONSES_PRESETS.contains(&config.llm_provider.as_str()),
    }
}

/// `id` served through the Responses API at `base_url`.
fn responses_adapter(
    config: &Config,
    id: &str,
    name: &str,
    base_url: String,
    key: String,
) -> Arc<dyn LlmProviderAdapter> {
    Arc::new(
        adapters::openai_responses::OpenAiResponsesAdapter::new(base_url, key, model(config))
            .with_id(id)
            .with_name(name)
            .with_headers(headers(config))
            .with_extra_body(extra_body(config, Default::default()))
            .with_overrides(config.provider.capabilities.clone()),
    )
}

/// The adapter for `config` with its one configured key.
fn adapter_from_config(config: &Config) -> Option<Arc<dyn LlmProviderAdapter>> {
    let adapter: Arc<dyn LlmProviderAdapter> = match config.llm_provider.as_str() {
        "azure-openai" => {
            let endpoint = config
                .azure_endpoint
                .clone()
                .or_else(|| std::env::var("AZURE_OPENAI_ENDPOINT").ok())
                .unwrap_or_default();
            let deployment = config
                .azure_deployment
                .clone()
                .or_else(|| std::env::var("AZURE_OPENAI_DEPLOYMENT").ok())
                .unwrap_or_else(|| "gpt-4o".into());
            let key = config
                .get_api_key("azure-openai")
                .map(|s| s.to_string())
                .or_else(|| std::env::var("AZURE_OPENAI_API_KEY").ok())
                .unwrap_or_default();
            let version = config
                .azure_api_version
                .clone()
                .or_else(|| std::env::var("AZURE_OPENAI_API_VERSION").ok())
                .unwrap_or_else(|| "2024-08-01-preview".into());
            if !key.is_empty() {
                let adapter =
                    AzureOpenAiAdapter::new(endpoint, deployment, key).with_api_version(version);
                return Some(Arc::new(adapter));
            }
            return None;
        }
        "openai" if wants_responses(config) || config.provider.service_tier.is_some() => {
            let key = api_key(config, "openai", &["OPENAI_API_KEY"])?;
            let url = base_url(config, "OPENAI_BASE_URL")
                .unwrap_or_else(|| "https://api.openai.com/v1".into());
            if wants_responses(config) {
                return Some(responses_adapter(config, "openai", "OpenAI", url, key));
            }
            Arc::new(
                configure_compatible(
                    OpenAiCompatibleAdapter::new(url, model(config))
                        .with_id("openai")
                        .with_name("OpenAI")
                        .with_provider_type(kernel::connector::ProviderType::Cloud),
                    config,
                    "OPENAI_BASE_URL",
                )
                .with_api_key(key),
            )
        }
        // Microsoft Foundry: the OpenAI-compatible endpoint of a resource,
        // the key in the `api-key` header.
        "azure-foundry" => {
            let Some(url) = base_url(config, "AZURE_FOUNDRY_BASE_URL") else {
                tracing::warn!(
                    "llm_provider=azure-foundry needs `base_url` under [provider] \
                     (or AZURE_FOUNDRY_BASE_URL)"
                );
                return None;
            };
            let key = api_key(config, "azure-foundry", &["AZURE_FOUNDRY_API_KEY"])?;
            Arc::new(
                configure_compatible(
                    OpenAiCompatibleAdapter::new(url, model(config))
                        .with_id("azure-foundry")
                        .with_name("Microsoft Foundry")
                        .with_provider_type(kernel::connector::ProviderType::Cloud)
                        .with_key_header("api-key"),
                    config,
                    "AZURE_FOUNDRY_BASE_URL",
                )
                .with_api_key(key),
            )
        }
        // A ChatGPT account (`starlings login openai-codex`, off by default):
        // the Responses API of its own backend, streamed only.
        "openai-codex" => {
            let key = api_key(config, "openai-codex", &[])?;
            let url = base_url(config, "OPENAI_CODEX_BASE_URL")
                .unwrap_or_else(|| "https://chatgpt.com/backend-api/codex".into());
            Arc::new(
                adapters::openai_responses::OpenAiResponsesAdapter::new(url, key, model(config))
                    .with_id("openai-codex")
                    .with_name("ChatGPT account")
                    .with_headers(headers(config))
                    .with_extra_body(extra_body(config, Default::default()))
                    .with_overrides(config.provider.capabilities.clone())
                    .with_stream_only(),
            )
        }
        crate::acp_backend::PROVIDER_ID => {
            if config.provider.acp_command.is_empty() {
                tracing::warn!("llm_provider = \"acp-agent\" needs [provider] acp_command");
                return None;
            }
            Arc::new(
                crate::acp_backend::AcpAgentAdapter::new(
                    config.provider.acp_command.clone(),
                    config.default_model.clone(),
                )
                .allowing_permissions(config.provider.acp_permission.as_deref() == Some("allow")),
            )
        }
        "openai" => {
            let key = api_key(config, "openai", &["OPENAI_API_KEY"])?;
            let mut adapter = OpenAiAdapter::new(key).with_model(model(config));
            if let Some(url) = config.provider.base_url.clone() {
                adapter = adapter.with_base_url(url);
            }
            Arc::new(adapter)
        }
        "anthropic" => {
            let key = api_key(config, "anthropic", &["ANTHROPIC_API_KEY"])?;
            let signed_in = key.starts_with("sk-ant-oat");
            let mut adapter = AnthropicAdapter::new(key)
                .with_model(model(config))
                .with_thinking(config.provider.thinking)
                .with_speed(config.provider.service_tier.clone())
                .with_thinking_shown(config.provider.show_thinking)
                .with_headers(headers(config));
            if signed_in {
                adapter = adapter.with_bearer_token();
            }
            if let Some(url) = config.provider.base_url.clone() {
                adapter = adapter.with_base_url(url);
            }
            Arc::new(adapter)
        }
        "groq" => {
            if let Some(key) = config
                .get_api_key("groq")
                .map(|s| s.to_string())
                .or_else(|| std::env::var("GROQ_API_KEY").ok())
            {
                let adapter = GroqAdapter::new(key).with_model(model(config));
                return Some(Arc::new(adapter));
            }
            return None;
        }
        "deepseek" => {
            if let Some(key) = config
                .get_api_key("deepseek")
                .map(|s| s.to_string())
                .or_else(|| std::env::var("DEEPSEEK_API_KEY").ok())
            {
                let adapter = DeepseekAdapter::new(key).with_model(model(config));
                return Some(Arc::new(adapter));
            }
            return None;
        }
        "local" => {
            // `[provider] base_url`, else the older `[api_keys] local`
            // slot, which held the address.
            let url = config
                .provider
                .base_url
                .clone()
                .or_else(|| config.get_api_key("local").map(str::to_string))
                .unwrap_or_else(|| OLLAMA_DEFAULT_URL.to_string());
            Arc::new(
                LocalLlmAdapter::new(url, model(config))
                    .with_overrides(config.provider.capabilities.clone()),
            )
        }
        "gemini" => {
            let key = api_key(config, "gemini", &["GEMINI_API_KEY"])?;
            let mut adapter = GeminiAdapter::new(key).with_model(model(config));
            if let Some(url) = config.provider.base_url.clone() {
                adapter = adapter.with_base_url(url);
            }
            Arc::new(adapter)
        }
        "vllm" => {
            // vLLM is self-hosted; the API key is optional. A configured base URL
            // can be supplied via the `local`-style key slot or the env var.
            let key = config
                .get_api_key("vllm")
                .map(|s| s.to_string())
                .or_else(|| std::env::var("VLLM_API_KEY").ok())
                .unwrap_or_default();
            let mut adapter = VllmAdapter::new(key).with_model(model(config));
            if let Some(url) = base_url(config, "VLLM_BASE_URL") {
                adapter = adapter.with_base_url(url);
            }
            return Some(Arc::new(adapter));
        }
        "huggingface" => {
            if let Some(key) = config
                .get_api_key("huggingface")
                .map(|s| s.to_string())
                .or_else(|| std::env::var("HUGGINGFACE_API_KEY").ok())
                .or_else(|| std::env::var("HF_API_KEY").ok())
            {
                let mut adapter = HuggingFaceAdapter::new(key).with_model(model(config));
                if config.huggingface_api_mode
                    == kernel::config::HuggingFaceApiMode::ChatCompletions
                {
                    adapter = adapter.with_chat_completions();
                }
                if let Some(url) = &config.huggingface_base_url {
                    adapter = adapter.with_base_url(url.clone());
                }
                return Some(Arc::new(adapter));
            }
            return None;
        }
        // In-process GGUF inference — no network, no sidecar. Only compiled with
        // `--features candle`; reads the model + tokenizer paths from the env
        // (STARLINGS_GGUF_MODEL / STARLINGS_TOKENIZER). A load failure or missing
        // model degrades to a logged warning, leaving the non-LLM syscalls live.
        #[cfg(feature = "candle")]
        "on-device" => match adapters::on_device::OnDeviceConfig::from_env() {
            Some(cfg) => match adapters::on_device::OnDeviceLlmAdapter::load(cfg) {
                Ok(adapter) => {
                    return Some(Arc::new(adapter));
                }
                Err(e) => {
                    tracing::error!("on-device model load failed: {e}");
                    return None;
                }
            },
            None => {
                tracing::warn!(
                    "llm_provider=on-device but STARLINGS_GGUF_MODEL/STARLINGS_TOKENIZER are unset"
                );
                return None;
            }
        },
        // Any server that speaks the OpenAI chat-completions API. The key is
        // optional: self-hosted servers usually have none.
        "openai-compatible" => {
            let Some(url) = base_url(config, "OPENAI_COMPATIBLE_BASE_URL") else {
                tracing::warn!(
                    "llm_provider=openai-compatible needs `base_url` under [provider] \
                     (or OPENAI_COMPATIBLE_BASE_URL)"
                );
                return None;
            };
            let key = api_key(config, "openai-compatible", &["OPENAI_COMPATIBLE_API_KEY"])
                .unwrap_or_default();
            if wants_responses(config) {
                return Some(responses_adapter(
                    config,
                    "openai-compatible",
                    "OpenAI-compatible",
                    url,
                    key,
                ));
            }
            Arc::new(
                configure_compatible(
                    OpenAiCompatibleAdapter::new(url, model(config)),
                    config,
                    "OPENAI_COMPATIBLE_BASE_URL",
                )
                .with_api_key(key),
            )
        }
        // Presets: thin configurations of the generic adapter.
        "glyd" => {
            let key = api_key(config, "glyd", &["GLYD_API_KEY"]).unwrap_or_default();
            Arc::new(
                configure_compatible(
                    OpenAiCompatibleAdapter::glyd(model(config)),
                    config,
                    "GLYD_BASE_URL",
                )
                .with_api_key(key),
            )
        }
        "openrouter" => {
            let Some(key) = api_key(config, "openrouter", &["OPENROUTER_API_KEY"]) else {
                tracing::warn!("llm_provider=openrouter but OPENROUTER_API_KEY is unset");
                return None;
            };
            Arc::new(
                configure_compatible(
                    OpenAiCompatibleAdapter::openrouter(key, model(config)),
                    config,
                    "OPENROUTER_BASE_URL",
                )
                .with_extra_body(extra_body(
                    config,
                    config.provider.openrouter.request_fields(),
                ))
                .with_headers(
                    headers(config)
                        .into_iter()
                        .chain(config.provider.openrouter.request_headers())
                        .collect(),
                ),
            )
        }
        "lmstudio" => {
            let key = api_key(config, "lmstudio", &["LMSTUDIO_API_KEY"]).unwrap_or_default();
            Arc::new(
                configure_compatible(
                    OpenAiCompatibleAdapter::lmstudio(model(config)),
                    config,
                    "LMSTUDIO_BASE_URL",
                )
                .with_api_key(key),
            )
        }
        "bedrock" => {
            let region = config
                .provider
                .region
                .clone()
                .or_else(|| std::env::var("AWS_REGION").ok())
                .or_else(|| std::env::var("AWS_DEFAULT_REGION").ok())
                .filter(|region| !region.is_empty())
                .unwrap_or_else(|| "us-east-1".into());
            let auth = match api_key(config, "bedrock", &["AWS_BEARER_TOKEN_BEDROCK"]) {
                Some(key) => BedrockAuth::ApiKey(key),
                None => BedrockAuth::SigV4(adapters::sigv4::AwsCredentials::from_env()?),
            };
            let guardrail = config.provider.guardrail_id.clone().map(|id| {
                let version = config
                    .provider
                    .guardrail_version
                    .clone()
                    .unwrap_or_else(|| "DRAFT".into());
                (id, version)
            });
            let model = model(config);
            if !adapters::bedrock_converse::is_claude_model(&model) {
                let mut adapter =
                    adapters::bedrock_converse::BedrockConverseAdapter::new(region, auth, model);
                if let Some(url) = config.provider.base_url.clone() {
                    adapter = adapter.with_base_url(url);
                }
                if let Some((id, version)) = guardrail {
                    adapter = adapter.with_guardrail(id, version);
                }
                return Some(Arc::new(adapter));
            }
            let mut adapter = AnthropicAdapter::bedrock(region, auth)
                .with_model(model)
                .with_thinking(config.provider.thinking)
                .with_headers(headers(config));
            if let Some(url) = config.provider.base_url.clone() {
                adapter = adapter.with_base_url(url);
            }
            if let Some((id, version)) = guardrail {
                adapter = adapter.with_guardrail(id, version);
            }
            Arc::new(adapter)
        }
        "vertex" => {
            let env = |names: &[&str]| {
                names
                    .iter()
                    .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            };
            let project = config.provider.project.clone().or_else(|| {
                env(&[
                    "ANTHROPIC_VERTEX_PROJECT_ID",
                    "GOOGLE_CLOUD_PROJECT",
                    "GCLOUD_PROJECT",
                ])
            })?;
            let region = config
                .provider
                .region
                .clone()
                .or_else(|| env(&["CLOUD_ML_REGION", "GOOGLE_CLOUD_REGION"]))
                .unwrap_or_else(|| "global".into());
            let token = match api_key(config, "vertex", &["GOOGLE_VERTEX_ACCESS_TOKEN"]) {
                Some(token) => VertexToken::fixed(token),
                None => VertexToken::gcloud(),
            };
            if model(config).starts_with("gemini") {
                let mut adapter =
                    GeminiAdapter::vertex(project, region, token).with_model(model(config));
                if let Some(url) = config.provider.base_url.clone() {
                    adapter = adapter.with_base_url(url);
                }
                return Some(Arc::new(adapter));
            }
            let mut adapter = AnthropicAdapter::vertex(project, region, token)
                .with_model(model(config))
                .with_thinking(config.provider.thinking);
            if let Some(url) = config.provider.base_url.clone() {
                adapter = adapter.with_base_url(url);
            }
            Arc::new(adapter)
        }
        id if hosted_preset(id).is_some() => {
            let preset = hosted_preset(id)?;
            let key = api_key(config, id, preset.key_env)?;
            if wants_responses(config) {
                let url = base_url(config, &format!("{}_BASE_URL", env_name(id)))
                    .unwrap_or_else(|| preset.base_url.to_string());
                return Some(responses_adapter(config, id, preset.name, url, key));
            }
            Arc::new(configure_compatible(
                OpenAiCompatibleAdapter::hosted(preset, key, model(config)),
                config,
                &format!("{}_BASE_URL", env_name(id)),
            ))
        }
        "llamacpp" => {
            let key = api_key(config, "llamacpp", &["LLAMACPP_API_KEY"]).unwrap_or_default();
            Arc::new(
                configure_compatible(
                    OpenAiCompatibleAdapter::llamacpp(model(config)),
                    config,
                    "LLAMACPP_BASE_URL",
                )
                .with_api_key(key),
            )
        }
        _ => return None,
    };
    Some(adapter)
}

/// Tell the operator at boot when tools will not be sent natively.
///
/// A primary that cannot call tools is still served, through a fallback
/// tier (constrained JSON output, or tool descriptions in the prompt). That
/// is weaker than native calling, so it should be visible at start-up rather
/// than inferred from bad answers.
fn report_tool_tier(kernel: &AgentKernelImpl, provider: &kernel::ProviderId) {
    match kernel.connector.tool_tier(provider) {
        Some(kernel::connector::ToolCallTier::JsonSchema) => tracing::warn!(
            provider = %provider,
            "tools are offered through JSON-schema constrained output, one call per reply"
        ),
        Some(kernel::connector::ToolCallTier::Prompt) => tracing::warn!(
            provider = %provider,
            "provider does not support tool calling; agent tool use will depend on \
             the model emitting tool intent as plain text"
        ),
        Some(kernel::connector::ToolCallTier::Native) | None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::connector::{CapabilityOverrides, ProviderType, ToolCallTier, ToolMode};

    #[tokio::test]
    async fn desktop_control_gets_its_driver_and_its_grounding_provider() {
        use kernel::connector::AgentConnector;
        let mut config = config("openai");
        config.desktop.enabled = true;
        config.desktop.helper = Some("/nonexistent/starlings-desktop-helper".into());
        config.desktop.grounding.provider = Some("grounder".into());
        config.desktop.grounding.model = Some("ui-vision".into());
        config.desktop.grounding.base_url = Some("http://127.0.0.1:9/v1".into());
        let kernel = AgentKernelImpl::new().expect("kernel");
        kernel.configure_desktop(config.desktop.clone());
        kernel.set_desktop_attended(true);
        let before = kernel.desktop().availability().expect_err("no driver yet");
        assert!(before.contains("no desktop driver"), "{before}");

        install_desktop_control(&kernel, &config);

        // The driver is installed: what is missing now is the helper file.
        let after = kernel.desktop().availability().expect_err("no helper");
        assert!(!after.contains("no desktop driver"), "{after}");
        assert!(after.contains("helper"), "{after}");
        assert!(kernel
            .connector
            .list_providers()
            .iter()
            .any(|provider| provider.id == "grounder"));
    }

    #[test]
    fn computer_use_is_enabled_by_config_and_gets_the_isolated_display_driver() {
        let mut config = config("openai");
        config.data_dir =
            std::env::temp_dir().join(format!("starlings-cu-{}", uuid::Uuid::new_v4()));
        config.desktop.helper = Some("/nonexistent/starlings-desktop-helper".into());
        config.computer_use.enabled = true;
        let kernel = AgentKernelImpl::from_config(&config).expect("kernel");
        let before = kernel.computer_use().availability().expect_err("no driver");
        assert!(before.contains("no display driver"), "{before}");

        install_computer_use(&kernel, &config);

        // Enabled with a driver: what is missing now is the helper (or, off
        // Linux, the isolated backend itself).
        let after = kernel.computer_use().availability().expect_err("no helper");
        assert!(!after.contains("no display driver"), "{after}");
        assert!(!after.contains("not enabled"), "{after}");
        assert!(
            after.contains("helper") || after.contains("Linux only"),
            "{after}"
        );
        drop(kernel);
        let _ = std::fs::remove_dir_all(&config.data_dir);
    }

    #[tokio::test]
    async fn named_providers_headers_extra_body_and_service_tier_reach_the_request() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("x-team", "blue"))
            .and(header("authorization", "Bearer stored-key"))
            .and(body_partial_json(serde_json::json!({
                "model": "own-model",
                "service_tier": "priority",
                "metadata": {"tag": "t"},
            })))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let mut config = config("corp");
        config.default_model = String::new();
        config.provider.service_tier = Some("priority".into());
        config.providers.insert(
            "corp".into(),
            kernel::config::provider_ext::NamedProvider {
                base_url: Some(format!("{}/v1", server.uri())),
                model: Some("own-model".into()),
                headers: [("x-team".to_string(), "blue".to_string())].into(),
                extra_body: [("metadata".to_string(), serde_json::json!({"tag": "t"}))].into(),
                ..Default::default()
            },
        );
        config.set_api_key("corp", "stored-key".into());
        let adapter = provider_from_config(&config).expect("named provider");
        assert_eq!(adapter.id(), "corp");
        let session = adapter.create_session().await.unwrap();
        let reply = session
            .send(vec![kernel::connector::StandardMessage::user("hi")])
            .await
            .unwrap();
        assert_eq!(reply.content, "ok");
        assert_eq!(split_model_spec_in(&config, "corp:m"), (Some("corp"), "m"));
        assert_eq!(split_model_spec_in(&config, "qwen3:8b"), (None, "qwen3:8b"));
        let role = config_for_model(&config, Some("groq"), Some("llama"), None);
        assert_eq!(
            (role.llm_provider.as_str(), role.default_model.as_str()),
            ("groq", "llama")
        );
        assert!(role.provider.service_tier.is_none());
    }

    #[tokio::test]
    async fn azure_foundry_sends_its_key_in_the_api_key_header() {
        use wiremock::matchers::{header, method, path};
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("POST"))
            .and(path("/openai/v1/chat/completions"))
            .and(header("api-key", "foundry-key"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(
                serde_json::json!({
                    "choices": [{"message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                }),
            ))
            .expect(1)
            .mount(&server)
            .await;
        let mut foundry = config("azure-foundry");
        foundry.set_api_key("azure-foundry", "foundry-key".into());
        foundry.provider.base_url = Some(format!("{}/openai/v1", server.uri()));
        let adapter = provider_from_config(&foundry).expect("foundry");
        assert_eq!(adapter.id(), "azure-foundry");
        let reply = adapter
            .create_session()
            .await
            .unwrap()
            .send(vec![kernel::connector::StandardMessage::user("hi")])
            .await
            .unwrap();
        assert_eq!(reply.content, "ok");
    }

    #[test]
    fn responses_api_codex_and_acp_agent_build_from_configuration() {
        let mut openai = config("openai");
        openai.set_api_key("openai", "key".into());
        openai.provider.api = Some("responses".into());
        let adapter = provider_from_config(&openai).expect("responses");
        assert_eq!(adapter.id(), "openai");
        assert!(adapter.capabilities().api_family.contains("responses"));

        // xAI uses the Responses API unless chat completions are asked for.
        let mut xai = config("xai");
        xai.set_api_key("xai", "key".into());
        assert!(provider_from_config(&xai)
            .unwrap()
            .capabilities()
            .api_family
            .contains("responses"));
        xai.provider.api = Some("chat".into());
        assert!(!provider_from_config(&xai)
            .unwrap()
            .capabilities()
            .api_family
            .contains("responses"));

        let mut codex = config("openai-codex");
        assert!(provider_from_config(&codex).is_none(), "needs a sign-in");
        codex.set_api_key("openai-codex", "token".into());
        assert_eq!(provider_from_config(&codex).unwrap().id(), "openai-codex");

        let mut acp = config(crate::acp_backend::PROVIDER_ID);
        assert!(provider_from_config(&acp).is_none(), "needs a command");
        acp.provider.acp_command = vec!["agent".into(), "--acp".into()];
        assert_eq!(
            provider_from_config(&acp).unwrap().id(),
            crate::acp_backend::PROVIDER_ID
        );
    }

    fn config(provider: &str) -> Config {
        Config {
            llm_provider: provider.into(),
            default_model: "fixture-model".into(),
            ..Config::default()
        }
    }

    #[test]
    fn presets_resolve_to_the_generic_adapter_with_their_own_identity() {
        // Explicit addresses keep the test independent of a developer's
        // *_BASE_URL environment.
        let mut glyd = config("glyd");
        glyd.provider.base_url = Some("http://127.0.0.1:8000/v1".into());
        let adapter = provider_from_config(&glyd).expect("glyd needs no key");
        assert_eq!(adapter.id(), "glyd");
        assert_eq!(adapter.name(), "Glyd");
        assert_eq!(adapter.provider_type(), ProviderType::Local);
        assert!(adapter.capabilities().model_discovery);
        assert!(adapter.capabilities().json_schema_output);

        let mut llamacpp = config("llamacpp");
        llamacpp.provider.base_url = Some("http://127.0.0.1:8080/v1".into());
        let adapter = provider_from_config(&llamacpp).expect("llama.cpp needs no key");
        assert_eq!(adapter.id(), "llamacpp");
        assert_eq!(adapter.provider_type(), ProviderType::Local);

        let mut openrouter = config("openrouter");
        openrouter.set_api_key("openrouter", "sk-test".into());
        let adapter = provider_from_config(&openrouter).expect("key supplied in config");
        assert_eq!(adapter.id(), "openrouter");
        assert_eq!(adapter.provider_type(), ProviderType::Cloud);

        let mut generic = config("openai-compatible");
        generic.provider.base_url = Some("https://models.example.test/v1".into());
        let adapter = provider_from_config(&generic).expect("base_url supplied");
        assert_eq!(adapter.id(), "openai-compatible");
        assert_eq!(adapter.provider_type(), ProviderType::Cloud);

        let mut vllm = config("vllm");
        vllm.provider.base_url = Some("http://127.0.0.1:8000/v1".into());
        let adapter = provider_from_config(&vllm).expect("vLLM needs no key");
        assert_eq!(adapter.id(), "vllm");
        assert!(adapter.capabilities().tool_calls);

        assert!(provider_from_config(&config("no-such-provider")).is_none());
    }

    #[test]
    fn hosted_presets_bedrock_and_vertex_build_from_configuration() {
        for preset in adapters::openai_compatible::all_hosted_presets() {
            let mut hosted = config(preset.id);
            hosted.set_api_key(preset.id, "key".into());
            let adapter = provider_from_config(&hosted).expect(preset.id);
            assert_eq!(adapter.id(), preset.id);
            let known = known_provider(preset.id).expect("in the setup catalog");
            assert_eq!(known.default_model, preset.default_model);
            assert_eq!(known.key_env, preset.key_env);
        }

        let mut bedrock = config("bedrock");
        bedrock.set_api_key("bedrock", "bedrock-api-key".into());
        bedrock.provider.region = Some("eu-west-1".into());
        let adapter = provider_from_config(&bedrock).expect("Bedrock API key");
        assert_eq!(adapter.id(), "bedrock");
        assert!(adapter.capabilities().native_streaming);
        // A model other than Claude goes through Converse.
        bedrock.default_model = "amazon.nova-pro-v1:0".into();
        bedrock.provider.guardrail_id = Some("guard".into());
        let converse = provider_from_config(&bedrock).expect("Converse");
        assert_eq!(converse.capabilities().api_family, "bedrock-converse-v1");

        let mut vertex = config("vertex");
        vertex.set_api_key("vertex", "token".into());
        vertex.provider.project = Some("project".into());
        assert_eq!(
            provider_from_config(&vertex).expect("project").id(),
            "vertex"
        );
        if std::env::var_os("ANTHROPIC_VERTEX_PROJECT_ID").is_none()
            && std::env::var_os("GOOGLE_CLOUD_PROJECT").is_none()
            && std::env::var_os("GCLOUD_PROJECT").is_none()
        {
            vertex.provider.project = None;
            assert!(
                provider_from_config(&vertex).is_none(),
                "a project is required"
            );
        }
    }

    #[test]
    fn a_key_pool_wraps_the_adapter_and_skips_missing_and_repeated_keys() {
        let mut pooled = config("openai");
        pooled.set_api_key("openai", "first".into());
        std::env::set_var("STARLINGS_TEST_POOL_KEY_A", "second");
        std::env::set_var("STARLINGS_TEST_POOL_KEY_B", "first");
        pooled.provider.api_key_envs = vec![
            "STARLINGS_TEST_POOL_KEY_A".into(),
            "STARLINGS_TEST_POOL_KEY_B".into(),
            "STARLINGS_TEST_POOL_KEY_UNSET".into(),
        ];
        assert_eq!(pool_keys(&pooled), vec!["second".to_string()]);
        let adapter = provider_from_config(&pooled).unwrap();
        assert_eq!(adapter.id(), "openai");
        // One attempt per key.
        assert_eq!(adapter.max_provider_attempts(), 2);
    }

    #[tokio::test]
    async fn fallbacks_are_chained_behind_the_primary_and_task_models_are_routed() {
        let kernel = AgentKernelImpl::new().unwrap();
        let mut primary = config("openai-compatible");
        primary.provider.base_url = Some("http://127.0.0.1:9/v1".into());
        primary.fallback = vec![
            kernel::config::FallbackSettings {
                provider: "llamacpp".into(),
                model: Some("small".into()),
                base_url: Some("http://127.0.0.1:9/v1".into()),
            },
            kernel::config::FallbackSettings {
                provider: "no-such-provider".into(),
                model: None,
                base_url: None,
            },
            kernel::config::FallbackSettings {
                provider: "openai-compatible".into(),
                model: Some("other".into()),
                base_url: None,
            },
        ];
        register_providers(&kernel, &primary);
        use kernel::connector::AgentConnector;
        let ids: Vec<String> = kernel
            .connector
            .list_providers()
            .into_iter()
            .map(|provider| provider.id)
            .collect();
        assert!(ids.contains(&"fallback-1".to_string()), "{ids:?}");
        assert!(!ids.contains(&"fallback-2".to_string()), "{ids:?}");
        assert!(ids.contains(&"fallback-3".to_string()), "{ids:?}");

        primary.models.compaction = Some("summarizer".into());
        primary.models.subagent = Some("llamacpp:worker".into());
        primary.models.flock_lead = Some("local:qwen3:8b".into());
        register_task_models(&kernel, &primary);
        assert_eq!(kernel.compaction_provider().as_deref(), Some("compaction"));
        assert_eq!(kernel.subagent_provider().as_deref(), Some("subagent"));
        assert_eq!(
            split_model_spec("local:qwen3:8b"),
            (Some("local"), "qwen3:8b")
        );
        assert_eq!(split_model_spec("qwen3:8b"), (None, "qwen3:8b"));
    }

    #[test]
    fn the_generic_provider_requires_an_endpoint() {
        if std::env::var_os("OPENAI_COMPATIBLE_BASE_URL").is_some() {
            return;
        }
        assert!(provider_from_config(&config("openai-compatible")).is_none());
    }

    #[test]
    fn configured_capabilities_reach_the_adapter() {
        let mut generic = config("openai-compatible");
        generic.provider.base_url = Some("http://127.0.0.1:9/v1".into());
        generic.provider.capabilities = CapabilityOverrides {
            context_window: Some(8192),
            tool_calls: Some(false),
            json_schema_output: Some(true),
            ..Default::default()
        };
        let adapter = provider_from_config(&generic).unwrap();
        let capabilities = adapter.capabilities();
        assert_eq!(capabilities.context_window, Some(8192));
        assert!(!capabilities.tool_calls);
        assert!(capabilities.json_schema_output);

        let mut local = config("local");
        local.provider.capabilities.context_window = Some(16384);
        let adapter = provider_from_config(&local).unwrap();
        assert_eq!(adapter.capabilities().context_window, Some(16384));
    }

    #[tokio::test]
    async fn registration_applies_tool_settings_and_overrides_to_the_connector() {
        let kernel = AgentKernelImpl::new().unwrap();
        let mut glyd = config("glyd");
        glyd.provider.base_url = Some("http://127.0.0.1:9/v1".into());
        glyd.provider.tool_mode = ToolMode::Auto;
        glyd.provider.capabilities.tool_calls = Some(false);
        register_providers(&kernel, &glyd);

        let id = "glyd".to_string();
        let settings = kernel.connector.tool_settings(&id);
        assert_eq!(settings.max_offered_tools, 25);
        assert!(settings.core_tools.contains(&"read_file".to_string()));
        // No native tools, but the preset can constrain output: middle tier.
        assert_eq!(
            kernel.connector.tool_tier(&id),
            Some(ToolCallTier::JsonSchema)
        );

        let forced = AgentKernelImpl::new().unwrap();
        glyd.provider.tool_mode = ToolMode::Prompt;
        register_providers(&forced, &glyd);
        assert_eq!(forced.connector.tool_tier(&id), Some(ToolCallTier::Prompt));

        // An unknown provider registers nothing and does not panic.
        let empty = AgentKernelImpl::new().unwrap();
        register_providers(&empty, &config("no-such-provider"));
        assert!(empty
            .connector
            .tool_tier(&"no-such-provider".to_string())
            .is_none());
    }
}
