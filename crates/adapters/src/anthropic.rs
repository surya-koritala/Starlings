//! Anthropic API adapter: the Messages API at Anthropic, and Claude on
//! Google Vertex AI and Amazon Bedrock, which take the same request body
//! with the model in the URL and their own authentication.

use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel::connector::*;
use kernel::{ConnectorError, ProviderId};

#[path = "anthropic_protocol.rs"]
mod protocol;

/// Where Claude is served and how requests are authenticated.
#[derive(Clone)]
enum Platform {
    /// Anthropic's API with an `x-api-key`.
    Direct,
    /// Vertex AI `rawPredict` / `streamRawPredict` with an OAuth token.
    Vertex {
        project: String,
        region: String,
        token: Arc<VertexToken>,
    },
    /// Bedrock `invoke` with a Bedrock API key or SigV4.
    Bedrock { region: String, auth: BedrockAuth },
}

/// How Bedrock requests are authenticated.
#[derive(Clone)]
pub enum BedrockAuth {
    /// A Bedrock API key (`AWS_BEARER_TOKEN_BEDROCK`), sent as a bearer token.
    ApiKey(String),
    /// AWS access keys; every request is signed with Signature Version 4.
    SigV4(crate::sigv4::AwsCredentials),
}

/// A Vertex AI access token: given, or printed by a command (by default
/// `gcloud auth print-access-token`) and reused for 45 minutes.
pub struct VertexToken {
    fixed: Option<String>,
    command: Vec<String>,
    cached: tokio::sync::Mutex<Option<(String, Instant)>>,
}

/// How long a token printed by the command is reused (they last an hour).
const VERTEX_TOKEN_REUSE: Duration = Duration::from_secs(45 * 60);

impl VertexToken {
    /// A fixed token (for example `GOOGLE_VERTEX_ACCESS_TOKEN`).
    pub fn fixed(token: impl Into<String>) -> Self {
        Self {
            fixed: Some(token.into()),
            command: Vec::new(),
            cached: tokio::sync::Mutex::new(None),
        }
    }

    /// A token printed by `command` (program and arguments).
    pub fn from_command(command: Vec<String>) -> Self {
        Self {
            fixed: None,
            command,
            cached: tokio::sync::Mutex::new(None),
        }
    }

    /// `gcloud auth print-access-token`.
    pub fn gcloud() -> Self {
        Self::from_command(
            ["gcloud", "auth", "print-access-token"]
                .map(String::from)
                .to_vec(),
        )
    }

    pub(crate) async fn get(&self, provider: &str) -> Result<String, ConnectorError> {
        if let Some(token) = &self.fixed {
            return Ok(token.clone());
        }
        let mut cached = self.cached.lock().await;
        if let Some((token, at)) = cached.as_ref() {
            if at.elapsed() < VERTEX_TOKEN_REUSE {
                return Ok(token.clone());
            }
        }
        let failed = |detail: String| {
            ConnectorError::authentication(
                provider.into(),
                format!(
                    "cannot get a Vertex AI access token from `{}`: {detail}",
                    self.command.join(" ")
                ),
                None,
            )
        };
        let (program, arguments) = self
            .command
            .split_first()
            .ok_or_else(|| failed("no command".into()))?;
        let output = tokio::time::timeout(
            Duration::from_secs(30),
            tokio::process::Command::new(program)
                .args(arguments)
                .stdin(std::process::Stdio::null())
                .output(),
        )
        .await
        .map_err(|_| failed("timed out".into()))?
        .map_err(|error| failed(error.to_string()))?;
        let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() || token.is_empty() {
            return Err(failed(format!("exit status {}", output.status)));
        }
        *cached = Some((token.clone(), Instant::now()));
        Ok(token)
    }
}

pub struct AnthropicAdapter {
    id: ProviderId,
    client: reqwest::Client,
    api_key: String,
    base_url: String,
    model: String,
    platform: Platform,
    thinking: Option<ThinkingMode>,
    extras: Extras,
}

/// Request settings beyond the Messages body.
#[derive(Clone, Default)]
struct Extras {
    /// The key is an OAuth access token, sent as a bearer token.
    bearer: bool,
    /// `speed` value (`fast`) for models that have a fast mode.
    speed: Option<String>,
    /// Bedrock guardrail id and version.
    guardrail: Option<(String, String)>,
    /// Headers added to every request.
    headers: Vec<(String, String)>,
    /// Ask for no thinking text (`display: omitted`); by default the
    /// summarized thinking is asked for, to be shown as reasoning.
    omit_thinking: bool,
}

