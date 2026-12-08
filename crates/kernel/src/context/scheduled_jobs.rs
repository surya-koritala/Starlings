//! Durable scheduled jobs: a prompt, a schedule and where the result goes.
//!
//! Linux analogue: the crontab spool. `starlings jobs` and the
//! `schedule_job` tool write rows; a user-space host (`starlings gateway`)
//! runs them. A run is claimed by advancing `next_run_at` in the same
//! statement that checks it, so a run is started at most once, also when a
//! host restarts or two hosts look at the same row.

use super::*;

fn failed(error: impl std::fmt::Display) -> ContextError {
    ContextError::PersistenceFailed(error.to_string())
}

/// One scheduled job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledJob {
    /// Short id.
    pub id: String,
    /// Tenant the job's runs belong to.
    pub tenant_id: String,
    /// The schedule as written.
    pub schedule: String,
    /// The schedule in stored form (`crate::timers::Schedule::spec`).
    pub spec: String,
    /// What each run asks.
    pub prompt: String,
    /// Where the result goes (`telegram:<chat>`, …); `None` keeps it in the
    /// job's record only, or sends it to the chat the job was created from.
    pub deliver: Option<String>,
    /// Paused jobs do not run.
    pub paused: bool,
    /// The next run (RFC 3339 UTC); `None` when nothing is due any more.
    pub next_run_at: Option<String>,
    /// When the last run started.
    pub last_run_at: Option<String>,
    /// `running`, `ok`, `failed`, `missed`.
    pub last_status: Option<String>,
    /// The last run's answer or error, bounded.
    pub last_output: Option<String>,
    /// Runs started.
    pub run_count: i64,
    /// When the job was created.
    pub created_at: String,
    /// `operator` or `agent:<id>`.
    pub created_by: String,
    /// The agent whose thread runs the job, once it has run.
    pub agent_id: Option<String>,
}

/// Longest stored run output.
pub const MAX_JOB_OUTPUT_BYTES: usize = 16 * 1024;

const COLUMNS: &str = "id, tenant_id, schedule, spec, prompt, deliver, paused, next_run_at, \
     last_run_at, last_status, last_output, run_count, created_at, created_by, agent_id";

pub(super) fn init_schema(conn: &Connection) -> Result<(), ContextError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scheduled_jobs (
             id TEXT PRIMARY KEY,
             tenant_id TEXT NOT NULL,
             schedule TEXT NOT NULL,
             spec TEXT NOT NULL,
             prompt TEXT NOT NULL,
             deliver TEXT,
             paused INTEGER NOT NULL DEFAULT 0,
             next_run_at TEXT,
             last_run_at TEXT,
             last_status TEXT,
             last_output TEXT,
             run_count INTEGER NOT NULL DEFAULT 0,
             created_at TEXT NOT NULL,
             created_by TEXT NOT NULL,
             agent_id TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_scheduled_jobs_due
             ON scheduled_jobs(paused, next_run_at);",
    )
    .map_err(|error| ContextError::StorageError(error.to_string()))
}

fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledJob> {
    Ok(ScheduledJob {
        id: row.get(0)?,
        tenant_id: row.get(1)?,
        schedule: row.get(2)?,
        spec: row.get(3)?,
        prompt: row.get(4)?,
        deliver: row.get(5)?,
        paused: row.get(6)?,
        next_run_at: row.get(7)?,
        last_run_at: row.get(8)?,
        last_status: row.get(9)?,
        last_output: row.get(10)?,
        run_count: row.get(11)?,
        created_at: row.get(12)?,
        created_by: row.get(13)?,
        agent_id: row.get(14)?,
    })
}

