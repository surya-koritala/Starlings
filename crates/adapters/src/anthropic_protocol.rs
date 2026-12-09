//! Messages history and typed SSE blocks, kept behind the native tool gate.

use std::collections::{BTreeMap, HashSet};

use kernel::connector::*;
use kernel::ConnectorError;
use serde_json::{json, Value};

fn invalid(detail: &str) -> ConnectorError {
    ConnectorError::ProtocolError(format!("Anthropic {detail}"))
}

fn identity(value: &Value) -> Result<&str, ConnectorError> {
    value
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control))
        .ok_or_else(|| invalid("invalid tool identity"))
}

fn parse_blocks(blocks: &[Value]) -> Result<(String, Vec<ToolCall>), ConnectorError> {
    if blocks.is_empty() || blocks.len() > crate::MAX_REPLY_CALLS {
        return Err(invalid("invalid content block count"));
    }
    let mut content = String::new();
    let mut calls = Vec::new();
    let mut ids = HashSet::new();
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => content.push_str(
                block["text"]
                    .as_str()
                    .ok_or_else(|| invalid("invalid text block"))?,
            ),
            Some("tool_use") => {
                let id = identity(&block["id"])?;
                let name = identity(&block["name"])?;
                if !ids.insert(id) || !block["input"].is_object() {
                    return Err(invalid("invalid or duplicate tool block"));
                }
                calls.push(ToolCall {
                    id: id.to_string(),
                    name: name.to_string(),
                    arguments: block["input"].clone(),
                    malformed: None,
                });
            }
            Some("thinking") => {
                if !block["thinking"].is_string() || identity(&block["signature"]).is_err() {
                    // Signatures can exceed tool ID lengths; enforce bytes at
                    // the opaque metadata boundary rather than truncating them.
                    if !block["thinking"].is_string()
                        || !block["signature"].as_str().is_some_and(|signature| {
                            !signature.is_empty() && !signature.chars().any(char::is_control)
                        })
                    {
                        return Err(invalid("invalid signed thinking block"));
                    }
                }
            }
            Some("redacted_thinking")
                if block["data"].as_str().is_some_and(|data| !data.is_empty()) => {}
            _ => return Err(invalid("unsupported native content block")),
        }
    }
    Ok((content, calls))
}

/// Image blocks for the attachments of `message` whose bytes the connector
/// resolved (it does so only for models that report vision).
fn image_blocks(message: &StandardMessage) -> Vec<Value> {
    message
        .attachments
        .iter()
        .filter_map(|part| {
            let data = part.data.as_deref()?;
            Some(json!({
                "type": "image",
                "source": {"type": "base64", "media_type": part.media_type, "data": data}
            }))
        })
        .collect()
}

/// `max_tokens` for a request that names no output allowance.
const DEFAULT_MAX_TOKENS: u32 = 4096;
/// Above this many output tokens a request must stream: a unary response
/// that long outlives HTTP timeouts.
pub(super) const UNARY_MAX_TOKENS: u64 = 16_000;

/// The Messages API spelling of `effort` for `model`: a level the model
/// does not have becomes the nearest one it has.
fn anthropic_effort(model: &str, effort: ReasoningEffort) -> &'static str {
    let id = model.to_ascii_lowercase();
    let adaptive = model_rules(model).adaptive;
    let no_xhigh = id.contains("opus-4-6") || id.contains("sonnet-4-6");
    match effort {
        ReasoningEffort::Max if adaptive => "max",
        ReasoningEffort::Xhigh if adaptive && !no_xhigh => "xhigh",
        other => other.basic(),
    }
}

/// What the Messages API documents for a model id, where the request shape
/// depends on it. An id this table does not know gets the current rules and
/// no output ceiling of its own.
struct ModelRules {
    /// Largest `max_tokens` the model takes.
    max_output: Option<u32>,
    /// Takes `thinking: {"type": "adaptive"}` (older models think only with
    /// a token budget, which is never sent).
    adaptive: bool,
    /// Takes `thinking: {"type": "disabled"}`.
    disable: bool,
}

