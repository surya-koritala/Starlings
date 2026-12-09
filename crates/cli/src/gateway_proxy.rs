//! `starlings gateway proxy start|status|providers`: a local
//! OpenAI-compatible endpoint over the providers this user has signed in
//! to or stored a key for. A request goes straight to the provider's
//! adapter, with no agent loop: other programs on this machine use the
//! user's models through one address and one key.
//!
//! Routes: `GET /health` (no key), `GET /v1/models`, `POST
//! /v1/chat/completions` (`stream` sends the whole answer as one chunk).
//! A model is named `provider:model`, or a model of the configured
//! provider. See `docs/GATEWAY.md`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kernel::config::Config;
use kernel::connector::{
    LlmProviderAdapter, LlmRequestOptions, LlmResponse, StandardMessage, ToolCall, ToolDefinition,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};

use crate::api_server::http::{self, ApiError, Request, Response, Sse};

/// The address the proxy listens on when none is configured.
pub const DEFAULT_BIND: &str = "127.0.0.1:7791";

/// `[proxy]` in the configuration file.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxySettings {
    /// Address to listen on.
    pub bind: String,
    /// Environment variable that holds the key clients send.
    pub key_env: String,
    /// The key itself; with neither, one is generated once and kept in
    /// `<data_dir>/proxy/key`.
    pub key: Option<String>,
    /// Allow an address that is not loopback (no TLS: put it behind one).
    pub allow_remote: bool,
    /// Providers served; empty serves every signed-in one.
    pub providers: Vec<String>,
    /// Largest request body in bytes.
    pub max_body_bytes: usize,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            bind: DEFAULT_BIND.into(),
            key_env: "STARLINGS_PROXY_KEY".into(),
            key: None,
            allow_remote: false,
            providers: Vec::new(),
            max_body_bytes: 32 * 1024 * 1024,
        }
    }
}

impl ProxySettings {
    /// Read `[proxy]` from the configuration file; missing means defaults.
    pub fn load(path: &Path) -> Result<Self, String> {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Ok(Self::default());
        };
        let table: toml::Table =
            toml::from_str(&text).map_err(|error| format!("the configuration file: {error}"))?;
        match table.get("proxy") {
            Some(value) => value
                .clone()
                .try_into()
                .map_err(|error| format!("[proxy]: {error}")),
            None => Ok(Self::default()),
        }
    }
}

/// Providers with a credential this user can use: the configured one,
/// and every known or configured provider with a stored key, a key in the
/// environment, a key pool or a sign-in.
pub fn signed_in_providers(config: &Config) -> Vec<String> {
    let mut ids: Vec<String> = std::iter::once(config.llm_provider.clone())
        .chain(
            crate::providers::KNOWN_PROVIDERS
                .iter()
                .map(|known| known.id.to_string()),
        )
        .chain(config.providers.keys().cloned())
        .filter(|id| !id.is_empty())
        .collect();
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    ids.into_iter()
        .filter(|id| {
            *id == config.llm_provider
                || crate::credentials::load(id).is_some()
                || !crate::auth::stored_pool(id).is_empty()
                || crate::auth::sign_in_source(config, id).is_some()
                || crate::providers::known_provider(id).is_some_and(|known| {
                    known
                        .key_env
                        .iter()
                        .any(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()))
                })
        })
        .collect()
}

/// The configuration that serves `model` of `provider`, credentials
/// filled in as a run would.
fn provider_config(config: &Config, provider: &str, model: Option<&str>) -> Config {
    let mut role = crate::providers::config_for_model(config, Some(provider), model, None);
    if role.default_model.is_empty() {
        if let Some(known) = crate::providers::known_provider(provider) {
            role.default_model = known.default_model.to_string();
        }
    }
    crate::credentials::hydrate(&mut role);
    crate::auth::hydrate(&mut role);
    role
}

/// The proxy: settings, the providers it serves and an adapter per model.
pub struct Proxy {
    config: Config,
    key: String,
    providers: Vec<String>,
    adapters: Mutex<HashMap<(String, String), Arc<dyn LlmProviderAdapter>>>,
    max_body_bytes: usize,
}

