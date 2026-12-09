//! The REST routes: sessions (`/api/sessions`), scheduled jobs
//! (`/api/jobs`), and what the server can do (`/v1/capabilities`,
//! `/v1/skills`, `/v1/toolsets`, `/health/detailed`).

use std::collections::BTreeMap;
use std::sync::Arc;

use gateway::jobs::JobCommand;
use kernel::context::ScheduledJob;
use kernel::conversation::{
    ClientCapabilities, ServerRequestAnswer, TurnImage, TurnItem, TurnMode,
};
use kernel::timers::Schedule;
use kernel::AgentId;
use serde_json::{json, Value};

use super::http::{ApiError, Request, Response};
use super::{ApiServer, Conn, TurnInput, TurnLog, SESSION_HEADER};

fn field<'a>(body: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| body.get(*name).and_then(Value::as_str))
}

/// `GET /health/detailed`.
pub(super) async fn health(server: &ApiServer) -> Result<Value, ApiError> {
    let config = server.config();
    let sessions = server
        .hub
        .threads()
        .await
        .map_or(0, |threads| threads.len());
    let jobs = server
        .kernel
        .context_manager
        .scheduled_jobs()
        .map_or(0, |jobs| jobs.len());
    Ok(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_seconds": server.started.elapsed().as_secs(),
        "provider": config.llm_provider,
        "model": server.model(),
        "profile": kernel::config::active_profile(),
        "sessions": sessions,
        "jobs": jobs,
        "job_runner": server.gateway.is_some(),
        "mcp": server.kernel.mcp().status().await,
    }))
}

/// `GET /v1/capabilities`.
pub(super) fn capabilities(server: &ApiServer) -> Value {
    json!({
        "object": "capabilities",
        "version": env!("CARGO_PKG_VERSION"),
        "model": server.model(),
        "model_name": server.settings.model_name,
        "auth": "bearer",
        "session_header": "X-Starlings-Session-Id",
        "features": {
            "chat_completions": true,
            "chat_completions_streaming": true,
            "responses": true,
            "responses_streaming": true,
            "stored_responses": true,
            "previous_response_id": true,
            "images": kernel::vision::IMAGE_MEDIA_TYPES,
            "client_tools": false,
            "sessions": true,
            "session_fork": true,
            "session_requests": true,
            "jobs": true,
            "job_runner": server.gateway.is_some(),
            "skills": true,
            "toolsets": true,
            "turn_modes": ["direct", "auto", "orchestrate"],
        },
        "endpoints": [
            "GET /health", "GET /health/detailed", "GET /v1/health",
            "GET /v1/models", "GET /v1/models/{id}", "GET /v1/capabilities",
            "GET /v1/skills", "GET /v1/toolsets",
            "POST /v1/chat/completions", "POST /v1/responses",
            "GET /v1/responses/{id}", "DELETE /v1/responses/{id}",
            "GET /api/sessions", "POST /api/sessions", "GET /api/sessions/{id}",
            "PATCH /api/sessions/{id}", "DELETE /api/sessions/{id}",
            "GET /api/sessions/{id}/messages", "GET /api/sessions/{id}/messages/{n}",
            "POST /api/sessions/{id}/fork", "POST /api/sessions/{id}/chat",
            "POST /api/sessions/{id}/chat/stream", "POST /api/sessions/{id}/model",
            "POST /api/sessions/{id}/steer", "POST /api/sessions/{id}/interrupt",
            "POST /api/sessions/{id}/requests/{request_id}",
            "GET /api/jobs", "POST /api/jobs", "GET /api/jobs/{id}", "PATCH /api/jobs/{id}",
            "DELETE /api/jobs/{id}", "POST /api/jobs/{id}/pause", "POST /api/jobs/{id}/resume",
            "POST /api/jobs/{id}/run", "POST /api/cron/fire",
        ],
    })
}

/// `GET /v1/skills`.
pub(super) fn skills(server: &ApiServer) -> Result<Value, ApiError> {
    let store = kernel::skills::SkillStore::from_store(Arc::clone(&server.kernel.context_manager));
    let records = store
        .list(kernel::context::DEFAULT_TENANT)
        .map_err(|error| ApiError::server(error.to_string()))?;
    let data: Vec<Value> = records
        .iter()
        .map(|record| {
            json!({
                "name": record.name,
                "version": record.version.to_string(),
                "description": record.description,
                "enabled": record.enabled,
                "scope": record.scope.label(),
                "source": record.source,
                "digest": record.digest,
                "allowed_tools": record.allowed_tools,
            })
        })
        .collect();
    Ok(json!({"object": "list", "data": data}))
}

