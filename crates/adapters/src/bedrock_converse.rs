//! Amazon Bedrock through the Converse API: every Bedrock model that is not
//! Claude (Nova, Llama, Mistral, DeepSeek and the rest), streamed with
//! ConverseStream, plus the listing of the account's foundation models.
//! Claude models keep the Messages route in [`crate::anthropic`], which
//! carries thinking replay and cache breakpoints.

use std::collections::BTreeMap;

use kernel::connector::*;
use kernel::{ConnectorError, ProviderId};
use serde_json::{json, Value};

use crate::anthropic::BedrockAuth;
use crate::aws_eventstream::Message;

/// True for a Bedrock model id that the Messages route serves.
pub fn is_claude_model(model: &str) -> bool {
    model.to_ascii_lowercase().contains("anthropic.")
}

fn invalid(detail: &str) -> ConnectorError {
    ConnectorError::ProtocolError(format!("invalid Converse reply: {detail}"))
}

/// Connection details shared by the adapter and its sessions.
#[derive(Clone)]
struct Endpoint {
    provider_id: ProviderId,
    client: reqwest::Client,
    base_url: String,
    region: String,
    auth: BedrockAuth,
    model: String,
    guardrail: Option<(String, String)>,
}

impl Endpoint {
    fn host(url: &str) -> &str {
        url.split_once("://")
            .map_or(url, |(_, rest)| rest)
            .split('/')
            .next()
            .unwrap_or_default()
    }

    /// A request to `url` + `path`, signed or keyed.
    fn request(
        &self,
        method: reqwest::Method,
        url: &str,
        path: &str,
        payload: Vec<u8>,
    ) -> reqwest::RequestBuilder {
        let url = url.trim_end_matches('/');
        let request = self
            .client
            .request(method.clone(), format!("{url}{path}"))
            .header("content-type", "application/json");
        let request = match &self.auth {
            BedrockAuth::ApiKey(key) => request.bearer_auth(key),
            BedrockAuth::SigV4(credentials) => crate::sigv4::sign(
                &crate::sigv4::SignedRequest {
                    method: method.as_str(),
                    path,
                    headers: &[
                        ("content-type", "application/json"),
                        ("host", Self::host(url)),
                    ],
                    payload: &payload,
                    region: &self.region,
                    service: "bedrock",
                },
                credentials,
                chrono::Utc::now(),
            )
            .into_iter()
            .fold(request, |request, (name, value)| {
                request.header(name, value)
            }),
        };
        request.body(payload)
    }

    fn converse(
        &self,
        body: &Value,
        stream: bool,
    ) -> Result<reqwest::RequestBuilder, ConnectorError> {
        let payload = serde_json::to_vec(body)
            .map_err(|error| ConnectorError::ProtocolError(error.to_string()))?;
        let path = format!(
            "/model/{}/{}",
            crate::sigv4::encode_segment(&self.model),
            if stream {
                "converse-stream"
            } else {
                "converse"
            }
        );
        Ok(self.request(reqwest::Method::POST, &self.base_url, &path, payload))
    }
}

/// The image block of an attachment, when its bytes are present and its
/// type is one Converse takes.
fn image_block(image: &ImagePart) -> Option<Value> {
    let format = match image.media_type.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => return None,
    };
    let data = image.data.as_deref()?;
    Some(json!({"image": {"format": format, "source": {"bytes": data}}}))
}

