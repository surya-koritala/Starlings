//! Provider sign-in: `starlings login`, `starlings logout` and
//! `starlings auth`.
//!
//! A sign-in entry names a provider's OAuth server ([`oauth`](crate::auth::oauth)). Tokens are
//! kept where API keys are ([`crate::credentials`]): the operating system's
//! credential store, else the owner-only file. They are refreshed shortly
//! before they expire and never printed.
//!
//! Entries for a consumer subscription account (a ChatGPT or Claude account
//! and similar) are refused unless `[auth] subscription_sign_in = true`,
//! which is off by default: the provider's terms may not allow use from a
//! third-party client, and that is the operator's decision. Those entries
//! carry no client id; one has to be configured. See `docs/AUTH.md`.

pub mod external;
pub mod oauth;

use std::time::Duration;

use kernel::config::provider_ext::OAuthProviderSettings;
use kernel::config::Config;
use serde::{Deserialize, Serialize};

use crate::credentials;
use oauth::{Endpoint, Flow, TokenSet};

/// One way to sign in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub title: String,
    /// The `llm_provider` the sign-in serves.
    pub provider: String,
    /// A consumer subscription account: needs `[auth]
    /// subscription_sign_in`.
    pub subscription: bool,
    pub flow: Flow,
    pub client_id: Option<String>,
    pub client_secret_env: Option<String>,
    pub authorize_url: String,
    pub token_url: String,
    pub device_url: String,
    pub scopes: Vec<String>,
    pub redirect_port: u16,
    pub redirect_path: String,
    /// The device flow is bound with PKCE.
    pub device_pkce: bool,
}

#[allow(clippy::too_many_arguments)]
fn built_in(
    name: &str,
    title: &str,
    provider: &str,
    subscription: bool,
    flow: Flow,
    authorize_url: &str,
    token_url: &str,
    device_url: &str,
    scopes: &[&str],
) -> Entry {
    Entry {
        name: name.into(),
        title: title.into(),
        provider: provider.into(),
        subscription,
        flow,
        client_id: None,
        client_secret_env: None,
        authorize_url: authorize_url.into(),
        token_url: token_url.into(),
        device_url: device_url.into(),
        scopes: scopes.iter().map(|scope| scope.to_string()).collect(),
        redirect_port: 0,
        redirect_path: "/callback".into(),
        device_pkce: false,
    }
}

/// The built-in entries. The first three are OAuth flows their providers
/// publish for third-party clients; the rest sign in with a subscription
/// account and are off unless the operator turns them on.
fn built_ins() -> Vec<Entry> {
    vec![
        built_in(
            "openrouter",
            "OpenRouter",
            "openrouter",
            false,
            Flow::KeyExchange,
            "https://openrouter.ai/auth",
            "https://openrouter.ai/api/v1/auth/keys",
            "",
            &[],
        ),
        built_in(
            "huggingface",
            "Hugging Face",
            "huggingface",
            false,
            Flow::Pkce,
            "https://huggingface.co/oauth/authorize",
            "https://huggingface.co/oauth/token",
            "https://huggingface.co/oauth/device",
            &["openid", "inference-api"],
        ),
        built_in(
            "google",
            "Google Cloud (Vertex AI)",
            "vertex",
            false,
            Flow::Pkce,
            "https://accounts.google.com/o/oauth2/v2/auth?access_type=offline&prompt=consent",
            "https://oauth2.googleapis.com/token",
            "https://oauth2.googleapis.com/device/code",
            &["https://www.googleapis.com/auth/cloud-platform"],
        ),
        built_in(
            "anthropic",
            "Claude account",
            "anthropic",
            true,
            Flow::Pkce,
            "https://claude.ai/oauth/authorize",
            "https://console.anthropic.com/v1/oauth/token",
            "",
            &["user:profile", "user:inference"],
        ),
        built_in(
            "openai-codex",
            "ChatGPT account",
            "openai-codex",
            true,
            Flow::Pkce,
            "https://auth.openai.com/oauth/authorize",
            "https://auth.openai.com/oauth/token",
            "",
            &["openid", "profile", "email", "offline_access"],
        ),
        // Endpoints from https://auth.x.ai/.well-known/openid-configuration.
        built_in(
            "xai",
            "xAI account",
            "xai",
            true,
            Flow::Device,
            "https://auth.x.ai/oauth2/authorize",
            "https://auth.x.ai/oauth2/token",
            "https://auth.x.ai/oauth2/device/code",
            &["openid", "profile", "email", "offline_access", "api:access"],
        ),
        Entry {
            device_pkce: true,
            ..built_in(
                "qwen-oauth",
                "Qwen account",
                "qwen-oauth",
                true,
                Flow::Device,
                "",
                "https://chat.qwen.ai/api/v1/oauth2/token",
                "https://chat.qwen.ai/api/v1/oauth2/device/code",
                &["openid", "profile", "email", "model.completion"],
            )
        },
        built_in(
            "nous",
            "Nous Portal account",
            "nous",
            true,
            Flow::Device,
            "",
            "https://portal.nousresearch.com/api/oauth/token",
            "https://portal.nousresearch.com/api/oauth/device/code",
            &["inference:invoke"],
        ),
        built_in(
            "minimax",
            "MiniMax account",
            "minimax",
            true,
            Flow::UserCode,
            "",
            "https://api.minimax.io/oauth/token",
            "https://api.minimax.io/oauth/code",
            &["group_id", "profile", "model.completion"],
        ),
    ]
}

