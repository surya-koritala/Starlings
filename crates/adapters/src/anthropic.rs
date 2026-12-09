//! Anthropic API adapter.

use kernel::connector::*;
use kernel::{ConnectorError, ProviderId};

#[path = "anthropic_protocol.rs"]
mod protocol;

pub use protocol::RequestSettings;

pub struct AnthropicAdapter {
    id: ProviderId,
    client: reqwest::Client,
    api_key: String,
    base_url: String,
    model: String,
    settings: RequestSettings,
}

impl AnthropicAdapter {
    pub fn new(api_key: String) -> Self {
        Self {
            id: "anthropic".to_string(),
            client: reqwest::Client::new(),
            api_key,
            base_url: "https://api.anthropic.com/v1".to_string(),
            model: "claude-3-5-sonnet-20241022".to_string(),
            settings: RequestSettings::default(),
        }
    }

    /// The output limit and thinking mode sent with every request (the
    /// `[provider]` keys `max_output_tokens` and `thinking`).
    pub fn with_request_settings(mut self, settings: RequestSettings) -> Self {
        self.settings = settings;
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
    settings: RequestSettings,
}

impl AnthropicSession {
    /// A Messages request with the key, the API version and any beta the
    /// body needs.
    fn post(&self, body: &serde_json::Value) -> reqwest::RequestBuilder {
        let request = self
            .client
            .post(format!("{}/messages", self.base_url.trim_end_matches('/')))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2023-06-01");
        match protocol::beta_header(body) {
            Some(beta) => request.header("anthropic-beta", beta),
            None => request,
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
            self.settings,
            true,
        )?;
        let request = self.post(&body).json(&body);
        let state = protocol::AnthropicStream::new(self.provider_id.clone(), self.model.clone());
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
            self.settings,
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

        let result = self.post(&body).json(&body).send().await;

        match result {
            Ok(resp) if resp.status().is_success() => {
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
                let tool_calls = json["content"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|block| {
                                if block["type"].as_str()? == "tool_use" {
                                    Some(ToolCall {
                                        id: block["id"].as_str()?.to_string(),
                                        name: block["name"].as_str()?.to_string(),
                                        arguments: block["input"].clone(),
                                        malformed: None,
                                    })
                                } else {
                                    None
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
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
        "Anthropic"
    }
    fn provider_type(&self) -> ProviderType {
        ProviderType::Cloud
    }
    fn sends_image_attachments(&self) -> bool {
        // The shared request builder turns attachments into image content.
        true
    }

    fn capabilities(&self) -> kernel::connector::ProviderCapabilities {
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
            model_discovery: true,
            // Every Claude model's window is at least 200,000 tokens (most
            // current ones take 1,000,000); an operator can raise it with
            // `[provider.capabilities] context_window`. The kernel sizes each
            // agent's prompt budget from it.
            context_window: Some(200_000),
            ..Default::default()
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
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
        ModelInfo::new(model_id, self.capabilities(), ModelSource::Default)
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
            settings: self.settings,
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
