//! Task board: the `kanban_*` tools.
//!
//! The board itself is [`crate::context`]'s task-board store, one per
//! tenant; these tools are how an agent reads and changes it. The user
//! works on the same rows with `starlings kanban` and `/kanban`.

use super::{
    optional_str, required_str, DriverClass, DriverContext, DriverSettings, DriverTool, Family,
    HttpRequest,
};
use crate::context::{
    BoardChange, BoardFilter, BoardTask, NewBoardTask, BOARD_BLOCK_KINDS, BOARD_STATUSES,
    DEFAULT_TENANT,
};
use futures_core::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// What happens to a `running` task whose worker stopped signalling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaleAction {
    /// Mark it `stale` in listings.
    #[default]
    Flag,
    /// Return it to `ready` so another worker can take it.
    Requeue,
}

/// `[kanban]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BoardSettings {
    /// Offer the `kanban_*` tools.
    pub enabled: bool,
    /// A `running` task with no heartbeat for this long is stale.
    pub stale_after_seconds: u64,
    /// What happens to a stale task.
    pub stale_action: StaleAction,
    /// Largest file `kanban_attach` and `kanban_attach_url` store.
    pub max_attachment_bytes: u64,
    /// Rows `kanban_list` returns when no `limit` is given.
    pub list_limit: u32,
}

impl Default for BoardSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            stale_after_seconds: 900,
            stale_action: StaleAction::Flag,
            max_attachment_bytes: 25 * 1024 * 1024,
            list_limit: 50,
        }
    }
}

impl BoardSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The time before which a `running` task's last sign of life is stale
    /// (RFC 3339 UTC).
    pub fn stale_cutoff(&self) -> String {
        let age = chrono::Duration::seconds(i64::try_from(self.stale_after_seconds).unwrap_or(0));
        (chrono::Utc::now() - age).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }
}

/// The family's entry in [`super::FAMILIES`].
pub const FAMILY: Family = Family {
    name: "board",
    tools,
    available,
    call,
};

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}