/// Beta that lets an OAuth access token call the Messages API.
const OAUTH_BETA: &str = "oauth-2025-04-20";
/// Beta of the `speed` request field.
const FAST_MODE_BETA: &str = "fast-mode-2026-02-01";

/// The Anthropic stream event inside a Bedrock `chunk` message.
fn bedrock_chunk(
    message: &crate::aws_eventstream::Message,
) -> Result<Option<serde_json::Value>, ConnectorError> {
    use base64::Engine as _;
    if message.header(":event-type") != Some("chunk") {
        return Ok(None);
    }
    let invalid = |detail: &str| ConnectorError::ProtocolError(format!("Bedrock chunk: {detail}"));
    let envelope: serde_json::Value =
        serde_json::from_slice(&message.payload).map_err(|_| invalid("not JSON"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(
            envelope["bytes"]
                .as_str()
                .ok_or_else(|| invalid("no bytes"))?,
        )
        .map_err(|_| invalid("bytes are not base64"))?;
    let event: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| invalid("event is not JSON"))?;
    // `ping` and the invocation metrics carry nothing for the reply.
    Ok((event["type"] != "ping").then_some(event))
}

impl AnthropicAdapter {
    pub fn new(api_key: String) -> Self {
        Self {
            id: "anthropic".to_string(),
            client: crate::http::client(),
            api_key,
            base_url: "https://api.anthropic.com/v1".to_string(),
            model: "claude-3-5-sonnet-20241022".to_string(),
            platform: Platform::Direct,
            thinking: None,
            extras: Extras::default(),
        }
    }

    /// Treat the key as an OAuth access token: it is sent as a bearer
    /// token with the beta that admits one.
    pub fn with_bearer_token(mut self) -> Self {
        self.extras.bearer = true;
        self
    }

    /// Ask for a speed (`fast`) on models that have a fast mode.
    pub fn with_speed(mut self, speed: Option<String>) -> Self {
        self.extras.speed = speed.filter(|speed| !speed.is_empty());
        self
    }

    /// Apply a Bedrock guardrail to every request.
    pub fn with_guardrail(mut self, id: impl Into<String>, version: impl Into<String>) -> Self {
        self.extras.guardrail = Some((id.into(), version.into()));
        self
    }

    /// `false` asks the API to leave thinking text out of replies; the
    /// default asks for summarized thinking, shown as reasoning.
    pub fn with_thinking_shown(mut self, shown: bool) -> Self {
        self.extras.omit_thinking = !shown;
        self
    }

    /// Headers added to every request.
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.extras.headers = headers;
        self
    }

    /// Claude on Google Vertex AI in `project` and `region` (or `global`).
    pub fn vertex(
        project: impl Into<String>,
        region: impl Into<String>,
        token: VertexToken,
    ) -> Self {
        let region = region.into();
        let host = if region == "global" {
            "aiplatform.googleapis.com".to_string()
        } else {
            format!("{region}-aiplatform.googleapis.com")
        };
        Self {
            base_url: format!("https://{host}/v1"),
            platform: Platform::Vertex {
                project: project.into(),
                region,
                token: Arc::new(token),
            },
            ..Self::new(String::new()).with_id("vertex")
        }
    }

    /// Claude on Amazon Bedrock in `region`.
    pub fn bedrock(region: impl Into<String>, auth: BedrockAuth) -> Self {
        let region = region.into();
        Self {
            base_url: format!("https://bedrock-runtime.{region}.amazonaws.com"),
            platform: Platform::Bedrock { region, auth },
            ..Self::new(String::new()).with_id("bedrock")
        }
    }

    /// The thinking mode sent with every request (`[provider] thinking`);
    /// `None` leaves the choice to the model.
    pub fn with_thinking(mut self, thinking: Option<ThinkingMode>) -> Self {
        self.thinking = thinking;
        self
    }

    /// Register under `id` instead of `anthropic`.
    pub fn with_id(mut self, id: impl Into<ProviderId>) -> Self {
        self.id = id.into();
        self
    }

    pub fn with_base_url(mut self, url: String) -> Self {
        self.base_url = url;
        self
    }

    pub fn with_model(mut self, model: String) -> Self {
        self.model = model;
        self
    }
}

