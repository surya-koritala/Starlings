//! An external agent that speaks the Agent Client Protocol on its standard
//! streams, used as a model (`llm_provider = "acp-agent"`, `[provider]
//! acp_command`).
//!
//! Each request starts the agent, opens a session, sends the conversation
//! as one prompt and collects the agent's message text until the prompt
//! turn ends. The conversation is kept by this runtime, not by the agent,
//! so nothing is carried from one request to the next.
//!
//! The agent decides its own tool use, outside this runtime's checks. Its
//! permission requests are therefore refused unless `[provider]
//! acp_permission = "allow"`; no file or terminal capability is offered to
//! it. Tools of this runtime reach it only as text in the prompt.

use std::time::Duration;

use kernel::connector::*;
use kernel::{ConnectorError, ProviderId};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// Provider id of an external ACP agent.
pub const PROVIDER_ID: &str = "acp-agent";

fn failed(detail: impl std::fmt::Display) -> ConnectorError {
    ConnectorError::ConnectionFailed(format!("the ACP agent: {detail}"))
}

/// The conversation as one prompt: the last user message alone when it is
/// the only one, else a transcript.
pub fn render_prompt(messages: &[StandardMessage]) -> String {
    let spoken: Vec<&StandardMessage> = messages
        .iter()
        .filter(|message| !message.content.trim().is_empty())
        .collect();
    if let [only] = spoken.as_slice() {
        return only.content.clone();
    }
    spoken
        .iter()
        .map(|message| {
            let speaker = match message.role.as_str() {
                "system" => "Instructions",
                "assistant" => "Assistant",
                "tool" => "Tool result",
                _ => "User",
            };
            format!("{speaker}:\n{}", message.content)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The answer to a permission request: the first option that allows once
/// (else any allowing one) when `allow`, else cancelled.
fn permission_answer(params: &Value, allow: bool) -> Value {
    let options = params["options"].as_array().cloned().unwrap_or_default();
    let pick = |kind: &str| {
        options
            .iter()
            .find(|option| option["kind"] == kind)
            .and_then(|option| option["optionId"].as_str())
    };
    match pick("allow_once")
        .or_else(|| pick("allow_always"))
        .filter(|_| allow)
    {
        Some(option) => json!({"outcome": {"outcome": "selected", "optionId": option}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}

/// Drive one prompt turn over the agent's streams. Returns the agent's
/// text and its stop reason.
pub async fn prompt_turn<R, W>(
    reader: R,
    mut writer: W,
    cwd: &str,
    prompt: &str,
    allow_permissions: bool,
    events: Option<&ProviderEventSink>,
) -> Result<(String, String), ConnectorError>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    let mut lines = BufReader::new(reader).lines();
    let mut text = String::new();
    let mut session = String::new();
    let mut step = 0u8;
    let requests = |step: u8, session: &str| match step {
        0 => json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false
            }
        }}),
        1 => json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {
            "cwd": cwd, "mcpServers": []
        }}),
        _ => json!({"jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {
            "sessionId": session,
            "prompt": [{"type": "text", "text": prompt}]
        }}),
    };
    async fn send<W: AsyncWrite + Unpin>(
        writer: &mut W,
        value: &Value,
    ) -> Result<(), ConnectorError> {
        writer
            .write_all(format!("{value}\n").as_bytes())
            .await
            .map_err(failed)?;
        writer.flush().await.map_err(failed)
    }
    send(&mut writer, &requests(0, "")).await?;
    loop {
        let line = lines
            .next_line()
            .await
            .map_err(failed)?
            .ok_or_else(|| failed("it exited before the turn ended"))?;
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            // Agents sometimes print a banner; anything not JSON is skipped.
            continue;
        };
        match (message["method"].as_str(), message.get("id")) {
            // A notification from the agent.
            (Some("session/update"), _) => {
                let update = &message["params"]["update"];
                if update["sessionUpdate"] == "agent_message_chunk" {
                    if let Some(chunk) = update["content"]["text"].as_str() {
                        text.push_str(chunk);
                        if let Some(events) = events {
                            events
                                .emit(ProviderStreamEvent::TextDelta(chunk.to_string()))
                                .await;
                        }
                    }
                }
            }
            // A request from the agent.
            (Some(method), Some(id)) => {
                let reply = match method {
                    "session/request_permission" => json!({
                        "jsonrpc": "2.0", "id": id,
                        "result": permission_answer(&message["params"], allow_permissions)
                    }),
                    _ => json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32601, "message": "method not offered by this client"}
                    }),
                };
                send(&mut writer, &reply).await?;
            }
            (Some(_), None) => {}
            // A response to one of our three requests.
            (None, Some(id)) if id == &json!(u64::from(step) + 1) => {
                if let Some(error) = message.get("error") {
                    return Err(failed(
                        error["message"].as_str().unwrap_or("request refused"),
                    ));
                }
                match step {
                    0 => {}
                    1 => {
                        session = message["result"]["sessionId"]
                            .as_str()
                            .ok_or_else(|| failed("session/new returned no session"))?
                            .to_string();
                    }
                    _ => {
                        let reason = message["result"]["stopReason"]
                            .as_str()
                            .unwrap_or("end_turn")
                            .to_string();
                        return Ok((text, reason));
                    }
                }
                step += 1;
                send(&mut writer, &requests(step, &session)).await?;
            }
            _ => {}
        }
    }
}