/// `GET /v1/toolsets`: the registered tools grouped by what they do.
pub(super) fn toolsets(server: &ApiServer) -> Value {
    let catalog = server.kernel.tool_registry.security_catalog();
    let mut groups: BTreeMap<&'static str, Vec<Value>> = BTreeMap::new();
    for definition in server.kernel.tool_registry.definitions() {
        let Some(security) = catalog.get(&definition.name) else {
            continue;
        };
        groups
            .entry(security.action.as_str())
            .or_default()
            .push(json!({"name": definition.name, "description": definition.description}));
    }
    let data: Vec<Value> = groups
        .into_iter()
        .map(|(name, mut tools)| {
            tools.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
            json!({"name": name, "tools": tools})
        })
        .collect();
    json!({"object": "list", "data": data})
}

async fn session_json(server: &ApiServer, thread: AgentId) -> Result<Value, ApiError> {
    let info = server
        .hub
        .thread(thread)
        .await
        .map_err(|_| ApiError::not_found(format!("no session '{thread}'")))?;
    let mut session =
        serde_json::to_value(&info).map_err(|error| ApiError::server(error.to_string()))?;
    session["id"] = json!(info.thread_id);
    session["object"] = json!("session");
    session["provider"] = json!(server.kernel.agent_manager.get_agent_provider(thread));
    let usage = server.kernel.context_manager.agent_usage_by_model(thread);
    session["tokens"] = json!(usage.iter().map(|row| row.tokens).sum::<u64>());
    Ok(session)
}

fn message_json(index: usize, message: &kernel::connector::StandardMessage) -> Value {
    json!({
        "id": index,
        "role": message.role,
        "content": message.content,
        "tool_call_id": message.tool_call_id,
        "tool_calls": message.tool_calls.as_ref().map(|calls| {
            calls
                .iter()
                .map(|call| json!({"id": call.id, "name": call.name}))
                .collect::<Vec<_>>()
        }),
    })
}

fn chat_input(server: &ApiServer, thread: AgentId, body: &Value) -> Result<TurnInput, ApiError> {
    let input = field(body, &["input", "message", "content"])
        .ok_or_else(|| ApiError::invalid("`input` is required"))?
        .to_string();
    let images: Vec<TurnImage> = match body.get("images") {
        Some(images) => serde_json::from_value(images.clone()).map_err(|error| {
            ApiError::invalid(format!(
                "`images` is a list of {{media_type, data}} (base64): {error}"
            ))
        })?,
        None => Vec::new(),
    };
    let mode: TurnMode = match body.get("mode") {
        Some(mode) => serde_json::from_value(mode.clone())
            .map_err(|_| ApiError::invalid("`mode` is one of: direct, auto, orchestrate"))?,
        None => server.turn_mode(),
    };
    // A client that says it shows questions and approvals to a person gets
    // them as `server_request` events and answers on
    // `/api/sessions/{id}/requests/{request_id}`.
    let client = if body.get("interactive").and_then(Value::as_bool) == Some(true) {
        ClientCapabilities::interactive()
    } else {
        ClientCapabilities::default()
    };
    Ok(TurnInput {
        thread,
        input,
        images,
        mode,
        client,
    })
}

fn turn_result(thread: AgentId, turn_id: &str, log: &TurnLog) -> Value {
    json!({
        "session_id": thread.to_string(),
        "turn_id": turn_id,
        "stop_reason": log.stop_reason_text(),
        "content": log.content,
        "usage": log.usage,
        "receipt_id": log.receipt_id,
        "tool_calls": log.tools,
        "error": log.error.as_ref().map(|(code, message)| json!({"code": code, "message": message})),
    })
}

async fn current_turn(
    server: &ApiServer,
    thread: AgentId,
    body: &Value,
) -> Result<String, ApiError> {
    if let Some(turn) = body.get("turn_id").and_then(Value::as_str) {
        return Ok(turn.to_string());
    }
    server
        .hub
        .turn_status(thread)
        .await?
        .map(|turn| turn.turn_id)
        .ok_or_else(|| ApiError::conflict("the session has no turn"))
}