fn model_rules(model: &str) -> ModelRules {
    let id = model.to_ascii_lowercase();
    let has = |names: &[&str]| names.iter().any(|name| id.contains(name));
    let rules = |max_output, adaptive, disable| ModelRules {
        max_output,
        adaptive,
        disable,
    };
    if has(&["fable", "mythos", "opus-5-5", "sonnet-5-5"]) {
        // Thinking cannot be turned off; effort is the control.
        rules(Some(128_000), true, false)
    } else if has(&[
        "opus-5",
        "sonnet-5",
        "haiku-5-5",
        "opus-4-8",
        "opus-4-7",
        "opus-4-6",
        "sonnet-4-6",
    ]) {
        rules(Some(128_000), true, true)
    } else if has(&["haiku-4-5", "sonnet-4-5", "opus-4-5"]) {
        rules(Some(64_000), false, true)
    } else if has(&[
        "claude-2",
        "claude-3",
        "opus-4-1",
        "opus-4-0",
        "sonnet-4-0",
        "opus-4-2",
        "sonnet-4-2",
    ]) {
        rules(Some(DEFAULT_MAX_TOKENS), false, true)
    } else {
        rules(None, true, true)
    }
}

/// The largest `max_tokens` the Messages API documents for `model`, when
/// the id is a known one.
pub(super) fn documented_max_output(model: &str) -> Option<u32> {
    model_rules(model).max_output
}

/// The error on a tool call whose arguments the output limit cut off.
const CUT_OFF: &str = "the reply was cut off at the output limit";

