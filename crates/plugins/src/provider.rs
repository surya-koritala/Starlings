//! A model provider served by a plugin (`llm_provider = "plugin:<name>"`).
//!
//! The plugin's program receives the kernel's standard messages and tool
//! definitions as JSON (`starlings/provider/complete`) and returns text,
//! tool calls and usage. Budgets, receipts, retries and the gate stay the
//! kernel's: the plugin only turns a prompt into a completion.

use std::sync::Arc;
use std::time::Duration;

use kernel::connector::{
    LlmProviderAdapter, LlmRequestOptions, LlmResponse, LlmSession, LlmUsage, ModelInfo,
    ModelSource, ProviderCapabilities, ProviderType, StandardMessage, ToolCall, ToolDefinition,
};
use kernel::{ConnectorError, ProviderId};
use serde_json::{json, Value};

use crate::host::PluginChannel;
use crate::manifest::{PluginManifest, ProviderSpec};

/// The provider id of plugin `name`.
pub fn provider_id(name: &str) -> String {
    format!("{}{name}", crate::PLUGIN_PREFIX)
}

/// The adapter for a provider plugin.
pub struct PluginProvider {
    id: ProviderId,
    name: String,
    model: String,
    spec: ProviderSpec,
    channel: Arc<dyn PluginChannel>,
}

impl PluginProvider {
    /// The provider of `manifest` (which must have a `[provider]` table)
    /// serving `model`, or its first model when `model` is empty.
    pub fn new(
        manifest: &PluginManifest,
        model: &str,
        channel: Arc<dyn PluginChannel>,
    ) -> Result<Self, String> {
        let spec = manifest
            .provider
            .clone()
            .or_else(|| manifest.delegation.clone())
            .ok_or_else(|| {
                format!(
                    "plugin '{}' is neither a model provider nor a delegation backend",
                    manifest.name
                )
            })?;
        let model = if model.is_empty() {
            spec.models.first().cloned().unwrap_or_default()
        } else {
            model.to_string()
        };
        Ok(Self {
            id: provider_id(&manifest.name),
            name: format!("plugin {}", manifest.name),
            model,
            spec,
            channel,
        })
    }
}

fn parse_response(reply: &Value) -> Result<LlmResponse, ConnectorError> {
    let malformed = |what: &str| ConnectorError::ProtocolError(format!("plugin provider: {what}"));
    let content = match reply.get("content") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => return Err(malformed("`content` must be a string")),
    };
    let mut tool_calls = Vec::new();
    for (index, call) in reply
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let name = call
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| malformed("a tool call has no `name`"))?;
        let arguments = match call.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(Value::Object(map)) => Value::Object(map.clone()),
            Some(_) => return Err(malformed("tool call `arguments` must be an object")),
        };
        tool_calls.push(ToolCall {
            id: call
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("call-{index}")),
            name: name.to_string(),
            arguments,
            malformed: None,
        });
    }
    if content.is_empty() && tool_calls.is_empty() {
        return Err(malformed("the reply has neither content nor tool calls"));
    }
    let count = |key: &str| {
        reply
            .get("usage")
            .and_then(|usage| usage.get(key))
            .and_then(Value::as_u64)
            .map(|tokens| u32::try_from(tokens).unwrap_or(u32::MAX))
    };
    let usage = match (count("input_tokens"), count("output_tokens")) {
        (Some(input), Some(output)) => LlmUsage::reported(input, output, 0),
        _ => LlmUsage::default(),
    };
    Ok(LlmResponse {
        content,
        finish_reason: reply
            .get("finish_reason")
            .and_then(Value::as_str)
            .map(str::to_string),
        tokens_used: usage.input_tokens.saturating_add(usage.output_tokens),
        usage,
        tool_calls,
        provider_metadata: None,
    })
}

struct PluginSession {
    id: ProviderId,
    model: String,
    channel: Arc<dyn PluginChannel>,
}

impl PluginSession {
    async fn complete(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        let params = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "options": {"max_output_tokens": options.max_output_tokens},
        });
        let reply = self
            .channel
            .request(
                "starlings/provider/complete",
                params,
                // No deadline of our own: `[budgets] max_request_seconds`
                // when set, else the MCP call timeout.
                options.timeout,
            )
            .await
            .map_err(ConnectorError::ConnectionFailed)?;
        parse_response(&reply)
    }
}

#[async_trait::async_trait]
impl LlmSession for PluginSession {
    async fn send(&self, messages: Vec<StandardMessage>) -> Result<LlmResponse, ConnectorError> {
        self.complete(messages, &[], LlmRequestOptions::default())
            .await
    }

    async fn send_with_tools(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.complete(messages, tools, LlmRequestOptions::default())
            .await
    }

    async fn send_with_options(
        &self,
        messages: Vec<StandardMessage>,
        tools: &[ToolDefinition],
        options: LlmRequestOptions,
    ) -> Result<LlmResponse, ConnectorError> {
        self.complete(messages, tools, options).await
    }

    fn provider_id(&self) -> &ProviderId {
        &self.id
    }

    fn model_id(&self) -> &str {
        &self.model
    }
}

