//! Adapter for the OpenAI Responses API (`POST {base}/responses`): OpenAI
//! itself, xAI and other services that serve the same API.
//!
//! Requests are stateless (`store: false`): the whole conversation is sent
//! as input items each time, tool calls as `function_call` items and their
//! results as `function_call_output` items. Model listing and the
//! availability probe are those of the chat-completions adapter at the same
//! address.

use std::sync::Arc;

use kernel::connector::*;
use kernel::{ConnectorError, ProviderId};
use serde_json::{json, Map, Value};

use crate::openai_compatible::OpenAiCompatibleAdapter;

fn invalid(detail: &str) -> ConnectorError {
    ConnectorError::ProtocolError(format!("invalid Responses reply: {detail}"))
}

/// The request body for `messages`.
pub(crate) fn request_body(
    messages: &[StandardMessage],
    tools: &[ToolDefinition],
    options: LlmRequestOptions,
    model: &str,
    stream: bool,
) -> Value {
    let mut instructions = Vec::new();
    let mut input = Vec::new();
    for message in messages {
        match message.role.as_str() {
            "system" => instructions.push(message.content.as_str()),
            "assistant" => {
                if !message.content.is_empty() {
                    input.push(json!({"role": "assistant", "content": [
                        {"type": "output_text", "text": message.content}
                    ]}));
                }
                for call in message.tool_calls.iter().flatten() {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call.id,
                        "name": call.name,
                        "arguments": call.arguments.to_string()
                    }));
                }
            }
            "tool" => {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": message.tool_call_id.clone().unwrap_or_default(),
                    "output": message.content
                }));
                // A function output is text; its images follow as user input.
                let images: Vec<Value> = message
                    .attachments
                    .iter()
                    .filter_map(ImagePart::data_url)
                    .map(|url| json!({"type": "input_image", "image_url": url}))
                    .collect();
                if !images.is_empty() {
                    input.push(json!({"role": "user", "content": images}));
                }
            }
            _ => {
                let mut content = vec![json!({"type": "input_text", "text": message.content})];
                content.extend(
                    message
                        .attachments
                        .iter()
                        .filter_map(ImagePart::data_url)
                        .map(|url| json!({"type": "input_image", "image_url": url})),
                );
                input.push(json!({"role": "user", "content": content}));
            }
        }
    }
    let mut body = json!({"model": model, "input": input, "store": false});
    if !instructions.is_empty() {
        body["instructions"] = instructions.join("\n\n").into();
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|tool| json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters
            }))
            .collect::<Vec<_>>());
    }
    if let Some(limit) = options.max_output_tokens {
        body["max_output_tokens"] = limit.into();
    }
    if let Some(effort) = options.reasoning_effort {
        if !options.reasoning_parameter.is_none() {
            // `summary` asks for the reasoning summaries that are streamed
            // as reasoning.
            body["reasoning"] = json!({
                "effort": crate::openai_chat::openai_effort(effort),
                "summary": "auto"
            });
        }
    }
    if stream {
        body["stream"] = true.into();
    }
    body
}

/// The reply in a finished `response` object.
pub(crate) fn parse_response(
    provider: &str,
    response: &Value,
) -> Result<LlmResponse, ConnectorError> {
    if let Some(error) = response["error"].as_object() {
        let detail = Value::Object(error.clone()).to_string();
        return Err(ConnectorError::invalid_request(
            provider.to_string(),
            detail,
            None,
        ));
    }
    let output = response["output"]
        .as_array()
        .ok_or_else(|| invalid("no output"))?;
    let mut content = String::new();
    let mut tool_calls = Vec::new();
    let mut refused = false;
    for item in output {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    match part["type"].as_str() {
                        Some("output_text") => {
                            content.push_str(part["text"].as_str().unwrap_or_default())
                        }
                        Some("refusal") => {
                            refused = true;
                            content.push_str(part["refusal"].as_str().unwrap_or_default());
                        }
                        _ => {}
                    }
                }
            }
            Some("function_call") => tool_calls.push(ToolCall::from_raw_arguments(
                item["call_id"].as_str().unwrap_or_default(),
                item["name"].as_str().unwrap_or_default(),
                item["arguments"].as_str().unwrap_or("{}"),
            )),
            // Reasoning and built-in tool items carry nothing to replay.
            _ => {}
        }
    }
    let incomplete = response["incomplete_details"]["reason"].as_str();
    if incomplete == Some("content_filter") {
        return Err(ConnectorError::content_filtered(
            provider.to_string(),
            "the reply was stopped by the provider's content filter",
            None,
        ));
    }
    let finish_reason = if incomplete == Some("max_output_tokens") {
        "length"
    } else if !tool_calls.is_empty() {
        "tool_calls"
    } else if refused {
        "refusal"
    } else {
        "stop"
    };
    let usage = &response["usage"];
    let usage = if usage.is_object() {
        LlmUsage::reported(
            crate::json_usage_u32(&usage["input_tokens"]),
            crate::json_usage_u32(&usage["output_tokens"]),
            crate::json_usage_u32(&usage["input_tokens_details"]["cached_tokens"]),
        )
    } else {
        LlmUsage::default()
    };
    Ok(LlmResponse {
        content,
        finish_reason: Some(finish_reason.into()),
        tokens_used: usage.total(),
        usage,
        tool_calls,
        provider_metadata: None,
    })
}