struct AnthropicSession {
    provider_id: ProviderId,
    client: reqwest::Client,
    api_key: String,
    base_url: String,
    model: String,
    platform: Platform,
    thinking: Option<ThinkingMode>,
    extras: Extras,
}

impl AnthropicSession {
    /// A Messages request for this platform: the key, the API version and
    /// any beta the body needs.
    async fn post(
        &self,
        body: &serde_json::Value,
    ) -> Result<reqwest::RequestBuilder, ConnectorError> {
        let base = self.base_url.trim_end_matches('/');
        let mut body = std::borrow::Cow::Borrowed(body);
        let mut betas: Vec<&str> = protocol::beta_header(&body).into_iter().collect();
        if let Some(speed) = &self.extras.speed {
            body.to_mut()["speed"] = speed.as_str().into();
            betas.push(FAST_MODE_BETA);
        }
        if self.extras.bearer && matches!(self.platform, Platform::Direct) {
            betas.push(OAUTH_BETA);
        }
        // Thinking text is left out unless asked for; it is shown as
        // reasoning. Only Anthropic's own API is sent the setting.
        if matches!(self.platform, Platform::Direct)
            && matches!(
                body["thinking"]["type"].as_str(),
                Some("adaptive" | "enabled")
            )
        {
            body.to_mut()["thinking"]["display"] = if self.extras.omit_thinking {
                "omitted"
            } else {
                "summarized"
            }
            .into();
        }
        let beta = (!betas.is_empty()).then(|| betas.join(","));
        let body: &serde_json::Value = &body;
        let stream = body["stream"] == true;
        let request = self.post_platform(base, body, beta, stream).await?;
        Ok(self
            .extras
            .headers
            .iter()
            .fold(request, |request, (name, value)| {
                request.header(name, value)
            }))
    }

    async fn post_platform(
        &self,
        base: &str,
        body: &serde_json::Value,
        beta: Option<String>,
        stream: bool,
    ) -> Result<reqwest::RequestBuilder, ConnectorError> {
        match &self.platform {
            Platform::Direct => {
                let request = self
                    .client
                    .post(format!("{base}/messages"))
                    .header("anthropic-version", "2023-06-01")
                    .json(body);
                let request = if self.extras.bearer {
                    request.bearer_auth(&self.api_key)
                } else {
                    request.header("x-api-key", &self.api_key)
                };
                Ok(match beta {
                    Some(beta) => request.header("anthropic-beta", beta),
                    None => request,
                })
            }
            Platform::Vertex {
                project,
                region,
                token,
            } => {
                let mut body = body.clone();
                body.as_object_mut().map(|object| object.remove("model"));
                body["anthropic_version"] = "vertex-2023-10-16".into();
                let method = if stream {
                    "streamRawPredict"
                } else {
                    "rawPredict"
                };
                let request = self
                    .client
                    .post(format!(
                        "{base}/projects/{project}/locations/{region}/publishers/anthropic/models/{}:{method}",
                        self.model
                    ))
                    .bearer_auth(token.get(&self.provider_id).await?)
                    .json(&body);
                Ok(match beta {
                    Some(beta) => request.header("anthropic-beta", beta),
                    None => request,
                })
            }
            Platform::Bedrock { region, auth } => {
                let mut body = body.clone();
                if let Some(object) = body.as_object_mut() {
                    object.remove("model");
                    object.remove("stream");
                }
                body["anthropic_version"] = "bedrock-2023-05-31".into();
                if let Some(beta) = beta {
                    body["anthropic_beta"] = serde_json::json!(beta.split(',').collect::<Vec<_>>());
                }
                let payload = serde_json::to_vec(&body)
                    .map_err(|error| ConnectorError::ProtocolError(error.to_string()))?;
                let path = format!(
                    "/model/{}/{}",
                    crate::sigv4::encode_segment(&self.model),
                    if stream {
                        "invoke-with-response-stream"
                    } else {
                        "invoke"
                    }
                );
                let request = self
                    .client
                    .post(format!("{base}{path}"))
                    .header("content-type", "application/json")
                    .header(
                        "accept",
                        if stream {
                            "application/vnd.amazon.eventstream"
                        } else {
                            "application/json"
                        },
                    );
                let request = match &self.extras.guardrail {
                    Some((id, version)) => request
                        .header("x-amzn-bedrock-guardrailidentifier", id)
                        .header("x-amzn-bedrock-guardrailversion", version),
                    None => request,
                };
                let request = match auth {
                    BedrockAuth::ApiKey(key) => request.bearer_auth(key),
                    BedrockAuth::SigV4(credentials) => {
                        let host = base
                            .split_once("://")
                            .map_or(base, |(_, rest)| rest)
                            .split('/')
                            .next()
                            .unwrap_or_default();
                        let signed = crate::sigv4::sign(
                            &crate::sigv4::SignedRequest {
                                method: "POST",
                                path: &path,
                                headers: &[("content-type", "application/json"), ("host", host)],
                                payload: &payload,
                                region,
                                service: "bedrock",
                            },
                            credentials,
                            chrono::Utc::now(),
                        );
                        signed.into_iter().fold(request, |request, (name, value)| {
                            request.header(name, value)
                        })
                    }
                };
                Ok(request.body(payload))
            }
        }
    }