fn apply(entry: &mut Entry, settings: &OAuthProviderSettings) -> Result<(), String> {
    if let Some(flow) = &settings.flow {
        entry.flow = flow.parse()?;
    }
    if settings.client_id.is_some() {
        entry.client_id = settings.client_id.clone();
    }
    if settings.client_secret_env.is_some() {
        entry.client_secret_env = settings.client_secret_env.clone();
    }
    for (slot, value) in [
        (&mut entry.authorize_url, &settings.authorize_url),
        (&mut entry.token_url, &settings.token_url),
        (&mut entry.device_url, &settings.device_url),
        (&mut entry.provider, &settings.provider),
        (&mut entry.redirect_path, &settings.redirect_path),
    ] {
        if let Some(value) = value {
            *slot = value.clone();
        }
    }
    if !settings.scopes.is_empty() {
        entry.scopes = settings.scopes.clone();
    }
    if let Some(port) = settings.redirect_port {
        entry.redirect_port = port;
    }
    if let Some(pkce) = settings.device_pkce {
        entry.device_pkce = pkce;
    }
    if let Some(subscription) = settings.subscription {
        // A built-in subscription entry stays one whatever the file says.
        entry.subscription |= subscription;
    }
    Ok(())
}

/// Every entry: the built-in ones with `[auth.providers.NAME]` applied,
/// then the ones that table adds.
pub fn entries(config: &Config) -> Result<Vec<Entry>, String> {
    let mut all = built_ins();
    for (name, settings) in &config.auth.providers {
        let position = all.iter().position(|entry| &entry.name == name);
        let index = position.unwrap_or_else(|| {
            all.push(built_in(
                name,
                name,
                name,
                false,
                Flow::Pkce,
                "",
                "",
                "",
                &[],
            ));
            all.len() - 1
        });
        apply(&mut all[index], settings)
            .map_err(|error| format!("[auth.providers.{name}]: {error}"))?;
    }
    Ok(all)
}

/// The entry named `name`.
pub fn entry(config: &Config, name: &str) -> Result<Entry, String> {
    entries(config)?
        .into_iter()
        .find(|entry| entry.name == name)
        .ok_or_else(|| {
            format!("no sign-in named '{name}'; `starlings login` lists them (docs/AUTH.md)")
        })
}

/// Why `entry` may not be used, when it may not.
pub fn refusal(config: &Config, entry: &Entry) -> Option<String> {
    (entry.subscription && !config.auth.subscription_sign_in).then(|| {
        format!(
            "'{}' signs in with a consumer subscription account. That is off by default: \
             the provider's terms may not allow use from a third-party client, and the choice \
             is yours to make. To allow it, set `subscription_sign_in = true` under `[auth]` \
             (docs/AUTH.md).",
            entry.name
        )
    })
}

/// The OAuth endpoint of `entry` for `flow`, or what is missing.
pub fn endpoint(entry: &Entry, flow: Flow) -> Result<Endpoint, String> {
    let missing = |what: &str| {
        format!(
            "sign-in '{}' has no {what}: set it under `[auth.providers.{}]` (docs/AUTH.md)",
            entry.name, entry.name
        )
    };
    let client_id = match (&entry.client_id, flow) {
        (Some(id), _) => id.clone(),
        (None, Flow::KeyExchange) => String::new(),
        (None, _) => return Err(missing("client_id")),
    };
    if entry.token_url.is_empty() {
        return Err(missing("token_url"));
    }
    match flow {
        Flow::Device | Flow::UserCode if entry.device_url.is_empty() => {
            return Err(missing("device_url"))
        }
        Flow::Pkce | Flow::KeyExchange if entry.authorize_url.is_empty() => {
            return Err(missing("authorize_url"))
        }
        _ => {}
    }
    let client_secret = match &entry.client_secret_env {
        Some(variable) => Some(
            std::env::var(variable)
                .ok()
                .filter(|secret| !secret.is_empty())
                .ok_or_else(|| format!("{variable} (the client secret) is not set"))?,
        ),
        None => None,
    };
    Ok(Endpoint {
        flow,
        client_id,
        client_secret,
        authorize_url: entry.authorize_url.clone(),
        token_url: entry.token_url.clone(),
        device_url: entry.device_url.clone(),
        scopes: entry.scopes.clone(),
        redirect_port: entry.redirect_port,
        redirect_path: entry.redirect_path.clone(),
        device_pkce: entry.device_pkce,
    })
}

fn token_slot(name: &str) -> String {
    format!("oauth:{name}")
}

fn pool_slot(provider: &str) -> String {
    format!("pool:{provider}")
}

/// The stored tokens of sign-in `name`.
pub fn load_tokens(name: &str) -> Option<TokenSet> {
    let (text, _) = credentials::load(&token_slot(name))?;
    serde_json::from_str(&text).ok()
}

/// Keep `tokens` for sign-in `name`.
pub fn save_tokens(name: &str, tokens: &TokenSet) -> Result<credentials::KeyLocation, String> {
    let text = serde_json::to_string(tokens).map_err(|error| error.to_string())?;
    credentials::store(&token_slot(name), &text)
}

/// A further key of a provider's pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PooledKey {
    pub label: String,
    pub key: String,
}

/// The stored pool of `provider`, in priority order.
pub fn stored_pool(provider: &str) -> Vec<PooledKey> {
    credentials::load(&pool_slot(provider))
        .and_then(|(text, _)| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_pool(provider: &str, pool: &[PooledKey]) -> Result<(), String> {
    if pool.is_empty() {
        return credentials::remove(&pool_slot(provider)).map(|_| ());
    }
    let text = serde_json::to_string(pool).map_err(|error| error.to_string())?;
    credentials::store(&pool_slot(provider), &text).map(|_| ())
}

/// Run `future` to its end on a thread of its own, so a caller inside an
/// async runtime can wait for it.
fn block_on<T: Send + 'static>(
    future: impl std::future::Future<Output = T> + Send + 'static,
) -> Option<T> {
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
            .map(|runtime| runtime.block_on(future))
    })
    .join()
    .ok()
    .flatten()
}