async fn session_action(
    server: &ApiServer,
    request: &Request,
    thread: AgentId,
    rest: &[&str],
) -> Result<Value, ApiError> {
    let body = request.json()?;
    match (request.method.as_str(), rest) {
        ("GET", []) => session_json(server, thread).await,
        ("PATCH", []) => {
            let title =
                field(&body, &["title"]).ok_or_else(|| ApiError::invalid("`title` is required"))?;
            server.hub.rename_thread(thread, title)?;
            session_json(server, thread).await
        }
        ("DELETE", []) => {
            server.hub.delete_thread(thread).await?;
            server.forget_thread(thread);
            Ok(json!({"id": thread.to_string(), "object": "session", "deleted": true}))
        }
        ("GET", ["messages"]) => {
            server.open_thread(thread).await?;
            let system = request
                .query
                .get("include_system")
                .is_some_and(|v| v == "true");
            let all: Vec<Value> = server
                .messages(thread)
                .await
                .iter()
                .enumerate()
                .filter(|(_, message)| system || message.role != "system")
                .map(|(index, message)| message_json(index, message))
                .collect();
            let number = |name: &str| {
                request
                    .query
                    .get(name)
                    .and_then(|v| v.parse::<usize>().ok())
            };
            let total = all.len();
            let offset = number("offset").unwrap_or(0).min(total);
            let limit = number("limit").unwrap_or(total);
            let data: Vec<Value> = all.into_iter().skip(offset).take(limit).collect();
            Ok(json!({"object": "list", "data": data, "total": total, "offset": offset}))
        }
        ("GET", ["messages", index]) => {
            server.open_thread(thread).await?;
            let index: usize = index
                .parse()
                .map_err(|_| ApiError::not_found("no such message"))?;
            server
                .messages(thread)
                .await
                .get(index)
                .map(|message| message_json(index, message))
                .ok_or_else(|| ApiError::not_found("no such message"))
        }
        ("POST", ["fork"]) => {
            let fork = server
                .hub
                .fork_thread(thread, field(&body, &["title"]).map(str::to_string))
                .await?;
            let fork = ApiServer::thread_id(&fork.thread_id)?;
            session_json(server, fork).await
        }
        ("POST", ["chat"]) => {
            let (turn_id, log) = server.run_turn(chat_input(server, thread, &body)?).await?;
            Ok(turn_result(thread, &turn_id, &log))
        }
        ("POST", ["model"]) => {
            let model =
                field(&body, &["model"]).ok_or_else(|| ApiError::invalid("`model` is required"))?;
            let save = body.get("save").and_then(Value::as_bool) == Some(true);
            let line = format!("/model {model}{}", if save { " --save" } else { "" });
            let command = match crate::model_switch::parse(&line) {
                Some(Ok(command)) => command,
                _ => return Err(ApiError::invalid("`model` is MODEL or PROVIDER:MODEL")),
            };
            server.open_thread(thread).await?;
            let mut config = server.config();
            let text = crate::model_switch::run(
                &server.kernel,
                thread,
                &mut config,
                command,
                &server.config_path,
            )
            .await;
            *server.config.lock().expect("config lock") = config;
            *server.provider_models.lock().await = None;
            Ok(json!({
                "session_id": thread.to_string(),
                "provider": server.kernel.agent_manager.get_agent_provider(thread),
                "model": server.model(),
                "message": text,
            }))
        }
        ("POST", ["steer"]) => {
            let text = field(&body, &["text", "input", "message"])
                .ok_or_else(|| ApiError::invalid("`text` is required"))?;
            let turn = current_turn(server, thread, &body).await?;
            let accepted = server.hub.steer_turn(thread, turn, text).await?;
            Ok(json!({"accepted": accepted}))
        }
        ("POST", ["interrupt"]) => {
            let turn = current_turn(server, thread, &body).await?;
            let accepted = server.hub.interrupt_turn(thread, turn).await?;
            Ok(json!({"accepted": accepted}))
        }
        ("POST", ["requests", request_id]) => {
            let answer = body.get("answer").unwrap_or(&body);
            let answer: ServerRequestAnswer = serde_json::from_value(answer.clone()).map_err(|error| {
                ApiError::invalid(format!(
                    "the answer is {{\"decision\": \"answer\", \"text\": ...}}, \"approve\", \"deny\", ...: {error}"
                ))
            })?;
            let resolution = server.hub.answer(thread, *request_id, answer).await?;
            Ok(json!({"resolution": resolution}))
        }
        _ => Err(ApiError::not_found(format!(
            "no route {} {}",
            request.method, request.path
        ))),
    }
}

