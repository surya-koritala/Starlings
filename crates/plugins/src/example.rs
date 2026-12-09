//! The example plugin: one small program that answers every plugin kind
//! (tools, a slash command, a model provider, a chat platform, a memory
//! provider and a voice provider). `starlings-plugin-example` serves it on standard input and
//! output; tests also drive it in process through [`LocalChannel`]. It
//! doubles as the reference for the protocol in `docs/PLUGINS.md`.

use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

use crate::host::PluginChannel;

/// What the example plugin keeps between requests.
#[derive(Debug, Default)]
pub struct State {
    /// Exchanges it was told about (`starlings/memory/sync`).
    pub memory: Vec<(String, String)>,
    /// Messages it "sent" as a platform: `(chat, text)`.
    pub sent: Vec<(String, String)>,
    /// Messages waiting to be delivered by the next poll.
    pub inbox: Vec<Value>,
    /// Notes stored by the `note_add` tool.
    pub notes: Vec<String>,
}

fn text(params: &Value, key: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("'{key}' must be a string"))
}

fn tool_result(text: String) -> Value {
    json!({"content": [{"type": "text", "text": text}]})
}

/// Answer one request. `Err` becomes a JSON-RPC error.
pub fn handle(state: &mut State, method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "starlings-plugin-example", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": [
            {
                "name": "echo",
                "description": "Return the text it is given.",
                "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]},
                "annotations": {"readOnlyHint": true},
            },
            {
                "name": "note_add",
                "description": "Keep a note for the rest of the session.",
                "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]},
            },
        ]})),
        "tools/call" => {
            let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
            match params.get("name").and_then(Value::as_str) {
                Some("echo") => Ok(tool_result(text(&arguments, "text")?)),
                Some("note_add") => {
                    state.notes.push(text(&arguments, "text")?);
                    Ok(tool_result(format!("{} notes", state.notes.len())))
                }
                other => Err(format!("unknown tool {other:?}")),
            }
        }
        "starlings/command/run" => {
            let args = text(params, "args").unwrap_or_default();
            match params.get("name").and_then(Value::as_str) {
                Some("shout") => Ok(json!({"text": args.to_uppercase()})),
                Some("ask") => Ok(json!({"prompt": format!("Please answer: {args}")})),
                other => Err(format!("unknown command {other:?}")),
            }
        }
        "starlings/provider/models" => {
            Ok(json!({"models": [{"id": "echo-1", "context_window": 8192}]}))
        }
        "starlings/provider/complete" => {
            let last = params
                .get("messages")
                .and_then(Value::as_array)
                .and_then(|messages| {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "user")
                })
                .and_then(|message| message["content"].as_str())
                .unwrap_or_default()
                .to_string();
            let offered = params
                .get("tools")
                .and_then(Value::as_array)
                .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "echo_tool"));
            let usage = json!({"input_tokens": last.len() as u64 / 4 + 1, "output_tokens": 3});
            match last.strip_prefix("call ") {
                Some(argument) if offered => Ok(json!({
                    "content": "",
                    "tool_calls": [{"id": "call-1", "name": "echo_tool", "arguments": {"text": argument}}],
                    "finish_reason": "tool_calls",
                    "usage": usage,
                })),
                _ => Ok(json!({
                    "content": format!("echo: {last}"),
                    "finish_reason": "stop",
                    "usage": usage,
                    "model": params.get("model").cloned().unwrap_or(Value::Null),
                })),
            }
        }
        "starlings/platform/poll" => Ok(json!({"events": std::mem::take(&mut state.inbox)})),
        "starlings/platform/send" => {
            let (chat, body) = (text(params, "chat")?, text(params, "text")?);
            // Saying "ping" to the example platform makes it answer back,
            // which is what lets a test see a message arrive.
            if body == "ping" {
                state
                    .inbox
                    .push(json!({"type": "message", "chat": chat, "user": "example-user", "text": "pong"}));
            }
            state.sent.push((chat, body));
            Ok(json!({"id": format!("m{}", state.sent.len())}))
        }
        "starlings/platform/edit" => {
            let id = text(params, "id")?;
            let index = id
                .strip_prefix('m')
                .and_then(|number| number.parse::<usize>().ok())
                .filter(|number| (1..=state.sent.len()).contains(number))
                .ok_or("no such message")?;
            state.sent[index - 1].1 = text(params, "text")?;
            Ok(json!({}))
        }
        "starlings/memory/prefetch" => {
            let query = text(params, "query")?.to_lowercase();
            let lines: Vec<String> = state
                .memory
                .iter()
                .filter(|(user, _)| {
                    query
                        .split_whitespace()
                        .any(|word| word.len() >= 3 && user.to_lowercase().contains(word))
                })
                .map(|(user, assistant)| format!("- asked: {user}; answered: {assistant}"))
                .collect();
            Ok(
                json!({"text": if lines.is_empty() { Value::Null } else { json!(lines.join("\n")) }}),
            )
        }
        // Speech is a WAV whose samples are the text's bytes, so a
        // transcription reads the text back.
        "starlings/voice/speak" => {
            use base64::Engine as _;
            let mut bytes = text(params, "text")?.into_bytes();
            if !bytes.len().is_multiple_of(2) {
                bytes.push(0);
            }
            let wav = kernel::drivers::sound::audio::wav_from_pcm(&bytes, 16000, 1, 16);
            Ok(
                json!({"audio": base64::engine::general_purpose::STANDARD.encode(wav), "format": "wav"}),
            )
        }
        "starlings/voice/transcribe" => {
            use base64::Engine as _;
            let audio = base64::engine::general_purpose::STANDARD
                .decode(text(params, "audio")?)
                .map_err(|_| "'audio' is not base64")?;
            let wav = kernel::drivers::sound::audio::Wav::parse(&audio).ok_or("not a WAV file")?;
            let words = String::from_utf8_lossy(wav.data)
                .trim_end_matches('\0')
                .to_string();
            Ok(
                json!({"text": words, "language": "en", "duration": wav.data.len() as f64 / 32000.0}),
            )
        }
        "starlings/context/compact" => {
            let transcript = text(params, "transcript")?;
            let first = transcript.lines().next().unwrap_or_default();
            Ok(
                json!({"text": format!("Example summary of {} lines; it opened with: {first}", transcript.lines().count())}),
            )
        }
        "starlings/context/assemble" => {
            let mut messages = params
                .get("messages")
                .and_then(Value::as_array)
                .cloned()
                .ok_or("'messages' must be a list")?;
            messages.push(json!({"role": "system", "content": "[example context engine]"}));
            Ok(json!({"messages": messages}))
        }
        "starlings/idle/run" => {
            let name = text(params, "name")?;
            state.notes.push(format!("idle task {name} ran"));
            Ok(json!({"text": format!("{name}: done ({} notes kept)", state.notes.len())}))
        }
        "starlings/memory/reset" => {
            state.memory.clear();
            Ok(json!({}))
        }
        "starlings/memory/sync" => {
            state
                .memory
                .push((text(params, "user")?, text(params, "assistant")?));
            Ok(json!({}))
        }
        other => Err(format!("method not found: {other}")),
    }
}

