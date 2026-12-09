//! Sampling: an MCP server asks the client's model for a completion
//! (`sampling/createMessage`).
//!
//! The request never reaches a model directly: the kernel runs it through a
//! registered provider adapter, with the server's own token limit capped by
//! `sampling_max_tokens`. The server gets text back and nothing else; it
//! cannot name tools, read the conversation or pick credentials.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::connector::{AgentConnectorImpl, LlmRequestOptions, StandardMessage};

/// Most messages one sampling request may carry.
const MAX_MESSAGES: usize = 64;
/// Most characters of one sampling request.
const MAX_REQUEST_CHARS: usize = 400_000;
/// How long the model may take.
const SAMPLING_TIMEOUT: Duration = Duration::from_secs(180);

/// One `sampling/createMessage` request, reduced to what a provider takes.
#[derive(Debug, Clone, PartialEq)]
pub struct SamplingRequest {
    /// The system prompt, if any, then the server's messages.
    pub messages: Vec<StandardMessage>,
    /// The output limit: the server's `maxTokens`, capped by the server
    /// entry's `sampling_max_tokens`.
    pub max_tokens: Option<u32>,
    /// The provider to use: the server's `sampling_provider`, else `[mcp]
    /// sampling_provider`, else the kernel's default provider.
    pub provider: Option<String>,
}

/// What the model answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamplingAnswer {
    pub text: String,
    pub model: String,
    /// The output limit ended the answer.
    pub truncated: bool,
}

/// Runs a server's sampling request on a model.
#[async_trait::async_trait]
pub trait SamplingHandler: Send + Sync {
    async fn sample(
        &self,
        server: &str,
        request: SamplingRequest,
    ) -> Result<SamplingAnswer, String>;
}

/// The text of one message's `content`: a content object or a list of them.
fn content_text(content: &Value) -> String {
    let one = |item: &Value| match item.get("type").and_then(Value::as_str) {
        Some("text") => item
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        Some(other) => format!("[{other} content omitted]"),
        None => String::new(),
    };
    match content {
        Value::Array(items) => items.iter().map(one).collect::<Vec<_>>().join("\n"),
        Value::String(text) => text.clone(),
        other => one(other),
    }
}

/// Read the parameters of `sampling/createMessage`. `cap` and `provider`
/// come from the server's configuration entry.
pub(crate) fn parse(
    params: &Value,
    cap: Option<u32>,
    provider: Option<String>,
) -> Result<SamplingRequest, String> {
    let listed = params
        .get("messages")
        .and_then(Value::as_array)
        .filter(|messages| !messages.is_empty())
        .ok_or("sampling needs at least one message")?;
    if listed.len() > MAX_MESSAGES {
        return Err(format!("sampling takes at most {MAX_MESSAGES} messages"));
    }
    let mut messages = Vec::with_capacity(listed.len() + 1);
    if let Some(system) = params
        .get("systemPrompt")
        .and_then(Value::as_str)
        .filter(|system| !system.trim().is_empty())
    {
        messages.push(StandardMessage::system(system));
    }
    for message in listed {
        let text = content_text(message.get("content").unwrap_or(&Value::Null));
        messages.push(match message.get("role").and_then(Value::as_str) {
            Some("assistant") => StandardMessage::assistant(text),
            Some("user") => StandardMessage::user(text),
            _ => return Err("a sampling message has no valid role".into()),
        });
    }
    if messages
        .iter()
        .map(|m| m.content.chars().count())
        .sum::<usize>()
        > MAX_REQUEST_CHARS
    {
        return Err("the sampling request is too large".into());
    }
    let asked = params
        .get("maxTokens")
        .and_then(Value::as_u64)
        .map(|tokens| u32::try_from(tokens).unwrap_or(u32::MAX));
    let max_tokens = match (asked, cap) {
        (Some(asked), Some(cap)) => Some(asked.min(cap)),
        (asked, cap) => asked.or(cap),
    };
    Ok(SamplingRequest {
        messages,
        max_tokens,
        provider,
    })
}

