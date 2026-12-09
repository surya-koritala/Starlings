//! The task board: durable tasks a tenant's agents and its user share.
//!
//! Linux analogue: a spool directory with a state file per job (like the
//! print or `at` spool): anyone with access queues work, a worker claims
//! it, and the record outlives every process. Tasks move through columns
//! (`triage`, `todo`, `ready`, `running`, `blocked`, `review`, `done`,
//! `archived`); a task with unfinished parents waits in `todo` and becomes
//! `ready` when the last parent is done. Every change is an event row, so
//! the history of a task is its event list.

use super::*;

/// The columns of the board, in display order.
pub const BOARD_STATUSES: [&str; 8] = [
    "triage", "todo", "ready", "running", "blocked", "review", "done", "archived",
];
/// Why a task is blocked.
pub const BOARD_BLOCK_KINDS: [&str; 4] = ["dependency", "needs_input", "capability", "transient"];
/// Longest title, in bytes.
pub const MAX_BOARD_TITLE_BYTES: usize = 512;
/// Longest body, comment, reason or summary, in bytes.
pub const MAX_BOARD_TEXT_BYTES: usize = 64 * 1024;

/// One task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardTask {
    /// Short id (`t_1a2b3c4d`).
    pub id: String,
    /// Tenant the task belongs to.
    pub tenant_id: String,
    /// One line.
    pub title: String,
    /// The full description.
    pub body: String,
    /// Column: one of [`BOARD_STATUSES`].
    pub status: String,
    /// Agent name the task is for; `None` for anyone.
    pub assignee: Option<String>,
    /// Higher is picked sooner.
    pub priority: i64,
    /// `user` or `agent:<name>`.
    pub created_by: String,
    /// RFC 3339 UTC.
    pub created_at: String,
    /// RFC 3339 UTC of the last change.
    pub updated_at: String,
    /// When work started.
    pub started_at: Option<String>,
    /// When it was completed.
    pub completed_at: Option<String>,
    /// Who is working on it.
    pub claimed_by: Option<String>,
    /// The last liveness signal of the worker.
    pub last_heartbeat_at: Option<String>,
    /// The note of that signal.
    pub heartbeat_note: Option<String>,
    /// One of [`BOARD_BLOCK_KINDS`] while blocked.
    pub block_kind: Option<String>,
    /// Why it is blocked, or what a reviewer asked to change.
    pub block_reason: Option<String>,
    /// Who should review it, while in `review`.
    pub reviewer: Option<String>,
    /// The completion or review summary.
    pub result: Option<String>,
    /// Structured facts of the completion or review hand-off (JSON).
    pub metadata: Option<String>,
    /// A key that makes creation repeatable.
    pub idempotency_key: Option<String>,
}

/// What a new task starts with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewBoardTask {
    /// Tenant.
    pub tenant_id: String,
    /// Title.
    pub title: String,
    /// Body.
    pub body: String,
    /// Assignee.
    pub assignee: Option<String>,
    /// Priority.
    pub priority: i64,
    /// Parents the task waits for.
    pub parents: Vec<String>,
    /// Start in `triage` instead of `todo`/`ready`.
    pub triage: bool,
    /// Creator.
    pub created_by: String,
    /// Repeatable-creation key.
    pub idempotency_key: Option<String>,
}

/// One entry of a task's history; a comment is an event of kind `comment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardEvent {
    /// Order within the board.
    pub seq: i64,
    /// The task.
    pub task_id: String,
    /// `created`, `comment`, `heartbeat`, `blocked`, `status`, …
    pub kind: String,
    /// `user` or `agent:<name>`.
    pub actor: String,
    /// Text of the event.
    pub body: String,
    /// RFC 3339 UTC.
    pub created_at: String,
}

/// A file attached to a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardAttachment {
    /// Short id.
    pub id: String,
    /// The task.
    pub task_id: String,
    /// File name, without directories.
    pub filename: String,
    /// MIME type, when known.
    pub content_type: Option<String>,
    /// Size in bytes.
    pub size: i64,
    /// Where it came from: a workspace path, a URL or `inline`.
    pub source: String,
    /// Where the kernel keeps the bytes.
    pub stored_path: String,
    /// `user` or `agent:<name>`.
    pub uploader: String,
    /// RFC 3339 UTC.
    pub created_at: String,
}