/// The Converse request body for `messages`. Roles must alternate, so
/// neighbouring messages of one role are joined, and the results of one
/// assistant turn's tool calls share a user message.
pub(crate) fn request_body(
    messages: &[StandardMessage],
    tools: &[ToolDefinition],
    options: LlmRequestOptions,
    guardrail: Option<&(String, String)>,
) -> Value {
    let mut system = Vec::new();
    let mut turns: Vec<(String, Vec<Value>)> = Vec::new();
    let mut push = |role: &str, blocks: Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        match turns.last_mut() {
            Some((last, content)) if last == role => content.extend(blocks),
            _ => turns.push((role.to_string(), blocks)),
        }
    };
    for message in messages {
        let text = (!message.content.is_empty()).then(|| json!({"text": message.content}));
        let images = message.attachments.iter().filter_map(image_block);
        match message.role.as_str() {
            "system" => system.extend(text),
            "assistant" => {
                let mut blocks: Vec<Value> = text.into_iter().collect();
                for call in message.tool_calls.iter().flatten() {
                    blocks.push(json!({"toolUse": {
                        "toolUseId": call.id, "name": call.name, "input": call.arguments
                    }}));
                }
                push("assistant", blocks);
            }
            "tool" => {
                let mut content = vec![json!({"text": message.content})];
                content.extend(images);
                push(
                    "user",
                    vec![json!({"toolResult": {
                        "toolUseId": message.tool_call_id.clone().unwrap_or_default(),
                        "content": content
                    }})],
                );
            }
            _ => push("user", text.into_iter().chain(images).collect()),
        }
    }
    let mut body = json!({
        "messages": turns
            .into_iter()
            .map(|(role, content)| json!({"role": role, "content": content}))
            .collect::<Vec<_>>()
    });
    if !system.is_empty() {
        body["system"] = json!(system);
    }
    if let Some(limit) = options.max_output_tokens {
        body["inferenceConfig"] = json!({"maxTokens": limit});
    }
    if !tools.is_empty() {
        body["toolConfig"] = json!({"tools": tools.iter().map(|tool| json!({"toolSpec": {
            "name": tool.name,
            "description": tool.description,
            "inputSchema": {"json": tool.parameters}
        }})).collect::<Vec<_>>()});
    }
    if let Some((id, version)) = guardrail {
        body["guardrailConfig"] = json!({"guardrailIdentifier": id, "guardrailVersion": version});
    }
    body
}

fn usage(value: &Value) -> LlmUsage {
    let read = crate::json_usage_u32(&value["cacheReadInputTokens"]);
    let write = crate::json_usage_u32(&value["cacheWriteInputTokens"]);
    LlmUsage::reported(
        crate::json_usage_u32(&value["inputTokens"])
            .saturating_add(read)
            .saturating_add(write),
        crate::json_usage_u32(&value["outputTokens"]),
        read,
    )
    .with_cache_write(write)
}

/// A guardrail that stepped in is a content stop, as a provider's own
/// filter is.
fn stop_error(provider: &str, reason: Option<&str>) -> Option<ConnectorError> {
    matches!(reason, Some("guardrail_intervened" | "content_filtered")).then(|| {
        ConnectorError::content_filtered(
            provider.to_string(),
            format!("the reply was stopped: {}", reason.unwrap_or_default()),
            None,
        )
    })
}

/// The reply in a unary Converse response.
pub(crate) fn parse_response(provider: &str, json: &Value) -> Result<LlmResponse, ConnectorError> {
    let reason = json["stopReason"].as_str();
    if let Some(error) = stop_error(provider, reason) {
        return Err(error);
    }
    let blocks = json["output"]["message"]["content"]
        .as_array()
        .ok_or_else(|| invalid("no message content"))?;
    let mut content = String::new();
    let mut tool_calls = Vec::new();
    for block in blocks {
        if let Some(text) = block["text"].as_str() {
            content.push_str(text);
        } else if block["toolUse"].is_object() {
            let call = &block["toolUse"];
            let (id, name) = (
                call["toolUseId"].as_str().unwrap_or_default(),
                call["name"].as_str().unwrap_or_default(),
            );
            tool_calls.push(if call["input"].is_object() {
                ToolCall::new(id, name, call["input"].clone())
            } else {
                ToolCall::malformed(
                    id,
                    name,
                    &call["input"].to_string(),
                    "arguments must be a JSON object",
                )
            });
        }
    }
    let usage = usage(&json["usage"]);
    Ok(LlmResponse {
        content,
        finish_reason: reason.map(str::to_string),
        tokens_used: usage.total(),
        usage,
        tool_calls,
        provider_metadata: None,
    })
}

#[derive(Default)]
struct StreamBlock {
    text: String,
    /// Tool call id and name, for a `toolUse` block.
    tool: Option<(String, String)>,
    arguments: String,
}

/// State of a ConverseStream reply.
#[derive(Default)]
pub(crate) struct ConverseStream {
    provider: String,
    blocks: BTreeMap<u64, StreamBlock>,
    stop_reason: Option<String>,
    usage: Option<LlmUsage>,
    stopped: bool,
    reasoning: Vec<String>,
}

impl ConverseStream {
    pub(crate) fn new(provider: &str) -> Self {
        Self {
            provider: provider.to_string(),
            ..Self::default()
        }
    }
}

impl crate::streaming::NativeSseProtocol for ConverseStream {
    fn take_reasoning(&mut self) -> Vec<String> {
        std::mem::take(&mut self.reasoning)
    }