#[async_trait::async_trait]
impl LlmProviderAdapter for PluginProvider {
    fn id(&self) -> &ProviderId {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn provider_type(&self) -> ProviderType {
        ProviderType::Local
    }

    async fn is_available(&self) -> bool {
        self.channel
            .request(
                "starlings/provider/models",
                json!({}),
                Some(Duration::from_secs(20)),
            )
            .await
            .is_ok()
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(PluginSession {
            id: self.id.clone(),
            model: self.model.clone(),
            channel: self.channel.clone(),
        }))
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            tool_calls: self.spec.tools,
            model_discovery: true,
            api_family: "starlings-plugin".into(),
            context_window: self.spec.context_window,
            ..Default::default()
        }
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConnectorError> {
        let reply = self
            .channel
            .request(
                "starlings/provider/models",
                json!({}),
                Some(Duration::from_secs(20)),
            )
            .await
            .map_err(ConnectorError::ConnectionFailed)?;
        let mut models = Vec::new();
        for model in reply
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(id) = model.get("id").and_then(Value::as_str) else {
                continue;
            };
            let mut capabilities = self.capabilities();
            if let Some(window) = model.get("context_window").and_then(Value::as_u64) {
                capabilities.context_window = u32::try_from(window).ok();
            }
            models.push(ModelInfo::new(id, capabilities, ModelSource::Discovered));
        }
        Ok(models)
    }

    fn translate_to_provider(&self, msg: &StandardMessage) -> Value {
        serde_json::to_value(msg).unwrap_or(Value::Null)
    }

    fn translate_from_provider(&self, value: &Value) -> Option<StandardMessage> {
        serde_json::from_value(value.clone()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::LocalChannel;

    fn provider() -> PluginProvider {
        let manifest = PluginManifest::parse(
            "name = \"echo\"\nversion = \"1.0.0\"\n[run]\ncommand = \"starlings-plugin-example\"\n[provider]\nmodels = [\"echo-1\"]\ntools = true\ncontext_window = 8192\n",
        )
        .unwrap();
        PluginProvider::new(&manifest, "", Arc::new(LocalChannel::default())).unwrap()
    }

    #[tokio::test]
    async fn a_plugin_provider_completes_calls_tools_and_lists_models() {
        let provider = provider();
        assert_eq!(provider.id(), "plugin:echo");
        assert!(provider.is_available().await);
        assert!(provider.capabilities().tool_calls);
        let models = provider.list_models().await.unwrap();
        assert_eq!(models[0].id, "echo-1");
        assert_eq!(models[0].capabilities.context_window, Some(8192));

        let session = provider.create_session().await.unwrap();
        assert_eq!(session.model_id(), "echo-1");
        let reply = session
            .send(vec![
                StandardMessage::system("be brief"),
                StandardMessage::user("hello"),
            ])
            .await
            .unwrap();
        assert_eq!(reply.content, "echo: hello");
        assert_eq!(reply.finish_reason.as_deref(), Some("stop"));
        assert!(reply.usage.provider_reported && reply.tokens_used > 0);

        let tool = ToolDefinition {
            name: "echo_tool".into(),
            description: "echo".into(),
            parameters: json!({"type": "object"}),
        };
        let called = session
            .send_with_tools(vec![StandardMessage::user("call me")], &[tool])
            .await
            .unwrap();
        assert_eq!(called.tool_calls.len(), 1);
        assert_eq!(called.tool_calls[0].name, "echo_tool");
        assert_eq!(called.tool_calls[0].arguments, json!({"text": "me"}));
    }

    #[test]
    fn malformed_replies_are_protocol_errors_not_empty_answers() {
        for reply in [
            json!({}),
            json!({"content": 5}),
            json!({"content": "", "tool_calls": [{"arguments": {}}]}),
            json!({"tool_calls": [{"name": "x", "arguments": "text"}]}),
        ] {
            assert!(
                matches!(
                    parse_response(&reply),
                    Err(ConnectorError::ProtocolError(_))
                ),
                "{reply}"
            );
        }
        let bare = parse_response(&json!({"content": "ok"})).unwrap();
        assert!(!bare.usage.provider_reported);
        let manifest = PluginManifest::parse("name = \"t\"\nversion = \"1.0.0\"\n").unwrap();
        assert!(PluginProvider::new(&manifest, "", Arc::new(LocalChannel::default())).is_err());
    }

    #[tokio::test]
    async fn a_delegation_backend_serves_sub_agents_with_the_provider_methods() {
        let manifest = PluginManifest::parse(
            "name = \"helper\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\n[delegation]\nmodels = [\"echo-1\"]\n",
        )
        .unwrap();
        assert!(manifest.kinds.contains(&crate::PluginKind::Delegation));
        assert!(manifest.provider.is_none());
        let backend =
            PluginProvider::new(&manifest, "", Arc::new(LocalChannel::default())).unwrap();
        assert_eq!(backend.id(), "plugin:helper");
        let reply = backend
            .create_session()
            .await
            .unwrap()
            .send(vec![StandardMessage::user("sub-task")])
            .await
            .unwrap();
        assert_eq!(reply.content, "echo: sub-task");
        assert!(
            PluginManifest::parse(
                "name = \"helper\"\nversion = \"1.0.0\"\n[delegation]\nmodels = [\"m\"]\n"
            )
            .is_err(),
            "a backend needs a program"
        );
    }
}