/// `/api/sessions...`; `rest` is the path after it.
pub(super) async fn sessions(
    server: &Arc<ApiServer>,
    request: &Request,
    rest: &[&str],
    mut conn: Conn,
) {
    match (request.method.as_str(), rest) {
        ("GET", []) => {
            let result = async {
                let mut threads = server.hub.threads().await?;
                threads.sort_by(|left, right| right.created_at.cmp(&left.created_at));
                let limit = request
                    .query
                    .get("limit")
                    .and_then(|limit| limit.parse::<usize>().ok())
                    .unwrap_or(usize::MAX);
                let data: Vec<Value> = threads
                    .iter()
                    .take(limit)
                    .filter_map(|info| {
                        let mut session = serde_json::to_value(info).ok()?;
                        session["id"] = json!(info.thread_id);
                        session["object"] = json!("session");
                        Some(session)
                    })
                    .collect();
                Ok(json!({"object": "list", "data": data}))
            }
            .await;
            conn.reply(result).await;
        }
        ("POST", []) => {
            let result = async {
                let body = request.json()?;
                let thread = server
                    .new_thread(
                        Vec::new(),
                        field(&body, &["instructions", "system"]),
                        field(&body, &["title"]).map(str::to_string),
                    )
                    .await?;
                session_json(server, thread).await
            }
            .await;
            match result {
                Ok(session) => conn.respond(Response::json(201, &session)).await,
                Err(error) => conn.respond(error).await,
            }
        }
        (_, [id, rest @ ..]) => {
            let thread = match ApiServer::thread_id(id) {
                Ok(thread) => thread,
                Err(error) => return conn.respond(error).await,
            };
            conn.header(SESSION_HEADER, thread.to_string());
            if (request.method.as_str(), rest) == ("POST", &["chat", "stream"][..]) {
                return chat_stream(server, request, thread, conn).await;
            }
            conn.reply(session_action(server, request, thread, rest).await)
                .await;
        }
        _ => {
            conn.respond(ApiError::new(
                405,
                "invalid_request_error",
                "method not allowed",
            ))
            .await
        }
    }
}

fn item_name(item: &TurnItem) -> String {
    serde_json::to_value(item)
        .ok()
        .and_then(|value| {
            value
                .get("item")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "item".into())
}

/// `POST /api/sessions/{id}/chat/stream`: every item of the turn as an
/// event named after it, then `done` with the result.
async fn chat_stream(server: &Arc<ApiServer>, request: &Request, thread: AgentId, conn: Conn) {
    let started = async {
        let input = chat_input(server, thread, &request.json()?)?;
        server.start_turn(input).await
    }
    .await;
    let mut turn = match started {
        Ok(turn) => turn,
        Err(error) => return conn.respond(error).await,
    };
    let mut sse = conn.sse().await;
    sse.event(
        "turn",
        &json!({"session_id": thread.to_string(), "turn_id": turn.turn_id}),
    )
    .await;
    let mut log = TurnLog::default();
    let mut heartbeat = tokio::time::interval(server.heartbeat());
    heartbeat.tick().await;
    loop {
        tokio::select! {
            item = turn.next() => {
                let Some(item) = item else { break };
                log.observe(&item);
                if let Ok(value) = serde_json::to_value(&item) {
                    sse.event(&item_name(&item), &value).await;
                }
            }
            _ = heartbeat.tick() => sse.comment("keep-alive").await,
        }
        if !sse.is_open() {
            return server.client_gone(&turn).await;
        }
    }
    sse.event("done", &turn_result(thread, &turn.turn_id, &log))
        .await;
    sse.finish().await;
}

fn job_json(job: &ScheduledJob) -> Value {
    let mut value = serde_json::to_value(job).unwrap_or_else(|_| json!({}));
    value["object"] = json!("job");
    value["schedule_text"] = json!(Schedule::from_spec(&job.spec)
        .map_or_else(|_| job.schedule.clone(), |schedule| schedule.describe()));
    value
}

fn store_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::server(error.to_string())
}

fn found_job(server: &ApiServer, id: &str) -> Result<ScheduledJob, ApiError> {
    server
        .kernel
        .context_manager
        .scheduled_job(id)
        .map_err(store_error)?
        .ok_or_else(|| ApiError::not_found(format!("no job '{id}'")))
}

fn new_job(body: &Value) -> Result<ScheduledJob, ApiError> {
    let schedule =
        field(body, &["schedule"]).ok_or_else(|| ApiError::invalid("`schedule` is required"))?;
    let prompt =
        field(body, &["prompt"]).ok_or_else(|| ApiError::invalid("`prompt` is required"))?;
    kernel::timers::new_job(
        kernel::context::DEFAULT_TENANT,
        schedule,
        prompt,
        field(body, &["deliver"]).map(str::to_string),
        "operator",
        chrono::Utc::now(),
    )
    .map_err(ApiError::invalid)
}