/// The `sampling/createMessage` result for `answer`.
pub(crate) fn result(answer: &SamplingAnswer) -> Value {
    json!({
        "role": "assistant",
        "content": {"type": "text", "text": answer.text},
        "model": answer.model,
        "stopReason": if answer.truncated { "maxTokens" } else { "endTurn" },
    })
}

/// Sampling through the kernel's registered provider adapters.
pub struct ConnectorSampling {
    connector: Arc<AgentConnectorImpl>,
}

impl ConnectorSampling {
    /// Sampling on `connector`'s providers.
    pub fn new(connector: Arc<AgentConnectorImpl>) -> Self {
        Self { connector }
    }
}

#[async_trait::async_trait]
impl SamplingHandler for ConnectorSampling {
    async fn sample(
        &self,
        server: &str,
        request: SamplingRequest,
    ) -> Result<SamplingAnswer, String> {
        use crate::connector::AgentConnector;
        let configured = request.provider;
        let adapter = configured
            .as_ref()
            .and_then(|provider| self.connector.provider(provider))
            // The named provider is not registered here (or none is
            // named): the only one there is.
            .or_else(|| {
                let mut providers = self.connector.list_providers();
                (providers.len() == 1)
                    .then(|| providers.pop())
                    .flatten()
                    .and_then(|info| self.connector.provider(&info.id))
            })
            .ok_or_else(|| match &configured {
                Some(provider) => format!("model provider '{provider}' is not registered"),
                None => "no model provider is configured for sampling".to_string(),
            })?;
        let session = adapter
            .create_session()
            .await
            .map_err(|error| error.to_string())?;
        let options = LlmRequestOptions {
            max_output_tokens: request.max_tokens,
            timeout: Some(SAMPLING_TIMEOUT),
            ..LlmRequestOptions::default()
        };
        let response = tokio::time::timeout(
            SAMPLING_TIMEOUT,
            session.send_with_options(request.messages, &[], options),
        )
        .await
        .map_err(|_| "the model did not answer in time".to_string())?
        .map_err(|error| error.to_string())?;
        tracing::info!(
            server,
            provider = %session.provider_id(),
            model = %session.model_id(),
            tokens = response.tokens_used,
            "MCP sampling request served"
        );
        Ok(SamplingAnswer {
            truncated: matches!(
                response.finish_reason.as_deref(),
                Some("length" | "max_tokens")
            ),
            text: response.content,
            model: session.model_id().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_reduced_to_messages_and_a_capped_limit() {
        let params = json!({
            "systemPrompt": "Be brief.",
            "maxTokens": 5000,
            "messages": [
                {"role": "user", "content": {"type": "text", "text": "hello"}},
                {"role": "assistant", "content": [{"type": "text", "text": "hi"},
                    {"type": "image", "data": "AAAA", "mimeType": "image/png"}]},
            ],
        });
        let request = parse(&params, Some(1000), Some("anthropic".into())).unwrap();
        assert_eq!(request.max_tokens, Some(1000));
        assert_eq!(request.provider.as_deref(), Some("anthropic"));
        let seen: Vec<(&str, &str)> = request
            .messages
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("system", "Be brief."),
                ("user", "hello"),
                ("assistant", "hi\n[image content omitted]"),
            ]
        );
        assert_eq!(parse(&params, None, None).unwrap().max_tokens, Some(5000));
        assert!(parse(&json!({"messages": []}), None, None).is_err());
        assert!(parse(
            &json!({"messages": [{"role": "tool", "content": {"type": "text", "text": "x"}}]}),
            None,
            None
        )
        .is_err());
    }

    #[test]
    fn the_result_names_the_model_and_why_it_stopped() {
        let value = result(&SamplingAnswer {
            text: "ok".into(),
            model: "m".into(),
            truncated: true,
        });
        assert_eq!(value["content"]["text"], "ok");
        assert_eq!(value["stopReason"], "maxTokens");
        assert_eq!(value["role"], "assistant");
    }
}
