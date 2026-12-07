//! User-space collector for globally attributable cluster audit (#433).
//!
//! Pages each node's signed outbox and the quorum authority stream by cursor,
//! verifies signatures and hash chains, deduplicates retries, accepts late
//! (reordered) events that fill a gap, and reports missing intervals,
//! retention floors, divergent histories, restarts and unreachable sources.
//! A report is `complete` only when every expected source is reachable,
//! verified to its reported head and free of gaps and divergence.

use std::collections::BTreeMap;
use std::path::Path;

use kernel::cluster_audit::{
    authority_event_sha256, verify_event, AuthorityAuditPage, ClusterAuditPage, GENESIS_SHA256,
};
use serde::{Deserialize, Serialize};

use crate::{KernelClient, SdkError};

/// Bound on per-source digests kept for duplicate and divergence checks.
const RECENT_WINDOW: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    previous_sha256: String,
    event_sha256: String,
    incarnation: Option<String>,
}

/// Durable per-source collection state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditSourceState {
    entries: BTreeMap<u64, Entry>,
    /// Every sequence at or below this was verified, or explicitly reported
    /// as retention-pruned; the next page starts after it.
    pub cursor: u64,
    pub head_sequence: u64,
    pub retained_from: u64,
    /// Sequences pruned at the source before they were collected.
    pub retention_gaps: Vec<(u64, u64)>,
    /// Sequences whose collected history disagrees with the source.
    pub divergences: Vec<u64>,
    /// `(sequence, incarnation)` where the source restarted.
    pub restarts: Vec<(u64, String)>,
    pub reachable: bool,
}

/// Why a page was refused without changing collector state.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuditCollectionError {
    #[error("audit source {0} is not a trusted active member")]
    UntrustedSource(String),
    #[error("audit event {0} failed signature or digest verification")]
    Forged(String),
    #[error("authority event {0} does not reproduce its chain digest")]
    BrokenAuthorityChain(u64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditSourceReport {
    pub source: String,
    pub cursor: u64,
    pub head_sequence: u64,
    /// Inclusive `(from, to)` sequences not collected and still pending.
    pub missing: Vec<(u64, u64)>,
    pub retention_gaps: Vec<(u64, u64)>,
    pub divergences: Vec<u64>,
    pub restarts: Vec<(u64, String)>,
    pub reachable: bool,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCollectionReport {
    /// True only when every expected source is complete.
    pub complete: bool,
    pub sources: Vec<AuditSourceReport>,
    /// Expected sources never collected.
    pub missing_sources: Vec<String>,
}

/// Cursor state for every audit source, persisted with [`Self::save`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCollector {
    pub sources: BTreeMap<String, AuditSourceState>,
}

pub fn node_source(node_id: &str) -> String {
    format!("node:{node_id}")
}

pub fn authority_source(cluster_id: &str) -> String {
    format!("authority:{cluster_id}")
}

impl AuditCollector {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Atomically replace `path` so a crash keeps the previous cursors.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(temporary, path)
    }

    /// The `after_sequence` for the next pull from `source`.
    pub fn next_after(&self, source: &str) -> u64 {
        self.sources.get(source).map_or(0, |state| state.cursor)
    }

    pub fn mark_unreachable(&mut self, source: &str) {
        self.sources.entry(source.into()).or_default().reachable = false;
    }

    /// Verify and ingest one node page. `trusted_public_key` comes from the
    /// current authority membership; `None` (unknown, left or revoked) and a
    /// page whose key differs are refused before any state changes.
    pub fn ingest_node_page(
        &mut self,
        page: &ClusterAuditPage,
        trusted_public_key: Option<&str>,
    ) -> Result<usize, AuditCollectionError> {
        let source = node_source(&page.node_id);
        let key = trusted_public_key
            .filter(|key| *key == page.public_key)
            .ok_or_else(|| AuditCollectionError::UntrustedSource(source.clone()))?;
        for event in &page.events {
            if event.sequence == 0 || event.node_id != page.node_id || !verify_event(event, key) {
                return Err(AuditCollectionError::Forged(event.event_id.clone()));
            }
        }
        let state = self.sources.entry(source).or_default();
        let entries = page.events.iter().map(|event| {
            (
                event.sequence,
                Entry {
                    previous_sha256: event.previous_sha256.clone(),
                    event_sha256: event.event_sha256.clone(),
                    incarnation: Some(event.incarnation.clone()),
                },
            )
        });
        Ok(state.ingest(entries, page.head_sequence, page.retained_from))
    }

    /// Verify and ingest one authority page. Every replica serves the same
    /// chain, so pages from different nodes must agree.
    pub fn ingest_authority_page(
        &mut self,
        page: &AuthorityAuditPage,
    ) -> Result<usize, AuditCollectionError> {
        for event in &page.events {
            if event.sequence == 0
                || event.cluster_id != page.cluster_id
                || authority_event_sha256(&event.previous_sha256, event) != event.event_sha256
            {
                return Err(AuditCollectionError::BrokenAuthorityChain(event.sequence));
            }
        }
        let state = self
            .sources
            .entry(authority_source(&page.cluster_id))
            .or_default();
        let entries = page.events.iter().map(|event| {
            (
                event.sequence,
                Entry {
                    previous_sha256: event.previous_sha256.clone(),
                    event_sha256: event.event_sha256.clone(),
                    incarnation: None,
                },
            )
        });
        Ok(state.ingest(entries, page.head_sequence, 1))
    }

    pub fn report(&self, expected_sources: &[String]) -> AuditCollectionReport {
        let sources = self
            .sources
            .iter()
            .map(|(source, state)| state.report(source))
            .collect::<Vec<_>>();
        let missing_sources = expected_sources
            .iter()
            .filter(|source| !self.sources.contains_key(*source))
            .cloned()
            .collect::<Vec<_>>();
        let complete = missing_sources.is_empty()
            && expected_sources.iter().all(|expected| {
                sources
                    .iter()
                    .any(|report| &report.source == expected && report.complete)
            });
        AuditCollectionReport {
            complete,
            sources,
            missing_sources,
        }
    }
}