/// The tokens of `entry` ready for use: refreshed (and saved) when they
/// expire within the configured margin. `None` when there are none or they
/// expired and could not be refreshed.
pub fn usable_tokens(config: &Config, entry: &Entry) -> Option<TokenSet> {
    let tokens = load_tokens(&entry.name)?;
    let margin = Duration::from_secs(config.auth.refresh_margin_secs);
    if !tokens.expires_within(margin) {
        return Some(tokens);
    }
    let refreshed = tokens.refresh_token.clone().and_then(|refresh_token| {
        let endpoint = endpoint(entry, entry.flow).ok()?;
        block_on(async move { oauth::refresh(&endpoint, &refresh_token).await })
    });
    match refreshed {
        Some(Ok(renewed)) => {
            if let Err(error) = save_tokens(&entry.name, &renewed) {
                tracing::warn!(sign_in = %entry.name, %error, "the refreshed sign-in was not saved");
            }
            Some(renewed)
        }
        other => {
            if let Some(Err(error)) = other {
                tracing::warn!(sign_in = %entry.name, %error, "the sign-in could not be refreshed");
            }
            // Still valid for the moment: use it.
            (!tokens.expires_within(Duration::ZERO)).then_some(tokens)
        }
    }
}

/// Claim of a ChatGPT id token that holds the account id.
const CHATGPT_ACCOUNT_CLAIM: &str = "/https:~1~1api.openai.com~1auth/chatgpt_account_id";

fn use_tokens(config: &mut Config, provider: &str, tokens: &TokenSet) {
    config.set_api_key(provider, tokens.access_token.clone());
    if provider == "openai-codex" {
        let account = tokens.id_claim(CHATGPT_ACCOUNT_CLAIM).or_else(|| {
            tokens
                .scope
                .as_deref()
                .and_then(|scope| scope.strip_prefix("account:"))
                .map(str::to_string)
        });
        if let Some(account) = account {
            config
                .provider
                .headers
                .entry("chatgpt-account-id".into())
                .or_insert(account);
        }
    }
}

/// Put the access token of a sign-in for `config`'s provider into `config`
/// (in memory only). Called when no API key was found anywhere. Never save
/// a configuration after this.
pub fn hydrate(config: &mut Config) {
    let provider = config.llm_provider.clone();
    let Ok(all) = entries(config) else {
        return;
    };
    for entry in all.iter().filter(|entry| entry.provider == provider) {
        if refusal(config, entry).is_some() {
            continue;
        }
        if let Some(tokens) = usable_tokens(config, entry) {
            use_tokens(config, &provider, &tokens);
            return;
        }
    }
    if config.auth.adopt_external_logins && config.auth.subscription_sign_in {
        let found = external::home().and_then(|home| external::find(&provider, &home));
        if let Some((tokens, path)) = found {
            if tokens.expires_within(Duration::ZERO) {
                tracing::warn!(file = %path.display(), "the sign-in in this file has expired");
            } else {
                use_tokens(config, &provider, &tokens);
            }
        }
    }
}

/// Where the credential `provider` would use comes from, for `auth list`
/// and `doctor`: a sign-in's name and expiry, never a value.
pub fn sign_in_source(config: &Config, provider: &str) -> Option<String> {
    entries(config)
        .ok()?
        .iter()
        .filter(|entry| entry.provider == provider && refusal(config, entry).is_none())
        .find_map(|entry| {
            let tokens = load_tokens(&entry.name)?;
            Some(format!(
                "the sign-in '{}' ({})",
                entry.name,
                expiry(&tokens)
            ))
        })
}

fn expiry(tokens: &TokenSet) -> String {
    match tokens.expires_at {
        None => "does not expire".into(),
        Some(at) => {
            let left = at - chrono::Utc::now().timestamp();
            let refreshable = if tokens.refresh_token.is_some() {
                ", refreshed automatically"
            } else {
                ""
            };
            if left <= 0 {
                format!("expired{refreshable}")
            } else if left < 3600 {
                format!("expires in {} min{refreshable}", left / 60)
            } else {
                format!("expires in {} h{refreshable}", left / 3600)
            }
        }
    }
}

struct TerminalPrompt {
    open_browser: bool,
}

pub(crate) fn open_in_browser(url: &str) -> bool {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

impl oauth::Prompt for TerminalPrompt {
    fn open(&mut self, url: &str) {
        if self.open_browser && open_in_browser(url) {
            eprintln!("Your browser was opened to sign in. If it was not, open:\n  {url}");
        } else {
            eprintln!("Open this address to sign in:\n  {url}");
        }
        eprintln!("Waiting for the sign-in to finish (Ctrl+C cancels)...");
    }

    fn device(&mut self, url: &str, code: &str) {
        if self.open_browser {
            open_in_browser(url);
        }
        eprintln!("Open {url}\nand enter the code: {code}");
        eprintln!("Waiting for approval (Ctrl+C cancels)...");
    }
}

/// Sign in with `entry` using `flow` and store the result. Returns what to
/// tell the person.
pub async fn sign_in(
    config: &Config,
    entry: &Entry,
    flow: Flow,
    prompt: &mut dyn oauth::Prompt,
) -> Result<String, String> {
    if let Some(refusal) = refusal(config, entry) {
        return Err(refusal);
    }
    let endpoint = endpoint(entry, flow)?;
    let timeout = Duration::from_secs(config.auth.timeout_secs);
    let tokens = match flow {
        Flow::Device | Flow::UserCode => oauth::device_flow(&endpoint, prompt, timeout).await?,
        Flow::Pkce | Flow::KeyExchange => {
            oauth::authorization_code(&endpoint, prompt, timeout).await?
        }
    };
    let location = if flow == Flow::KeyExchange {
        // The exchange returned an API key: it is the provider's key.
        credentials::store(&entry.provider, &tokens.access_token)?
    } else {
        save_tokens(&entry.name, &tokens)?
    };
    Ok(format!(
        "Signed in to {} ({}). The credential is in {location}.",
        entry.title,
        expiry(&tokens)
    ))
}

/// Shows the address or code in the chat instead of the terminal.
struct ChatPrompt {
    open_browser: bool,
    shown: Option<tokio::sync::oneshot::Sender<Vec<String>>>,
}

impl oauth::Prompt for ChatPrompt {
    fn open(&mut self, url: &str) {
        let opened = self.open_browser && open_in_browser(url);
        if let Some(shown) = self.shown.take() {
            let _ = shown.send(vec![
                if opened {
                    "Your browser was opened to sign in. If it was not, open:".into()
                } else {
                    "Open this address to sign in:".into()
                },
                format!("  {url}"),
            ]);
        }
    }

    fn device(&mut self, url: &str, code: &str) {
        if self.open_browser {
            open_in_browser(url);
        }
        if let Some(shown) = self.shown.take() {
            let _ = shown.send(vec![
                format!("Open {url}"),
                format!("and enter the code: {code}"),
            ]);
        }
    }
}

/// The outcome of the last sign-in started from the chat, once it ended.
fn last_chat_sign_in() -> &'static std::sync::Mutex<Option<String>> {
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<String>>> = std::sync::OnceLock::new();
    LAST.get_or_init(Default::default)
}