/// A change to one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardChange {
    /// Finish it.
    Complete {
        /// What was done.
        summary: String,
        /// Structured facts (JSON).
        metadata: Option<String>,
    },
    /// Stop work on it.
    Block {
        /// One of [`BOARD_BLOCK_KINDS`].
        kind: String,
        /// Why.
        reason: String,
    },
    /// Return a blocked task to the queue.
    Unblock,
    /// Hand it to a reviewer.
    RequestReview {
        /// What was done and how it was checked.
        summary: String,
        /// Who should review.
        reviewer: Option<String>,
        /// Structured facts (JSON).
        metadata: Option<String>,
    },
    /// A reviewer sends it back.
    RequestChanges {
        /// What must change.
        reason: String,
    },
    /// The worker is alive; a `ready` task starts.
    Heartbeat {
        /// Progress note.
        note: Option<String>,
    },
    /// Put it in a column (the user's move).
    Move {
        /// One of [`BOARD_STATUSES`].
        status: String,
    },
    /// Give it to an agent, or to anyone.
    Assign {
        /// The agent name.
        assignee: Option<String>,
    },
}

/// Which tasks to list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoardFilter {
    /// Only this assignee's.
    pub assignee: Option<String>,
    /// Only this column.
    pub status: Option<String>,
    /// Include `archived`.
    pub include_archived: bool,
    /// At most this many (0 = no bound).
    pub limit: usize,
}

const COLUMNS: &str = "id, tenant_id, title, body, status, assignee, priority, created_by, \
     created_at, updated_at, started_at, completed_at, claimed_by, last_heartbeat_at, \
     heartbeat_note, block_kind, block_reason, reviewer, result, metadata, idempotency_key";

pub(super) fn init_schema(conn: &Connection) -> Result<(), ContextError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS board_tasks (
             id TEXT PRIMARY KEY,
             tenant_id TEXT NOT NULL,
             title TEXT NOT NULL,
             body TEXT NOT NULL DEFAULT '',
             status TEXT NOT NULL,
             assignee TEXT,
             priority INTEGER NOT NULL DEFAULT 0,
             created_by TEXT NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL,
             started_at TEXT,
             completed_at TEXT,
             claimed_by TEXT,
             last_heartbeat_at TEXT,
             heartbeat_note TEXT,
             block_kind TEXT,
             block_reason TEXT,
             reviewer TEXT,
             result TEXT,
             metadata TEXT,
             idempotency_key TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_board_tasks_tenant
             ON board_tasks(tenant_id, status);
         CREATE TABLE IF NOT EXISTS board_links (
             tenant_id TEXT NOT NULL,
             parent_id TEXT NOT NULL,
             child_id TEXT NOT NULL,
             PRIMARY KEY (parent_id, child_id)
         );
         CREATE TABLE IF NOT EXISTS board_events (
             seq INTEGER PRIMARY KEY AUTOINCREMENT,
             tenant_id TEXT NOT NULL,
             task_id TEXT NOT NULL,
             kind TEXT NOT NULL,
             actor TEXT NOT NULL,
             body TEXT NOT NULL,
             created_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_board_events_task ON board_events(task_id, seq);
         CREATE TABLE IF NOT EXISTS board_attachments (
             id TEXT PRIMARY KEY,
             tenant_id TEXT NOT NULL,
             task_id TEXT NOT NULL,
             filename TEXT NOT NULL,
             content_type TEXT,
             size INTEGER NOT NULL,
             source TEXT NOT NULL,
             stored_path TEXT NOT NULL,
             uploader TEXT NOT NULL,
             created_at TEXT NOT NULL
         );",
    )
    .map_err(|error| ContextError::StorageError(error.to_string()))
}

/// The board's tables, for tenant erasure.
pub(super) const TABLES: [&str; 4] = [
    "board_tasks",
    "board_links",
    "board_events",
    "board_attachments",
];

fn failed(error: impl std::fmt::Display) -> String {
    format!("the task board could not be read or written: {error}")
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn short_id(prefix: &str) -> String {
    format!(
        "{prefix}_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    )
}

fn task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BoardTask> {
    Ok(BoardTask {
        id: row.get(0)?,
        tenant_id: row.get(1)?,
        title: row.get(2)?,
        body: row.get(3)?,
        status: row.get(4)?,
        assignee: row.get(5)?,
        priority: row.get(6)?,
        created_by: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        started_at: row.get(10)?,
        completed_at: row.get(11)?,
        claimed_by: row.get(12)?,
        last_heartbeat_at: row.get(13)?,
        heartbeat_note: row.get(14)?,
        block_kind: row.get(15)?,
        block_reason: row.get(16)?,
        reviewer: row.get(17)?,
        result: row.get(18)?,
        metadata: row.get(19)?,
        idempotency_key: row.get(20)?,
    })
}

fn bounded(name: &str, text: &str, limit: usize) -> Result<(), String> {
    if text.len() > limit {
        return Err(format!("`{name}` is longer than {limit} bytes"));
    }
    Ok(())
}

fn get(conn: &Connection, tenant: &str, id: &str) -> Result<BoardTask, String> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM board_tasks WHERE tenant_id = ?1 AND id = ?2"),
        params![tenant, id],
        task_row,
    )
    .optional()
    .map_err(failed)?
    .ok_or_else(|| format!("no task '{id}' on the board"))
}