impl AuditSourceState {
    fn ingest(
        &mut self,
        events: impl Iterator<Item = (u64, Entry)>,
        head_sequence: u64,
        retained_from: u64,
    ) -> usize {
        self.reachable = true;
        if head_sequence < self.cursor && !self.divergences.contains(&head_sequence) {
            // The source lost history it already served: a restore or rollback.
            self.divergences.push(head_sequence);
        }
        self.head_sequence = head_sequence;
        self.retained_from = retained_from;
        let mut accepted = 0;
        for (sequence, entry) in events {
            match self.entries.get(&sequence) {
                Some(existing) if existing == &entry => continue,
                Some(_) => {
                    if !self.divergences.contains(&sequence) {
                        self.divergences.push(sequence);
                    }
                    continue;
                }
                None if sequence <= self.cursor => {
                    // Earlier than the verified cursor and not retained here.
                    continue;
                }
                None => {}
            }
            if let (Some(previous), Some(incarnation)) = (
                self.entries.get(&(sequence - 1)),
                entry.incarnation.as_ref(),
            ) {
                if previous.incarnation.as_ref() != Some(incarnation) {
                    self.restarts.push((sequence, incarnation.clone()));
                }
            }
            self.entries.insert(sequence, entry);
            accepted += 1;
        }
        self.advance();
        accepted
    }

    /// Advance the cursor over verified contiguous entries and explicit
    /// retention floors, checking every chain link it crosses.
    fn advance(&mut self) {
        if self.cursor + 1 < self.retained_from && !self.entries.contains_key(&(self.cursor + 1)) {
            let gap = (self.cursor + 1, self.retained_from - 1);
            if !self.retention_gaps.contains(&gap) {
                self.retention_gaps.push(gap);
            }
            self.cursor = self.retained_from - 1;
        }
        while let Some(next) = self.entries.get(&(self.cursor + 1)) {
            let anchor = if self.cursor == 0 {
                Some(GENESIS_SHA256)
            } else {
                self.entries
                    .get(&self.cursor)
                    .map(|entry| entry.event_sha256.as_str())
            };
            if anchor.is_some_and(|anchor| anchor != next.previous_sha256)
                && !self.divergences.contains(&(self.cursor + 1))
            {
                self.divergences.push(self.cursor + 1);
            }
            self.cursor += 1;
        }
        while self.entries.len() > RECENT_WINDOW {
            let oldest = *self.entries.keys().next().expect("non-empty window");
            if oldest >= self.cursor {
                break;
            }
            self.entries.remove(&oldest);
        }
    }

    fn report(&self, source: &str) -> AuditSourceReport {
        let mut missing = Vec::new();
        let mut from = self.cursor + 1;
        for sequence in self.entries.range(from..).map(|(sequence, _)| *sequence) {
            if sequence > from {
                missing.push((from, sequence - 1));
            }
            from = sequence + 1;
        }
        if from <= self.head_sequence {
            missing.push((from, self.head_sequence));
        }
        let complete = self.reachable
            && missing.is_empty()
            && self.retention_gaps.is_empty()
            && self.divergences.is_empty()
            && self.cursor >= self.head_sequence;
        AuditSourceReport {
            source: source.into(),
            cursor: self.cursor,
            head_sequence: self.head_sequence,
            missing,
            retention_gaps: self.retention_gaps.clone(),
            divergences: self.divergences.clone(),
            restarts: self.restarts.clone(),
            reachable: self.reachable,
            complete,
        }
    }
}

/// Pull every page from one node until its reported head, or mark it
/// unreachable on a transport failure (collector outage or network loss).
pub async fn collect_node(
    client: &mut KernelClient,
    collector: &mut AuditCollector,
    node_id: &str,
    trusted_public_key: Option<&str>,
) -> Result<(), SdkError> {
    loop {
        let after = collector.next_after(&node_source(node_id));
        let page = match client.cluster_audit_events(after, 500).await {
            Ok(page) => page,
            Err(error @ SdkError::Transport(_)) => {
                collector.mark_unreachable(&node_source(node_id));
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let done = page.events.is_empty()
            || page.events.last().map(|e| e.sequence) >= Some(page.head_sequence);
        collector
            .ingest_node_page(&page, trusted_public_key)
            .map_err(|error| SdkError::Kernel(error.to_string()))?;
        if done {
            return Ok(());
        }
    }
}

/// Pull the authority stream to its head through one member.
pub async fn collect_authority(
    client: &mut KernelClient,
    collector: &mut AuditCollector,
    cluster_id: &str,
) -> Result<(), SdkError> {
    loop {
        let after = collector.next_after(&authority_source(cluster_id));
        let page = client.cluster_authority_audit_events(after, 500).await?;
        let done = page.events.is_empty()
            || page.events.last().map(|e| e.sequence) >= Some(page.head_sequence);
        collector
            .ingest_authority_page(&page)
            .map_err(|error| SdkError::Kernel(error.to_string()))?;
        if done {
            return Ok(());
        }
    }
}