fn tools() -> Vec<DriverTool> {
    let id =
        json!({"type": "string", "description": "Task id (from kanban_list or kanban_create)."});
    let metadata = json!({"type": "object", "description": "Structured facts for whoever reads the task next, e.g. {\"changed_files\": [...], \"tests_run\": 12}."});
    let tool = DriverTool::new;
    vec![
        tool(
            "kanban_show",
            DriverClass::Read,
            "Read one task of the shared task board in full: body, column, assignee, the tasks it waits for and that wait for it, comments, recent history and attachments. Read it before starting or resuming work on a task.",
            object(json!({"task_id": id}), &["task_id"]),
        ),
        tool(
            "kanban_list",
            DriverClass::Read,
            "List tasks of the shared task board: id, title, column, assignee, priority, and whether a running task has gone stale. Filter by assignee or column. A task waits in `todo` until the tasks it depends on are done, then it is `ready`.",
            object(
                json!({
                    "assignee": {"type": "string", "description": "Only tasks for this agent name."},
                    "status": {"type": "string", "enum": BOARD_STATUSES, "description": "Only this column."},
                    "include_archived": {"type": "boolean", "description": "Include archived tasks."},
                    "limit": {"type": "integer", "minimum": 1, "description": "Most rows to return."}
                }),
                &[],
            ),
        ),
        tool(
            "kanban_create",
            DriverClass::Write,
            "Create a task on the shared task board. Give it to an agent by name with `assignee`; list `parents` to make it wait until those tasks are done. Returns the new task with its id.",
            object(
                json!({
                    "title": {"type": "string", "description": "One line."},
                    "body": {"type": "string", "description": "The full description: what to do, acceptance criteria, links."},
                    "assignee": {"type": "string", "description": "Agent name the task is for. Omit for anyone."},
                    "priority": {"type": "integer", "description": "Higher is listed and picked sooner. Default 0."},
                    "parents": {"type": "array", "items": {"type": "string"}, "description": "Task ids this task waits for."},
                    "triage": {"type": "boolean", "description": "Start in `triage`: the task still needs a full description."},
                    "idempotency_key": {"type": "string", "description": "If a task with this key exists, it is returned instead of a duplicate."}
                }),
                &["title"],
            ),
        ),
        tool(
            "kanban_complete",
            DriverClass::Write,
            "Mark a task done with a short summary of what was done; tasks that waited only for it become ready. Put machine-readable facts in `metadata`.",
            object(
                json!({
                    "task_id": id,
                    "summary": {"type": "string", "description": "What was done, in one to three sentences."},
                    "metadata": metadata
                }),
                &["task_id", "summary"],
            ),
        ),
        tool(
            "kanban_block",
            DriverClass::Write,
            "Stop work on a task you cannot finish and say why. kind: `dependency` (waits for a task it depends on and resumes by itself), `needs_input` (a person must answer), `capability` (no access or credentials), `transient` (a failure that may clear).",
            object(
                json!({
                    "task_id": id,
                    "reason": {"type": "string", "description": "What you need or what stopped you, in one or two sentences."},
                    "kind": {"type": "string", "enum": BOARD_BLOCK_KINDS, "description": "Why. Default needs_input."}
                }),
                &["task_id", "reason"],
            ),
        ),
        tool(
            "kanban_unblock",
            DriverClass::Write,
            "Return a blocked task to the queue: `ready` when everything it waits for is done, else `todo`.",
            object(json!({"task_id": id}), &["task_id"]),
        ),
        tool(
            "kanban_comment",
            DriverClass::Write,
            "Add a comment to a task: notes that should outlive this conversation (questions, partial findings, reasons).",
            object(
                json!({"task_id": id, "body": {"type": "string", "description": "The comment (Markdown)."}}),
                &["task_id", "body"],
            ),
        ),
        tool(
            "kanban_link",
            DriverClass::Write,
            "Make one task wait for another: `child_id` stays in `todo` until `parent_id` is done. A link that would close a loop is refused.",
            object(
                json!({
                    "parent_id": {"type": "string", "description": "The task that must finish first."},
                    "child_id": {"type": "string", "description": "The task that waits."}
                }),
                &["parent_id", "child_id"],
            ),
        ),
        tool(
            "kanban_heartbeat",
            DriverClass::Write,
            "Say you are working on a task. The first heartbeat on a `ready` task starts it (`running`, claimed by you); later ones keep it from going stale during long work.",
            object(
                json!({"task_id": id, "note": {"type": "string", "description": "Short progress note."}}),
                &["task_id"],
            ),
        ),
        tool(
            "kanban_request_review",
            DriverClass::Write,
            "Hand a finished, self-checked task to a reviewer: it moves to `review`. Not a block.",
            object(
                json!({
                    "task_id": id,
                    "summary": {"type": "string", "description": "What was built and how it was checked."},
                    "reviewer": {"type": "string", "description": "Agent name that should review."},
                    "metadata": metadata
                }),
                &["task_id", "summary"],
            ),
        ),
        tool(
            "kanban_request_changes",
            DriverClass::Write,
            "Reviewer's verdict on a task in `review`: send it back to the queue with the changes that are required.",
            object(
                json!({"task_id": id, "reason": {"type": "string", "description": "Specific changes to make before the next review."}}),
                &["task_id", "reason"],
            ),
        ),
        tool(
            "kanban_attach",
            DriverClass::Write,
            "Attach a file to a task: a file of your workspace (`path`) or inline bytes (`content_base64` with `filename`). The task keeps its own copy.",
            object(
                json!({
                    "task_id": id,
                    "path": {"type": "string", "description": "Workspace file to attach."},
                    "content_base64": {"type": "string", "description": "The file's bytes, base64. Needs `filename`."},
                    "filename": {"type": "string", "description": "Name to store it under. Default: the path's file name."},
                    "content_type": {"type": "string", "description": "MIME type."}
                }),
                &["task_id"],
            ),
        ),
        tool(
            "kanban_attach_url",
            DriverClass::Net,
            "Attach a file to a task by http(s) URL: it is downloaded once and the task keeps the copy.",
            object(
                json!({
                    "task_id": id,
                    "url": {"type": "string", "description": "http(s) URL to fetch."},
                    "filename": {"type": "string", "description": "Name to store it under. Default: the last part of the URL path."},
                    "content_type": {"type": "string", "description": "MIME type. Default: what the server reports."}
                }),
                &["task_id", "url"],
            ),
        ),
        tool(
            "kanban_attachments",
            DriverClass::Read,
            "List a task's attached files: id, file name, type, size, where it came from and the stored path.",
            object(json!({"task_id": id}), &["task_id"]),
        ),
    ]
}