impl Proxy {
    /// Build the proxy for `config` and `settings` with `key`.
    pub fn new(config: Config, settings: &ProxySettings, key: String) -> Arc<Self> {
        let providers = signed_in_providers(&config)
            .into_iter()
            .filter(|id| settings.providers.is_empty() || settings.providers.contains(id))
            .collect();
        Arc::new(Self {
            config,
            key,
            providers,
            adapters: Mutex::new(HashMap::new()),
            max_body_bytes: settings.max_body_bytes,
        })
    }

    /// The providers served.
    pub fn providers(&self) -> &[String] {
        &self.providers
    }

    /// `(provider, model)` for a requested model name.
    fn route(&self, requested: &str) -> Result<(String, String), ApiError> {
        let (provider, model) = match requested.split_once(':') {
            Some((provider, model)) if self.providers.iter().any(|id| id == provider) => {
                (provider.to_string(), model.to_string())
            }
            _ => (self.config.llm_provider.clone(), requested.to_string()),
        };
        if !self.providers.contains(&provider) {
            return Err(ApiError::not_found(format!(
                "provider '{provider}' is not signed in here"
            )));
        }
        Ok((provider, model))
    }

    fn adapter(
        &self,
        provider: &str,
        model: &str,
    ) -> Result<Arc<dyn LlmProviderAdapter>, ApiError> {
        let key = (provider.to_string(), model.to_string());
        if let Some(adapter) = self.adapters.lock().expect("adapter lock").get(&key) {
            return Ok(Arc::clone(adapter));
        }
        let role = provider_config(
            &self.config,
            provider,
            Some(model).filter(|m| !m.is_empty()),
        );
        let adapter = crate::providers::provider_from_config(&role).ok_or_else(|| {
            ApiError::server(format!(
                "provider '{provider}' could not be set up: check its key or endpoint"
            ))
        })?;
        self.adapters
            .lock()
            .expect("adapter lock")
            .insert(key, Arc::clone(&adapter));
        Ok(adapter)
    }

    /// The model a provider serves when a request names only the provider.
    fn default_model(&self, provider: &str) -> String {
        provider_config(&self.config, provider, None).default_model
    }

    /// Serve until the listener fails.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            };
            let proxy = Arc::clone(&self);
            tokio::spawn(async move { proxy.handle(stream).await });
        }
    }

    async fn handle(self: Arc<Self>, mut stream: TcpStream) {
        let request = match http::read_request(&mut stream, self.max_body_bytes).await {
            Ok(request) => request,
            Err(http::ReadError::Closed) => return,
            Err(_) => {
                let error = ApiError::invalid("malformed or oversized request");
                let _ = http::write_response(&mut stream, error.into(), &[]).await;
                return;
            }
        };
        let answer = match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/health") => Ok(Response::ok(
                json!({"status": "ok", "providers": self.providers}),
            )),
            _ if request.token() != Some(self.key.as_str()) => Err(ApiError::unauthorized()),
            ("GET", "/v1/models") => Ok(Response::ok(self.models())),
            ("POST", "/v1/chat/completions") => {
                return self.chat(request, stream).await;
            }
            _ => Err(ApiError::not_found("no such route")),
        };
        let response = answer.unwrap_or_else(Response::from);
        let _ = http::write_response(&mut stream, response, &[]).await;
    }

    fn models(&self) -> Value {
        let data: Vec<Value> = self
            .providers
            .iter()
            .map(|provider| {
                json!({
                    "id": format!("{provider}:{}", self.default_model(provider)),
                    "object": "model",
                    "owned_by": provider,
                })
            })
            .collect();
        json!({"object": "list", "data": data})
    }

    async fn chat(self: Arc<Self>, request: Request, mut stream: TcpStream) {
        let prepared = request.json().and_then(|body| {
            let requested = body["model"].as_str().unwrap_or_default().to_string();
            let (provider, model) = self.route(&requested)?;
            let messages = messages_from(&body["messages"])?;
            let tools = tools_from(&body["tools"]);
            let options = LlmRequestOptions {
                max_output_tokens: body["max_tokens"]
                    .as_u64()
                    .or_else(|| body["max_completion_tokens"].as_u64())
                    .and_then(|tokens| u32::try_from(tokens).ok()),
                ..Default::default()
            };
            Ok((
                provider,
                model,
                messages,
                tools,
                options,
                body["stream"] == true,
            ))
        });
        let (provider, model, messages, tools, options, streaming) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let _ = http::write_response(&mut stream, error.into(), &[]).await;
                return;
            }
        };
        let result = async {
            let adapter = self.adapter(&provider, &model)?;
            let session = adapter
                .create_session()
                .await
                .map_err(|error| upstream(&error))?;
            session
                .send_with_options(messages, &tools, options)
                .await
                .map_err(|error| upstream(&error))
        }
        .await;
        let name = format!("{provider}:{model}");
        match result {
            Ok(reply) if streaming => {
                let mut sse = Sse::start(stream, &[]).await;
                sse.data(&completion(&name, &reply, true)).await;
                sse.done().await;
                sse.finish().await;
            }
            Ok(reply) => {
                let _ = http::write_response(
                    &mut stream,
                    Response::ok(completion(&name, &reply, false)),
                    &[],
                )
                .await;
            }
            Err(error) => {
                let _ = http::write_response(&mut stream, error.into(), &[]).await;
            }
        }
    }
}

