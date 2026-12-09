//! Google Gemini (Generative Language API) adapter.
//!
//! Uses Gemini's native `generateContent` shape rather than an OpenAI-compatible
//! surface: requests carry a `contents` array of role-tagged `parts`, and the
//! API key travels in a header. Native function calls, results and signed
//! assistant parts survive durable multi-step conversations.

use kernel::connector::*;
use kernel::{ConnectorError, ProviderId};

#[path = "gemini_protocol.rs"]
mod protocol;

const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";
const DEFAULT_MODEL: &str = "gemini-1.5-flash";

pub struct GeminiAdapter {
    id: ProviderId,
    client: reqwest::Client,
    api_key: String,
    base_url: String,
    model: String,
    vertex: Option<VertexRoute>,
}

/// Gemini served by Vertex AI: the same request body under a project and
/// region, authenticated with a Google Cloud access token.
#[derive(Clone)]
struct VertexRoute {
    project: String,
    region: String,
    token: std::sync::Arc<crate::anthropic::VertexToken>,
}

/// Where a model method lives and how the request is authenticated.
async fn route(
    client: &reqwest::Client,
    provider: &str,
    base_url: &str,
    api_key: &str,
    vertex: Option<&VertexRoute>,
    model: &str,
    method: &str,
) -> Result<reqwest::RequestBuilder, ConnectorError> {
    let base = base_url.trim_end_matches('/');
    Ok(match vertex {
        None => client
            .post(format!("{base}/v1beta/models/{model}:{method}"))
            .header("x-goog-api-key", api_key),
        Some(vertex) => client
            .post(format!(
                "{base}/v1/projects/{}/locations/{}/publishers/google/models/{model}:{method}",
                vertex.project, vertex.region
            ))
            .bearer_auth(vertex.token.get(provider).await?),
    })
}

impl GeminiAdapter {
    pub fn new(api_key: String) -> Self {
        Self {
            id: "gemini".to_string(),
            client: crate::http::client(),
            api_key,
            base_url: DEFAULT_BASE_URL.to_string(),
            model: DEFAULT_MODEL.to_string(),
            vertex: None,
        }
    }

    /// Gemini on Google Vertex AI in `project` and `region` (or `global`).
    pub fn vertex(
        project: impl Into<String>,
        region: impl Into<String>,
        token: crate::anthropic::VertexToken,
    ) -> Self {
        let region = region.into();
        let host = if region == "global" {
            "aiplatform.googleapis.com".to_string()
        } else {
            format!("{region}-aiplatform.googleapis.com")
        };
        Self {
            id: "vertex".to_string(),
            base_url: format!("https://{host}"),
            vertex: Some(VertexRoute {
                project: project.into(),
                region,
                token: std::sync::Arc::new(token),
            }),
            ..Self::new(String::new())
        }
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

struct GeminiSession {
    provider_id: ProviderId,
    client: reqwest::Client,
    api_key: String,
    base_url: String,
    model: String,
    vertex: Option<VertexRoute>,
}

/// Whether `model` is a thinking model, whose thought summaries can be
/// asked for: every Gemini model from 2.5 on.
fn thinks(model: &str) -> bool {
    let id = model.rsplit('/').next().unwrap_or(model);
    id.starts_with("gemini") && !id.starts_with("gemini-1") && !id.starts_with("gemini-2.0")
}

impl GeminiSession {
    async fn stream(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: Option<ProviderEventSink>,
    ) -> Result<LlmResponse, ConnectorError> {
        let mut body = protocol::request(&messages, tools, &self.provider_id, &self.model)?;
        if let Some(max_output_tokens) = options.max_output_tokens {
            body["generationConfig"] = serde_json::json!({"maxOutputTokens": max_output_tokens});
        }
        if thinks(&self.model) {
            // Thought summaries are streamed as reasoning, apart from the
            // answer.
            body["generationConfig"]["thinkingConfig"] =
                serde_json::json!({"includeThoughts": true});
        }
        let request = route(
            &self.client,
            &self.provider_id,
            &self.base_url,
            &self.api_key,
            self.vertex.as_ref(),
            &self.model,
            "streamGenerateContent?alt=sse",
        )
        .await?
        .json(&body);
        let state = protocol::GeminiStream::new(self.provider_id.clone(), self.model.clone());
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
impl LlmSession for GeminiSession {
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
        let mut body = protocol::request(&messages, tools, &self.provider_id, &self.model)?;
        if let Some(max_output_tokens) = options.max_output_tokens {
            body["generationConfig"] = serde_json::json!({
                "maxOutputTokens": max_output_tokens
            });
        }

        // The key travels in `x-goog-api-key`, never the query string: reqwest
        // renders the request URL into its `Display`, so a key in the URL would
        // reach transport error text, logs, and wire clients verbatim.
        let result = route(
            &self.client,
            &self.provider_id,
            &self.base_url,
            &self.api_key,
            self.vertex.as_ref(),
            &self.model,
            "generateContent",
        )
        .await?
        .json(&body)
        .send()
        .await;

        match result {
            Ok(resp) if resp.status().is_success() => {
                crate::rate_limits::record(&self.provider_id, resp.status(), resp.headers());
                let bytes = protocol::response_bytes(resp).await?;
                let json: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
                    ConnectorError::ProtocolError("invalid Gemini response JSON".into())
                })?;
                protocol::response(&json, &self.provider_id, &self.model)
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
impl LlmProviderAdapter for GeminiAdapter {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        if self.vertex.is_some() {
            "Gemini on Google Vertex AI"
        } else {
            "Google Gemini"
        }
    }
    fn provider_type(&self) -> ProviderType {
        ProviderType::Cloud
    }
    fn sends_image_attachments(&self) -> bool {
        // User images become `inlineData` parts; tool images follow the
        // function responses of their turn.
        true
    }
    fn capabilities(&self) -> kernel::connector::ProviderCapabilities {
        kernel::connector::ProviderCapabilities {
            prompt_cancellation: true,
            native_streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            // Vertex lists models in its console, not through this API.
            model_discovery: self.vertex.is_none(),
            // Every current Gemini model reads images; a listing or an
            // operator override can still turn it off for one model.
            vision: true,
            context_window: Some(1_048_576),
            api_family: "gemini-generate-content-v1beta".into(),
            ..Default::default()
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
        if self.vertex.is_some() {
            return Err(ConnectorError::unsupported(
                self.id.clone(),
                "model discovery is not supported by this adapter",
            ));
        }
        crate::model_discovery::list_gemini(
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
        let url = format!("{}/v1beta/models", self.base_url);
        self.client
            .get(url)
            .header("x-goog-api-key", &self.api_key)
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false)
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(GeminiSession {
            provider_id: self.id.clone(),
            client: self.client.clone(),
            api_key: self.api_key.clone(),
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            vertex: self.vertex.clone(),
        }))
    }

    fn translate_to_provider(&self, msg: &StandardMessage) -> serde_json::Value {
        // Pairing tool results requires complete history. The session request
        // compiler is the fallible authority for multi-step conversations.
        protocol::single_message(msg, &self.id, &self.model)
            .ok()
            .unwrap_or(serde_json::Value::Null)
    }

    fn translate_from_provider(&self, value: &serde_json::Value) -> Option<StandardMessage> {
        protocol::message(value, &self.id, &self.model).ok()
    }
}