fn available(_tool: &str, settings: &DriverSettings) -> bool {
    settings.board.enabled
}

/// One task as tools and the CLI show it in a list.
pub fn task_summary(task: &BoardTask, stale_cutoff: &str) -> Value {
    let mut row = json!({
        "id": task.id,
        "title": task.title,
        "status": task.status,
        "assignee": task.assignee,
        "priority": task.priority,
        "updated_at": task.updated_at,
    });
    if let Some(claimed) = &task.claimed_by {
        row["claimed_by"] = json!(claimed);
    }
    if let Some(reason) = &task.block_reason {
        row["block_reason"] = json!(reason);
    }
    if task.is_stale(stale_cutoff) {
        row["stale"] = json!(true);
    }
    row
}

fn task_json(task: &BoardTask, stale_cutoff: &str) -> Value {
    let mut value = serde_json::to_value(task).unwrap_or_default();
    if let Some(metadata) = task
        .metadata
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
    {
        value["metadata"] = metadata;
    }
    if let Some(map) = value.as_object_mut() {
        map.remove("tenant_id");
        map.retain(|_, field| !field.is_null());
        if task.is_stale(stale_cutoff) {
            map.insert("stale".into(), json!(true));
        }
    }
    value
}

fn file_leaf(name: &str) -> String {
    let leaf = name
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or("");
    let clean: String = leaf
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '.' | '-' | '_' | ' ') {
                character
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    let clean = clean.trim_matches(['.', ' ']).to_string();
    if clean.is_empty() {
        "attachment".into()
    } else {
        clean
    }
}