/// The adapter: a command, how its permission requests are answered and
/// the name shown as the model.
pub struct AcpAgentAdapter {
    id: ProviderId,
    command: Vec<String>,
    allow_permissions: bool,
    model: String,
}

impl AcpAgentAdapter {
    /// An agent started with `command` (program and arguments).
    pub fn new(command: Vec<String>, model: impl Into<String>) -> Self {
        let model = model.into();
        Self {
            id: PROVIDER_ID.into(),
            model: if model.is_empty() {
                command.first().cloned().unwrap_or_default()
            } else {
                model
            },
            command,
            allow_permissions: false,
        }
    }

    /// Approve the agent's own permission requests.
    pub fn allowing_permissions(mut self, allow: bool) -> Self {
        self.allow_permissions = allow;
        self
    }
}

struct AcpSession {
    id: ProviderId,
    command: Vec<String>,
    allow_permissions: bool,
    model: String,
}

impl AcpSession {
    async fn run(
        &self,
        messages: &[StandardMessage],
        events: Option<&ProviderEventSink>,
    ) -> Result<LlmResponse, ConnectorError> {
        let (program, arguments) = self
            .command
            .split_first()
            .ok_or_else(|| failed("`[provider] acp_command` is empty"))?;
        let mut child = tokio::process::Command::new(program)
            .args(arguments)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| failed(format!("cannot start `{program}`: {error}")))?;
        let (stdin, stdout) = (
            child
                .stdin
                .take()
                .ok_or_else(|| failed("no input stream"))?,
            child
                .stdout
                .take()
                .ok_or_else(|| failed("no output stream"))?,
        );
        let cwd = std::env::current_dir()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| "/".into());
        let turn = prompt_turn(
            stdout,
            stdin,
            &cwd,
            &render_prompt(messages),
            self.allow_permissions,
            events,
        )
        .await;
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        let (content, reason) = turn?;
        Ok(LlmResponse {
            content,
            finish_reason: Some(reason),
            tokens_used: 0,
            usage: LlmUsage::default(),
            tool_calls: Vec::new(),
            provider_metadata: None,
        })
    }
}

#[async_trait::async_trait]
impl LlmSession for AcpSession {
    async fn send(&self, messages: Vec<StandardMessage>) -> Result<LlmResponse, ConnectorError> {
        self.run(&messages, None).await
    }

    async fn send_with_tools(
        &self,
        messages: Vec<StandardMessage>,
        _tools: &[ToolDefinition],
    ) -> Result<LlmResponse, ConnectorError> {
        self.run(&messages, None).await
    }

    async fn send_streaming_events_controlled(
        &self,
        messages: Vec<StandardMessage>,
        _tools: &[ToolDefinition],
        options: LlmRequestOptions,
        cancellation: &tokio_util::sync::CancellationToken,
        events: ProviderEventSink,
    ) -> Result<LlmResponse, ConnectorError> {
        let run = self.run(&messages, Some(&events));
        let bounded = async {
            match options.timeout {
                Some(timeout) => tokio::time::timeout(timeout, run)
                    .await
                    .unwrap_or_else(|_| {
                        Err(ConnectorError::timeout(
                            self.id.clone(),
                            "the ACP agent exceeded the request deadline",
                            None,
                        ))
                    }),
                None => run.await,
            }
        };
        // Dropping the turn kills the agent process.
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err(ConnectorError::cancelled(self.id.clone(), None)),
            result = bounded => result,
        }
    }

    fn provider_id(&self) -> &ProviderId {
        &self.id
    }

    fn model_id(&self) -> &str {
        &self.model
    }
}

#[async_trait::async_trait]
impl LlmProviderAdapter for AcpAgentAdapter {
    fn id(&self) -> &ProviderId {
        &self.id
    }

    fn name(&self) -> &str {
        "External ACP agent"
    }