fn bounded(text: &str) -> String {
    let mut end = text.len().min(MAX_JOB_OUTPUT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

impl SqliteContextManager {
    /// Store a new job.
    pub fn insert_scheduled_job(&self, job: &ScheduledJob) -> Result<(), ContextError> {
        self.locked_conn()
            .execute(
                &format!("INSERT INTO scheduled_jobs ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"),
                params![
                    job.id,
                    job.tenant_id,
                    job.schedule,
                    job.spec,
                    job.prompt,
                    job.deliver,
                    job.paused,
                    job.next_run_at,
                    job.last_run_at,
                    job.last_status,
                    job.last_output,
                    job.run_count,
                    job.created_at,
                    job.created_by,
                    job.agent_id,
                ],
            )
            .map_err(failed)?;
        Ok(())
    }

    /// Every job, oldest first.
    pub fn scheduled_jobs(&self) -> Result<Vec<ScheduledJob>, ContextError> {
        let conn = self.locked_conn();
        let mut statement = conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM scheduled_jobs ORDER BY created_at, id"
            ))
            .map_err(failed)?;
        let jobs = statement
            .query_map([], row)
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(jobs)
    }

    /// One job.
    pub fn scheduled_job(&self, id: &str) -> Result<Option<ScheduledJob>, ContextError> {
        let conn = self.locked_conn();
        match conn.query_row(
            &format!("SELECT {COLUMNS} FROM scheduled_jobs WHERE id = ?1"),
            [id],
            row,
        ) {
            Ok(job) => Ok(Some(job)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    /// Jobs whose next run is at or before `now` (RFC 3339 UTC).
    pub fn due_scheduled_jobs(&self, now: &str) -> Result<Vec<ScheduledJob>, ContextError> {
        let conn = self.locked_conn();
        let mut statement = conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM scheduled_jobs
                 WHERE paused = 0 AND next_run_at IS NOT NULL AND next_run_at <= ?1
                 ORDER BY next_run_at, id"
            ))
            .map_err(failed)?;
        let jobs = statement
            .query_map([now], row)
            .map_err(failed)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        Ok(jobs)
    }

    /// Remove a job. Returns whether it existed.
    pub fn delete_scheduled_job(&self, id: &str) -> Result<bool, ContextError> {
        self.locked_conn()
            .execute("DELETE FROM scheduled_jobs WHERE id = ?1", [id])
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    /// Pause or resume a job; a resumed job's next run is `next_run_at`.
    pub fn set_scheduled_job_paused(
        &self,
        id: &str,
        paused: bool,
        next_run_at: Option<&str>,
    ) -> Result<bool, ContextError> {
        let conn = self.locked_conn();
        let changed = if paused {
            conn.execute("UPDATE scheduled_jobs SET paused = 1 WHERE id = ?1", [id])
        } else {
            conn.execute(
                "UPDATE scheduled_jobs SET paused = 0, next_run_at = ?2 WHERE id = ?1",
                params![id, next_run_at],
            )
        };
        changed.map(|changed| changed == 1).map_err(failed)
    }

    /// Claim the run of `job` that was due at `due`: move its next run to
    /// `next` and mark it running, only if its next run is still `due`.
    /// Exactly one caller wins a given occurrence; a run that was claimed is
    /// never claimed again, also after a restart.
    pub fn claim_scheduled_run(
        &self,
        id: &str,
        due: &str,
        next: Option<&str>,
        now: &str,
    ) -> Result<bool, ContextError> {
        self.locked_conn()
            .execute(
                "UPDATE scheduled_jobs
                 SET next_run_at = ?3, last_run_at = ?4, last_status = 'running',
                     run_count = run_count + 1
                 WHERE id = ?1 AND paused = 0 AND next_run_at = ?2",
                params![id, due, next, now],
            )
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    /// Claim a run asked for now (`run-now`), unless one is running that
    /// started after `stale_before`.
    pub fn claim_scheduled_run_now(
        &self,
        id: &str,
        now: &str,
        stale_before: &str,
    ) -> Result<bool, ContextError> {
        self.locked_conn()
            .execute(
                "UPDATE scheduled_jobs
                 SET last_run_at = ?2, last_status = 'running', run_count = run_count + 1
                 WHERE id = ?1 AND (last_status IS NOT 'running' OR last_run_at < ?3)",
                params![id, now, stale_before],
            )
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    /// Mark an occurrence skipped (`missed`) without running it.
    pub fn skip_scheduled_run(
        &self,
        id: &str,
        due: &str,
        next: Option<&str>,
    ) -> Result<bool, ContextError> {
        self.locked_conn()
            .execute(
                "UPDATE scheduled_jobs SET next_run_at = ?3, last_status = 'missed'
                 WHERE id = ?1 AND next_run_at = ?2",
                params![id, due, next],
            )
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    /// Record how a run ended.
    pub fn finish_scheduled_run(
        &self,
        id: &str,
        status: &str,
        output: &str,
    ) -> Result<(), ContextError> {
        self.locked_conn()
            .execute(
                "UPDATE scheduled_jobs SET last_status = ?2, last_output = ?3 WHERE id = ?1",
                params![id, status, bounded(output)],
            )
            .map_err(failed)?;
        Ok(())
    }

    /// Remember the agent whose thread runs the job.
    pub fn set_scheduled_job_agent(&self, id: &str, agent: AgentId) -> Result<(), ContextError> {
        self.locked_conn()
            .execute(
                "UPDATE scheduled_jobs SET agent_id = ?2 WHERE id = ?1",
                params![id, agent.to_string()],
            )
            .map_err(failed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, next: &str) -> ScheduledJob {
        ScheduledJob {
            id: id.into(),
            tenant_id: DEFAULT_TENANT.into(),
            schedule: "every 1h".into(),
            spec: "interval:60".into(),
            prompt: "check".into(),
            deliver: None,
            paused: false,
            next_run_at: Some(next.into()),
            last_run_at: None,
            last_status: None,
            last_output: None,
            run_count: 0,
            created_at: "2026-12-12T00:00:00Z".into(),
            created_by: "operator".into(),
            agent_id: None,
        }
    }

    #[test]
    fn an_occurrence_is_claimed_once_even_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs.db");
        {
            let store = SqliteContextManager::new(&path).unwrap();
            store
                .insert_scheduled_job(&job("a", "2026-12-12T09:00:00Z"))
                .unwrap();
            assert_eq!(
                store
                    .due_scheduled_jobs("2026-12-12T08:59:59Z")
                    .unwrap()
                    .len(),
                0
            );
            assert_eq!(
                store
                    .due_scheduled_jobs("2026-12-12T09:00:00Z")
                    .unwrap()
                    .len(),
                1
            );
            let next = Some("2026-12-12T10:00:00Z");
            assert!(store
                .claim_scheduled_run("a", "2026-12-12T09:00:00Z", next, "2026-12-12T09:00:01Z")
                .unwrap());
            // A second host (or the same one again) loses the claim.
            assert!(!store
                .claim_scheduled_run("a", "2026-12-12T09:00:00Z", next, "2026-12-12T09:00:02Z")
                .unwrap());
            // run-now while the claimed run is still running is refused.
            assert!(!store
                .claim_scheduled_run_now("a", "2026-12-12T09:00:03Z", "2026-12-12T03:00:00Z")
                .unwrap());
        }
        let store = SqliteContextManager::new(&path).unwrap();
        // After a restart the claimed occurrence is not due any more.
        assert!(store
            .due_scheduled_jobs("2026-12-12T09:30:00Z")
            .unwrap()
            .is_empty());
        let stored = store.scheduled_job("a").unwrap().unwrap();
        assert_eq!(stored.run_count, 1);
        assert_eq!(stored.last_status.as_deref(), Some("running"));
        store
            .finish_scheduled_run("a", "ok", &"x".repeat(MAX_JOB_OUTPUT_BYTES + 10))
            .unwrap();
        let stored = store.scheduled_job("a").unwrap().unwrap();
        assert_eq!(stored.last_output.unwrap().len(), MAX_JOB_OUTPUT_BYTES);
        assert!(store.set_scheduled_job_paused("a", true, None).unwrap());
        assert!(store
            .due_scheduled_jobs("2026-12-13T00:00:00Z")
            .unwrap()
            .is_empty());
        assert!(store.delete_scheduled_job("a").unwrap());
        assert!(!store.delete_scheduled_job("a").unwrap());
    }
}