/// State of a streamed reply: text deltas are passed on as they arrive and
/// the final `response` object gives the reply.
pub(crate) struct ResponsesStream {
    provider: String,
    finished: Option<Value>,
    reasoning: Vec<String>,
}

impl ResponsesStream {
    pub(crate) fn new(provider: &str) -> Self {
        Self {
            provider: provider.to_string(),
            finished: None,
            reasoning: Vec::new(),
        }
    }
}

impl crate::streaming::NativeSseProtocol for ResponsesStream {
    fn take_reasoning(&mut self) -> Vec<String> {
        std::mem::take(&mut self.reasoning)
    }

    fn event(&mut self, json: Value) -> Result<Vec<String>, ConnectorError> {
        match json["type"].as_str().unwrap_or_default() {
            "response.output_text.delta" => Ok(json["delta"]
                .as_str()
                .map(str::to_string)
                .into_iter()
                .collect()),
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(text) = json["delta"].as_str() {
                    self.reasoning.push(text.to_string());
                }
                Ok(Vec::new())
            }
            "response.completed" | "response.incomplete" => {
                self.finished = Some(json["response"].clone());
                Ok(Vec::new())
            }
            "response.failed" => Err(ConnectorError::service_unavailable(
                self.provider.clone(),
                format!("the response failed: {}", json["response"]["error"]),
                None,
            )),
            "error" => Err(ConnectorError::invalid_request(
                self.provider.clone(),
                json.to_string(),
                None,
            )),
            _ => Ok(Vec::new()),
        }
    }

    fn complete(&self) -> bool {
        self.finished.is_some()
    }

    fn finish(self) -> Result<LlmResponse, ConnectorError> {
        let response = self.finished.ok_or_else(|| {
            ConnectorError::StreamError("the response stream ended before it completed".into())
        })?;
        parse_response(&self.provider, &response)
    }
}

#[derive(Clone)]
struct Endpoint {
    provider_id: ProviderId,
    client: reqwest::Client,
    api_key: String,
    base_url: String,
    model: String,
    headers: Arc<Vec<(String, String)>>,
    extra_body: Arc<Map<String, Value>>,
    stream_only: bool,
}

impl Endpoint {
    fn post(&self, mut body: Value) -> reqwest::RequestBuilder {
        if let Some(object) = body.as_object_mut() {
            for (key, value) in self.extra_body.iter() {
                if !matches!(key.as_str(), "input" | "tools" | "model" | "stream") {
                    object.insert(key.clone(), value.clone());
                }
            }
        }
        let request = self
            .client
            .post(format!("{}/responses", self.base_url.trim_end_matches('/')))
            .json(&body);
        let request = self.headers.iter().fold(request, |request, (name, value)| {
            request.header(name, value)
        });
        if self.api_key.is_empty() {
            request
        } else {
            request.bearer_auth(&self.api_key)
        }
    }
}

/// A provider served through the Responses API.
pub struct OpenAiResponsesAdapter {
    name: String,
    endpoint: Endpoint,
    overrides: CapabilityOverrides,
    /// Model listing and availability at the same address.
    listing: OpenAiCompatibleAdapter,
}

impl OpenAiResponsesAdapter {
    /// `model` at `base_url` (including any `/v1` suffix).
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        let (base_url, api_key, model) = (base_url.into(), api_key.into(), model.into());
        Self {
            name: "OpenAI Responses".into(),
            listing: OpenAiCompatibleAdapter::new(base_url.clone(), model.clone())
                .with_api_key(api_key.clone())
                .with_provider_type(ProviderType::Cloud),
            endpoint: Endpoint {
                provider_id: "openai".into(),
                client: reqwest::Client::new(),
                api_key,
                base_url,
                model,
                headers: Arc::default(),
                extra_body: Arc::default(),
                stream_only: false,
            },
            overrides: CapabilityOverrides::default(),
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.endpoint.provider_id = id.into();
        self.listing = self.listing.with_id(self.endpoint.provider_id.clone());
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Headers added to every request.
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.listing = self.listing.with_headers(headers.clone());
        self.endpoint.headers = Arc::new(headers);
        self
    }