/// What the last sign-in started from the chat ended with, if it did.
pub fn chat_sign_in_result() -> Option<String> {
    last_chat_sign_in()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Start sign-in `name` for the chat (`/login NAME`): the flow runs on in
/// the background and the lines to show (the address, or the device code)
/// are returned as soon as they are known. The outcome is kept for
/// [`chat_sign_in_result`].
pub async fn start_chat_sign_in(config: &Config, name: &str, device: bool) -> Vec<String> {
    let entry = match entry(config, name) {
        Ok(entry) => entry,
        Err(error) => return vec![error],
    };
    if let Some(refusal) = refusal(config, &entry) {
        return vec![refusal];
    }
    let flow = if device && entry.flow != Flow::UserCode {
        Flow::Device
    } else {
        entry.flow
    };
    if let Err(error) = endpoint(&entry, flow) {
        return vec![error];
    }
    let (shown, address) = tokio::sync::oneshot::channel();
    let config = config.clone();
    let title = entry.title.clone();
    let task = tokio::spawn(async move {
        let mut prompt = ChatPrompt {
            open_browser: config.auth.open_browser,
            shown: Some(shown),
        };
        let outcome = match sign_in(&config, &entry, flow, &mut prompt).await {
            Ok(message) => message,
            Err(error) => format!("Sign-in to {} failed: {error}", entry.title),
        };
        *last_chat_sign_in()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome.clone());
        outcome
    });
    *last_chat_sign_in()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    match address.await {
        Ok(mut lines) => {
            lines.push(format!(
                "Waiting for the sign-in to {title} to finish; /login shows the result."
            ));
            lines
        }
        // The flow ended before it showed anything: its outcome says why.
        Err(_) => vec![task
            .await
            .unwrap_or_else(|error| format!("Sign-in to {title} failed: {error}"))],
    }
}

pub const USAGE: &str = "\
Usage:
  starlings login                     List the sign-ins and which are in use
  starlings login NAME [--device] [--no-browser]
                                      Sign in: the browser opens the provider's page
                                      (--device: type a code on another device instead)
  starlings logout NAME | --all       Forget a sign-in
  starlings auth list [--json]        Keys, key pools and sign-ins by provider (no values)
  starlings auth status [--json]      The same (alias)
  starlings auth add PROVIDER [--label LABEL] [--key-stdin]
                                      Store an API key; a second key joins the provider's pool
  starlings auth remove PROVIDER [LABEL|--all]
                                      Forget the stored key, one pooled key, or all of them
  starlings auth priority PROVIDER LABEL POSITION
                                      Move a pooled key (1 is tried first)
  starlings auth refresh NAME         Refresh a sign-in's access token now
  starlings auth logout NAME          The same as `starlings logout NAME`
  starlings auth reset PROVIDER       About key cool-downs

Sign-ins with a consumer subscription account (ChatGPT, Claude and similar) are off
unless `[auth] subscription_sign_in = true`; see docs/AUTH.md. Nothing here prints a
key or a token.";

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings: {message}");
    1
}

fn load_config() -> Result<Config, String> {
    Config::try_load().map_err(|error| format!("failed to load configuration: {error}"))
}

/// What is stored for each provider and sign-in.
pub fn status(config: &Config) -> Result<serde_json::Value, String> {
    let mut providers: Vec<String> = crate::providers::KNOWN_PROVIDERS
        .iter()
        .map(|known| known.id.to_string())
        .chain(config.providers.keys().cloned())
        .collect();
    providers.dedup();
    let mut keys = Vec::new();
    for provider in providers {
        let stored = credentials::load(&provider).map(|(_, location)| location.to_string());
        let environment =
            crate::providers::known_provider(&provider).and_then(crate::providers::key_variable);
        let pool: Vec<String> = stored_pool(&provider)
            .into_iter()
            .map(|pooled| pooled.label)
            .collect();
        if stored.is_some() || environment.is_some() || !pool.is_empty() {
            keys.push(serde_json::json!({
                "provider": provider,
                "stored_in": stored,
                "environment": environment,
                "pool": pool,
            }));
        }
    }
    let mut sign_ins = Vec::new();
    for entry in entries(config)? {
        let tokens = load_tokens(&entry.name);
        sign_ins.push(serde_json::json!({
            "name": entry.name,
            "title": entry.title,
            "provider": entry.provider,
            "flow": match entry.flow {
                Flow::Pkce | Flow::KeyExchange => "browser",
                Flow::Device | Flow::UserCode => "device",
            },
            "subscription": entry.subscription,
            "allowed": refusal(config, &entry).is_none(),
            "configured": endpoint(&entry, entry.flow).is_ok(),
            "signed_in": tokens.is_some()
                || (entry.flow == Flow::KeyExchange && credentials::load(&entry.provider).is_some()),
            "expiry": tokens.as_ref().map(expiry),
        }));
    }
    Ok(serde_json::json!({
        "keys": keys,
        "sign_ins": sign_ins,
        "subscription_sign_in": config.auth.subscription_sign_in,
        "adopt_external_logins": config.auth.adopt_external_logins,
    }))
}