async fn job_command(server: &ApiServer, command: JobCommand, id: &str) -> Result<Value, ApiError> {
    let needs_runner = matches!(command, JobCommand::RunNow { .. });
    if needs_runner && server.gateway.is_none() {
        return Err(ApiError::new(
            503,
            "server_error",
            "this server does not run jobs: start it with `starlings serve` or `starlings gateway`",
        ));
    }
    let message = gateway::jobs::apply(&server.kernel, command, server.gateway.as_ref())
        .await
        .map_err(ApiError::conflict)?;
    let mut job = job_json(&found_job(server, id)?);
    job["message"] = json!(message);
    Ok(job)
}

/// `/api/jobs...`; `rest` is the path after it.
pub(super) async fn jobs(
    server: &ApiServer,
    request: &Request,
    rest: &[&str],
) -> Result<Value, ApiError> {
    let store = &server.kernel.context_manager;
    let body = request.json()?;
    match (request.method.as_str(), rest) {
        ("GET", []) => {
            let jobs = store.scheduled_jobs().map_err(store_error)?;
            let data: Vec<Value> = jobs.iter().map(job_json).collect();
            Ok(json!({"object": "list", "data": data, "job_runner": server.gateway.is_some()}))
        }
        ("POST", []) => {
            let job = new_job(&body)?;
            store.insert_scheduled_job(&job).map_err(store_error)?;
            Ok(job_json(&job))
        }
        ("GET", [id]) => Ok(job_json(&found_job(server, id)?)),
        ("PATCH", [id]) => {
            let old = found_job(server, id)?;
            let changes = ["schedule", "prompt", "deliver"]
                .iter()
                .any(|name| body.get(*name).is_some());
            if changes {
                let merged = json!({
                    "schedule": body.get("schedule").cloned().unwrap_or_else(|| json!(old.schedule)),
                    "prompt": body.get("prompt").cloned().unwrap_or_else(|| json!(old.prompt)),
                    "deliver": body.get("deliver").cloned().unwrap_or_else(|| json!(old.deliver)),
                });
                let fresh = new_job(&merged)?;
                let job = ScheduledJob {
                    schedule: fresh.schedule,
                    spec: fresh.spec,
                    prompt: fresh.prompt,
                    deliver: fresh.deliver,
                    next_run_at: if old.paused {
                        old.next_run_at.clone()
                    } else {
                        fresh.next_run_at
                    },
                    ..old.clone()
                };
                store.delete_scheduled_job(id).map_err(store_error)?;
                store.insert_scheduled_job(&job).map_err(store_error)?;
            }
            match body.get("paused").and_then(Value::as_bool) {
                Some(true) if !old.paused => {
                    job_command(server, JobCommand::Pause { id: id.to_string() }, id).await
                }
                Some(false) if old.paused => {
                    job_command(server, JobCommand::Resume { id: id.to_string() }, id).await
                }
                _ => Ok(job_json(&found_job(server, id)?)),
            }
        }
        ("DELETE", [id]) => match store.delete_scheduled_job(id).map_err(store_error)? {
            true => Ok(json!({"id": id, "object": "job", "deleted": true})),
            false => Err(ApiError::not_found(format!("no job '{id}'"))),
        },
        ("POST", [id, action @ ("pause" | "resume" | "run")]) => {
            found_job(server, id)?;
            let id = id.to_string();
            let command = match *action {
                "pause" => JobCommand::Pause { id: id.clone() },
                "resume" => JobCommand::Resume { id: id.clone() },
                _ => JobCommand::RunNow { id: id.clone() },
            };
            job_command(server, command, &id).await
        }
        _ => Err(ApiError::not_found(format!(
            "no route {} {}",
            request.method, request.path
        ))),
    }
}

/// `POST /api/cron/fire`: start every job that is due now.
pub(super) async fn fire_jobs(server: &ApiServer) -> Result<Value, ApiError> {
    let Some(gateway) = &server.gateway else {
        return Err(ApiError::new(
            503,
            "server_error",
            "this server does not run jobs: start it with `starlings serve` or `starlings gateway`",
        ));
    };
    let started = gateway.run_due(chrono::Utc::now()).await;
    Ok(json!({"started": started}))
}