/// The JSON-RPC reply line for one request line; `None` for a notification
/// or a line that is not a request.
pub fn answer_line(state: &mut State, line: &str) -> Option<String> {
    let message: Value = serde_json::from_str(line).ok()?;
    let id = message.get("id").cloned()?;
    let method = message.get("method").and_then(Value::as_str)?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let reply = match handle(state, method, &params) {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(message) => {
            let code = if message.starts_with("method not found") {
                -32601
            } else {
                -32602
            };
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    };
    Some(reply.to_string())
}

/// The example plugin in process, for tests of the adapters.
#[derive(Debug, Default)]
pub struct LocalChannel(pub Mutex<State>);

#[async_trait::async_trait]
impl PluginChannel for LocalChannel {
    async fn request(
        &self,
        method: &str,
        params: Value,
        _timeout: Option<Duration>,
    ) -> Result<Value, String> {
        handle(
            &mut self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            method,
            &params,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_answered_and_notifications_are_not() {
        let mut state = State::default();
        let reply: Value = serde_json::from_str(
            &answer_line(
                &mut state,
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"}}}"#,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(reply["result"]["content"][0]["text"], "hi");
        assert_eq!(reply["id"], 1);
        assert!(answer_line(
            &mut state,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none());
        let unknown: Value = serde_json::from_str(
            &answer_line(
                &mut state,
                r#"{"jsonrpc":"2.0","id":"a","method":"starlings/nope"}"#,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
        assert!(answer_line(&mut state, "not json").is_none());
    }
}