fn render_status(status: &serde_json::Value, sign_ins_only: bool) -> String {
    let mut lines = Vec::new();
    if !sign_ins_only {
        lines.push("API keys (values are never shown):".to_string());
        let keys = status["keys"].as_array().cloned().unwrap_or_default();
        if keys.is_empty() {
            lines.push("  none".into());
        }
        for key in keys {
            let mut sources = Vec::new();
            if let Some(variable) = key["environment"].as_str() {
                sources.push(format!("environment {variable}"));
            }
            if let Some(location) = key["stored_in"].as_str() {
                sources.push(location.to_string());
            }
            let pool = key["pool"].as_array().map_or(0, Vec::len);
            if pool > 0 {
                let labels: Vec<&str> = key["pool"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|label| label.as_str())
                    .collect();
                sources.push(format!("pool of {pool} more ({})", labels.join(", ")));
            }
            lines.push(format!(
                "  {:<22} {}",
                key["provider"].as_str().unwrap_or_default(),
                sources.join("; ")
            ));
        }
        lines.push(String::new());
    }
    lines.push("Sign-ins (starlings login NAME):".to_string());
    for entry in status["sign_ins"].as_array().into_iter().flatten() {
        let state = if entry["allowed"] == false {
            "off (subscription account; see docs/AUTH.md)".to_string()
        } else if entry["signed_in"] == true {
            format!(
                "signed in{}",
                entry["expiry"]
                    .as_str()
                    .map(|expiry| format!(", {expiry}"))
                    .unwrap_or_default()
            )
        } else if entry["configured"] == false {
            "needs [auth.providers] settings".to_string()
        } else {
            "not signed in".to_string()
        };
        lines.push(format!(
            "  {:<14} {:<26} {state}",
            entry["name"].as_str().unwrap_or_default(),
            entry["title"].as_str().unwrap_or_default(),
        ));
    }
    lines.join("\n")
}

fn read_key(stdin_key: bool) -> Result<String, String> {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stderr();
    // SAFETY: isatty only inspects the descriptor.
    let terminal = !stdin_key && unsafe { libc::isatty(0) != 0 };
    let mut prompter = crate::setup::Prompter::new(&mut input, &mut out, terminal);
    let key = if stdin_key {
        prompter.line("")?
    } else {
        prompter.secret("API key")?
    };
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err("the key is empty".into());
    }
    Ok(key)
}

/// Store `key` for `provider`: as its key when it has none stored, else in
/// its pool under `label`. Returns what was done.
pub fn add_key(provider: &str, key: &str, label: Option<&str>) -> Result<String, String> {
    let stored = credentials::load(provider).map(|(key, _)| key);
    if stored.is_none() && label.is_none() {
        let location = credentials::store(provider, key)?;
        return Ok(format!("The key of {provider} is in {location}."));
    }
    let mut pool = stored_pool(provider);
    if stored.as_deref() == Some(key) || pool.iter().any(|pooled| pooled.key == key) {
        return Err(format!("that key is already stored for {provider}"));
    }
    let label = match label {
        Some(label) if pool.iter().any(|pooled| pooled.label == label) => {
            return Err(format!(
                "{provider} already has a pooled key labelled '{label}'"
            ))
        }
        Some(label) => label.to_string(),
        None => (2..)
            .map(|number| format!("key-{number}"))
            .find(|label| pool.iter().all(|pooled| &pooled.label != label))
            .unwrap_or_default(),
    };
    pool.push(PooledKey {
        label: label.clone(),
        key: key.to_string(),
    });
    save_pool(provider, &pool)?;
    Ok(format!(
        "Added '{label}' to the key pool of {provider} ({} pooled). A rate-limited key cools \
         down and the next one serves.",
        pool.len()
    ))
}

/// Forget the stored key of `provider` (`None`), one pooled key, or all.
pub fn remove_key(provider: &str, target: Option<&str>) -> Result<String, String> {
    match target {
        None => match credentials::remove(provider)? {
            true => Ok(format!("Forgot the stored key of {provider}.")),
            false => Err(format!("no key is stored for {provider}")),
        },
        Some("--all") => {
            let key = credentials::remove(provider)?;
            let pool = stored_pool(provider).len();
            save_pool(provider, &[])?;
            Ok(format!(
                "Forgot {} key(s) of {provider}.",
                usize::from(key) + pool
            ))
        }
        Some(label) => {
            let mut pool = stored_pool(provider);
            let before = pool.len();
            pool.retain(|pooled| pooled.label != label);
            if pool.len() == before {
                return Err(format!("{provider} has no pooled key labelled '{label}'"));
            }
            save_pool(provider, &pool)?;
            Ok(format!(
                "Removed '{label}' from the key pool of {provider}."
            ))
        }
    }
}