    async fn stream(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: Option<ProviderEventSink>,
    ) -> Result<LlmResponse, ConnectorError> {
        let body = protocol::request(
            &messages,
            tools,
            &self.provider_id,
            &self.model,
            options,
            self.thinking,
            true,
        )?;
        let request = self.post(&body).await?;
        let state = protocol::AnthropicStream::new(self.provider_id.clone(), self.model.clone());
        if matches!(self.platform, Platform::Bedrock { .. }) {
            // Bedrock streams the same events in AWS's event-stream framing.
            return crate::aws_eventstream::send_controlled(
                &self.provider_id,
                request,
                state,
                options,
                cancellation,
                events,
                bedrock_chunk,
            )
            .await;
        }
        crate::streaming::send_native_sse_controlled(
            &self.provider_id,
            request,
            state,
            options,
            cancellation,
            events,
        )
        .await
    }
}

#[async_trait::async_trait]
impl LlmSession for AnthropicSession {
    async fn send(&self, messages: Vec<StandardMessage>) -> Result<LlmResponse, ConnectorError> {
        self.send_with_tools(messages, &[]).await
    }

    async fn send_with_tools(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.send_with_options(messages, tools, LlmRequestOptions::default())
            .await
    }

    async fn send_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        let body = protocol::request(
            &messages,
            tools,
            &self.provider_id,
            &self.model,
            options,
            self.thinking,
            false,
        )?;
        if body["max_tokens"].as_u64() > Some(protocol::UNARY_MAX_TOKENS) {
            // A reply this long must stream; the caller still gets one
            // complete response.
            return self
                .stream(
                    messages,
                    tools,
                    options,
                    &tokio_util::sync::CancellationToken::new(),
                    None,
                )
                .await;
        }

        let result = self.post(&body).await?.send().await;

        match result {
            Ok(resp) if resp.status().is_success() => {
                crate::rate_limits::record(&self.provider_id, resp.status(), resp.headers());
                let json: serde_json::Value = resp
                    .json()
                    .await
                    .map_err(|e| ConnectorError::ProtocolError(e.to_string()))?;
                protocol::log_input_transformations(
                    &self.provider_id,
                    &self.model,
                    &json["input_transformations"],
                );
                if let Some(error) =
                    crate::content_filter_error(&self.provider_id, json["stop_reason"].as_str())
                {
                    return Err(error);
                }
                // A model that thinks first puts its text after a thinking
                // block: the answer is every text block, not the first block.
                let content: String = json["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect();
                let tool_calls = protocol::unary_tool_calls(&json);
                Ok(LlmResponse {
                    provider_metadata: None,
                    content,
                    finish_reason: json["stop_reason"].as_str().map(|s| s.to_string()),
                    tokens_used: protocol::usage(&json["usage"]).total(),
                    usage: protocol::usage(&json["usage"]),
                    tool_calls,
                })
            }
            Ok(resp) => Err(crate::provider_http_error(&self.provider_id, resp).await),
            Err(e) => Err(crate::transport_error(&self.provider_id, e)),
        }
    }

