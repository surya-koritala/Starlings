//! The OpenAI-compatible routes: `/v1/models`, `/v1/chat/completions` and
//! `/v1/responses`, in the request and response shapes the stock client
//! libraries use. The model's tools are the agent's own: a request's
//! `tools` are not offered to it.

use std::sync::Arc;

use kernel::connector::StandardMessage;
use kernel::conversation::{ClientCapabilities, TurnImage, TurnItem};
use kernel::AgentId;
use serde_json::{json, Value};

use super::http::{ApiError, Request, Response, Sse};
use super::store::StoredResponse;
use super::{unix_now, ApiServer, Conn, RunningTurn, TurnInput, TurnLog, SESSION_HEADER};
use crate::model_switch::ModelCommand;

/// What a request asks, in the hub's terms.
#[derive(Debug, Default)]
struct Prompt {
    /// System and developer text.
    system: Option<String>,
    /// Earlier user and assistant messages.
    history: Vec<StandardMessage>,
    /// The message to answer.
    input: String,
    /// Images of that message.
    images: Vec<TurnImage>,
    /// The first user message (the input when there is no history).
    first_user: String,
}

fn data_url_image(url: &str) -> Result<TurnImage, ApiError> {
    let image = url
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .ok_or_else(|| {
            ApiError::invalid("send an image as a data URL (data:image/png;base64,...)")
        })?;
    Ok(TurnImage {
        media_type: image.0.to_string(),
        data: image.1.to_string(),
    })
}

/// The text of a message's `content` (a string or a list of parts); its
/// images go to `images`.
fn content_text(content: &Value, images: &mut Vec<TurnImage>) -> Result<String, ApiError> {
    match content {
        Value::Null => Ok(String::new()),
        Value::String(text) => Ok(text.clone()),
        Value::Array(parts) => {
            let mut text = Vec::new();
            for part in parts {
                match part.get("type").and_then(Value::as_str).unwrap_or("text") {
                    "text" | "input_text" | "output_text" => {
                        if let Some(piece) = part.get("text").and_then(Value::as_str) {
                            text.push(piece.to_string());
                        }
                    }
                    "image_url" | "input_image" => {
                        let url = part
                            .get("image_url")
                            .and_then(|image| image.get("url").or(Some(image)))
                            .and_then(Value::as_str)
                            .ok_or_else(|| ApiError::invalid("an image part has no image_url"))?;
                        images.push(data_url_image(url)?);
                    }
                    "refusal" => {}
                    other => {
                        return Err(ApiError::invalid(format!(
                            "content parts of type '{other}' are not supported"
                        )))
                    }
                }
            }
            Ok(text.join("\n"))
        }
        _ => Err(ApiError::invalid(
            "message content is a string or a list of parts",
        )),
    }
}

/// Split role-tagged messages into system text, history and the message
/// to answer.
fn prompt_from_messages(messages: &[Value], system: Option<String>) -> Result<Prompt, ApiError> {
    let mut prompt = Prompt::default();
    let mut system: Vec<String> = system.into_iter().collect();
    let mut turns: Vec<(String, String, Vec<TurnImage>)> = Vec::new();
    for message in messages {
        // Items of the Responses API that are not messages (tool calls and
        // their outputs) belong to a client-side loop this server does not
        // run.
        if message
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind != "message")
        {
            continue;
        }
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::invalid("every message needs a role"))?;
        let mut images = Vec::new();
        let text = content_text(message.get("content").unwrap_or(&Value::Null), &mut images)?;
        match role {
            "system" | "developer" => system.push(text),
            "user" | "assistant" => turns.push((role.to_string(), text, images)),
            // Results of the client's own tools: not part of this agent's
            // conversation.
            "tool" | "function" => {}
            other => return Err(ApiError::invalid(format!("unknown role '{other}'"))),
        }
    }
    let Some((role, input, images)) = turns.pop() else {
        return Err(ApiError::invalid("the request has no user message"));
    };
    if role != "user" {
        return Err(ApiError::invalid("the last message must be a user message"));
    }
    prompt.first_user = turns
        .iter()
        .find(|(role, _, _)| role == "user")
        .map_or_else(|| input.clone(), |(_, text, _)| text.clone());
    prompt.history = turns
        .into_iter()
        .filter(|(_, text, _)| !text.trim().is_empty())
        .map(|(role, text, _)| match role.as_str() {
            "user" => StandardMessage::user(text),
            _ => StandardMessage::assistant(text),
        })
        .collect();
    if input.trim().is_empty() && images.is_empty() {
        return Err(ApiError::invalid("the last user message is empty"));
    }
    prompt.input = input;
    prompt.images = images;
    let system = system.join("\n\n");
    prompt.system = (!system.trim().is_empty()).then_some(system);
    Ok(prompt)
}