fn upstream(error: &kernel::ConnectorError) -> ApiError {
    let status = match error {
        kernel::ConnectorError::RateLimited(_) => 429,
        _ => 502,
    };
    ApiError::new(status, "upstream_error", error.to_string())
}

/// The text of an OpenAI `content`: a string, or the text parts of a list.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn messages_from(value: &Value) -> Result<Vec<StandardMessage>, ApiError> {
    let list = value
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or_else(|| ApiError::invalid("messages must be a non-empty list"))?;
    list.iter()
        .map(|message| {
            let role = message["role"]
                .as_str()
                .ok_or_else(|| ApiError::invalid("each message needs a role"))?;
            let role = if role == "developer" { "system" } else { role };
            let calls = message["tool_calls"].as_array().map(|calls| {
                calls
                    .iter()
                    .map(|call| {
                        let raw = call["function"]["arguments"].as_str().unwrap_or("{}");
                        ToolCall::from_raw_arguments(
                            call["id"].as_str().unwrap_or_default(),
                            call["function"]["name"].as_str().unwrap_or_default(),
                            raw,
                        )
                    })
                    .collect()
            });
            Ok(StandardMessage {
                role: role.to_string(),
                content: text_of(&message["content"]),
                tool_calls: calls,
                tool_call_id: message["tool_call_id"].as_str().map(str::to_string),
                attachments: Vec::new(),
                provider_metadata: None,
            })
        })
        .collect()
}

fn tools_from(value: &Value) -> Vec<ToolDefinition> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            let function = &tool["function"];
            Some(ToolDefinition {
                name: function["name"].as_str()?.to_string(),
                description: function["description"].as_str().unwrap_or_default().into(),
                parameters: function
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object"})),
            })
        })
        .collect()
}

/// A chat completion (or, with `chunk`, its one stream chunk).
fn completion(model: &str, reply: &LlmResponse, chunk: bool) -> Value {
    let calls: Vec<Value> = reply
        .tool_calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            json!({
                "index": index,
                "id": call.id,
                "type": "function",
                "function": {"name": call.name, "arguments": call.arguments.to_string()},
            })
        })
        .collect();
    let finish = if calls.is_empty() {
        reply.finish_reason.clone().unwrap_or_else(|| "stop".into())
    } else {
        "tool_calls".into()
    };
    let mut message = json!({"role": "assistant", "content": reply.content});
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    let id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
    let created = chrono::Utc::now().timestamp();
    if chunk {
        return json!({
            "id": id, "object": "chat.completion.chunk", "created": created, "model": model,
            "choices": [{"index": 0, "delta": message, "finish_reason": finish}],
        });
    }
    json!({
        "id": id, "object": "chat.completion", "created": created, "model": model,
        "choices": [{"index": 0, "message": message, "finish_reason": finish}],
        "usage": {
            "prompt_tokens": reply.usage.input_tokens,
            "completion_tokens": reply.usage.output_tokens,
            "total_tokens": reply.usage.input_tokens.saturating_add(reply.usage.output_tokens),
        },
    })
}