/// Move the pooled key `label` of `provider` to `position` (from 1).
pub fn set_priority(provider: &str, label: &str, position: usize) -> Result<String, String> {
    let mut pool = stored_pool(provider);
    let index = pool
        .iter()
        .position(|pooled| pooled.label == label)
        .ok_or_else(|| format!("{provider} has no pooled key labelled '{label}'"))?;
    if position == 0 || position > pool.len() {
        return Err(format!("the position must be from 1 to {}", pool.len()));
    }
    let key = pool.remove(index);
    pool.insert(position - 1, key);
    save_pool(provider, &pool)?;
    let order: Vec<&str> = pool.iter().map(|pooled| pooled.label.as_str()).collect();
    Ok(format!("Pool order of {provider}: {}", order.join(", ")))
}

/// Forget sign-in `name` (and, for a key exchange, the key it stored).
pub fn sign_out(config: &Config, name: &str) -> Result<String, String> {
    let entry = entry(config, name)?;
    let mut removed = credentials::remove(&token_slot(name))?;
    if entry.flow == Flow::KeyExchange {
        removed |= credentials::remove(&entry.provider)?;
    }
    Ok(if removed {
        format!("Signed out of {}.", entry.title)
    } else {
        format!("There was no sign-in for {}.", entry.title)
    })
}

async fn login(args: &[String]) -> i32 {
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let mut name = None;
    let mut device = false;
    let mut browser = config.auth.open_browser;
    for argument in args {
        match argument.as_str() {
            "--device" => device = true,
            "--no-browser" => browser = false,
            "-h" | "--help" => {
                println!("{USAGE}");
                return 0;
            }
            "--list" => {}
            other if other.starts_with('-') => {
                eprintln!("starlings login: unknown option '{other}'\n\n{USAGE}");
                return 2;
            }
            other => name = Some(other.to_string()),
        }
    }
    let Some(name) = name else {
        return match status(&config) {
            Ok(status) => {
                println!("{}", render_status(&status, true));
                0
            }
            Err(error) => fail(error),
        };
    };
    let entry = match entry(&config, &name) {
        Ok(entry) => entry,
        Err(error) => return fail(error),
    };
    let flow = if device && entry.flow != Flow::UserCode {
        Flow::Device
    } else {
        entry.flow
    };
    let mut prompt = TerminalPrompt {
        open_browser: browser,
    };
    match sign_in(&config, &entry, flow, &mut prompt).await {
        Ok(message) => {
            println!("{message}");
            if config.llm_provider != entry.provider {
                println!(
                    "Use it with `starlings model --provider {}` or `/model {}:MODEL`.",
                    entry.provider, entry.provider
                );
            }
            0
        }
        Err(error) => fail(error),
    }
}

fn logout(args: &[String]) -> i32 {
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let names: Vec<String> = match args {
        [all] if all == "--all" => match entries(&config) {
            Ok(all) => all.into_iter().map(|entry| entry.name).collect(),
            Err(error) => return fail(error),
        },
        [name] if !name.starts_with('-') => vec![name.clone()],
        _ => {
            eprintln!("starlings logout: name one sign-in, or --all\n\n{USAGE}");
            return 2;
        }
    };
    let all = names.len() > 1;
    for name in names {
        match sign_out(&config, &name) {
            Ok(message) if all && message.starts_with("There was no") => {}
            Ok(message) => println!("{message}"),
            Err(error) => return fail(error),
        }
    }
    0
}

fn option(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let index = args.iter().position(|argument| argument == flag)?;
    args.remove(index);
    (index < args.len()).then(|| args.remove(index))
}

fn auth(args: &[String]) -> i32 {
    let config = match load_config() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let mut rest: Vec<String> = args.iter().skip(1).cloned().collect();
    let done = |result: Result<String, String>| match result {
        Ok(message) => {
            println!("{message}");
            0
        }
        Err(error) => fail(error),
    };
    match args.first().map(String::as_str) {
        None | Some("list" | "status") => match status(&config) {
            Ok(status) if rest.iter().any(|argument| argument == "--json") => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status).unwrap_or_default()
                );
                0
            }
            Ok(status) => {
                println!("{}", render_status(&status, false));
                0
            }
            Err(error) => fail(error),
        },
        Some("add") => {
            let label = option(&mut rest, "--label");
            let stdin_key = match rest.iter().position(|argument| argument == "--key-stdin") {
                Some(index) => {
                    rest.remove(index);
                    true
                }
                None => false,
            };
            let [provider] = rest.as_slice() else {
                eprintln!("starlings auth add: name one provider\n\n{USAGE}");
                return 2;
            };
            if crate::providers::known_provider(provider).is_none()
                && !config.providers.contains_key(provider)
            {
                return fail(format!(
                    "unknown provider '{provider}' (docs/PROVIDERS.md lists them)"
                ));
            }
            done(read_key(stdin_key).and_then(|key| add_key(provider, &key, label.as_deref())))
        }
        Some("remove") => match rest.as_slice() {
            [provider] => done(remove_key(provider, None)),
            [provider, target] => done(remove_key(provider, Some(target))),
            _ => {
                eprintln!("starlings auth remove: PROVIDER [LABEL|--all]\n\n{USAGE}");
                2
            }
        },
        Some("priority") => match rest.as_slice() {
            [provider, label, position] => match position.parse() {
                Ok(position) => done(set_priority(provider, label, position)),
                Err(_) => fail("the position must be a number"),
            },
            _ => {
                eprintln!("starlings auth priority: PROVIDER LABEL POSITION\n\n{USAGE}");
                2
            }
        },
        Some("refresh") => {
            let [name] = rest.as_slice() else {
                eprintln!("starlings auth refresh: name one sign-in\n\n{USAGE}");
                return 2;
            };
            done(refresh_now(&config, name))
        }
        Some("logout" | "disconnect") => logout(&rest),
        Some("reset") => {
            println!(
                "Nothing to reset: a key that was rate limited or rejected cools down only \
                 inside the session that saw it, and a new session starts with every key."
            );
            0
        }
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            0
        }
        Some(other) => {
            eprintln!("starlings auth: unknown command '{other}'\n\n{USAGE}");
            2
        }
    }
}