fn users(messages: &[StandardMessage]) -> usize {
    messages
        .iter()
        .filter(|message| message.role == "user")
        .count()
}

fn conversation_key(prompt: &Prompt) -> String {
    let seed = format!(
        "{}\n{}",
        prompt.system.as_deref().unwrap_or(""),
        prompt.first_user
    );
    ring::digest::digest(&ring::digest::SHA256, seed.as_bytes())
        .as_ref()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn title(prompt: &Prompt) -> Option<String> {
    let title: String = prompt
        .first_user
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect();
    (!title.is_empty()).then_some(title)
}

/// The conversation a chat-completions request belongs to: the one its
/// session header names, the one it repeats the history of, or a new one
/// started from the history it carries.
async fn chat_thread(
    server: &ApiServer,
    request: &Request,
    prompt: &Prompt,
) -> Result<AgentId, ApiError> {
    if let Some(session) = request.header(SESSION_HEADER) {
        let thread = ApiServer::thread_id(session)?;
        server.open_thread(thread).await?;
        return Ok(thread);
    }
    let key = conversation_key(prompt);
    if server.settings.session_reuse {
        if let Some(thread) = server
            .store
            .session(&key)
            .and_then(|thread| thread.parse::<AgentId>().ok())
        {
            let asked = users(&prompt.history);
            if asked > 0
                && server.open_thread(thread).await.is_ok()
                && users(&server.messages(thread).await) == asked
            {
                return Ok(thread);
            }
        }
    }
    let thread = server
        .new_thread(
            prompt.history.clone(),
            prompt.system.as_deref(),
            title(prompt),
        )
        .await?;
    if server.settings.session_reuse {
        server.store.set_session(&key, &thread.to_string());
    }
    Ok(thread)
}

async fn provider_models(server: &ApiServer) -> Vec<String> {
    let mut cached = server.provider_models.lock().await;
    if let Some(models) = cached.as_ref() {
        return models.clone();
    }
    let models: Vec<String> = match crate::models::list_models(&server.config()).await {
        Ok(listing) => listing.models.into_iter().map(|model| model.id).collect(),
        Err(_) => Vec::new(),
    };
    *cached = Some(models.clone());
    models
}

/// Switch models when the request names another one and
/// `[api_server] honor_model` is on.
async fn honor_model(server: &ApiServer, thread: AgentId, requested: Option<&str>) {
    let Some(requested) = requested.filter(|_| server.settings.honor_model) else {
        return;
    };
    if requested == server.settings.model_name || requested == server.model() {
        return;
    }
    let (provider, model) = match requested.split_once(':') {
        Some((provider, model)) if crate::providers::known_provider(provider).is_some() => {
            (Some(provider.to_string()), model.to_string())
        }
        _ if provider_models(server)
            .await
            .iter()
            .any(|known| known == requested) =>
        {
            (None, requested.to_string())
        }
        _ => return,
    };
    let mut config = server.config();
    let text = crate::model_switch::run(
        &server.kernel,
        thread,
        &mut config,
        ModelCommand::Switch {
            provider,
            model: Some(model),
            save: false,
        },
        &server.config_path,
    )
    .await;
    tracing::info!(%thread, "{text}");
    *server.config.lock().expect("config lock") = config;
}

fn model_entry(id: &str) -> Value {
    json!({"id": id, "object": "model", "created": 0, "owned_by": "starlings"})
}

async fn model_ids(server: &ApiServer) -> Vec<String> {
    let mut ids = vec![server.settings.model_name.clone()];
    let configured = server.model();
    if !configured.is_empty() {
        ids.push(configured);
    }
    if server.settings.list_provider_models {
        ids.extend(provider_models(server).await);
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|id| !id.is_empty() && seen.insert(id.clone()));
    ids
}

/// `GET /v1/models`.
pub(super) async fn models(server: &ApiServer) -> Result<Value, ApiError> {
    let data: Vec<Value> = model_ids(server)
        .await
        .iter()
        .map(|id| model_entry(id))
        .collect();
    Ok(json!({"object": "list", "data": data}))
}

/// `GET /v1/models/{id}`.
pub(super) async fn model(server: &ApiServer, id: &str) -> Result<Value, ApiError> {
    if model_ids(server).await.iter().any(|known| known == id) {
        Ok(model_entry(id))
    } else {
        Err(ApiError::not_found(format!("no model '{id}'")))
    }
}

fn usage_chat(log: &TurnLog) -> Value {
    json!({
        "prompt_tokens": log.usage.input_tokens,
        "completion_tokens": log.usage.output_tokens,
        "total_tokens": log.usage.total_tokens,
    })
}

/// The non-standard block every answer carries.
fn extension(thread: AgentId, log: &TurnLog) -> Value {
    json!({
        "session_id": thread.to_string(),
        "stop_reason": log.stop_reason_text(),
        "receipt_id": log.receipt_id,
        "tool_calls": log.tools,
        "llm_requests": log.usage.llm_requests,
    })
}

async fn tool_progress(server: &ApiServer, sse: &mut Sse, item: &TurnItem) {
    let line = match item {
        TurnItem::ToolCallStarted { name, .. } => format!("tool {name} started"),
        TurnItem::ToolCallCompleted {
            name,
            decision,
            duration_ms,
            ..
        } => format!("tool {name} {decision} in {duration_ms} ms"),
        _ => return,
    };
    match server.settings.tool_progress.as_str() {
        "comment" => sse.comment(&line).await,
        "event" => {
            if let Ok(value) = serde_json::to_value(item) {
                sse.event("starlings.tool", &value).await;
            }
        }
        _ => {}
    }
}

/// One step of a streamed turn.
enum Piece {
    /// Answer text.
    Text(String),
    /// Any other item.
    Item(Box<TurnItem>),
    Heartbeat,
}

/// Follows a turn for a stream. Text of separate messages of one turn is
/// separated by a blank line; a turn whose model did not stream gives its
/// answer as one piece at the end.
struct Follower {
    log: TurnLog,
    text: String,
    gap: bool,
    heartbeat: tokio::time::Interval,
}

impl Follower {
    async fn new(server: &ApiServer) -> Self {
        let mut heartbeat = tokio::time::interval(server.heartbeat());
        heartbeat.tick().await;
        Self {
            log: TurnLog::default(),
            text: String::new(),
            gap: false,
            heartbeat,
        }
    }

    async fn next(&mut self, turn: &mut RunningTurn) -> Option<Piece> {
        loop {
            tokio::select! {
                item = turn.next() => {
                    let Some(item) = item else {
                        if self.text.is_empty() && !self.log.content.is_empty() {
                            self.text = self.log.content.clone();
                            return Some(Piece::Text(self.text.clone()));
                        }
                        return None;
                    };
                    self.log.observe(&item);
                    match item {
                        TurnItem::AgentMessageDelta { delta } => {
                            let piece = if self.gap && !self.text.is_empty() {
                                format!("\n\n{delta}")
                            } else {
                                delta
                            };
                            self.gap = false;
                            self.text.push_str(&piece);
                            return Some(Piece::Text(piece));
                        }
                        TurnItem::AgentMessage { .. } => self.gap = true,
                        other => return Some(Piece::Item(Box::new(other))),
                    }
                }
                _ = self.heartbeat.tick() => return Some(Piece::Heartbeat),
            }
        }
    }
}

/// `POST /v1/chat/completions`.
pub(super) async fn chat_completions(server: &Arc<ApiServer>, request: &Request, mut conn: Conn) {
    let prepared = async {
        let body = request.json()?;
        let messages = body
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::invalid("`messages` is required"))?;
        let prompt = prompt_from_messages(messages, None)?;
        let thread = chat_thread(server, request, &prompt).await?;
        Ok::<_, ApiError>((body, prompt, thread))
    }
    .await;
    let (body, prompt, thread) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return conn.respond(error).await,
    };
    conn.header(SESSION_HEADER, thread.to_string());
    let requested = body.get("model").and_then(Value::as_str);
    honor_model(server, thread, requested).await;
    let model = requested.map_or_else(|| server.model(), str::to_string);
    let input = TurnInput {
        thread,
        input: prompt.input,
        images: prompt.images,
        mode: server.turn_mode(),
        client: ClientCapabilities::default(),
    };
    let created = unix_now();
    if !body.get("stream").and_then(Value::as_bool).unwrap_or(false) {
        let (turn_id, log) = match server.run_turn(input).await {
            Ok(done) => done,
            Err(error) => return conn.respond(error).await,
        };
        if !log.succeeded() {
            return conn.respond(log.failure()).await;
        }
        return conn
            .respond(Response::ok(json!({
                "id": format!("chatcmpl-{}", turn_id.replace('-', "")),
                "object": "chat.completion",
                "created": created,
                "model": model,
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": log.content, "refusal": null},
                    "logprobs": null,
                    "finish_reason": "stop",
                }],
                "usage": usage_chat(&log),
                "system_fingerprint": null,
                "starlings": extension(thread, &log),
            })))
            .await;
    }
    let mut turn = match server.start_turn(input).await {
        Ok(turn) => turn,
        Err(error) => return conn.respond(error).await,
    };
    let id = format!("chatcmpl-{}", turn.turn_id.replace('-', ""));
    let chunk = |delta: Value, finish: Value| {
        json!({
            "id": id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "system_fingerprint": null,
            "choices": [{"index": 0, "delta": delta, "logprobs": null, "finish_reason": finish}],
        })
    };
    let mut sse = conn.sse().await;
    sse.data(&chunk(
        json!({"role": "assistant", "content": ""}),
        Value::Null,
    ))
    .await;
    let mut follower = Follower::new(server).await;
    while let Some(piece) = follower.next(&mut turn).await {
        match piece {
            Piece::Text(text) => {
                sse.data(&chunk(json!({"content": text}), Value::Null))
                    .await
            }
            Piece::Item(item) => tool_progress(server, &mut sse, &item).await,
            Piece::Heartbeat => sse.comment("keep-alive").await,
        }
        if !sse.is_open() {
            return server.client_gone(&turn).await;
        }
    }
    let log = follower.log;
    if !log.succeeded() {
        sse.data(&log.failure().body()).await;
    } else {
        sse.data(&chunk(json!({}), json!("stop"))).await;
        let include_usage = body
            .pointer("/stream_options/include_usage")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if include_usage {
            let mut last = chunk(json!({}), Value::Null);
            last["choices"] = json!([]);
            last["usage"] = usage_chat(&log);
            sse.data(&last).await;
        }
    }
    sse.done().await;
    sse.finish().await;
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::new_v4().simple())
}

