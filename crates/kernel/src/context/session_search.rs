//! Full-text search over a tenant's earlier conversations, for the
//! read-only `session_search` tool.
//!
//! Linux analogue: `locate` over the page cache's backing store. The index
//! is the one `search_conversations` already keeps (`conversations_fts` and
//! the execution-snapshot index); this view only adds the tenant boundary,
//! ranking, and bounded reads of one conversation.

use super::*;

/// Most conversations one search returns.
pub const MAX_SESSION_HITS: usize = 10;
/// Most bytes of one conversation a single read returns.
pub const MAX_SESSION_READ_BYTES: usize = 12 * 1024;
const MAX_MESSAGE_CHARS: usize = 1000;
const MAX_QUERY_TERMS: usize = 8;

/// One conversation that matched a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationHit {
    /// The conversation id (`session_search` reads it with `conversation`).
    pub conversation: String,
    /// Name of the agent the conversation belongs to.
    pub agent: String,
    /// When the conversation last changed (RFC 3339).
    pub updated_at: String,
    /// The best-matching passage, matches between `**`.
    pub excerpt: String,
}

/// Part of one conversation: `(role, text)` messages and the offset to
/// continue from.
pub type ConversationPage = (Vec<(String, String)>, Option<usize>);

/// FTS5 query for free text: the words, each quoted and matched as a prefix
/// (so `release` finds `releases`), all required (`any` false) or any of
/// them (`any` true). `None` when there is no word.
fn fts_query(text: &str, any: bool) -> Option<String> {
    let terms: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|term| term.chars().count() >= 2)
        .take(MAX_QUERY_TERMS)
        .map(|term| format!("\"{term}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(if any { " OR " } else { " " }))
}

impl SqliteContextManager {
    /// Whether `agent`'s tenant has a conversation other than `current`.
    pub fn has_earlier_conversations(&self, agent: AgentId, current: &str) -> bool {
        let conn = self.locked_conn();
        let Ok(tenant) = Self::agent_tenant_locked(&conn, agent) else {
            return false;
        };
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations c JOIN agents a ON a.id = c.agent_id
                           WHERE COALESCE(a.tenant_id, ?1) = ?1 AND c.id <> ?2)",
            params![tenant, current],
            |row| row.get::<_, bool>(0),
        )
        .unwrap_or(false)
    }

    /// Search the conversations of `agent`'s tenant for `query`, best match
    /// first, leaving out `exclude` (the conversation asking). Every word is
    /// required; when that finds nothing, any word is enough.
    pub fn search_tenant_conversations(
        &self,
        agent: AgentId,
        query: &str,
        exclude: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ConversationHit>, ContextError> {
        let limit = limit.clamp(1, MAX_SESSION_HITS);
        let conn = self.locked_conn();
        let tenant = Self::agent_tenant_locked(&conn, agent)?;
        for any in [false, true] {
            let Some(fts) = fts_query(query, any) else {
                return Ok(Vec::new());
            };
            let mut statement = conn
                .prepare(
                    "WITH RECURSIVE reachable(conversation_id, snapshot_id) AS (
                         SELECT conversation_id, snapshot_id FROM conversation_snapshot_refs
                         UNION
                         SELECT r.conversation_id, s.parent_id FROM reachable r
                         JOIN execution_context_snapshots s ON s.id = r.snapshot_id
                         WHERE s.parent_id IS NOT NULL
                     ), hits AS MATERIALIZED (
                         SELECT conversation_id,
                                snippet(conversations_fts, 1, '**', '**', '…', 24) AS excerpt,
                                rank
                         FROM conversations_fts WHERE conversations_fts MATCH ?1
                         UNION ALL
                         SELECT r.conversation_id,
                                snippet(execution_snapshot_fts, 1, '**', '**', '…', 24),
                                execution_snapshot_fts.rank
                         FROM execution_snapshot_fts
                         JOIN reachable r ON r.snapshot_id = execution_snapshot_fts.snapshot_id
                         WHERE execution_snapshot_fts MATCH ?1
                     )
                     SELECT h.conversation_id, a.name, c.updated_at, h.excerpt, MIN(h.rank)
                     FROM hits h
                     JOIN conversations c ON c.id = h.conversation_id
                     JOIN agents a ON a.id = c.agent_id
                     WHERE COALESCE(a.tenant_id, ?2) = ?2 AND h.conversation_id <> ?3
                     GROUP BY h.conversation_id
                     ORDER BY MIN(h.rank), c.updated_at DESC
                     LIMIT ?4",
                )
                .map_err(|error| ContextError::StorageError(error.to_string()))?;
            let rows = statement
                .query_map(
                    params![fts, tenant, exclude.unwrap_or(""), limit as i64],
                    |row| {
                        Ok(ConversationHit {
                            conversation: row.get(0)?,
                            agent: row.get(1)?,
                            updated_at: row.get(2)?,
                            excerpt: row.get(3)?,
                        })
                    },
                )
                .map_err(|error| ContextError::StorageError(error.to_string()))?;
            let hits: Vec<ConversationHit> = rows
                .collect::<Result<_, _>>()
                .map_err(|error| ContextError::StorageError(error.to_string()))?;
            if !hits.is_empty() {
                return Ok(hits);
            }
        }
        Ok(Vec::new())
    }

    /// Read part of one conversation of `agent`'s tenant: its user and
    /// assistant messages from `offset`, each cut to 1000 characters, at
    /// most [`MAX_SESSION_READ_BYTES`] in all. Tool results are summarised
    /// by name. Returns the messages as `(role, text)` and the offset to
    /// continue from, or `Ok(None)` when the conversation is not the
    /// tenant's.
    pub fn read_tenant_conversation(
        &self,
        agent: AgentId,
        conversation: &str,
        offset: usize,
    ) -> Result<Option<ConversationPage>, ContextError> {
        let owned = {
            let conn = self.locked_conn();
            let tenant = Self::agent_tenant_locked(&conn, agent)?;
            conn.query_row(
                "SELECT COALESCE(a.tenant_id, ?2) FROM conversations c
                 JOIN agents a ON a.id = c.agent_id WHERE c.id = ?1",
                params![conversation, tenant],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| ContextError::StorageError(error.to_string()))?
                == Some(tenant)
        };
        if !owned {
            return Ok(None);
        }
        let messages = self.load_conversation(conversation)?;
        let mut out = Vec::new();
        let mut used = 0usize;
        let mut next = None;
        for (index, message) in messages.iter().enumerate().skip(offset) {
            let text = match message.role.as_str() {
                "user" | "assistant" => {
                    let mut text = message.content.clone();
                    for call in message.tool_calls.iter().flatten() {
                        text.push_str(&format!(" [called {}]", call.name));
                    }
                    text
                }
                _ => continue,
            };
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                continue;
            }
            let mut clipped: String = text.chars().take(MAX_MESSAGE_CHARS).collect();
            if clipped.len() < text.len() {
                clipped.push('…');
            }
            if used + clipped.len() > MAX_SESSION_READ_BYTES {
                next = Some(index);
                break;
            }
            used += clipped.len();
            out.push((message.role.clone(), clipped));
        }
        Ok(Some((out, next)))
    }
}