pub(super) fn request(
    messages: &[StandardMessage],
    tools: &[ToolDefinition],
    provider: &str,
    model: &str,
    options: LlmRequestOptions,
    thinking: Option<ThinkingMode>,
    stream: bool,
) -> Result<Value, ConnectorError> {
    validate_provider_history(messages, provider, model)?;
    let mut output = Vec::<Value>::new();
    let mut system = Vec::new();
    let mut pending = HashSet::<String>::new();
    let mut seen = HashSet::<String>::new();
    let mut results = Vec::new();
    for message in messages {
        if message.role != "assistant"
            && message
                .tool_calls
                .as_ref()
                .is_some_and(|calls| !calls.is_empty())
        {
            return Err(invalid("non-assistant history cannot request tools"));
        }
        if message.role != "tool" && message.tool_call_id.is_some() {
            return Err(invalid("only tool results may carry a call id"));
        }
        if message.role != "tool" {
            if !pending.is_empty() {
                return Err(invalid("native tools are missing results"));
            }
            if !results.is_empty() {
                output.push(json!({"role": "user", "content": std::mem::take(&mut results)}));
            }
        }
        match message.role.as_str() {
            // The system prompt is the run of system messages the
            // conversation starts with. One added later (a turn's memory,
            // skill or pinned-skill block) stays where it is, as a note on
            // the user's side: lifted into `system` it would change the
            // prefix of every request after it, losing the prompt cache and
            // the replayed reasoning bound to it.
            "system" if message.provider_metadata.is_none() && output.is_empty() => {
                system.push(json!({"type": "text", "text": message.content}))
            }
            "system" if message.provider_metadata.is_none() => output.push(json!({
                "role": "user",
                "content": [{
                    "type": "text",
                    "text": format!("<system-reminder>\n{}\n</system-reminder>", message.content)
                }]
            })),
            "user" if message.provider_metadata.is_none() => {
                let images = image_blocks(message);
                if images.is_empty() {
                    output.push(json!({"role": "user", "content": message.content}))
                } else {
                    let mut blocks = vec![json!({"type": "text", "text": message.content})];
                    blocks.extend(images);
                    output.push(json!({"role": "user", "content": blocks}))
                }
            }
            "assistant" => {
                let blocks = if let Some(metadata) = &message.provider_metadata {
                    metadata.payload()["blocks"]
                        .as_array()
                        .ok_or_else(|| invalid("invalid replay blocks"))?
                        .clone()
                } else {
                    let mut blocks = Vec::new();
                    if !message.content.is_empty() {
                        blocks.push(json!({"type": "text", "text": message.content}));
                    }
                    blocks.extend(message.tool_calls.as_deref().unwrap_or_default().iter().map(|call| json!({"type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments})));
                    blocks
                };
                let (content, calls) = parse_blocks(&blocks)?;
                // A call flagged as malformed or cut off is replayed with its
                // empty input; the flag itself is not part of the blocks.
                let held = message.tool_calls.as_deref().unwrap_or_default();
                let same_calls = calls.len() == held.len()
                    && calls.iter().zip(held).all(|(call, held)| {
                        (&call.id, &call.name, &call.arguments)
                            == (&held.id, &held.name, &held.arguments)
                    });
                if content != message.content || !same_calls {
                    return Err(invalid("native replay content or calls changed"));
                }
                for call in calls {
                    if !seen.insert(call.id.clone()) {
                        return Err(invalid("native tool id was reused"));
                    }
                    pending.insert(call.id);
                }
                output.push(json!({"role": "assistant", "content": blocks}));
            }
            "tool" if message.provider_metadata.is_none() => {
                let id = message
                    .tool_call_id
                    .as_deref()
                    .ok_or_else(|| invalid("tool result has no id"))?;
                if !pending.remove(id) {
                    return Err(invalid("orphan or duplicate tool result"));
                }
                let images = image_blocks(message);
                if images.is_empty() {
                    results.push(json!({"type": "tool_result", "tool_use_id": id, "content": message.content}));
                } else {
                    // A tool result may hold image blocks beside its text.
                    let mut blocks = vec![json!({"type": "text", "text": message.content})];
                    blocks.extend(images);
                    results
                        .push(json!({"type": "tool_result", "tool_use_id": id, "content": blocks}));
                }
            }
            _ => return Err(invalid("unsupported standard message role")),
        }
    }
    if !pending.is_empty() {
        return Err(invalid("native tools are missing results"));
    }
    if !results.is_empty() {
        output.push(json!({"role": "user", "content": results}));
    }
    let rules = model_rules(model);
    let thinking = thinking.filter(|mode| {
        let taken = match mode {
            ThinkingMode::Adaptive => rules.adaptive,
            ThinkingMode::Off => rules.disable,
        };
        if !taken {
            tracing::warn!(
                target: "starlings::thinking",
                provider,
                model,
                thinking = mode.as_str(),
                "the model does not take this thinking setting; it is not sent"
            );
        }
        taken
    });
    let is_thinking = |block: &Value| {
        matches!(
            block["type"].as_str(),
            Some("thinking" | "redacted_thinking")
        )
    };
    if thinking == Some(ThinkingMode::Off) {
        // Thinking blocks are replayed only with thinking on: without them
        // the request needs no binding control, which disabled thinking
        // does not take.
        for message in &mut output {
            if let Some(blocks) = message["content"].as_array_mut() {
                blocks.retain(|block| !is_thinking(block));
            }
        }
        output.retain(|message| {
            message["content"]
                .as_array()
                .is_none_or(|blocks| !blocks.is_empty())
        });
    }
    let replays_thinking = output.iter().any(|message| {
        message["content"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(is_thinking))
    });
    // The caller's output allowance, never above the model's documented
    // maximum.
    let max_tokens = options
        .max_output_tokens
        .unwrap_or(DEFAULT_MAX_TOKENS)
        .min(rules.max_output.unwrap_or(u32::MAX));
    let mut body = json!({"model": model, "messages": output, "max_tokens": max_tokens});
    if replays_thinking {
        // Current models (Claude Opus 5.5, Claude Haiku 5.5 and later) bind
        // each thinking block to the system prompt, tools and messages
        // before it, and answer a replay after any of them changed with a
        // 400. The orchestrator's phases and the flock's lead change the
        // system prompt and tools within one conversation, so such blocks
        // are dropped instead (the model reasons again). Only models that
        // think without being asked, or were asked to with the adaptive
        // setting, return blocks here.
        body["thinking"] = json!({
            "type": "adaptive",
            "block_binding": {"prefix_mismatch_behavior": "drop_block"}
        });
    } else if let Some(mode) = thinking {
        body["thinking"] = json!({"type": match mode {
            ThinkingMode::Adaptive => "adaptive",
            ThinkingMode::Off => "disabled",
        }});
    }
    if stream {
        body["stream"] = json!(true);
    }
    if !system.is_empty() {
        body["system"] = json!(system);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools.iter().map(|tool| json!({"name": tool.name, "description": tool.description, "input_schema": tool.parameters})).collect::<Vec<_>>());
    }
    if options.prompt_cache {
        mark_cache_breakpoints(&mut body);
    }
    if let (Some(effort), ReasoningEffortParameter::Native) =
        (options.reasoning_effort, options.reasoning_parameter)
    {
        body["output_config"] = json!({"effort": anthropic_effort(model, effort)});
    }
    Ok(body)
}

/// The `anthropic-beta` value a request body needs: the thinking-binding
/// controls when it sets what happens to a replayed thinking block whose
/// conversation changed.
pub(super) fn beta_header(body: &Value) -> Option<&'static str> {
    body["thinking"]["block_binding"]
        .is_object()
        .then_some("thinking-binding-controls-2026-08-01")
}

/// Log the replayed thinking blocks the API dropped (a changed system
/// prompt, tool list or earlier message, or another model's block).
pub(super) fn log_input_transformations(provider: &str, model: &str, value: &Value) {
    let Some(entries) = value.as_array().filter(|entries| !entries.is_empty()) else {
        return;
    };
    let reasons: Vec<&str> = entries
        .iter()
        .map(|entry| entry["reason"].as_str().unwrap_or("unknown"))
        .collect();
    tracing::debug!(
        target: "starlings::thinking",
        provider,
        model,
        dropped = entries.len(),
        ?reasons,
        "replayed thinking blocks dropped"
    );
}

/// Prompt-cache breakpoints, at most three of the four allowed: the last
/// tool declaration, the first system block (the stable system prompt with
/// any project instructions) and the last block of the final user turn (the
/// conversation so far). Render order is tools, then system, then messages,
/// so each marks a longer prefix.
fn mark_cache_breakpoints(body: &mut Value) {
    let ephemeral = json!({"type": "ephemeral"});
    // `get_mut`, not indexing: `body["tools"]` on a body without tools
    // inserts `"tools": null`, which the API rejects with a 400.
    if let Some(tool) = body
        .get_mut("tools")
        .and_then(Value::as_array_mut)
        .and_then(|tools| tools.last_mut())
    {
        tool["cache_control"] = ephemeral.clone();
    }
    if let Some(block) = body
        .get_mut("system")
        .and_then(Value::as_array_mut)
        .and_then(|blocks| blocks.first_mut())
    {
        if block["text"].as_str().is_some_and(|text| !text.is_empty()) {
            block["cache_control"] = ephemeral.clone();
        }
    }
    let Some(last) = body["messages"]
        .as_array_mut()
        .and_then(|messages| messages.last_mut())
        .filter(|message| message["role"] == "user")
    else {
        return;
    };
    let content = &mut last["content"];
    if let Some(text) = content.as_str() {
        if text.is_empty() {
            return;
        }
        *content = json!([{"type": "text", "text": text}]);
    }
    if let Some(block) = content.as_array_mut().and_then(|blocks| blocks.last_mut()) {
        if matches!(
            block["type"].as_str(),
            Some("text" | "tool_result" | "image")
        ) {
            block["cache_control"] = ephemeral;
        }
    }
}

/// Usage from an Anthropic `usage` object. Its `input_tokens` excludes the
/// tokens read from and written to the prompt cache, so the prompt total is
/// the sum of the three; the cache read and write are recorded as parts of
/// it.
pub(super) fn usage(value: &Value) -> LlmUsage {
    let uncached = crate::json_usage_u32(&value["input_tokens"]);
    let read = crate::json_usage_u32(&value["cache_read_input_tokens"]);
    let write = crate::json_usage_u32(&value["cache_creation_input_tokens"]);
    LlmUsage::reported(
        uncached.saturating_add(read).saturating_add(write),
        crate::json_usage_u32(&value["output_tokens"]),
        read,
    )
    .with_cache_write(write)
}

struct Block {
    value: Value,
    arguments: String,
    closed: bool,
    malformed: Option<MalformedToolArguments>,
}

pub(super) struct AnthropicStream {
    provider: String,
    model: String,
    blocks: BTreeMap<usize, Block>,
    started: bool,
    stopped: bool,
    finish_reason: Option<String>,
    usage: Value,
    retained_bytes: usize,
    reasoning: Vec<String>,
}

impl AnthropicStream {
    pub(super) fn new(provider: String, model: String) -> Self {
        Self {
            provider,
            model,
            blocks: BTreeMap::new(),
            started: false,
            stopped: false,
            finish_reason: None,
            usage: Value::Null,
            reasoning: Vec::new(),
            retained_bytes: 0,
        }
    }

    fn update_usage(&mut self, usage: &Value) -> Result<(), ConnectorError> {
        if !usage.is_object() {
            return Err(invalid("invalid streamed usage"));
        }
        if !self.usage.is_object() {
            self.usage = json!({});
        }
        for (key, value) in usage.as_object().expect("validated usage") {
            self.usage[key] = value.clone();
        }
        Ok(())
    }
}

impl AnthropicStream {
    /// The output limit is a normal stop that can leave the last block
    /// open. Text is kept as written. A tool call is kept as a call that
    /// must not run: its arguments are incomplete, so it is flagged for the
    /// executor (with an empty, replayable input). A thinking block without
    /// its signature cannot be replayed and is left out.
    fn close_cut_off_blocks(&mut self) {
        let open: Vec<usize> = self
            .blocks
            .iter()
            .filter(|(_, block)| !block.closed)
            .map(|(index, _)| *index)
            .collect();
        for index in open {
            let block = self.blocks.get_mut(&index).expect("listed above");
            match block.value["type"].as_str() {
                Some("text") => block.closed = true,
                Some("tool_use") => {
                    block.value["input"] = json!({});
                    block.malformed = Some(MalformedToolArguments {
                        raw: block
                            .arguments
                            .chars()
                            .take(MalformedToolArguments::MAX_RAW_BYTES / 4)
                            .collect(),
                        error: CUT_OFF.into(),
                    });
                    block.closed = true;
                }
                _ => {
                    self.blocks.remove(&index);
                }
            }
        }
    }
}

/// Tool calls of a unary reply; the last block of a reply the output limit
/// cut off, if it is a call, is flagged so that it is never executed.
pub(super) fn unary_tool_calls(json: &Value) -> Vec<ToolCall> {
    let blocks = json["content"].as_array().map_or(&[][..], Vec::as_slice);
    let cut_off = json["stop_reason"] == "max_tokens";
    blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| {
            if block["type"].as_str()? != "tool_use" {
                return None;
            }
            let (id, name) = (block["id"].as_str()?, block["name"].as_str()?);
            Some(if cut_off && index + 1 == blocks.len() {
                ToolCall::malformed(id, name, &block["input"].to_string(), CUT_OFF)
            } else {
                ToolCall {
                    id: id.to_string(),
                    name: name.to_string(),
                    arguments: block["input"].clone(),
                    malformed: None,
                }
            })
        })
        .collect()
}

impl crate::streaming::NativeSseProtocol for AnthropicStream {
    fn take_reasoning(&mut self) -> Vec<String> {
        std::mem::take(&mut self.reasoning)
    }

    fn event(&mut self, json: Value) -> Result<Vec<String>, ConnectorError> {
        let kind = json["type"]
            .as_str()
            .ok_or_else(|| invalid("stream event has no type"))?;
        let mut texts = Vec::new();
        match kind {
            "message_start" => {
                if self.started {
                    return Err(invalid("duplicate message start"));
                }
                self.started = true;
                log_input_transformations(
                    &self.provider,
                    &self.model,
                    &json["message"]["input_transformations"],
                );
                if let Some(usage) = json["message"].get("usage") {
                    self.update_usage(usage)?;
                }
            }
            "content_block_start" | "content_block_delta" | "content_block_stop" => {
                if !self.started {
                    return Err(invalid("content preceded message start"));
                }
                let index = json["index"]
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .filter(|index| *index < 64)
                    .ok_or_else(|| invalid("invalid or excessive block index"))?;
                if kind == "content_block_start" {
                    if self.blocks.contains_key(&index) {
                        return Err(invalid("duplicate content block start"));
                    }
                    let value = json["content_block"].clone();
                    if !value.is_object() {
                        return Err(invalid("invalid content block"));
                    }
                    self.retained_bytes = self.retained_bytes.saturating_add(
                        serde_json::to_vec(&value)
                            .map_err(|_| invalid("invalid block"))?
                            .len(),
                    );
                    if value["type"] == "text" {
                        texts.push(
                            value["text"]
                                .as_str()
                                .ok_or_else(|| invalid("invalid text block"))?
                                .to_string(),
                        );
                    }
                    self.blocks.insert(
                        index,
                        Block {
                            value,
                            arguments: String::new(),
                            closed: false,
                            malformed: None,
                        },
                    );
                } else {
                    let block = self
                        .blocks
                        .get_mut(&index)
                        .filter(|block| !block.closed)
                        .ok_or_else(|| invalid("delta or stop has no open block"))?;
                    if kind == "content_block_stop" {
                        if block.value["type"] == "tool_use" && !block.arguments.is_empty() {
                            // Streamed argument text is model output. Text
                            // that is not a JSON object is flagged on the call
                            // (with an empty, replayable input) so the executor
                            // can report it back to the model.
                            let decoded = ToolCall::from_raw_arguments("", "", &block.arguments);
                            block.value["input"] = decoded.arguments;
                            block.malformed = decoded.malformed;
                        }
                        parse_blocks(std::slice::from_ref(&block.value))?;
                        block.closed = true;
                    } else {
                        let delta = &json["delta"];
                        let (field, fragment) = match delta["type"].as_str() {
                            Some("text_delta") if block.value["type"] == "text" => {
                                ("text", delta["text"].as_str())
                            }
                            Some("input_json_delta") if block.value["type"] == "tool_use" => {
                                ("input", delta["partial_json"].as_str())
                            }
                            Some("thinking_delta") if block.value["type"] == "thinking" => {
                                ("thinking", delta["thinking"].as_str())
                            }
                            Some("signature_delta") if block.value["type"] == "thinking" => {
                                ("signature", delta["signature"].as_str())
                            }
                            _ => return Err(invalid("delta does not match its block")),
                        };
                        let fragment =
                            fragment.ok_or_else(|| invalid("delta fragment must be a string"))?;
                        self.retained_bytes = self.retained_bytes.saturating_add(fragment.len());
                        if field == "input" {
                            block.arguments.push_str(fragment);
                        } else {
                            let value = block
                                .value
                                .as_object_mut()
                                .ok_or_else(|| invalid("invalid delta block"))?
                                .entry(field.to_string())
                                .or_insert_with(|| json!(""));
                            if let Value::String(value) = value {
                                value.push_str(fragment);
                            } else {
                                return Err(invalid("delta destination is not a string"));
                            }
                            if field == "text" {
                                texts.push(fragment.to_string());
                            } else if field == "thinking" {
                                self.reasoning.push(fragment.to_string());
                            }
                        }
                    }
                }
            }
            "message_delta" => {
                if !self.started {
                    return Err(invalid("message delta preceded message start"));
                }
                if let Some(reason) = json["delta"]["stop_reason"].as_str() {
                    if let Some(error) = crate::content_filter_error(&self.provider, Some(reason)) {
                        return Err(error);
                    }
                    self.finish_reason = Some(reason.to_string());
                }
                if let Some(usage) = json.get("usage") {
                    self.update_usage(usage)?;
                }
            }
            "message_stop" => {
                if self.finish_reason.as_deref() == Some("max_tokens") {
                    self.close_cut_off_blocks();
                }
                if !self.started
                    || self.finish_reason.is_none()
                    || self.blocks.values().any(|block| !block.closed)
                {
                    return Err(invalid("message stopped before content completed"));
                }
                self.stopped = true;
            }
            "error" => return Err(invalid("stream returned an in-band error")),
            // SSE ping and future informational event types contain no tools.
            _ => {}
        }
        if self.retained_bytes > ProviderMessageMetadata::MAX_BYTES - 4096 {
            return Err(invalid("stream exceeds the replay byte limit"));
        }
        Ok(texts)
    }

    fn complete(&self) -> bool {
        self.stopped
    }

    fn finish(self) -> Result<LlmResponse, ConnectorError> {
        if !self.started {
            return Err(invalid("empty stream"));
        }
        if !self.stopped
            && self
                .blocks
                .values()
                .any(|block| block.value["type"] != "text")
        {
            return Err(ConnectorError::StreamError(
                "Anthropic stream ended before native blocks completed".into(),
            ));
        }
        let mut values = Vec::with_capacity(self.blocks.len());
        let mut malformed_calls = std::collections::HashMap::new();
        for (expected, (index, block)) in self.blocks.into_iter().enumerate() {
            if expected != index {
                return Err(invalid("content block indexes are sparse"));
            }
            if let (Some(malformed), Some(id)) = (block.malformed, block.value["id"].as_str()) {
                malformed_calls.insert(id.to_string(), malformed);
            }
            values.push(block.value);
        }
        // A reply the output limit cut off inside its first block (thinking
        // that never finished) holds nothing.
        let cut_off_empty =
            values.is_empty() && self.finish_reason.as_deref() == Some("max_tokens");
        let (content, mut tool_calls) = if cut_off_empty {
            (String::new(), Vec::new())
        } else {
            parse_blocks(&values)?
        };
        for call in &mut tool_calls {
            call.malformed = malformed_calls.remove(&call.id);
        }
        let usage = if self.usage.is_object() {
            usage(&self.usage)
        } else {
            LlmUsage::default()
        };
        let metadata = if cut_off_empty {
            None
        } else {
            Some(ProviderMessageMetadata::new(
                self.provider,
                self.model,
                json!({"blocks": values}),
            )?)
        };
        Ok(LlmResponse {
            content,
            finish_reason: if self.stopped {
                self.finish_reason
            } else {
                None
            },
            tokens_used: usage.total(),
            usage,
            tool_calls,
            provider_metadata: metadata,
        })
    }
}