/// The thread and prompt of a `/v1/responses` request.
async fn responses_thread(
    server: &ApiServer,
    request: &Request,
    body: &Value,
) -> Result<(Prompt, AgentId), ApiError> {
    let instructions = body
        .get("instructions")
        .and_then(Value::as_str)
        .map(str::to_string);
    let prompt = match body.get("input") {
        Some(Value::String(text)) => {
            prompt_from_messages(&[json!({"role": "user", "content": text})], instructions)?
        }
        Some(Value::Array(items)) => prompt_from_messages(items, instructions)?,
        _ => return Err(ApiError::invalid("`input` is a string or a list of items")),
    };
    let named = request
        .header(SESSION_HEADER)
        .map(str::to_string)
        .or_else(|| {
            let conversation = body.get("conversation")?;
            conversation
                .as_str()
                .or_else(|| conversation.get("id")?.as_str())
                .map(str::to_string)
        });
    if let Some(previous) = body.get("previous_response_id").and_then(Value::as_str) {
        let stored = server.store.get(previous).ok_or_else(|| {
            ApiError::not_found(format!("previous response '{previous}' was not found"))
        })?;
        let thread = ApiServer::thread_id(&stored.thread)?;
        server.open_thread(thread).await?;
        if server.store.latest(&stored.thread).as_deref() == Some(previous) {
            return Ok((prompt, thread));
        }
        // An earlier response: branch from the conversation as it was then.
        let history: Vec<StandardMessage> = server
            .messages(thread)
            .await
            .into_iter()
            .take(stored.messages)
            .filter(|message| message.role != "system")
            .collect();
        let thread = server
            .new_thread(history, prompt.system.as_deref(), title(&prompt))
            .await?;
        return Ok((prompt, thread));
    }
    if let Some(session) = named {
        let thread = ApiServer::thread_id(&session)?;
        server.open_thread(thread).await?;
        return Ok((prompt, thread));
    }
    let thread = server
        .new_thread(
            prompt.history.clone(),
            prompt.system.as_deref(),
            title(&prompt),
        )
        .await?;
    Ok((prompt, thread))
}