/// Longest summary of one conversation.
pub const MAX_SESSION_SUMMARY_CHARS: usize = 700;

fn clip_chars(text: &str, limit: usize) -> String {
    let mut clipped: String = text.chars().take(limit).collect();
    if clipped.len() < text.len() {
        clipped.push('…');
    }
    clipped
}

/// A short extractive summary of a conversation's `(role, text)` messages
/// for someone who searched for `query`: what was asked first, the passages
/// that mention the query's words, and how it ended. It quotes the
/// conversation and asks no model.
pub fn summarize_conversation(messages: &[(String, String)], query: &str) -> String {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|term| term.chars().count() >= 3)
        .take(MAX_QUERY_TERMS)
        .map(str::to_lowercase)
        .collect();
    let first = messages.iter().position(|(role, _)| role == "user");
    let last = messages.iter().rposition(|(role, _)| role == "assistant");
    let mut scored: Vec<(usize, usize)> = messages
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != first && Some(*index) != last)
        .map(|(index, (_, text))| {
            let lower = text.to_lowercase();
            (
                terms.iter().filter(|term| lower.contains(*term)).count(),
                index,
            )
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
    let mut matching: Vec<usize> = scored.into_iter().take(2).map(|(_, index)| index).collect();
    matching.sort_unstable();
    let mut parts = Vec::new();
    if let Some(index) = first {
        parts.push(format!("Asked: {}", clip_chars(&messages[index].1, 180)));
    }
    for index in matching {
        let (role, text) = &messages[index];
        parts.push(format!("{role}: {}", clip_chars(text, 160)));
    }
    if let Some(index) = last {
        parts.push(format!("Ended: {}", clip_chars(&messages[index].1, 180)));
    }
    let turns = messages.iter().filter(|(role, _)| role == "user").count();
    parts.push(format!("({turns} user turns)"));
    clip_chars(&parts.join(" | "), MAX_SESSION_SUMMARY_CHARS)
}

#[cfg(test)]
mod tests {
    use super::fts_query;

    #[test]
    fn a_summary_quotes_the_request_the_matching_passages_and_the_end() {
        let message = |role: &str, text: &str| (role.to_string(), text.to_string());
        let messages = vec![
            message("user", "Help me plan the database migration"),
            message("assistant", "Which engine?"),
            message("user", "Postgres, and the rollback must be tested"),
            message("assistant", "Here is the plan with a tested rollback step."),
        ];
        let summary = super::summarize_conversation(&messages, "rollback");
        assert!(summary.starts_with("Asked: Help me plan the database migration"));
        assert!(summary.contains("user: Postgres, and the rollback must be tested"));
        assert!(summary.contains("Ended: Here is the plan"));
        assert!(summary.ends_with("(2 user turns)"));
        assert!(!summary.contains("Which engine?"));
        let long = vec![message("user", &"x".repeat(5000)); 2];
        assert!(
            super::summarize_conversation(&long, "x").chars().count()
                <= super::MAX_SESSION_SUMMARY_CHARS + 1
        );
    }

    #[test]
    fn free_text_becomes_quoted_terms_without_fts_syntax() {
        assert_eq!(
            fts_query("what's the release-command?", false).as_deref(),
            Some("\"what\"* \"the\"* \"release\"* \"command\"*")
        );
        assert_eq!(
            fts_query("a OR b* NEAR(x)", true).as_deref(),
            Some("\"OR\"* OR \"NEAR\"*")
        );
        assert_eq!(fts_query("? !", false), None);
    }
}