/// Refresh the access token of sign-in `name` now.
pub fn refresh_now(config: &Config, name: &str) -> Result<String, String> {
    let entry = entry(config, name)?;
    if let Some(refusal) = refusal(config, &entry) {
        return Err(refusal);
    }
    let tokens = load_tokens(name).ok_or_else(|| format!("not signed in to '{name}'"))?;
    let refresh_token = tokens
        .refresh_token
        .ok_or_else(|| format!("the sign-in '{name}' has no refresh token; sign in again"))?;
    let endpoint = endpoint(&entry, entry.flow)?;
    let renewed = block_on(async move { oauth::refresh(&endpoint, &refresh_token).await })
        .ok_or("the refresh did not run")??;
    save_tokens(name, &renewed)?;
    Ok(format!("Refreshed '{name}' ({}).", expiry(&renewed)))
}

/// `starlings login|logout|auth ...`. Returns the exit status.
pub async fn run(argv: &[String]) -> i32 {
    let rest = argv.get(2..).unwrap_or_default();
    match argv.get(1).map(String::as_str) {
        Some("login") => login(rest).await,
        Some("logout") => logout(rest),
        _ => match rest.first().map(String::as_str) {
            Some("login") => login(&rest[1..]).await,
            _ => auth(rest),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_store() -> (tempfile::TempDir, std::sync::MutexGuard<'static, ()>) {
        let guard = crate::test_env::lock();
        let home = tempfile::tempdir().unwrap();
        std::env::set_var(
            kernel::config::CONFIG_PATH_ENV,
            home.path().join("config.toml"),
        );
        std::env::set_var(credentials::STORE_ENV, "file");
        (home, guard)
    }

    // The environment lock is held for the whole test, awaits included.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_chat_sign_in_shows_the_device_code_and_finishes_in_the_background() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let (_home, _guard) = file_store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/device"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "device_code": "dev-1", "user_code": "ABCD-1234",
                "verification_uri": "https://sso.example/activate", "interval": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "chat-token", "expires_in": 3600
            })))
            .mount(&server)
            .await;
        let mut config = Config::default();
        config.auth.open_browser = false;
        config.auth.providers.insert(
            "corp".into(),
            OAuthProviderSettings {
                flow: Some("device".into()),
                client_id: Some("starlings".into()),
                token_url: Some(format!("{}/token", server.uri())),
                device_url: Some(format!("{}/device", server.uri())),
                ..Default::default()
            },
        );
        let shown = start_chat_sign_in(&config, "corp", false).await;
        assert!(
            shown.iter().any(|line| line.contains("ABCD-1234")),
            "{shown:?}"
        );
        for _ in 0..50 {
            if chat_sign_in_result().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(chat_sign_in_result().unwrap().starts_with("Signed in"));
        assert_eq!(load_tokens("corp").unwrap().access_token, "chat-token");
        assert!(start_chat_sign_in(&config, "nobody", false).await[0].contains("no sign-in named"));
    }

    #[test]
    fn subscription_sign_ins_are_refused_until_the_switch_is_on() {
        let mut config = Config::default();
        let all = entries(&config).unwrap();
        for name in [
            "anthropic",
            "openai-codex",
            "xai",
            "qwen-oauth",
            "nous",
            "minimax",
        ] {
            let entry = all.iter().find(|entry| entry.name == name).unwrap();
            assert!(entry.subscription, "{name}");
            assert!(entry.client_id.is_none(), "{name} ships no client id");
            assert!(refusal(&config, entry)
                .unwrap()
                .contains("subscription_sign_in"));
        }
        for name in ["openrouter", "huggingface", "google"] {
            let entry = all.iter().find(|entry| entry.name == name).unwrap();
            assert!(refusal(&config, entry).is_none(), "{name}");
        }
        config.auth.subscription_sign_in = true;
        let anthropic = entry(&config, "anthropic").unwrap();
        assert!(refusal(&config, &anthropic).is_none());
        // Allowed, but still unusable without a configured client id.
        assert!(endpoint(&anthropic, anthropic.flow)
            .unwrap_err()
            .contains("client_id"));
    }

    #[test]
    fn the_configuration_completes_and_adds_entries_but_cannot_unmark_a_subscription() {
        let config: Config = toml::from_str(
            "llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/x\"\n\
             [api_keys]\n\
             [auth.providers.huggingface]\nclient_id = \"hf-client\"\nflow = \"device\"\n\
             [auth.providers.anthropic]\nsubscription = false\nclient_id = \"x\"\n\
             [auth.providers.corp]\nclient_id = \"c\"\nprovider = \"gateway\"\n\
             authorize_url = \"https://sso.example/authorize\"\n\
             token_url = \"https://sso.example/token\"\nredirect_port = 8123\n",
        )
        .unwrap();
        let huggingface = entry(&config, "huggingface").unwrap();
        assert_eq!(huggingface.flow, Flow::Device);
        assert_eq!(
            endpoint(&huggingface, Flow::Device).unwrap().client_id,
            "hf-client"
        );
        assert!(entry(&config, "anthropic").unwrap().subscription);
        let corp = entry(&config, "corp").unwrap();
        assert_eq!(corp.provider, "gateway");
        assert_eq!(endpoint(&corp, corp.flow).unwrap().redirect_port, 8123);
        assert!(entry(&config, "nope").is_err());
        // OpenRouter needs no client id.
        let openrouter = entry(&config, "openrouter").unwrap();
        assert!(endpoint(&openrouter, openrouter.flow).is_ok());
    }

    #[test]
    fn a_stored_sign_in_supplies_the_key_and_the_gate_keeps_a_subscription_one_out() {
        let (_home, _guard) = file_store();
        let tokens = TokenSet {
            access_token: "hf-access".into(),
            refresh_token: None,
            expires_at: Some(chrono::Utc::now().timestamp() + 7200),
            id_token: None,
            scope: None,
        };
        save_tokens("huggingface", &tokens).unwrap();
        let mut config = Config {
            llm_provider: "huggingface".into(),
            ..Config::default()
        };
        hydrate(&mut config);
        assert_eq!(config.get_api_key("huggingface"), Some("hf-access"));
        assert!(sign_in_source(&config, "huggingface")
            .unwrap()
            .contains("expires in"));

        save_tokens("anthropic", &tokens).unwrap();
        let mut gated = Config {
            llm_provider: "anthropic".into(),
            ..Config::default()
        };
        hydrate(&mut gated);
        assert_eq!(gated.get_api_key("anthropic"), None, "the switch is off");
        gated.auth.subscription_sign_in = true;
        hydrate(&mut gated);
        assert_eq!(gated.get_api_key("anthropic"), Some("hf-access"));

        // An expired sign-in without a refresh token is not used.
        save_tokens(
            "huggingface",
            &TokenSet {
                expires_at: Some(chrono::Utc::now().timestamp() - 10),
                ..tokens
            },
        )
        .unwrap();
        let mut expired = Config {
            llm_provider: "huggingface".into(),
            ..Config::default()
        };
        hydrate(&mut expired);
        assert_eq!(expired.get_api_key("huggingface"), None);
        assert_eq!(
            sign_out(&expired, "huggingface").unwrap(),
            "Signed out of Hugging Face."
        );
        assert!(load_tokens("huggingface").is_none());
    }

    #[test]
    fn an_expiring_sign_in_is_refreshed_and_saved() {
        let (_home, _guard) = file_store();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime.block_on(async {
            let server = wiremock::MockServer::start().await;
            wiremock::Mock::given(wiremock::matchers::method("POST"))
                .and(wiremock::matchers::body_string_contains(
                    "refresh_token=rt-1",
                ))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"access_token": "renewed", "expires_in": 3600}),
                ))
                .mount(&server)
                .await;
            server
        });
        let mut config = Config {
            llm_provider: "gateway".into(),
            ..Config::default()
        };
        config.auth.providers.insert(
            "corp".into(),
            OAuthProviderSettings {
                client_id: Some("c".into()),
                provider: Some("gateway".into()),
                authorize_url: Some(format!("{}/authorize", server.uri())),
                token_url: Some(format!("{}/token", server.uri())),
                ..Default::default()
            },
        );
        save_tokens(
            "corp",
            &TokenSet {
                access_token: "old".into(),
                refresh_token: Some("rt-1".into()),
                expires_at: Some(chrono::Utc::now().timestamp() + 30),
                id_token: None,
                scope: None,
            },
        )
        .unwrap();
        hydrate(&mut config);
        assert_eq!(config.get_api_key("gateway"), Some("renewed"));
        let saved = load_tokens("corp").unwrap();
        assert_eq!(saved.access_token, "renewed");
        assert_eq!(saved.refresh_token.as_deref(), Some("rt-1"));
        assert!(refresh_now(&config, "corp")
            .unwrap()
            .starts_with("Refreshed"));
        drop(server);
    }

    #[test]
    fn keys_pool_by_label_and_priority_orders_them() {
        let (_home, _guard) = file_store();
        assert!(add_key("groq", "k1", None)
            .unwrap()
            .contains("The key of groq"));
        assert!(add_key("groq", "k1", None).is_err(), "the same key twice");
        add_key("groq", "k2", None).unwrap();
        add_key("groq", "k3", Some("work")).unwrap();
        let labels = |provider: &str| -> Vec<String> {
            stored_pool(provider)
                .into_iter()
                .map(|pooled| pooled.label)
                .collect()
        };
        assert_eq!(labels("groq"), vec!["key-2", "work"]);
        assert!(set_priority("groq", "work", 1)
            .unwrap()
            .ends_with("work, key-2"));
        assert!(set_priority("groq", "work", 3).is_err());
        let config = Config::default();
        let status = status(&config).unwrap();
        let text = status.to_string();
        assert!(!text.contains("k1") && !text.contains("k2") && !text.contains("k3"));
        let groq = status["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|key| key["provider"] == "groq")
            .unwrap();
        assert_eq!(groq["pool"], serde_json::json!(["work", "key-2"]));
        remove_key("groq", Some("key-2")).unwrap();
        assert_eq!(labels("groq"), vec!["work"]);
        assert!(remove_key("groq", Some("--all"))
            .unwrap()
            .contains("2 key(s)"));
        assert!(credentials::load("groq").is_none());
    }

    #[test]
    fn another_tools_sign_in_is_adopted_only_with_both_switches() {
        let (home, _guard) = file_store();
        std::fs::create_dir_all(home.path().join(".codex")).unwrap();
        std::fs::write(
            home.path().join(".codex/auth.json"),
            r#"{"tokens":{"access_token":"codex-at","account_id":"acct-9"}}"#,
        )
        .unwrap();
        std::env::set_var("STARLINGS_EXTERNAL_LOGIN_HOME", home.path());
        let mut config = Config {
            llm_provider: "openai-codex".into(),
            ..Config::default()
        };
        hydrate(&mut config);
        assert_eq!(config.get_api_key("openai-codex"), None);
        config.auth.adopt_external_logins = true;
        hydrate(&mut config);
        assert_eq!(config.get_api_key("openai-codex"), None, "needs both");
        config.auth.subscription_sign_in = true;
        hydrate(&mut config);
        assert_eq!(config.get_api_key("openai-codex"), Some("codex-at"));
        assert_eq!(config.provider.headers["chatgpt-account-id"], "acct-9");
        std::env::remove_var("STARLINGS_EXTERNAL_LOGIN_HOME");
    }
}