fn message_item(id: &str, status: &str, text: Option<&str>) -> Value {
    json!({
        "id": id,
        "type": "message",
        "status": status,
        "role": "assistant",
        "content": text.map_or_else(Vec::new, |text| vec![text_part(text)]),
    })
}

fn text_part(text: &str) -> Value {
    json!({"type": "output_text", "text": text, "annotations": []})
}

/// A response object.
struct ResponseShape<'a> {
    id: &'a str,
    created: i64,
    model: &'a str,
    body: &'a Value,
    thread: AgentId,
}

impl ResponseShape<'_> {
    fn render(&self, status: &str, output: Vec<Value>, log: Option<&TurnLog>) -> Value {
        let text: String = output
            .iter()
            .filter_map(|item| item.pointer("/content/0/text").and_then(Value::as_str))
            .collect();
        let field = |name: &str, default: Value| self.body.get(name).cloned().unwrap_or(default);
        let error = match (status, log) {
            ("failed", Some(log)) => {
                json!({"code": "server_error", "message": log.failure().message})
            }
            _ => Value::Null,
        };
        json!({
            "id": self.id,
            "object": "response",
            "created_at": self.created,
            "status": status,
            "error": error,
            "incomplete_details": null,
            "instructions": field("instructions", Value::Null),
            "metadata": field("metadata", json!({})),
            "model": self.model,
            "output": output,
            "output_text": text,
            "parallel_tool_calls": true,
            "previous_response_id": field("previous_response_id", Value::Null),
            "store": field("store", json!(true)),
            "temperature": field("temperature", Value::Null),
            "tool_choice": "auto",
            "tools": [],
            "top_p": field("top_p", Value::Null),
            "truncation": "disabled",
            "usage": log.map(|log| json!({
                "input_tokens": log.usage.input_tokens,
                "input_tokens_details": {"cached_tokens": 0},
                "output_tokens": log.usage.output_tokens,
                "output_tokens_details": {"reasoning_tokens": 0},
                "total_tokens": log.usage.total_tokens,
            })),
            "starlings": log.map_or_else(
                || json!({"session_id": self.thread.to_string()}),
                |log| extension(self.thread, log),
            ),
        })
    }
}