    fn event(&mut self, json: Value) -> Result<Vec<String>, ConnectorError> {
        let index = json["contentBlockIndex"].as_u64().unwrap_or(0);
        let mut texts = Vec::new();
        match json["type"].as_str().unwrap_or_default() {
            "contentBlockStart" => {
                let start = &json["start"]["toolUse"];
                if start.is_object() {
                    self.blocks.entry(index).or_default().tool = Some((
                        start["toolUseId"].as_str().unwrap_or_default().to_string(),
                        start["name"].as_str().unwrap_or_default().to_string(),
                    ));
                }
            }
            "contentBlockDelta" => {
                let block = self.blocks.entry(index).or_default();
                if let Some(text) = json["delta"]["text"].as_str() {
                    block.text.push_str(text);
                    texts.push(text.to_string());
                }
                if let Some(text) = json["delta"]["reasoningContent"]["text"].as_str() {
                    self.reasoning.push(text.to_string());
                }
                if let Some(part) = json["delta"]["toolUse"]["input"].as_str() {
                    block.arguments.push_str(part);
                }
            }
            "messageStop" => {
                self.stop_reason = json["stopReason"].as_str().map(str::to_string);
                self.stopped = true;
            }
            "metadata" => self.usage = Some(usage(&json["usage"])),
            // messageStart, contentBlockStop and anything newer.
            _ => {}
        }
        Ok(texts)
    }

    fn complete(&self) -> bool {
        // The usage arrives in `metadata`, after `messageStop`.
        self.stopped && self.usage.is_some()
    }

    fn finish(self) -> Result<LlmResponse, ConnectorError> {
        if !self.stopped {
            return Err(ConnectorError::StreamError(
                "the Converse stream ended before the message did".into(),
            ));
        }
        if let Some(error) = stop_error(&self.provider, self.stop_reason.as_deref()) {
            return Err(error);
        }
        let mut content = String::new();
        let mut tool_calls = Vec::new();
        for block in self.blocks.into_values() {
            content.push_str(&block.text);
            if let Some((id, name)) = block.tool {
                let arguments = if block.arguments.trim().is_empty() {
                    "{}"
                } else {
                    &block.arguments
                };
                tool_calls.push(ToolCall::from_raw_arguments(id, name, arguments));
            }
        }
        let usage = self.usage.unwrap_or_default();
        Ok(LlmResponse {
            content,
            finish_reason: self.stop_reason,
            tokens_used: usage.total(),
            usage,
            tool_calls,
            provider_metadata: None,
        })
    }
}

/// A ConverseStream message as the JSON event [`ConverseStream`] reads: the
/// payload with the event type added.
fn stream_event(message: &Message) -> Result<Option<Value>, ConnectorError> {
    let Some(kind) = message.header(":event-type") else {
        return Ok(None);
    };
    let mut json: Value =
        serde_json::from_slice(&message.payload).map_err(|_| invalid("event is not JSON"))?;
    if !json.is_object() {
        return Err(invalid("event is not an object"));
    }
    json["type"] = kind.into();
    Ok(Some(json))
}

/// Bedrock models other than Claude, through Converse.
pub struct BedrockConverseAdapter {
    endpoint: Endpoint,
}

impl BedrockConverseAdapter {
    /// `model` on Bedrock in `region`.
    pub fn new(region: impl Into<String>, auth: BedrockAuth, model: impl Into<String>) -> Self {
        let region = region.into();
        Self {
            endpoint: Endpoint {
                provider_id: "bedrock".into(),
                client: reqwest::Client::new(),
                base_url: format!("https://bedrock-runtime.{region}.amazonaws.com"),
                region,
                auth,
                model: model.into(),
                guardrail: None,
            },
        }
    }

    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        self.endpoint.base_url = url.into();
        self
    }

    /// Apply a guardrail to every request.
    pub fn with_guardrail(mut self, id: impl Into<String>, version: impl Into<String>) -> Self {
        self.endpoint.guardrail = Some((id.into(), version.into()));
        self
    }
}