fn metadata_text(arguments: &Value) -> Result<Option<String>, String> {
    match arguments.get("metadata") {
        None | Some(Value::Null) => Ok(None),
        Some(value @ Value::Object(_)) => Ok(Some(value.to_string())),
        Some(_) => Err("`metadata` must be an object".into()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn store_attachment(
    context: &DriverContext,
    tenant: &str,
    actor: &str,
    task_id: &str,
    filename: &str,
    content_type: Option<&str>,
    source: &str,
    data: &[u8],
) -> Result<Value, String> {
    let kernel = context.kernel()?;
    let limit = context.settings.board.max_attachment_bytes;
    if data.len() as u64 > limit {
        return Err(format!("the file is larger than {limit} bytes"));
    }
    kernel.context_manager.board_task(tenant, task_id)?;
    let directory = context
        .settings
        .data_dir
        .join("kanban")
        .join(file_leaf(tenant))
        .join(file_leaf(task_id));
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    let filename = file_leaf(filename);
    let path = directory.join(format!(
        "{}-{filename}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    tokio::fs::write(&path, data)
        .await
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    let attachment = kernel.context_manager.board_add_attachment(
        tenant,
        task_id,
        &filename,
        content_type,
        data.len(),
        source,
        &path.to_string_lossy(),
        actor,
    )?;
    serde_json::to_value(attachment).map_err(|error| error.to_string())
}

fn call<'a>(
    tool: &'a str,
    arguments: Value,
    context: &'a DriverContext,
) -> BoxFuture<'a, Result<Value, String>> {
    Box::pin(async move {
        let settings = &context.settings.board;
        if !settings.enabled {
            return Err("the task board is off ([kanban] enabled = false)".into());
        }
        let kernel = context.kernel()?;
        let store = &kernel.context_manager;
        let (tenant, actor) = match context.agent {
            Some(agent) => (
                store
                    .agent_tenant(agent)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| DEFAULT_TENANT.to_string()),
                format!(
                    "agent:{}",
                    kernel
                        .agent_manager
                        .get_agent_config(agent)
                        .map_or_else(|| agent.to_string(), |config| config.name)
                ),
            ),
            None => (DEFAULT_TENANT.to_string(), "user".to_string()),
        };
        let tenant = tenant.as_str();
        let actor = actor.as_str();
        let cutoff = settings.stale_cutoff();
        let task_id = || required_str(&arguments, "task_id");
        let text = |name: &str| optional_str(&arguments, name).map(str::to_string);
        let change = |change: BoardChange| -> Result<Value, String> {
            let task = store.board_change(tenant, task_id()?, &change, actor)?;
            Ok(task_json(&task, &cutoff))
        };
        match tool {
            "kanban_show" => {
                let id = task_id()?;
                let task = store.board_task(tenant, id)?;
                let (parents, children) = store.board_links(tenant, id)?;
                let events = store.board_events(tenant, id, None)?;
                let comments: Vec<Value> = events
                    .iter()
                    .filter(|event| event.kind == "comment")
                    .map(|event| json!({"author": event.actor, "body": event.body, "at": event.created_at}))
                    .collect();
                let history: Vec<&crate::context::BoardEvent> = events
                    .iter()
                    .filter(|event| event.kind != "comment")
                    .collect();
                let history: Vec<Value> = history[history.len().saturating_sub(20)..]
                    .iter()
                    .map(|event| json!({"kind": event.kind, "actor": event.actor, "detail": event.body, "at": event.created_at}))
                    .collect();
                let mut value = task_json(&task, &cutoff);
                value["parents"] = json!(parents);
                value["children"] = json!(children);
                value["comments"] = json!(comments);
                value["history"] = json!(history);
                value["attachments"] = json!(store.board_attachments(tenant, id)?);
                Ok(value)
            }
            "kanban_list" => {
                let requeued = if settings.stale_action == StaleAction::Requeue {
                    store.board_requeue_stale(tenant, &cutoff)?
                } else {
                    Vec::new()
                };
                let limit = arguments
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map_or(settings.list_limit as usize, |limit| limit as usize)
                    .max(1);
                let filter = BoardFilter {
                    assignee: text("assignee"),
                    status: text("status"),
                    include_archived: arguments
                        .get("include_archived")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    limit: limit.saturating_add(1),
                };
                if let Some(status) = &filter.status {
                    if !BOARD_STATUSES.contains(&status.as_str()) {
                        return Err(format!(
                            "`status` must be one of {}",
                            BOARD_STATUSES.join(", ")
                        ));
                    }
                }
                let mut tasks = store.board_list(tenant, &filter)?;
                let truncated = tasks.len() > limit;
                tasks.truncate(limit);
                let mut result = json!({
                    "tasks": tasks.iter().map(|task| task_summary(task, &cutoff)).collect::<Vec<_>>(),
                    "truncated": truncated,
                });
                if !requeued.is_empty() {
                    result["requeued_stale"] = json!(requeued);
                }
                Ok(result)
            }
            "kanban_create" => {
                let parents = arguments
                    .get("parents")
                    .and_then(Value::as_array)
                    .map(|parents| {
                        parents
                            .iter()
                            .filter_map(|parent| parent.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let task = store.board_create(&NewBoardTask {
                    tenant_id: tenant.to_string(),
                    title: required_str(&arguments, "title")?.to_string(),
                    body: text("body").unwrap_or_default(),
                    assignee: text("assignee"),
                    priority: arguments
                        .get("priority")
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    parents,
                    triage: arguments
                        .get("triage")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    created_by: actor.to_string(),
                    idempotency_key: text("idempotency_key"),
                })?;
                Ok(task_json(&task, &cutoff))
            }
            "kanban_complete" => change(BoardChange::Complete {
                summary: required_str(&arguments, "summary")?.to_string(),
                metadata: metadata_text(&arguments)?,
            }),
            "kanban_block" => change(BoardChange::Block {
                kind: text("kind").unwrap_or_else(|| "needs_input".into()),
                reason: required_str(&arguments, "reason")?.to_string(),
            }),
            "kanban_unblock" => change(BoardChange::Unblock),
            "kanban_heartbeat" => change(BoardChange::Heartbeat { note: text("note") }),
            "kanban_request_review" => change(BoardChange::RequestReview {
                summary: required_str(&arguments, "summary")?.to_string(),
                reviewer: text("reviewer"),
                metadata: metadata_text(&arguments)?,
            }),
            "kanban_request_changes" => change(BoardChange::RequestChanges {
                reason: required_str(&arguments, "reason")?.to_string(),
            }),
            "kanban_comment" => {
                let id = task_id()?;
                store.board_comment(tenant, id, actor, required_str(&arguments, "body")?)?;
                Ok(json!({"task_id": id, "commented": true}))
            }
            "kanban_link" => {
                let task = store.board_link(
                    tenant,
                    required_str(&arguments, "parent_id")?,
                    required_str(&arguments, "child_id")?,
                    actor,
                )?;
                Ok(task_json(&task, &cutoff))
            }
            "kanban_attach" => {
                use base64::Engine as _;
                let id = task_id()?;
                let limit = usize::try_from(settings.max_attachment_bytes).unwrap_or(usize::MAX);
                let (data, source, default_name) = match (
                    optional_str(&arguments, "path"),
                    optional_str(&arguments, "content_base64"),
                ) {
                    (Some(path), None) => (
                        context.read_file(path, limit).await?,
                        path.to_string(),
                        Some(path),
                    ),
                    (None, Some(encoded)) => (
                        base64::engine::general_purpose::STANDARD
                            .decode(encoded.trim())
                            .map_err(|_| "`content_base64` is not valid base64".to_string())?,
                        "inline".to_string(),
                        None,
                    ),
                    _ => return Err("give either `path` or `content_base64`".into()),
                };
                let filename = optional_str(&arguments, "filename")
                    .or(default_name)
                    .ok_or("`filename` is required with `content_base64`")?;
                store_attachment(
                    context,
                    tenant,
                    actor,
                    id,
                    filename,
                    optional_str(&arguments, "content_type"),
                    &source,
                    &data,
                )
                .await
            }
            "kanban_attach_url" => {
                let id = task_id()?;
                let url = required_str(&arguments, "url")?;
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err("only http and https URLs can be attached".into());
                }
                store.board_task(tenant, id)?;
                let mut request = HttpRequest::get(url);
                request.max_bytes = usize::try_from(settings.max_attachment_bytes).ok();
                let response = context.http.send(request).await?;
                response.success()?;
                let reported = response
                    .header("content-type")
                    .map(|value| value.split(';').next().unwrap_or(value).trim().to_string());
                let path = url.split(['?', '#']).next().unwrap_or(url);
                let leaf = path
                    .strip_prefix("https://")
                    .or(path.strip_prefix("http://"));
                let leaf = leaf
                    .and_then(|rest| rest.split_once('/'))
                    .map_or("", |(_, path)| path);
                let filename = optional_str(&arguments, "filename").unwrap_or(leaf);
                store_attachment(
                    context,
                    tenant,
                    actor,
                    id,
                    filename,
                    optional_str(&arguments, "content_type").or(reported.as_deref()),
                    url,
                    &response.body,
                )
                .await
            }
            "kanban_attachments" => {
                Ok(json!({"attachments": store.board_attachments(tenant, task_id()?)?}))
            }
            _ => Err(format!("no driver serves '{tool}'")),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_on_and_file_names_are_leaves() {
        let settings: BoardSettings = toml::from_str("").unwrap();
        assert!(settings.enabled && settings.is_default());
        let settings: BoardSettings =
            toml::from_str("stale_action = \"requeue\"\nstale_after_seconds = 60").unwrap();
        assert_eq!(settings.stale_action, StaleAction::Requeue);
        assert!(toml::from_str::<BoardSettings>("nope = 1").is_err());
        assert_eq!(file_leaf("../../etc/passwd"), "passwd");
        assert_eq!(file_leaf("a\\b\\report v2.pdf"), "report v2.pdf");
        assert_eq!(file_leaf("x/<script>.html"), "_script_.html");
        assert_eq!(file_leaf("/"), "attachment");
        assert_eq!(file_leaf(".."), "attachment");
    }
}