    /// Fields added to every request body (`service_tier`, ...). They never
    /// replace `input`, `tools` or `model`.
    pub fn with_extra_body(mut self, extra: Map<String, Value>) -> Self {
        self.endpoint.extra_body = Arc::new(extra);
        self
    }

    /// Operator capability values; they win over the defaults.
    pub fn with_overrides(mut self, overrides: CapabilityOverrides) -> Self {
        self.overrides = overrides;
        self
    }

    /// The service only answers streamed requests: unary sends stream and
    /// return the whole reply.
    pub fn with_stream_only(mut self) -> Self {
        self.endpoint.stream_only = true;
        self
    }

    fn info(&self, model_id: &str) -> ModelInfo {
        let capabilities = ProviderCapabilities {
            native_streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            prompt_cancellation: true,
            model_discovery: true,
            vision: true,
            api_family: "openai-responses-v1".into(),
            reasoning_effort: ReasoningEffortParameter::Native,
            context_window: crate::hosted_presets::family_context_window(model_id),
            ..Default::default()
        };
        let mut info = ModelInfo::new(model_id, capabilities, ModelSource::Default);
        if model_id == self.endpoint.model {
            self.overrides.apply(&mut info);
        }
        info
    }
}

struct ResponsesSession {
    endpoint: Endpoint,
    model_info: ModelInfo,
}

impl ResponsesSession {
    async fn stream(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: Option<ProviderEventSink>,
    ) -> Result<LlmResponse, ConnectorError> {
        let body = request_body(&messages, tools, options, &self.endpoint.model, true);
        crate::streaming::send_native_sse_controlled(
            &self.endpoint.provider_id,
            self.endpoint.post(body),
            ResponsesStream::new(&self.endpoint.provider_id),
            options,
            cancellation,
            events,
        )
        .await
    }
}

#[async_trait::async_trait]
impl LlmSession for ResponsesSession {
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
        let provider = &self.endpoint.provider_id;
        if self.endpoint.stream_only {
            let cancellation = tokio_util::sync::CancellationToken::new();
            return self
                .stream(messages, tools, options, &cancellation, None)
                .await;
        }
        let body = request_body(&messages, tools, options, &self.endpoint.model, false);
        let response = self
            .endpoint
            .post(body)
            .send()
            .await
            .map_err(|error| crate::transport_error(provider, error))?;
        crate::rate_limits::record(provider, response.status(), response.headers());
        if !response.status().is_success() {
            return Err(crate::provider_http_error(provider, response).await);
        }
        let json: Value = response
            .json()
            .await
            .map_err(|error| ConnectorError::ProtocolError(error.to_string()))?;
        parse_response(provider, &json)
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
        let cancellation = tokio_util::sync::CancellationToken::new();
        self.stream(messages, tools, options, &cancellation, None)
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
        &self.endpoint.provider_id
    }

    fn model_id(&self) -> &str {
        &self.endpoint.model
    }

    fn model_info(&self) -> Option<ModelInfo> {
        Some(self.model_info.clone())
    }
}

#[async_trait::async_trait]
impl LlmProviderAdapter for OpenAiResponsesAdapter {
    fn id(&self) -> &ProviderId {
        &self.endpoint.provider_id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn provider_type(&self) -> ProviderType {
        ProviderType::Cloud
    }

    fn sends_image_attachments(&self) -> bool {
        true
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.info(&self.endpoint.model).capabilities
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
        self.listing.list_models().await
    }

    async fn model_info(&self, model_id: &str) -> ModelInfo {
        self.info(model_id)
    }

    async fn is_available(&self) -> bool {
        self.listing.is_available().await
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(ResponsesSession {
            endpoint: self.endpoint.clone(),
            model_info: self.info(&self.endpoint.model),
        }))
    }

    fn translate_to_provider(&self, msg: &StandardMessage) -> Value {
        json!({"role": msg.role, "content": msg.content})
    }

    fn translate_from_provider(&self, value: &Value) -> Option<StandardMessage> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn tool() -> ToolDefinition {
        ToolDefinition {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        }
    }

    fn finished() -> Value {
        json!({
            "status": "completed",
            "output": [
                {"type": "reasoning", "summary": []},
                {"type": "message", "role": "assistant", "content": [
                    {"type": "output_text", "text": "Reading."}
                ]},
                {"type": "function_call", "call_id": "call_1", "name": "read_file",
                 "arguments": "{\"path\":\"x\"}"}
            ],
            "usage": {"input_tokens": 20, "output_tokens": 6,
                      "input_tokens_details": {"cached_tokens": 8}}
        })
    }