    fn provider_type(&self) -> ProviderType {
        ProviderType::Local
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            native_streaming: true,
            prompt_cancellation: true,
            api_family: "agent-client-protocol-v1".into(),
            ..Default::default()
        }
    }

    async fn is_available(&self) -> bool {
        !self.command.is_empty()
    }

    async fn create_session(&self) -> Result<Box<dyn LlmSession>, ConnectorError> {
        Ok(Box::new(AcpSession {
            id: self.id.clone(),
            command: self.command.clone(),
            allow_permissions: self.allow_permissions,
            model: self.model.clone(),
        }))
    }

    fn translate_to_provider(&self, msg: &StandardMessage) -> Value {
        json!({"type": "text", "text": msg.content})
    }

    fn translate_from_provider(&self, value: &Value) -> Option<StandardMessage> {
        Some(StandardMessage::assistant(value["text"].as_str()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scripted agent on the other end of a duplex pipe: it answers the
    /// three requests, streams two chunks and asks one permission.
    async fn agent(stream: tokio::io::DuplexStream) -> (Vec<Value>, Value) {
        let (reader, mut writer) = tokio::io::split(stream);
        let mut lines = BufReader::new(reader).lines();
        let mut seen = Vec::new();
        let mut permission = Value::Null;
        let say = |value: Value| format!("{value}\n");
        writer.write_all(b"agent 1.0 starting\n").await.unwrap();
        while let Some(line) = lines.next_line().await.unwrap() {
            let message: Value = serde_json::from_str(&line).unwrap();
            seen.push(message.clone());
            let reply = match message["method"].as_str() {
                Some("initialize") => {
                    json!({"jsonrpc":"2.0","id":message["id"],"result":{"protocolVersion":1}})
                }
                Some("session/new") => {
                    json!({"jsonrpc":"2.0","id":message["id"],"result":{"sessionId":"s-1"}})
                }
                Some("session/prompt") => {
                    for chunk in ["Hel", "lo"] {
                        writer.write_all(say(json!({"jsonrpc":"2.0","method":"session/update","params":{
                            "sessionId":"s-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":chunk}}
                        }})).as_bytes()).await.unwrap();
                    }
                    writer.write_all(say(json!({"jsonrpc":"2.0","id":77,"method":"session/request_permission","params":{
                        "sessionId":"s-1","options":[
                            {"optionId":"no","kind":"reject_once"},{"optionId":"yes","kind":"allow_once"}]
                    }})).as_bytes()).await.unwrap();
                    writer.write_all(say(json!({"jsonrpc":"2.0","id":78,"method":"fs/read_text_file","params":{}})).as_bytes()).await.unwrap();
                    continue;
                }
                None if message["id"] == 77 => {
                    permission = message["result"].clone();
                    continue;
                }
                None => json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}),
                _ => continue,
            };
            writer.write_all(say(reply).as_bytes()).await.unwrap();
            if message["id"] == 78 {
                break;
            }
        }
        (seen, permission)
    }

    #[tokio::test]
    async fn a_prompt_turn_collects_the_text_and_refuses_permissions_by_default() {
        for allow in [false, true] {
            let (ours, theirs) = tokio::io::duplex(64 * 1024);
            let agent = tokio::spawn(agent(theirs));
            let (reader, writer) = tokio::io::split(ours);
            let (sender, mut receiver) = tokio::sync::mpsc::channel(8);
            let sink = ProviderEventSink::new(sender);
            let (text, reason) =
                prompt_turn(reader, writer, "/work", "say hello", allow, Some(&sink))
                    .await
                    .unwrap();
            assert_eq!(text, "Hello");
            assert_eq!(reason, "end_turn");
            let mut deltas = Vec::new();
            while let Ok(ProviderStreamEvent::TextDelta(delta)) = receiver.try_recv() {
                deltas.push(delta);
            }
            assert_eq!(deltas, vec!["Hel", "lo"]);
            let (seen, permission) = agent.await.unwrap();
            assert_eq!(seen[0]["params"]["clientCapabilities"]["terminal"], false);
            assert_eq!(seen[1]["params"]["cwd"], "/work");
            assert_eq!(seen[2]["params"]["prompt"][0]["text"], "say hello");
            assert_eq!(
                permission,
                if allow {
                    json!({"outcome": {"outcome": "selected", "optionId": "yes"}})
                } else {
                    json!({"outcome": {"outcome": "cancelled"}})
                }
            );
            // The file request got "method not offered".
            assert_eq!(seen.last().unwrap()["error"]["code"], -32601);
        }
    }

    #[test]
    fn one_message_is_sent_as_is_and_a_conversation_as_a_transcript() {
        assert_eq!(render_prompt(&[StandardMessage::user("hi")]), "hi");
        let transcript = render_prompt(&[
            StandardMessage::system("be brief"),
            StandardMessage::user("hi"),
            StandardMessage::assistant("hello"),
            StandardMessage::user("again"),
        ]);
        assert!(transcript.starts_with("Instructions:\nbe brief\n\nUser:\nhi\n\nAssistant:\nhello"));
        assert!(transcript.ends_with("User:\nagain"));
    }

    #[tokio::test]
    async fn an_agent_that_cannot_start_is_a_connection_failure() {
        let adapter = AcpAgentAdapter::new(vec!["/nonexistent/acp-agent".into()], "");
        assert_eq!(adapter.id(), PROVIDER_ID);
        assert!(!adapter.capabilities().tool_calls);
        let session = adapter.create_session().await.unwrap();
        assert_eq!(session.model_id(), "/nonexistent/acp-agent");
        let error = session
            .send(vec![StandardMessage::user("hi")])
            .await
            .unwrap_err();
        assert!(
            matches!(error, ConnectorError::ConnectionFailed(_)),
            "{error}"
        );
    }
}