fn load() -> Result<(Config, ProxySettings), String> {
    let config =
        Config::try_load().map_err(|error| format!("failed to load configuration: {error}"))?;
    let settings = ProxySettings::load(&kernel::config::config_file_path())?;
    Ok((config, settings))
}

/// `starlings gateway proxy …`.
pub async fn run(args: &[String]) -> i32 {
    let outcome = match args.first().map(String::as_str) {
        Some("start") => start(&args[1..]).await,
        Some("status") => status().await,
        Some("providers") => load().map(|(config, settings)| {
            let served: Vec<String> = signed_in_providers(&config)
                .into_iter()
                .filter(|id| settings.providers.is_empty() || settings.providers.contains(id))
                .collect();
            for provider in &served {
                println!("{provider}");
            }
            if served.is_empty() {
                println!("no signed-in providers (starlings auth login, or starlings setup)");
            }
        }),
        _ => {
            println!("{PROXY_USAGE}");
            return i32::from(args.is_empty());
        }
    };
    match outcome {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("starlings gateway proxy: {error}");
            1
        }
    }
}

/// Usage of `starlings gateway proxy`.
pub const PROXY_USAGE: &str = "\
starlings gateway proxy start [--bind ADDR]   Serve an OpenAI-compatible endpoint over your
                                              signed-in providers (key: STARLINGS_PROXY_KEY,
                                              [proxy] key, or one generated once)
starlings gateway proxy status                Whether a proxy answers at [proxy] bind
starlings gateway proxy providers             The providers it serves";

async fn start(args: &[String]) -> Result<(), String> {
    let (config, mut settings) = load()?;
    if let Some(at) = args.iter().position(|arg| arg == "--bind") {
        settings.bind = args.get(at + 1).cloned().ok_or("--bind needs an address")?;
    }
    if !settings.allow_remote && !crate::api_server::is_loopback_bind(&settings.bind) {
        return Err(format!(
            "{} is not a loopback address; set [proxy] allow_remote = true to serve it",
            settings.bind
        ));
    }
    let (key, generated) = crate::api_server::resolve_key_in(
        settings.key.as_deref(),
        &settings.key_env,
        &config.data_dir.join("proxy"),
    )?;
    let listener = TcpListener::bind(&settings.bind)
        .await
        .map_err(|error| format!("cannot listen on {}: {error}", settings.bind))?;
    let proxy = Proxy::new(config, &settings, key.clone());
    eprintln!(
        "starlings gateway proxy: http://{}/v1 serving {}. Ctrl-C stops.",
        listener
            .local_addr()
            .map_or(settings.bind.clone(), |a| a.to_string()),
        if proxy.providers().is_empty() {
            "no providers".to_string()
        } else {
            proxy.providers().join(", ")
        }
    );
    if generated {
        eprintln!("starlings gateway proxy: key (shown once): {key}");
    }
    proxy.serve(listener).await;
    Ok(())
}