    async fn send_streaming(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.send_streaming_with_options(messages, tools, LlmRequestOptions::default())
            .await
    }

    async fn send_streaming_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        self.stream(
            messages,
            tools,
            options,
            &tokio_util::sync::CancellationToken::new(),
            None,
        )
        .await
    }

    async fn send_streaming_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<LlmResponse, ConnectorError> {
        self.stream(messages, tools, options, cancellation, None)
            .await
    }

    async fn send_streaming_events_controlled(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: ProviderEventSink,
    ) -> Result<LlmResponse, ConnectorError> {
        self.stream(messages, tools, options, cancellation, Some(events))
            .await
    }

    fn enforces_max_output_tokens(&self) -> bool {
        true
    }

    fn provider_id(&self) -> &ProviderId {
        &self.provider_id
    }

    fn model_id(&self) -> &str {
        &self.model
    }
}

#[async_trait::async_trait]
impl LlmProviderAdapter for AnthropicAdapter {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        match self.platform {
            Platform::Direct => "Anthropic",
            Platform::Vertex { .. } => "Claude on Google Vertex AI",
            Platform::Bedrock { .. } => "Claude on Amazon Bedrock",
        }
    }
    fn provider_type(&self) -> ProviderType {
        ProviderType::Cloud
    }
    fn sends_image_attachments(&self) -> bool {
        // The shared request builder turns attachments into image content.
        true
    }

    fn capabilities(&self) -> kernel::connector::ProviderCapabilities {
        let lists = !matches!(self.platform, Platform::Vertex { .. });
        kernel::connector::ProviderCapabilities {
            native_streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            prompt_cancellation: true,
            api_family: "anthropic-messages-v1".into(),
            // Messages API: explicit `cache_control` breakpoints and the
            // `output_config.effort` setting. A model that rejects effort
            // is configured with `reasoning_effort = "none"`.
            prompt_caching: true,
            reasoning_effort: ReasoningEffortParameter::Native,
            // Bedrock lists its foundation models; Vertex lists models in
            // its own console only.
            model_discovery: lists,
            // Every Claude model's window is at least 200,000 tokens (most
            // current ones take 1,000,000); an operator can raise it with
            // `[provider.capabilities] context_window`. The kernel sizes each
            // agent's prompt budget from it.
            context_window: Some(200_000),
            ..Default::default()
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
        if let Platform::Bedrock { region, auth } = &self.platform {
            let replaced = !self.base_url.contains(".amazonaws.com");
            return crate::bedrock_converse::list_foundation_models(
                region,
                auth,
                replaced.then_some(self.base_url.as_str()),
            )
            .await;
        }
        if !matches!(self.platform, Platform::Direct) {
            return Err(ConnectorError::unsupported(
                self.id.clone(),
                "model discovery is not supported by this adapter",
            ));
        }
        crate::model_discovery::list_anthropic(
            &self.id,
            &self.base_url,
            &self.api_key,
            &self.capabilities(),
        )
        .await
    }

    async fn model_info(&self, model_id: &str) -> ModelInfo {
        // Listing is for operators; opening a session does not wait on it.
        // The documented output maximum of a known model id lets the kernel
        // size the default output allowance for it.
        let mut capabilities = self.capabilities();
        capabilities.max_output_tokens = protocol::documented_max_output(model_id);
        ModelInfo::new(model_id, capabilities, ModelSource::Default)
    }

    async fn is_available(&self) -> bool {
        // Simple connectivity check
        self.client.get(&self.base_url).send().await.is_ok()
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(AnthropicSession {
            provider_id: self.id.clone(),
            client: self.client.clone(),
            api_key: self.api_key.clone(),
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            platform: self.platform.clone(),
            thinking: self.thinking,
            extras: self.extras.clone(),
        }))
    }

    fn translate_to_provider(&self, msg: &StandardMessage) -> serde_json::Value {
        serde_json::json!({"role": msg.role, "content": msg.content})
    }

    fn translate_from_provider(&self, value: &serde_json::Value) -> Option<StandardMessage> {
        Some(StandardMessage {
            attachments: Vec::new(),
            provider_metadata: None,
            role: value.get("role")?.as_str()?.to_string(),
            content: value.get("content")?.as_str().unwrap_or("").to_string(),
            tool_call_id: None,
            tool_calls: None,
        })
    }
}