/// The foundation models of the account in `region` that produce text:
/// `GET /foundation-models` on the Bedrock control plane (`control_url`,
/// by default `https://bedrock.<region>.amazonaws.com`).
pub async fn list_foundation_models(
    region: &str,
    auth: &BedrockAuth,
    control_url: Option<&str>,
) -> Result<Vec<ModelInfo>, ConnectorError> {
    let provider = "bedrock";
    let endpoint = Endpoint {
        provider_id: provider.into(),
        client: reqwest::Client::new(),
        base_url: String::new(),
        region: region.to_string(),
        auth: auth.clone(),
        model: String::new(),
        guardrail: None,
    };
    let default_url = format!("https://bedrock.{region}.amazonaws.com");
    let response = endpoint
        .request(
            reqwest::Method::GET,
            control_url.unwrap_or(&default_url),
            "/foundation-models",
            Vec::new(),
        )
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|error| crate::transport_error(provider, error))?;
    if !response.status().is_success() {
        return Err(crate::provider_http_error(provider, response).await);
    }
    let listing: Value = response
        .json()
        .await
        .map_err(|error| ConnectorError::ProtocolError(error.to_string()))?;
    let has = |model: &Value, key: &str, wanted: &str| {
        model[key]
            .as_array()
            .is_some_and(|values| values.iter().any(|value| value == wanted))
    };
    Ok(listing["modelSummaries"]
        .as_array()
        .ok_or_else(|| invalid("no modelSummaries"))?
        .iter()
        .filter(|model| has(model, "outputModalities", "TEXT"))
        .filter_map(|model| {
            let id = model["modelId"].as_str()?;
            let capabilities = ProviderCapabilities {
                native_streaming: model["responseStreamingSupported"] == true,
                tool_calls: true,
                parallel_tool_calls: true,
                vision: has(model, "inputModalities", "IMAGE"),
                prompt_cancellation: true,
                model_discovery: true,
                api_family: "bedrock-converse-v1".into(),
                context_window: crate::hosted_presets::family_context_window(id),
                ..Default::default()
            };
            Some(ModelInfo::new(id, capabilities, ModelSource::Discovered))
        })
        .collect())
}

struct ConverseSession {
    endpoint: Endpoint,
}

impl ConverseSession {
    async fn stream(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: Option<ProviderEventSink>,
    ) -> Result<LlmResponse, ConnectorError> {
        let body = request_body(&messages, tools, options, self.endpoint.guardrail.as_ref());
        crate::aws_eventstream::send_controlled(
            &self.endpoint.provider_id,
            self.endpoint.converse(&body, true)?,
            ConverseStream::new(&self.endpoint.provider_id),
            options,
            cancellation,
            events,
            stream_event,
        )
        .await
    }
}

#[async_trait::async_trait]
impl LlmSession for ConverseSession {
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
        let body = request_body(&messages, tools, options, self.endpoint.guardrail.as_ref());
        let response = self
            .endpoint
            .converse(&body, false)?
            .send()
            .await
            .map_err(|error| crate::transport_error(provider, error))?;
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
}

#[async_trait::async_trait]
impl LlmProviderAdapter for BedrockConverseAdapter {
    fn id(&self) -> &ProviderId {
        &self.endpoint.provider_id
    }

    fn name(&self) -> &str {
        "Amazon Bedrock"
    }

    fn provider_type(&self) -> ProviderType {
        ProviderType::Cloud
    }

    fn sends_image_attachments(&self) -> bool {
        true
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            native_streaming: true,
            tool_calls: true,
            parallel_tool_calls: true,
            prompt_cancellation: true,
            model_discovery: true,
            api_family: "bedrock-converse-v1".into(),
            context_window: crate::hosted_presets::family_context_window(&self.endpoint.model),
            ..Default::default()
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
        // The control plane lives beside the runtime endpoint; a replaced
        // runtime address (a proxy, a test server) serves both.
        let replaced = !self.endpoint.base_url.contains(".amazonaws.com");
        list_foundation_models(
            &self.endpoint.region,
            &self.endpoint.auth,
            replaced.then_some(self.endpoint.base_url.as_str()),
        )
        .await
    }