async fn status() -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (_, settings) = load()?;
    let answer = async {
        let mut stream = TcpStream::connect(&settings.bind).await.ok()?;
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: proxy\r\nConnection: close\r\n\r\n")
            .await
            .ok()?;
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await.ok()?;
        let reply = String::from_utf8_lossy(&reply).to_string();
        let body = reply.split_once("\r\n\r\n")?.1.to_string();
        serde_json::from_str::<Value>(&body).ok()
    };
    match tokio::time::timeout(std::time::Duration::from_secs(5), answer)
        .await
        .ok()
        .flatten()
    {
        Some(health) => println!(
            "running at http://{}/v1, providers: {}",
            settings.bind,
            health["providers"]
                .as_array()
                .map(|list| list
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default()
        ),
        None => println!(
            "not running at {} (starlings gateway proxy start)",
            settings.bind
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_translate_to_standard_messages_and_back() {
        let messages = messages_from(&json!([
            {"role": "developer", "content": "be brief"},
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "c1", "type": "function",
                 "function": {"name": "f", "arguments": "{\"a\":1}"}}]},
            {"role": "tool", "tool_call_id": "c1", "content": "done"},
        ]))
        .unwrap();
        assert_eq!(messages[0].role, "system");
        assert_eq!(messages[1].content, "hi");
        assert_eq!(
            messages[2].tool_calls.as_ref().unwrap()[0].arguments,
            json!({"a": 1})
        );
        assert_eq!(messages[3].tool_call_id.as_deref(), Some("c1"));
        assert!(messages_from(&json!([])).is_err());
        let tools = tools_from(&json!([{"type": "function",
            "function": {"name": "f", "parameters": {"type": "object"}}}]));
        assert_eq!(tools[0].name, "f");

        let reply = LlmResponse {
            content: String::new(),
            finish_reason: None,
            tokens_used: 0,
            usage: Default::default(),
            tool_calls: vec![ToolCall::from_raw_arguments("c2", "g", "{}")],
            provider_metadata: None,
        };
        let body = completion("p:m", &reply, false);
        assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(
            body["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
            "g"
        );
    }

    #[tokio::test]
    async fn a_request_reaches_the_provider_and_comes_back_in_openai_form() {
        use wiremock::matchers::{method, path_regex};
        let upstream = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("POST"))
            .and(path_regex("chat/completions$"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
                "id": "x", "object": "chat.completion", "model": "m",
                "choices": [{"index": 0, "finish_reason": "stop",
                             "message": {"role": "assistant", "content": "pong"}}],
                "usage": {"prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4},
            })))
            .mount(&upstream)
            .await;
        let mut config = Config {
            llm_provider: "openai-compatible".into(),
            default_model: "m".into(),
            ..Config::default()
        };
        config.provider.base_url = Some(upstream.uri());
        let proxy = Proxy::new(config, &ProxySettings::default(), "k".into());
        assert!(proxy
            .providers()
            .iter()
            .any(|name| name == "openai-compatible"));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(Arc::clone(&proxy).serve(listener));
        let client = reqwest::Client::new();
        let url = format!("http://{address}/v1/chat/completions");
        let body = json!({"model": "openai-compatible:m",
                          "messages": [{"role": "user", "content": "ping"}]});
        let refused = client.post(&url).json(&body).send().await.unwrap();
        assert_eq!(refused.status(), 401);
        let reply: Value = client
            .post(&url)
            .bearer_auth("k")
            .json(&body)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reply["choices"][0]["message"]["content"], "pong", "{reply}");
        assert_eq!(reply["model"], "openai-compatible:m");
        let unknown = client
            .post(&url)
            .bearer_auth("k")
            .json(&json!({"model": "nowhere:m", "messages": [{"role": "user", "content": "x"}]}))
            .send()
            .await
            .unwrap();
        // An unknown provider prefix is read as a model of the configured one.
        assert!(unknown.status().is_success() || unknown.status() == 502);
        let models: Value = client
            .get(format!("http://{address}/v1/models"))
            .bearer_auth("k")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(models["data"][0]["id"], "openai-compatible:m");
        let health: Value = reqwest::get(format!("http://{address}/health"))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["status"], "ok");
    }

    #[test]
    fn settings_default_to_loopback_and_read_the_table() {
        let settings = ProxySettings::default();
        assert_eq!(settings.bind, DEFAULT_BIND);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "[proxy]\nbind = \"127.0.0.1:9\"\nproviders = [\"openai\"]\n",
        )
        .unwrap();
        let settings = ProxySettings::load(&path).unwrap();
        assert_eq!(settings.bind, "127.0.0.1:9");
        assert_eq!(settings.providers, ["openai"]);
        std::fs::write(&path, "[proxy]\nbogus = 1\n").unwrap();
        assert!(ProxySettings::load(&path).is_err());
    }
}