async fn keep(server: &ApiServer, thread: AgentId, id: &str, response: &Value) {
    if response.get("store").and_then(Value::as_bool) == Some(false) {
        server.store.clear_latest(&thread.to_string());
        return;
    }
    let stored = StoredResponse {
        response: response.clone(),
        thread: thread.to_string(),
        messages: server.messages(thread).await.len(),
    };
    if let Err(error) = server.store.put(id, &stored) {
        tracing::warn!(%error, "a response was not stored");
    }
}

/// `POST /v1/responses`.
pub(super) async fn responses(server: &Arc<ApiServer>, request: &Request, mut conn: Conn) {
    let prepared = async {
        let body = request.json()?;
        let (prompt, thread) = responses_thread(server, request, &body).await?;
        Ok::<_, ApiError>((body, prompt, thread))
    }
    .await;
    let (body, prompt, thread) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return conn.respond(error).await,
    };
    conn.header(SESSION_HEADER, thread.to_string());
    let requested = body.get("model").and_then(Value::as_str);
    honor_model(server, thread, requested).await;
    let model = requested.map_or_else(|| server.model(), str::to_string);
    let id = new_id("resp");
    let message_id = new_id("msg");
    let shape = ResponseShape {
        id: &id,
        created: unix_now(),
        model: &model,
        body: &body,
        thread,
    };
    let input = TurnInput {
        thread,
        input: prompt.input,
        images: prompt.images,
        mode: server.turn_mode(),
        client: ClientCapabilities::default(),
    };
    if !body.get("stream").and_then(Value::as_bool).unwrap_or(false) {
        let log = match server.run_turn(input).await {
            Ok((_, log)) => log,
            Err(error) => return conn.respond(error).await,
        };
        if !log.succeeded() {
            return conn.respond(log.failure()).await;
        }
        let output = vec![message_item(&message_id, "completed", Some(&log.content))];
        let response = shape.render("completed", output, Some(&log));
        keep(server, thread, &id, &response).await;
        return conn.respond(Response::ok(response)).await;
    }
    let mut turn = match server.start_turn(input).await {
        Ok(turn) => turn,
        Err(error) => return conn.respond(error).await,
    };
    let mut sse = conn.sse().await;
    let sequence = std::sync::atomic::AtomicU64::new(0);
    let event = |kind: &str, mut fields: Value| {
        fields["type"] = json!(kind);
        fields["sequence_number"] =
            json!(sequence.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        fields
    };
    let started = shape.render("in_progress", Vec::new(), None);
    sse.event(
        "response.created",
        &event("response.created", json!({"response": started})),
    )
    .await;
    sse.event(
        "response.in_progress",
        &event("response.in_progress", json!({"response": started})),
    )
    .await;
    sse.event(
        "response.output_item.added",
        &event(
            "response.output_item.added",
            json!({"output_index": 0, "item": message_item(&message_id, "in_progress", None)}),
        ),
    )
    .await;
    sse.event(
        "response.content_part.added",
        &event(
            "response.content_part.added",
            json!({"item_id": message_id, "output_index": 0, "content_index": 0, "part": text_part("")}),
        ),
    )
    .await;
    let mut follower = Follower::new(server).await;
    while let Some(piece) = follower.next(&mut turn).await {
        match piece {
            Piece::Text(delta) => {
                sse.event(
                    "response.output_text.delta",
                    &event(
                        "response.output_text.delta",
                        json!({"item_id": message_id, "output_index": 0, "content_index": 0, "delta": delta}),
                    ),
                )
                .await;
            }
            Piece::Item(item) => tool_progress(server, &mut sse, &item).await,
            Piece::Heartbeat => sse.comment("keep-alive").await,
        }
        if !sse.is_open() {
            return server.client_gone(&turn).await;
        }
    }
    let (log, text) = (follower.log, follower.text);
    if !log.succeeded() {
        let failed = shape.render("failed", Vec::new(), Some(&log));
        sse.event(
            "response.failed",
            &event("response.failed", json!({"response": failed})),
        )
        .await;
        return sse.finish().await;
    }
    sse.event(
        "response.output_text.done",
        &event(
            "response.output_text.done",
            json!({"item_id": message_id, "output_index": 0, "content_index": 0, "text": text}),
        ),
    )
    .await;
    sse.event(
        "response.content_part.done",
        &event(
            "response.content_part.done",
            json!({"item_id": message_id, "output_index": 0, "content_index": 0, "part": text_part(&text)}),
        ),
    )
    .await;
    let item = message_item(&message_id, "completed", Some(&text));
    sse.event(
        "response.output_item.done",
        &event(
            "response.output_item.done",
            json!({"output_index": 0, "item": item}),
        ),
    )
    .await;
    let response = shape.render("completed", vec![item], Some(&log));
    keep(server, thread, &id, &response).await;
    sse.event(
        "response.completed",
        &event("response.completed", json!({"response": response})),
    )
    .await;
    sse.finish().await;
}

