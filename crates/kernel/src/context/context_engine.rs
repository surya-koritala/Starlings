//! A context engine supplied from user space: it writes the summary of a
//! compacted span and may rewrite the messages of each model call.
//!
//! Linux analogue: a pluggable memory-management policy, as `zswap` lets a
//! compressor decide how evicted pages are stored. The kernel still decides
//! when to compact and what is pinned, keeps the lossless spill, and sends
//! every call through the same admission and accounting; the engine only
//! supplies text. Its output is prompt content: it grants nothing and the
//! syscall gate never reads it.

use std::sync::Arc;
use std::time::Duration;

use crate::connector::StandardMessage;

/// Longest the kernel waits for a context engine before going on without it.
pub const CONTEXT_ENGINE_TIMEOUT: Duration = Duration::from_secs(30);

/// A context engine.
#[async_trait::async_trait]
pub trait ContextEngine: Send + Sync {
    /// Name in compaction reports and logs.
    fn name(&self) -> &str;
    /// The summary of a compacted span (`transcript`), at most about
    /// `max_tokens` tokens; `None` lets the model write it.
    async fn compact(
        &self,
        conversation: &str,
        transcript: &str,
        focus: Option<&str>,
        max_tokens: u32,
    ) -> Result<Option<String>, String>;
    /// The messages to send instead of `messages` for one model call;
    /// `None` sends them unchanged.
    async fn assemble(
        &self,
        conversation: &str,
        messages: &[StandardMessage],
    ) -> Result<Option<Vec<StandardMessage>>, String>;
}

impl super::SqliteContextManager {
    /// Use `engine` for compaction summaries and prompt assembly; `None`
    /// goes back to the built-in behaviour.
    pub fn set_context_engine(&self, engine: Option<Arc<dyn ContextEngine>>) {
        *self
            .context_engine
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = engine;
    }

    /// The context engine in use, if any.
    pub fn context_engine(&self) -> Option<Arc<dyn ContextEngine>> {
        self.context_engine
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// What the engine returns for `messages`, or `messages` when there is no
/// engine, it declines, fails, times out or returns nothing to send.
pub async fn assembled(
    engine: Option<Arc<dyn ContextEngine>>,
    conversation: &str,
    messages: Vec<StandardMessage>,
) -> Vec<StandardMessage> {
    let Some(engine) = engine else {
        return messages;
    };
    match tokio::time::timeout(
        CONTEXT_ENGINE_TIMEOUT,
        engine.assemble(conversation, &messages),
    )
    .await
    {
        Ok(Ok(Some(assembled))) if !assembled.is_empty() => assembled,
        Ok(Ok(_)) => messages,
        Ok(Err(error)) => {
            tracing::warn!(engine = engine.name(), %error, "context engine assembly failed");
            messages
        }
        Err(_) => {
            tracing::warn!(engine = engine.name(), "context engine assembly timed out");
            messages
        }
    }
}

/// The engine's summary of `transcript`, or `None` (no engine, declined,
/// failed or timed out: the model writes it).
pub async fn engine_summary(
    engine: Option<Arc<dyn ContextEngine>>,
    conversation: &str,
    transcript: &str,
    focus: Option<&str>,
    max_tokens: u32,
) -> Option<(String, String)> {
    let engine = engine?;
    match tokio::time::timeout(
        CONTEXT_ENGINE_TIMEOUT,
        engine.compact(conversation, transcript, focus, max_tokens),
    )
    .await
    {
        Ok(Ok(Some(text))) if !text.trim().is_empty() => Some((engine.name().to_string(), text)),
        Ok(Ok(_)) => None,
        Ok(Err(error)) => {
            tracing::warn!(engine = engine.name(), %error, "context engine compaction failed");
            None
        }
        Err(_) => {
            tracing::warn!(
                engine = engine.name(),
                "context engine compaction timed out"
            );
            None
        }
    }
}