    async fn is_available(&self) -> bool {
        self.endpoint
            .client
            .get(&self.endpoint.base_url)
            .send()
            .await
            .is_ok()
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(ConverseSession {
            endpoint: self.endpoint.clone(),
        }))
    }

    fn translate_to_provider(&self, msg: &StandardMessage) -> Value {
        json!({"role": msg.role, "content": [{"text": msg.content}]})
    }

    fn translate_from_provider(&self, value: &Value) -> Option<StandardMessage> {
        Some(StandardMessage {
            attachments: Vec::new(),
            provider_metadata: None,
            role: value.get("role")?.as_str()?.to_string(),
            content: value["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string(),
            tool_call_id: None,
            tool_calls: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anthropic::AnthropicAdapter;
    use crate::aws_eventstream::encode;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn tool() -> ToolDefinition {
        ToolDefinition {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        }
    }

    fn frame(kind: &str, payload: Value) -> Vec<u8> {
        encode(
            &[(":event-type", kind), (":message-type", "event")],
            payload.to_string().as_bytes(),
        )
    }

    #[test]
    fn the_request_joins_tool_results_and_keeps_roles_alternating() {
        let mut call = StandardMessage::assistant("");
        call.tool_calls = Some(vec![
            ToolCall::new("a", "read_file", json!({"path": "x"})),
            ToolCall::new("b", "read_file", json!({"path": "y"})),
        ]);
        let body = request_body(
            &[
                StandardMessage::system("be brief"),
                StandardMessage::user("read both"),
                call,
                StandardMessage::tool_result("a", "one"),
                StandardMessage::tool_result("b", "two"),
            ],
            &[tool()],
            LlmRequestOptions {
                max_output_tokens: Some(512),
                ..Default::default()
            },
            Some(&("gr-1".into(), "3".into())),
        );
        assert_eq!(body["system"][0]["text"], "be brief");
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1]["content"][1]["toolUse"]["toolUseId"], "b");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(messages[2]["content"][1]["toolResult"]["toolUseId"], "b");
        assert_eq!(body["inferenceConfig"]["maxTokens"], 512);
        assert_eq!(
            body["toolConfig"]["tools"][0]["toolSpec"]["inputSchema"]["json"]["type"],
            "object"
        );
        assert_eq!(body["guardrailConfig"]["guardrailVersion"], "3");
    }

    #[tokio::test]
    async fn a_unary_reply_and_a_streamed_reply_give_the_same_answer() {
        let server = MockServer::start().await;
        let model = "amazon.nova-pro-v1:0";
        Mock::given(method("POST"))
            .and(path("/model/amazon.nova-pro-v1%3A0/converse"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "output": {"message": {"role": "assistant", "content": [
                    {"text": "Reading."},
                    {"toolUse": {"toolUseId": "t1", "name": "read_file", "input": {"path": "x"}}}
                ]}},
                "stopReason": "tool_use",
                "usage": {"inputTokens": 12, "outputTokens": 5, "totalTokens": 17}
            })))
            .mount(&server)
            .await;
        let mut wire = Vec::new();
        for (kind, payload) in [
            ("messageStart", json!({"role": "assistant"})),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex": 0, "delta": {"text": "Read"}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex": 0, "delta": {"text": "ing."}}),
            ),
            ("contentBlockStop", json!({"contentBlockIndex": 0})),
            (
                "contentBlockStart",
                json!({"contentBlockIndex": 1, "start": {"toolUse": {"toolUseId": "t1", "name": "read_file"}}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex": 1, "delta": {"toolUse": {"input": "{\"path\":"}}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex": 1, "delta": {"toolUse": {"input": "\"x\"}"}}}),
            ),
            ("contentBlockStop", json!({"contentBlockIndex": 1})),
            ("messageStop", json!({"stopReason": "tool_use"})),
            (
                "metadata",
                json!({"usage": {"inputTokens": 12, "outputTokens": 5, "totalTokens": 17}}),
            ),
        ] {
            wire.extend(frame(kind, payload));
        }
        Mock::given(method("POST"))
            .and(path("/model/amazon.nova-pro-v1%3A0/converse-stream"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(wire))
            .mount(&server)
            .await;
        let adapter = BedrockConverseAdapter::new(
            "us-east-1",
            BedrockAuth::ApiKey("bedrock-key".into()),
            model,
        )
        .with_base_url(server.uri())
        .with_guardrail("gr-1", "DRAFT");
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
            assert_eq!(reply.finish_reason.as_deref(), Some("tool_use"));
            assert_eq!(reply.tool_calls.len(), 1);
            assert_eq!(reply.tool_calls[0].arguments, json!({"path": "x"}));
            assert_eq!(reply.usage.input_tokens, 12);
            assert_eq!(reply.usage.output_tokens, 5);
        }
        let requests = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["guardrailConfig"]["guardrailIdentifier"], "gr-1");
        assert_eq!(
            requests[0].headers["authorization"].to_str().unwrap(),
            "Bearer bedrock-key"
        );
    }

    #[tokio::test]
    async fn a_guardrail_stop_and_a_stream_exception_are_typed_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/model/m/converse"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "output": {"message": {"role": "assistant", "content": [{"text": "blocked"}]}},
                "stopReason": "guardrail_intervened",
                "usage": {"inputTokens": 1, "outputTokens": 1}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/model/m/converse-stream"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(encode(
                &[
                    (":message-type", "exception"),
                    (":exception-type", "throttlingException"),
                ],
                br#"{"message":"slow down"}"#,
            )))
            .mount(&server)
            .await;
        let adapter =
            BedrockConverseAdapter::new("us-east-1", BedrockAuth::ApiKey("k".into()), "m")
                .with_base_url(server.uri());
        let session = adapter.create_session().await.unwrap();
        let stopped = session
            .send(vec![StandardMessage::user("hi")])
            .await
            .unwrap_err();
        assert!(
            matches!(stopped, ConnectorError::ContentFiltered(_)),
            "{stopped}"
        );
        let throttled = session
            .send_streaming(vec![StandardMessage::user("hi")], &[])
            .await
            .unwrap_err();
        assert!(
            matches!(throttled, ConnectorError::RateLimited(_)),
            "{throttled}"
        );
    }

    #[tokio::test]
    async fn foundation_models_that_write_text_are_listed() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/foundation-models"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"modelSummaries": [
                    {"modelId": "amazon.nova-pro-v1:0", "inputModalities": ["TEXT", "IMAGE"],
                     "outputModalities": ["TEXT"], "responseStreamingSupported": true},
                    {"modelId": "amazon.titan-image-generator-v2:0", "inputModalities": ["TEXT"],
                     "outputModalities": ["IMAGE"]}
                ]})),
            )
            .mount(&server)
            .await;
        let adapter =
            BedrockConverseAdapter::new("us-east-1", BedrockAuth::ApiKey("k".into()), "m")
                .with_base_url(server.uri());
        let models = adapter.list_models().await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "amazon.nova-pro-v1:0");
        assert!(models[0].capabilities.vision);
        assert!(is_claude_model(
            "global.anthropic.claude-sonnet-4-5-20250929-v1:0"
        ));
        assert!(!is_claude_model("amazon.nova-pro-v1:0"));
    }

    /// Claude on Bedrock streams the Messages events inside event-stream
    /// `chunk` messages, with the guardrail headers on the request.
    #[tokio::test]
    async fn claude_on_bedrock_streams_through_the_event_stream_route() {
        use base64::Engine as _;
        let server = MockServer::start().await;
        let mut wire = Vec::new();
        for event in [
            json!({"type": "message_start", "message": {"usage": {"input_tokens": 7, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hel"}}),
            json!({"type": "ping"}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "lo"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 3}}),
            json!({"type": "message_stop"}),
        ] {
            let bytes = base64::engine::general_purpose::STANDARD.encode(event.to_string());
            wire.extend(frame("chunk", json!({"bytes": bytes})));
        }
        Mock::given(method("POST"))
            .and(path(
                "/model/anthropic.claude-sonnet-4-5-20250929-v1%3A0/invoke-with-response-stream",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(wire))
            .mount(&server)
            .await;
        let adapter = AnthropicAdapter::bedrock("us-west-2", BedrockAuth::ApiKey("k".into()))
            .with_base_url(server.uri())
            .with_model("anthropic.claude-sonnet-4-5-20250929-v1:0".into())
            .with_guardrail("gr-9", "2");
        assert!(adapter.capabilities().native_streaming);
        let session = adapter.create_session().await.unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(16);
        let reply = session
            .send_streaming_events_controlled(
                vec![StandardMessage::user("hi")],
                &[],
                LlmRequestOptions::default(),
                &tokio_util::sync::CancellationToken::new(),
                ProviderEventSink::new(sender),
            )
            .await
            .unwrap();
        assert_eq!(reply.content, "Hello");
        assert_eq!(reply.usage.output_tokens, 3);
        let mut deltas = Vec::new();
        while let Ok(ProviderStreamEvent::TextDelta(text)) = receiver.try_recv() {
            deltas.push(text);
        }
        assert_eq!(deltas, vec!["Hel", "lo"]);
        let request = &server.received_requests().await.unwrap()[0];
        assert_eq!(
            request.headers["accept"].to_str().unwrap(),
            "application/vnd.amazon.eventstream"
        );
        assert_eq!(
            request.headers["x-amzn-bedrock-guardrailidentifier"]
                .to_str()
                .unwrap(),
            "gr-9"
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert!(body.get("stream").is_none());
        assert_eq!(body["anthropic_version"], "bedrock-2023-05-31");
    }
}
