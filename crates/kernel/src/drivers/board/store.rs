//! The task-board store the board tools work on. The tools see only this
//! trait, so another board can serve them: [`set_store`] installs it, and
//! without one the kernel's own tables ([`crate::context::SqliteContextManager`])
//! are used.

use crate::context::{
    BoardAttachment, BoardChange, BoardEvent, BoardFilter, BoardTask, NewBoardTask,
    SqliteContextManager,
};
use std::sync::{Arc, OnceLock, RwLock};

/// What the board tools need of a task board.
#[allow(clippy::too_many_arguments)]
pub trait TaskBoardStore: Send + Sync {
    fn create(&self, new: &NewBoardTask) -> Result<BoardTask, String>;
    fn task(&self, tenant: &str, id: &str) -> Result<BoardTask, String>;
    fn list(&self, tenant: &str, filter: &BoardFilter) -> Result<Vec<BoardTask>, String>;
    fn change(
        &self,
        tenant: &str,
        id: &str,
        change: &BoardChange,
        actor: &str,
    ) -> Result<BoardTask, String>;
    fn comment(&self, tenant: &str, id: &str, author: &str, body: &str) -> Result<(), String>;
    fn link(
        &self,
        tenant: &str,
        parent: &str,
        child: &str,
        actor: &str,
    ) -> Result<BoardTask, String>;
    /// `(parents, children)` of a task.
    fn links(&self, tenant: &str, id: &str) -> Result<(Vec<String>, Vec<String>), String>;
    fn events(&self, tenant: &str, id: &str, kind: Option<&str>)
        -> Result<Vec<BoardEvent>, String>;
    fn add_attachment(
        &self,
        tenant: &str,
        task_id: &str,
        filename: &str,
        content_type: Option<&str>,
        size: usize,
        source: &str,
        stored_path: &str,
        uploader: &str,
    ) -> Result<BoardAttachment, String>;
    fn attachments(&self, tenant: &str, task_id: &str) -> Result<Vec<BoardAttachment>, String>;
    /// Put running tasks with no heartbeat since `cutoff` back on the queue.
    fn requeue_stale(&self, tenant: &str, cutoff: &str) -> Result<Vec<String>, String>;
}

impl TaskBoardStore for SqliteContextManager {
    fn create(&self, new: &NewBoardTask) -> Result<BoardTask, String> {
        self.board_create(new)
    }
    fn task(&self, tenant: &str, id: &str) -> Result<BoardTask, String> {
        self.board_task(tenant, id)
    }
    fn list(&self, tenant: &str, filter: &BoardFilter) -> Result<Vec<BoardTask>, String> {
        self.board_list(tenant, filter)
    }
    fn change(
        &self,
        tenant: &str,
        id: &str,
        change: &BoardChange,
        actor: &str,
    ) -> Result<BoardTask, String> {
        self.board_change(tenant, id, change, actor)
    }
    fn comment(&self, tenant: &str, id: &str, author: &str, body: &str) -> Result<(), String> {
        self.board_comment(tenant, id, author, body)
    }
    fn link(
        &self,
        tenant: &str,
        parent: &str,
        child: &str,
        actor: &str,
    ) -> Result<BoardTask, String> {
        self.board_link(tenant, parent, child, actor)
    }
    fn links(&self, tenant: &str, id: &str) -> Result<(Vec<String>, Vec<String>), String> {
        self.board_links(tenant, id)
    }
    fn events(
        &self,
        tenant: &str,
        id: &str,
        kind: Option<&str>,
    ) -> Result<Vec<BoardEvent>, String> {
        self.board_events(tenant, id, kind)
    }
    fn add_attachment(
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
        self.board_add_attachment(
            tenant,
            task_id,
            filename,
            content_type,
            size,
            source,
            stored_path,
            uploader,
        )
    }
    fn attachments(&self, tenant: &str, task_id: &str) -> Result<Vec<BoardAttachment>, String> {
        self.board_attachments(tenant, task_id)
    }
    fn requeue_stale(&self, tenant: &str, cutoff: &str) -> Result<Vec<String>, String> {
        self.board_requeue_stale(tenant, cutoff)
    }
}

fn installed() -> &'static RwLock<Option<Arc<dyn TaskBoardStore>>> {
    static STORE: OnceLock<RwLock<Option<Arc<dyn TaskBoardStore>>>> = OnceLock::new();
    STORE.get_or_init(RwLock::default)
}

/// Serve the board tools from `store` instead of the kernel's own tables.
pub fn set_store(store: Arc<dyn TaskBoardStore>) {
    *installed()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(store);
}

/// The store the board tools use with `kernel`.
pub fn store(kernel: &crate::AgentKernelImpl) -> Arc<dyn TaskBoardStore> {
    installed()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| Arc::clone(&kernel.context_manager) as Arc<dyn TaskBoardStore>)
}