/// `GET /v1/responses/{id}`.
pub(super) fn get_response(server: &ApiServer, id: &str) -> Result<Value, ApiError> {
    server
        .store
        .get(id)
        .map(|stored| stored.response)
        .ok_or_else(|| ApiError::not_found(format!("no response '{id}'")))
}

/// `DELETE /v1/responses/{id}`.
pub(super) fn delete_response(server: &ApiServer, id: &str) -> Result<Value, ApiError> {
    if server.store.delete(id) {
        Ok(json!({"id": id, "object": "response", "deleted": true}))
    } else {
        Err(ApiError::not_found(format!("no response '{id}'")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_split_into_system_history_and_input() {
        let prompt = prompt_from_messages(
            &[
                json!({"role": "system", "content": "Be brief."}),
                json!({"role": "user", "content": "first"}),
                json!({"role": "assistant", "content": "answer", "tool_calls": []}),
                json!({"role": "tool", "content": "ignored", "tool_call_id": "c"}),
                json!({"role": "user", "content": [
                    {"type": "text", "text": "look"},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
                ]}),
            ],
            None,
        )
        .unwrap();
        assert_eq!(prompt.system.as_deref(), Some("Be brief."));
        assert_eq!(prompt.first_user, "first");
        assert_eq!(prompt.history.len(), 2);
        assert_eq!(prompt.input, "look");
        assert_eq!(prompt.images.len(), 1);
        assert_eq!(prompt.images[0].media_type, "image/png");
    }

    #[test]
    fn a_request_must_end_with_a_user_message() {
        let last_assistant = [
            json!({"role": "user", "content": "a"}),
            json!({"role": "assistant", "content": "b"}),
        ];
        assert!(prompt_from_messages(&last_assistant, None).is_err());
        assert!(prompt_from_messages(&[], None).is_err());
        assert!(prompt_from_messages(&[json!({"role": "user", "content": " "})], None).is_err());
        let remote_image = [json!({"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
        ]})];
        assert!(prompt_from_messages(&remote_image, None).is_err());
    }

    #[test]
    fn responses_items_that_are_not_messages_are_skipped() {
        let prompt = prompt_from_messages(
            &[
                json!({"type": "function_call_output", "call_id": "c", "output": "x"}),
                json!({"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "hello"},
                ]}),
            ],
            Some("Instructions.".into()),
        )
        .unwrap();
        assert_eq!(prompt.input, "hello");
        assert_eq!(prompt.system.as_deref(), Some("Instructions."));
    }

    #[test]
    fn the_conversation_key_is_the_opening() {
        let first =
            prompt_from_messages(&[json!({"role": "user", "content": "hi"})], None).unwrap();
        let later = prompt_from_messages(
            &[
                json!({"role": "user", "content": "hi"}),
                json!({"role": "assistant", "content": "hello"}),
                json!({"role": "user", "content": "more"}),
            ],
            None,
        )
        .unwrap();
        assert_eq!(conversation_key(&first), conversation_key(&later));
        let other =
            prompt_from_messages(&[json!({"role": "user", "content": "bye"})], None).unwrap();
        assert_ne!(conversation_key(&first), conversation_key(&other));
    }
}