    #[test]
    fn the_conversation_becomes_input_items() {
        let mut call = StandardMessage::assistant("Reading.");
        call.tool_calls = Some(vec![ToolCall::new(
            "call_1",
            "read_file",
            json!({"path": "x"}),
        )]);
        let body = request_body(
            &[
                StandardMessage::system("be brief"),
                StandardMessage::user("read x"),
                call,
                StandardMessage::tool_result("call_1", "contents"),
            ],
            &[tool()],
            LlmRequestOptions {
                max_output_tokens: Some(900),
                reasoning_effort: Some(ReasoningEffort::Max),
                reasoning_parameter: ReasoningEffortParameter::Native,
                ..Default::default()
            },
            "gpt-test",
            true,
        );
        assert_eq!(body["instructions"], "be brief");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0]["content"][0]["type"], "input_text");
        assert_eq!(input[1]["content"][0]["type"], "output_text");
        assert_eq!(input[2]["type"], "function_call");
        assert_eq!(input[2]["arguments"], "{\"path\":\"x\"}");
        assert_eq!(input[3]["type"], "function_call_output");
        assert_eq!(input[3]["call_id"], "call_1");
        assert_eq!(body["tools"][0]["name"], "read_file");
        assert_eq!(body["max_output_tokens"], 900);
        assert_eq!(body["reasoning"]["effort"], "xhigh");
    }

    #[tokio::test]
    async fn unary_and_streamed_replies_agree_and_extra_fields_are_sent() {
        let server = MockServer::start().await;
        let sse = [
            json!({"type": "response.created", "response": {}}),
            json!({"type": "response.output_text.delta", "delta": "Read"}),
            json!({"type": "response.output_text.delta", "delta": "ing."}),
            json!({"type": "response.completed", "response": finished()}),
        ]
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>();
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .and(body_partial_json(json!({"stream": true})))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(200).set_body_json(finished()))
            .with_priority(6)
            .mount(&server)
            .await;
        let mut extra = Map::new();
        extra.insert("service_tier".into(), "priority".into());
        extra.insert("model".into(), "ignored".into());
        let adapter =
            OpenAiResponsesAdapter::new(format!("{}/v1", server.uri()), "key", "gpt-test")
                .with_id("xai")
                .with_headers(vec![("x-team".into(), "a".into())])
                .with_extra_body(extra);
        assert_eq!(adapter.id(), "xai");
        let session = adapter.create_session().await.unwrap();
        let unary = session
            .send_with_tools(vec![StandardMessage::user("read x")], &[tool()])
            .await
            .unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(16);
        let streamed = session
            .send_streaming_events_controlled(
                vec![StandardMessage::user("read x")],
                &[tool()],
                LlmRequestOptions::default(),
                &tokio_util::sync::CancellationToken::new(),
                ProviderEventSink::new(sender),
            )
            .await
            .unwrap();
        let mut deltas = String::new();
        while let Ok(ProviderStreamEvent::TextDelta(text)) = receiver.try_recv() {
            deltas.push_str(&text);
        }
        assert_eq!(deltas, "Reading.");
        for reply in [&unary, &streamed] {
            assert_eq!(reply.content, "Reading.");
            assert_eq!(reply.finish_reason.as_deref(), Some("tool_calls"));
            assert_eq!(reply.tool_calls[0].id, "call_1");
            assert_eq!(reply.tool_calls[0].arguments, json!({"path": "x"}));
            assert_eq!(reply.usage.input_tokens, 20);
            assert_eq!(reply.usage.cached_tokens, 8);
        }
        let request = &server.received_requests().await.unwrap()[0];
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["service_tier"], "priority");
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(request.headers["x-team"].to_str().unwrap(), "a");
        assert_eq!(
            request.headers["authorization"].to_str().unwrap(),
            "Bearer key"
        );
    }

    #[tokio::test]
    async fn a_stream_only_service_answers_unary_sends_by_streaming() {
        let server = MockServer::start().await;
        let sse = format!(
            "data: {}\n\n",
            json!({"type": "response.incomplete", "response": {
                "status": "incomplete",
                "incomplete_details": {"reason": "max_output_tokens"},
                "output": [{"type": "message", "content": [{"type": "output_text", "text": "cut"}]}]
            }})
        );
        Mock::given(method("POST"))
            .and(body_partial_json(json!({"stream": true})))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse))
            .expect(1)
            .mount(&server)
            .await;
        let adapter = OpenAiResponsesAdapter::new(server.uri(), "", "m").with_stream_only();
        let reply = adapter
            .create_session()
            .await
            .unwrap()
            .send(vec![StandardMessage::user("hi")])
            .await
            .unwrap();
        assert_eq!(reply.content, "cut");
        assert_eq!(reply.finish_reason.as_deref(), Some("length"));
    }
}