fn open_parents(conn: &Connection, id: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM board_links l JOIN board_tasks p ON p.id = l.parent_id
         WHERE l.child_id = ?1 AND p.status NOT IN ('done', 'archived')",
        [id],
        |row| row.get(0),
    )
    .map_err(failed)
}

fn queue_status(conn: &Connection, id: &str) -> Result<&'static str, String> {
    Ok(if open_parents(conn, id)? > 0 {
        "todo"
    } else {
        "ready"
    })
}

fn event(
    conn: &Connection,
    tenant: &str,
    id: &str,
    kind: &str,
    actor: &str,
    body: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO board_events (tenant_id, task_id, kind, actor, body, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![tenant, id, kind, actor, body, now()],
    )
    .map_err(failed)?;
    Ok(())
}

/// Children of `id` that wait in `todo` and have no open parent left become
/// `ready`.
fn promote_children(conn: &Connection, tenant: &str, id: &str) -> Result<(), String> {
    let children: Vec<String> = {
        let mut statement = conn
            .prepare(
                "SELECT c.id FROM board_links l JOIN board_tasks c ON c.id = l.child_id
                 WHERE l.parent_id = ?1 AND c.status = 'todo'",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map([id], |row| row.get(0))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        rows
    };
    for child in children {
        if open_parents(conn, &child)? == 0 {
            conn.execute(
                "UPDATE board_tasks SET status = 'ready', updated_at = ?2 WHERE id = ?1",
                params![child, now()],
            )
            .map_err(failed)?;
            event(
                conn,
                tenant,
                &child,
                "status",
                "board",
                "ready: parents done",
            )?;
        }
    }
    Ok(())
}

impl SqliteContextManager {
    /// Create a task. With an `idempotency_key` that a task that is not
    /// archived already has, that task is returned instead.
    pub fn board_create(&self, new: &NewBoardTask) -> Result<BoardTask, String> {
        let title = new.title.trim();
        if title.is_empty() {
            return Err("`title` is required".into());
        }
        bounded("title", title, MAX_BOARD_TITLE_BYTES)?;
        bounded("body", &new.body, MAX_BOARD_TEXT_BYTES)?;
        let conn = self.locked_conn();
        let transaction = conn.unchecked_transaction().map_err(failed)?;
        if let Some(key) = new.idempotency_key.as_deref().filter(|key| !key.is_empty()) {
            let existing = transaction
                .query_row(
                    &format!(
                        "SELECT {COLUMNS} FROM board_tasks
                         WHERE tenant_id = ?1 AND idempotency_key = ?2 AND status != 'archived'"
                    ),
                    params![new.tenant_id, key],
                    task_row,
                )
                .optional()
                .map_err(failed)?;
            if let Some(task) = existing {
                return Ok(task);
            }
        }
        for parent in &new.parents {
            get(&transaction, &new.tenant_id, parent)?;
        }
        let id = short_id("t");
        let at = now();
        transaction
            .execute(
                "INSERT INTO board_tasks (id, tenant_id, title, body, status, assignee, priority,
                     created_by, created_at, updated_at, idempotency_key)
                 VALUES (?1, ?2, ?3, ?4, 'todo', ?5, ?6, ?7, ?8, ?8, ?9)",
                params![
                    id,
                    new.tenant_id,
                    title,
                    new.body,
                    new.assignee,
                    new.priority,
                    new.created_by,
                    at,
                    new.idempotency_key,
                ],
            )
            .map_err(failed)?;
        for parent in &new.parents {
            transaction
                .execute(
                    "INSERT OR IGNORE INTO board_links (tenant_id, parent_id, child_id)
                     VALUES (?1, ?2, ?3)",
                    params![new.tenant_id, parent, id],
                )
                .map_err(failed)?;
        }
        let status = if new.triage {
            "triage"
        } else {
            queue_status(&transaction, &id)?
        };
        transaction
            .execute(
                "UPDATE board_tasks SET status = ?2 WHERE id = ?1",
                params![id, status],
            )
            .map_err(failed)?;
        event(
            &transaction,
            &new.tenant_id,
            &id,
            "created",
            &new.created_by,
            status,
        )?;
        let task = get(&transaction, &new.tenant_id, &id)?;
        transaction.commit().map_err(failed)?;
        Ok(task)
    }

    /// One task.
    pub fn board_task(&self, tenant: &str, id: &str) -> Result<BoardTask, String> {
        get(&self.locked_conn(), tenant, id)
    }

    /// Tasks of a tenant: by priority (highest first), then oldest first.
    pub fn board_list(&self, tenant: &str, filter: &BoardFilter) -> Result<Vec<BoardTask>, String> {
        let conn = self.locked_conn();
        let mut statement = conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM board_tasks
                 WHERE tenant_id = ?1
                   AND (?2 IS NULL OR assignee = ?2)
                   AND (?3 IS NULL OR status = ?3)
                   AND (?4 OR status != 'archived' OR ?3 = 'archived')
                 ORDER BY priority DESC, created_at, id
                 LIMIT ?5"
            ))
            .map_err(failed)?;
        let limit = if filter.limit == 0 {
            -1
        } else {
            i64::try_from(filter.limit).unwrap_or(i64::MAX)
        };
        let tasks = statement
            .query_map(
                params![
                    tenant,
                    filter.assignee,
                    filter.status,
                    filter.include_archived,
                    limit
                ],
                task_row,
            )
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(tasks)
    }

    /// Apply `change` to a task as `actor` and return the task after it.
    pub fn board_change(
        &self,
        tenant: &str,
        id: &str,
        change: &BoardChange,
        actor: &str,
    ) -> Result<BoardTask, String> {
        let conn = self.locked_conn();
        let transaction = conn.unchecked_transaction().map_err(failed)?;
        let task = get(&transaction, tenant, id)?;
        let at = now();
        let closed = matches!(task.status.as_str(), "done" | "archived");
        let set = |sql: &str, values: &[&dyn rusqlite::ToSql]| -> Result<(), String> {
            let mut all: Vec<&dyn rusqlite::ToSql> = vec![&id, &at];
            all.extend_from_slice(values);
            transaction
                .execute(
                    &format!("UPDATE board_tasks SET updated_at = ?2, {sql} WHERE id = ?1"),
                    all.as_slice(),
                )
                .map(|_| ())
                .map_err(failed)
        };
        match change {
            BoardChange::Complete { summary, metadata } => {
                if closed {
                    return Err(format!("task '{id}' is already {}", task.status));
                }
                bounded("summary", summary, MAX_BOARD_TEXT_BYTES)?;
                set(
                    "status = 'done', completed_at = ?2, result = ?3, metadata = COALESCE(?4, metadata),
                     block_kind = NULL, block_reason = NULL, reviewer = NULL",
                    params![summary, metadata],
                )?;
                event(&transaction, tenant, id, "completed", actor, summary)?;
                promote_children(&transaction, tenant, id)?;
            }
            BoardChange::Block { kind, reason } => {
                if closed {
                    return Err(format!("task '{id}' is already {}", task.status));
                }
                if !BOARD_BLOCK_KINDS.contains(&kind.as_str()) {
                    return Err(format!(
                        "`kind` must be one of {}",
                        BOARD_BLOCK_KINDS.join(", ")
                    ));
                }
                bounded("reason", reason, MAX_BOARD_TEXT_BYTES)?;
                // Waiting on a parent needs no person: it resumes by itself.
                let waits = kind == "dependency" && open_parents(&transaction, id)? > 0;
                let kind = if kind == "dependency" && !waits {
                    "needs_input"
                } else {
                    kind.as_str()
                };
                let status = if waits { "todo" } else { "blocked" };
                set(
                    "status = ?3, block_kind = ?4, block_reason = ?5, claimed_by = NULL",
                    params![status, kind, reason],
                )?;
                event(
                    &transaction,
                    tenant,
                    id,
                    "blocked",
                    actor,
                    &format!("{kind}: {reason}"),
                )?;
            }
            BoardChange::Unblock => {
                if task.status != "blocked" {
                    return Err(format!("task '{id}' is {}, not blocked", task.status));
                }
                let status = queue_status(&transaction, id)?;
                set(
                    "status = ?3, block_kind = NULL, block_reason = NULL",
                    params![status],
                )?;
                event(&transaction, tenant, id, "unblocked", actor, status)?;
            }
            BoardChange::RequestReview {
                summary,
                reviewer,
                metadata,
            } => {
                if closed {
                    return Err(format!("task '{id}' is already {}", task.status));
                }
                bounded("summary", summary, MAX_BOARD_TEXT_BYTES)?;
                set(
                    "status = 'review', result = ?3, reviewer = ?4, metadata = COALESCE(?5, metadata),
                     block_kind = NULL, block_reason = NULL",
                    params![summary, reviewer, metadata],
                )?;
                event(&transaction, tenant, id, "review_requested", actor, summary)?;
            }
            BoardChange::RequestChanges { reason } => {
                if task.status != "review" {
                    return Err(format!("task '{id}' is {}, not in review", task.status));
                }
                bounded("reason", reason, MAX_BOARD_TEXT_BYTES)?;
                let status = queue_status(&transaction, id)?;
                set(
                    "status = ?3, block_reason = ?4, reviewer = NULL, claimed_by = NULL",
                    params![status, reason],
                )?;
                event(&transaction, tenant, id, "changes_requested", actor, reason)?;
            }
            BoardChange::Heartbeat { note } => {
                match task.status.as_str() {
                    "ready" => set(
                        "status = 'running', started_at = ?2, claimed_by = ?3,
                         last_heartbeat_at = ?2, heartbeat_note = ?4",
                        params![actor, note],
                    )?,
                    "running" => set(
                        "last_heartbeat_at = ?2, heartbeat_note = ?3,
                         claimed_by = COALESCE(claimed_by, ?4)",
                        params![note, actor],
                    )?,
                    other => {
                        return Err(format!(
                            "task '{id}' is {other}; only a ready or running task takes a heartbeat"
                        ))
                    }
                }
                event(
                    &transaction,
                    tenant,
                    id,
                    "heartbeat",
                    actor,
                    note.as_deref().unwrap_or(""),
                )?;
            }
            BoardChange::Move { status } => {
                if !BOARD_STATUSES.contains(&status.as_str()) {
                    return Err(format!(
                        "`status` must be one of {}",
                        BOARD_STATUSES.join(", ")
                    ));
                }
                let running = status == "running";
                let done = status == "done";
                set(
                    "status = ?3,
                     started_at = CASE WHEN ?4 THEN COALESCE(started_at, ?2) ELSE started_at END,
                     last_heartbeat_at = CASE WHEN ?4 THEN ?2 ELSE last_heartbeat_at END,
                     claimed_by = CASE WHEN ?4 THEN COALESCE(claimed_by, ?6) ELSE NULL END,
                     completed_at = CASE WHEN ?5 THEN ?2 ELSE NULL END,
                     block_kind = CASE WHEN ?3 = 'blocked' THEN block_kind ELSE NULL END,
                     block_reason = CASE WHEN ?3 = 'blocked' THEN block_reason ELSE NULL END",
                    params![status, running, done, actor],
                )?;
                event(&transaction, tenant, id, "status", actor, status)?;
                if done || status == "archived" {
                    promote_children(&transaction, tenant, id)?;
                }
            }
            BoardChange::Assign { assignee } => {
                set("assignee = ?3", params![assignee])?;
                event(
                    &transaction,
                    tenant,
                    id,
                    "assigned",
                    actor,
                    assignee.as_deref().unwrap_or("anyone"),
                )?;
            }
        }
        let task = get(&transaction, tenant, id)?;
        transaction.commit().map_err(failed)?;
        Ok(task)
    }

    /// Add a comment to a task.
    pub fn board_comment(
        &self,
        tenant: &str,
        id: &str,
        author: &str,
        body: &str,
    ) -> Result<(), String> {
        if body.trim().is_empty() {
            return Err("`body` is required".into());
        }
        bounded("body", body, MAX_BOARD_TEXT_BYTES)?;
        let conn = self.locked_conn();
        get(&conn, tenant, id)?;
        event(&conn, tenant, id, "comment", author, body)
    }

    /// Make `child` wait for `parent`. A `ready` child with an unfinished
    /// parent goes back to `todo`. A link that would close a loop is refused.
    pub fn board_link(
        &self,
        tenant: &str,
        parent: &str,
        child: &str,
        actor: &str,
    ) -> Result<BoardTask, String> {
        if parent == child {
            return Err("a task cannot depend on itself".into());
        }
        let conn = self.locked_conn();
        let transaction = conn.unchecked_transaction().map_err(failed)?;
        get(&transaction, tenant, parent)?;
        let task = get(&transaction, tenant, child)?;
        let loops: bool = transaction
            .query_row(
                "WITH RECURSIVE up(id) AS (
                     SELECT ?1 UNION SELECT l.parent_id FROM board_links l JOIN up ON l.child_id = up.id
                 ) SELECT EXISTS(SELECT 1 FROM up WHERE id = ?2)",
                params![parent, child],
                |row| row.get(0),
            )
            .map_err(failed)?;
        if loops {
            return Err(format!(
                "'{parent}' already depends on '{child}': the link would close a loop"
            ));
        }
        transaction
            .execute(
                "INSERT OR IGNORE INTO board_links (tenant_id, parent_id, child_id)
                 VALUES (?1, ?2, ?3)",
                params![tenant, parent, child],
            )
            .map_err(failed)?;
        if task.status == "ready" && open_parents(&transaction, child)? > 0 {
            transaction
                .execute(
                    "UPDATE board_tasks SET status = 'todo', updated_at = ?2 WHERE id = ?1",
                    params![child, now()],
                )
                .map_err(failed)?;
        }
        event(&transaction, tenant, child, "linked", actor, parent)?;
        let task = get(&transaction, tenant, child)?;
        transaction.commit().map_err(failed)?;
        Ok(task)
    }

    /// The parents and the children of a task.
    pub fn board_links(
        &self,
        tenant: &str,
        id: &str,
    ) -> Result<(Vec<String>, Vec<String>), String> {
        let conn = self.locked_conn();
        let ids = |sql: &str| -> Result<Vec<String>, String> {
            let mut statement = conn.prepare(sql).map_err(failed)?;
            let rows = statement
                .query_map(params![tenant, id], |row| row.get(0))
                .map_err(failed)?
                .collect::<Result<_, _>>()
                .map_err(failed)?;
            Ok(rows)
        };
        Ok((
            ids("SELECT parent_id FROM board_links WHERE tenant_id = ?1 AND child_id = ?2 ORDER BY parent_id")?,
            ids("SELECT child_id FROM board_links WHERE tenant_id = ?1 AND parent_id = ?2 ORDER BY child_id")?,
        ))
    }

    /// A task's history, oldest first; `kind` limits it to one kind.
    pub fn board_events(
        &self,
        tenant: &str,
        id: &str,
        kind: Option<&str>,
    ) -> Result<Vec<BoardEvent>, String> {
        let conn = self.locked_conn();
        let mut statement = conn
            .prepare(
                "SELECT seq, task_id, kind, actor, body, created_at FROM board_events
                 WHERE tenant_id = ?1 AND task_id = ?2 AND (?3 IS NULL OR kind = ?3)
                 ORDER BY seq",
            )
            .map_err(failed)?;
        let events = statement
            .query_map(params![tenant, id, kind], |row| {
                Ok(BoardEvent {
                    seq: row.get(0)?,
                    task_id: row.get(1)?,
                    kind: row.get(2)?,
                    actor: row.get(3)?,
                    body: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(events)
    }

    /// Record a file the caller already stored at `stored_path`.
    #[allow(clippy::too_many_arguments)]
    pub fn board_add_attachment(
        &self,
        tenant: &str,
        task_id: &str,
        filename: &str,
        content_type: Option<&str>,
        size: usize,
        source: &str,
        stored_path: &str,
        uploader: &str,
    ) -> Result<BoardAttachment, String> {
        let conn = self.locked_conn();
        get(&conn, tenant, task_id)?;
        let attachment = BoardAttachment {
            id: short_id("a"),
            task_id: task_id.to_string(),
            filename: filename.to_string(),
            content_type: content_type.map(str::to_string),
            size: i64::try_from(size).unwrap_or(i64::MAX),
            source: source.to_string(),
            stored_path: stored_path.to_string(),
            uploader: uploader.to_string(),
            created_at: now(),
        };
        conn.execute(
            "INSERT INTO board_attachments (id, tenant_id, task_id, filename, content_type, size,
                 source, stored_path, uploader, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                attachment.id,
                tenant,
                task_id,
                attachment.filename,
                attachment.content_type,
                attachment.size,
                attachment.source,
                attachment.stored_path,
                attachment.uploader,
                attachment.created_at,
            ],
        )
        .map_err(failed)?;
        event(&conn, tenant, task_id, "attached", uploader, filename)?;
        Ok(attachment)
    }

    /// The files attached to a task, oldest first.
    pub fn board_attachments(
        &self,
        tenant: &str,
        task_id: &str,
    ) -> Result<Vec<BoardAttachment>, String> {
        let conn = self.locked_conn();
        get(&conn, tenant, task_id)?;
        let mut statement = conn
            .prepare(
                "SELECT id, task_id, filename, content_type, size, source, stored_path, uploader,
                        created_at
                 FROM board_attachments WHERE tenant_id = ?1 AND task_id = ?2
                 ORDER BY created_at, id",
            )
            .map_err(failed)?;
        let attachments = statement
            .query_map(params![tenant, task_id], |row| {
                Ok(BoardAttachment {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    filename: row.get(2)?,
                    content_type: row.get(3)?,
                    size: row.get(4)?,
                    source: row.get(5)?,
                    stored_path: row.get(6)?,
                    uploader: row.get(7)?,
                    created_at: row.get(8)?,
                })
            })
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(attachments)
    }

    /// Return `running` tasks whose last sign of life is older than
    /// `cutoff` (RFC 3339 UTC) to `ready`, and list them.
    pub fn board_requeue_stale(&self, tenant: &str, cutoff: &str) -> Result<Vec<String>, String> {
        let conn = self.locked_conn();
        let transaction = conn.unchecked_transaction().map_err(failed)?;
        let stale: Vec<String> = {
            let mut statement = transaction
                .prepare(
                    "SELECT id FROM board_tasks
                     WHERE tenant_id = ?1 AND status = 'running'
                       AND COALESCE(last_heartbeat_at, started_at, updated_at) < ?2",
                )
                .map_err(failed)?;
            let rows = statement
                .query_map(params![tenant, cutoff], |row| row.get(0))
                .map_err(failed)?
                .collect::<Result<_, _>>()
                .map_err(failed)?;
            rows
        };
        for id in &stale {
            transaction
                .execute(
                    "UPDATE board_tasks SET status = 'ready', claimed_by = NULL, updated_at = ?2
                     WHERE id = ?1",
                    params![id, now()],
                )
                .map_err(failed)?;
            event(
                &transaction,
                tenant,
                id,
                "status",
                "board",
                "ready: no heartbeat",
            )?;
        }
        transaction.commit().map_err(failed)?;
        Ok(stale)
    }
}

impl BoardTask {
    /// Whether the task is `running` with no sign of life since `cutoff`
    /// (RFC 3339 UTC).
    pub fn is_stale(&self, cutoff: &str) -> bool {
        self.status == "running"
            && self
                .last_heartbeat_at
                .as_deref()
                .or(self.started_at.as_deref())
                .unwrap_or(&self.updated_at)
                < cutoff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, SqliteContextManager) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteContextManager::new(&dir.path().join("board.db")).unwrap();
        (dir, store)
    }

    fn new(title: &str, parents: &[&str]) -> NewBoardTask {
        NewBoardTask {
            tenant_id: DEFAULT_TENANT.into(),
            title: title.into(),
            created_by: "user".into(),
            parents: parents.iter().map(|id| (*id).to_string()).collect(),
            ..Default::default()
        }
    }

    const T: &str = DEFAULT_TENANT;

    #[test]
    fn a_child_waits_for_its_parents_and_is_promoted_when_they_finish() {
        let (_dir, store) = store();
        let a = store.board_create(&new("research a", &[])).unwrap();
        let b = store.board_create(&new("research b", &[])).unwrap();
        let c = store
            .board_create(&new("write up", &[&a.id, &b.id]))
            .unwrap();
        assert_eq!((a.status.as_str(), c.status.as_str()), ("ready", "todo"));
        let complete = BoardChange::Complete {
            summary: "done".into(),
            metadata: Some("{\"files\":1}".into()),
        };
        store.board_change(T, &a.id, &complete, "agent:x").unwrap();
        assert_eq!(store.board_task(T, &c.id).unwrap().status, "todo");
        let done = store.board_change(T, &b.id, &complete, "agent:x").unwrap();
        assert_eq!(done.result.as_deref(), Some("done"));
        assert_eq!(done.metadata.as_deref(), Some("{\"files\":1}"));
        assert_eq!(store.board_task(T, &c.id).unwrap().status, "ready");
        assert!(store.board_change(T, &b.id, &complete, "agent:x").is_err());
        let (parents, children) = store.board_links(T, &c.id).unwrap();
        assert_eq!(parents.len(), 2);
        assert!(children.is_empty());
        assert!(store.board_create(&new("x", &["t_missing"])).is_err());
    }

    #[test]
    fn links_refuse_loops_and_send_a_ready_child_back_to_todo() {
        let (_dir, store) = store();
        let a = store.board_create(&new("a", &[])).unwrap();
        let b = store.board_create(&new("b", &[])).unwrap();
        let linked = store.board_link(T, &a.id, &b.id, "user").unwrap();
        assert_eq!(linked.status, "todo");
        let error = store.board_link(T, &b.id, &a.id, "user").unwrap_err();
        assert!(error.contains("loop"), "{error}");
        assert!(store.board_link(T, &a.id, &a.id, "user").is_err());
        assert!(store.board_link("other", &a.id, &b.id, "user").is_err());
    }

    #[test]
    fn block_unblock_review_and_changes_follow_the_columns() {
        let (_dir, store) = store();
        let parent = store.board_create(&new("parent", &[])).unwrap();
        let task = store.board_create(&new("task", &[])).unwrap();
        let block = |kind: &str| BoardChange::Block {
            kind: kind.into(),
            reason: "why".into(),
        };
        assert!(store
            .board_change(T, &task.id, &block("nope"), "a")
            .is_err());
        // No open parent: a dependency block needs a person.
        let blocked = store
            .board_change(T, &task.id, &block("dependency"), "a")
            .unwrap();
        assert_eq!(
            (blocked.status.as_str(), blocked.block_kind.as_deref()),
            ("blocked", Some("needs_input"))
        );
        let ready = store
            .board_change(T, &task.id, &BoardChange::Unblock, "user")
            .unwrap();
        assert_eq!((ready.status.as_str(), ready.block_reason), ("ready", None));
        assert!(store
            .board_change(T, &task.id, &BoardChange::Unblock, "user")
            .is_err());
        // With an open parent it waits in todo and resumes by itself.
        store.board_link(T, &parent.id, &task.id, "user").unwrap();
        let waiting = store
            .board_change(T, &task.id, &block("dependency"), "a")
            .unwrap();
        assert_eq!(waiting.status, "todo");
        store
            .board_change(
                T,
                &parent.id,
                &BoardChange::Move {
                    status: "done".into(),
                },
                "user",
            )
            .unwrap();
        assert_eq!(store.board_task(T, &task.id).unwrap().status, "ready");

        let changes = BoardChange::RequestChanges {
            reason: "add tests".into(),
        };
        assert!(store.board_change(T, &task.id, &changes, "r").is_err());
        let review = store
            .board_change(
                T,
                &task.id,
                &BoardChange::RequestReview {
                    summary: "built".into(),
                    reviewer: Some("reviewer".into()),
                    metadata: None,
                },
                "a",
            )
            .unwrap();
        assert_eq!(
            (review.status.as_str(), review.reviewer.as_deref()),
            ("review", Some("reviewer"))
        );
        let back = store.board_change(T, &task.id, &changes, "r").unwrap();
        assert_eq!(
            (
                back.status.as_str(),
                back.block_reason.as_deref(),
                back.reviewer
            ),
            ("ready", Some("add tests"), None)
        );
        let kinds: Vec<String> = store
            .board_events(T, &task.id, None)
            .unwrap()
            .into_iter()
            .map(|event| event.kind)
            .collect();
        assert!(kinds.contains(&"review_requested".to_string()));
        assert!(kinds.contains(&"changes_requested".to_string()));
    }

    #[test]
    fn heartbeats_start_a_task_and_stale_ones_are_found_and_requeued() {
        let (_dir, store) = store();
        let task = store.board_create(&new("long job", &[])).unwrap();
        let beat = BoardChange::Heartbeat {
            note: Some("10%".into()),
        };
        let running = store.board_change(T, &task.id, &beat, "agent:w").unwrap();
        assert_eq!(running.status, "running");
        assert_eq!(running.claimed_by.as_deref(), Some("agent:w"));
        assert_eq!(running.heartbeat_note.as_deref(), Some("10%"));
        assert!(!running.is_stale("2000-01-01T00:00:00Z"));
        assert!(running.is_stale("2999-01-01T00:00:00Z"));
        assert!(store
            .board_requeue_stale(T, "2000-01-01T00:00:00Z")
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .board_requeue_stale(T, "2999-01-01T00:00:00Z")
                .unwrap(),
            std::slice::from_ref(&task.id)
        );
        let requeued = store.board_task(T, &task.id).unwrap();
        assert_eq!(
            (requeued.status.as_str(), requeued.claimed_by),
            ("ready", None)
        );
        store
            .board_change(
                T,
                &task.id,
                &BoardChange::Move {
                    status: "done".into(),
                },
                "user",
            )
            .unwrap();
        assert!(store.board_change(T, &task.id, &beat, "agent:w").is_err());
    }

    #[test]
    fn lists_filter_comments_and_attachments_persist_and_tenants_are_apart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board.db");
        let id = {
            let store = SqliteContextManager::new(&path).unwrap();
            let mut low = new("low", &[]);
            low.assignee = Some("writer".into());
            low.idempotency_key = Some("k".into());
            let low_task = store.board_create(&low).unwrap();
            assert_eq!(store.board_create(&low).unwrap().id, low_task.id);
            let mut high = new("high", &[]);
            high.priority = 5;
            high.triage = true;
            let high_task = store.board_create(&high).unwrap();
            assert_eq!(high_task.status, "triage");
            let mut other = new("theirs", &[]);
            other.tenant_id = "other".into();
            store.board_create(&other).unwrap();
            let all = store.board_list(T, &BoardFilter::default()).unwrap();
            assert_eq!(
                all.iter()
                    .map(|task| task.title.as_str())
                    .collect::<Vec<_>>(),
                ["high", "low"]
            );
            let writers = BoardFilter {
                assignee: Some("writer".into()),
                ..Default::default()
            };
            assert_eq!(store.board_list(T, &writers).unwrap().len(), 1);
            let one = BoardFilter {
                limit: 1,
                ..Default::default()
            };
            assert_eq!(store.board_list(T, &one).unwrap().len(), 1);
            store
                .board_change(
                    T,
                    &high_task.id,
                    &BoardChange::Move {
                        status: "archived".into(),
                    },
                    "user",
                )
                .unwrap();
            assert_eq!(
                store.board_list(T, &BoardFilter::default()).unwrap().len(),
                1
            );
            let archived = BoardFilter {
                status: Some("archived".into()),
                ..Default::default()
            };
            assert_eq!(store.board_list(T, &archived).unwrap().len(), 1);
            store
                .board_comment(T, &low_task.id, "user", "please hurry")
                .unwrap();
            assert!(store.board_comment(T, &low_task.id, "user", " ").is_err());
            assert!(store
                .board_comment("other", &low_task.id, "user", "x")
                .is_err());
            store
                .board_add_attachment(
                    T,
                    &low_task.id,
                    "r.pdf",
                    Some("application/pdf"),
                    3,
                    "inline",
                    "/x/r.pdf",
                    "user",
                )
                .unwrap();
            low_task.id
        };
        let store = SqliteContextManager::new(&path).unwrap();
        let comments = store.board_events(T, &id, Some("comment")).unwrap();
        assert_eq!(comments[0].body, "please hurry");
        let attachments = store.board_attachments(T, &id).unwrap();
        assert_eq!(
            (attachments[0].filename.as_str(), attachments[0].size),
            ("r.pdf", 3)
        );
        assert!(store.board_attachments("other", &id).is_err());
    }
}
