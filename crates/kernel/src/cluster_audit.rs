//! Globally attributable cluster audit events (#433).
//!
//! Linux analogue: the kernel audit subsystem. `kauditd` stamps each record
//! with a serial number and counts lost records; `auditd` collects them. Each
//! node appends signed, hash-chained events to a durable outbox inside the
//! SQLite transaction of the mutation they describe, so a committed mutation
//! always has its event and a rolled-back one never does. The replicated
//! authority's retained receipts are a second, quorum-ordered stream with
//! authority-term attribution. Collectors (user space, see the SDK) page both
//! streams by cursor and report gaps, divergence and restarts instead of
//! implying completeness.

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::cluster_control::{hex_encode, sha256_hex, NodeIdentity};
use crate::context::SqliteContextManager;
use crate::ContextError;

/// Oldest events beyond this many are pruned; pages report the retained floor
/// so a collector sees an explicit retention gap, never a silent one.
pub const MAX_RETAINED_EVENTS: u64 = if cfg!(test) { 8 } else { 65_536 };
pub const MAX_EVENT_PAGE: usize = 1_000;
const EVENT_DOMAIN: &[u8] = b"Starlings cluster audit event v1";
const AUTHORITY_EVENT_DOMAIN: &[u8] = b"Starlings cluster authority event v1";
/// Chain anchor before the first event of a stream.
pub const GENESIS_SHA256: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// One signed node-local event. The digest covers every field but the digest,
/// signature and redaction flag; the signature covers the digest, so a
/// redacted copy still proves its place in the chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusterAuditEvent {
    /// `<node_id>/<incarnation>/<sequence>`: unique even when a restored
    /// database reuses a sequence number.
    pub event_id: String,
    pub node_id: String,
    pub incarnation: String,
    pub sequence: u64,
    pub kind: String,
    pub subject: String,
    pub tenant_id: Option<String>,
    pub actor: String,
    pub detail: serde_json::Value,
    pub recorded_at: DateTime<Utc>,
    pub previous_sha256: String,
    pub event_sha256: String,
    pub signature_hex: String,
    /// The caller may not read this tenant's event: only identity, chain and
    /// signature remain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redacted: bool,
}

/// One bounded page of a node's outbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusterAuditPage {
    pub node_id: String,
    pub public_key: String,
    pub incarnation: String,
    /// Highest appended sequence.
    pub head_sequence: u64,
    /// Oldest retained sequence; anything earlier was pruned by retention.
    pub retained_from: u64,
    pub events: Vec<ClusterAuditEvent>,
}

/// One quorum-committed authority mutation, derived from its retained receipt
/// in the same state-machine transaction as the mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityAuditEvent {
    /// `<cluster_id>/authority/<sequence>`.
    pub event_id: String,
    pub cluster_id: String,
    pub sequence: u64,
    pub authority_term: u64,
    pub leader_node_id: u64,
    pub log_index: u64,
    pub operation_id: String,
    pub command: String,
    pub principal_id: Option<String>,
    pub tenant_id: Option<String>,
    pub subject: Option<String>,
    pub committed_at: Option<DateTime<Utc>>,
    pub command_sha256: String,
    pub previous_sha256: String,
    pub event_sha256: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityAuditPage {
    pub cluster_id: String,
    pub head_sequence: u64,
    pub events: Vec<AuthorityAuditEvent>,
}

/// Event fields supplied by the mutation that records it. `detail` must not
/// carry secrets, prompts, tool payloads or free-text reasons; record a
/// digest of operator text instead.
pub(crate) struct NewClusterEvent<'a> {
    pub kind: &'a str,
    pub subject: &'a str,
    pub tenant_id: Option<&'a str>,
    pub actor: &'a str,
    pub detail: serde_json::Value,
}

fn storage_error(message: impl Into<String>) -> ContextError {
    ContextError::StorageError(message.into())
}

fn field(payload: &mut Vec<u8>, value: &str) {
    payload.extend_from_slice(&(value.len() as u64).to_be_bytes());
    payload.extend_from_slice(value.as_bytes());
}

/// Recompute the digest of an unredacted event.
pub fn event_sha256(event: &ClusterAuditEvent) -> String {
    let mut payload = EVENT_DOMAIN.to_vec();
    field(&mut payload, &event.node_id);
    field(&mut payload, &event.incarnation);
    payload.extend_from_slice(&event.sequence.to_be_bytes());
    field(&mut payload, &event.kind);
    field(&mut payload, &event.subject);
    match &event.tenant_id {
        Some(tenant) => {
            payload.push(1);
            field(&mut payload, tenant);
        }
        None => payload.push(0),
    }
    field(&mut payload, &event.actor);
    field(&mut payload, &event.detail.to_string());
    field(&mut payload, &event.recorded_at.to_rfc3339());
    field(&mut payload, &event.previous_sha256);
    sha256_hex(&payload)
}

/// The exact bytes the source node signs for an event digest.
pub fn event_signature_payload(event_sha256: &str) -> Vec<u8> {
    let mut payload = EVENT_DOMAIN.to_vec();
    field(&mut payload, event_sha256);
    payload
}

/// Verify one event against the source's trusted node public key: the
/// signature always, the digest whenever the event is not redacted.
pub fn verify_event(event: &ClusterAuditEvent, public_key: &str) -> bool {
    let Some(signature) = crate::cluster_control::hex_decode(&event.signature_hex) else {
        return false;
    };
    event.event_id == format!("{}/{}/{}", event.node_id, event.incarnation, event.sequence)
        && (event.redacted || event_sha256(event) == event.event_sha256)
        && crate::cluster_control::ClusterControl::verify_challenge(
            public_key,
            &event_signature_payload(&event.event_sha256),
            &signature,
        )
}

/// Append one event in the caller's transaction. The node key is read through
/// the same transaction, so signing never re-enters the connection lock.
pub(crate) fn append(
    transaction: &Connection,
    node_id: &str,
    incarnation: &str,
    event: NewClusterEvent<'_>,
) -> Result<u64, ContextError> {
    let last: Option<(i64, String)> = transaction
        .query_row(
            "SELECT sequence, event_sha256 FROM cluster_audit_events
             ORDER BY sequence DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| storage_error(format!("read audit outbox head: {error}")))?;
    let (sequence, previous_sha256) = match last {
        Some((sequence, digest)) => (sequence as u64 + 1, digest),
        None => (1, GENESIS_SHA256.to_string()),
    };
    let mut record = ClusterAuditEvent {
        event_id: format!("{node_id}/{incarnation}/{sequence}"),
        node_id: node_id.into(),
        incarnation: incarnation.into(),
        sequence,
        kind: event.kind.into(),
        subject: event.subject.into(),
        tenant_id: event.tenant_id.map(str::to_string),
        actor: event.actor.into(),
        detail: event.detail,
        recorded_at: Utc::now(),
        previous_sha256,
        event_sha256: String::new(),
        signature_hex: String::new(),
        redacted: false,
    };
    record.event_sha256 = event_sha256(&record);
    let private_key: Vec<u8> = transaction
        .query_row(
            "SELECT private_key FROM cluster_node_identity WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .map_err(|error| storage_error(format!("read node audit key: {error}")))?;
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(&private_key)
        .map_err(|_| storage_error("persisted cluster private key is invalid"))?;
    record.signature_hex = hex_encode(
        pair.sign(&event_signature_payload(&record.event_sha256))
            .as_ref(),
    );
    transaction
        .execute(
            "INSERT INTO cluster_audit_events
             (sequence, incarnation, kind, subject, tenant_id, actor, detail_json,
              recorded_at, previous_sha256, event_sha256, signature_hex)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                sequence as i64,
                record.incarnation,
                record.kind,
                record.subject,
                record.tenant_id,
                record.actor,
                record.detail.to_string(),
                record.recorded_at.to_rfc3339(),
                record.previous_sha256,
                record.event_sha256,
                record.signature_hex,
            ],
        )
        .map_err(|error| storage_error(format!("append audit event: {error}")))?;
    transaction
        .execute(
            "DELETE FROM cluster_audit_events WHERE sequence <= ?1",
            [sequence as i64 - MAX_RETAINED_EVENTS as i64],
        )
        .map_err(|error| storage_error(format!("prune audit outbox: {error}")))?;
    Ok(sequence)
}

/// Bounded page after `after_sequence`. `tenant` is the caller's tenant
/// (`None` for a trusted-system caller); other tenants' events are redacted.
pub(crate) fn page(
    store: &SqliteContextManager,
    identity: &NodeIdentity,
    incarnation: &str,
    after_sequence: u64,
    limit: usize,
    tenant: Option<&str>,
) -> Result<ClusterAuditPage, ContextError> {
    let connection = store
        .conn
        .lock()
        .map_err(|_| storage_error("SQLite connection mutex is poisoned"))?;
    let (head, floor): (Option<i64>, Option<i64>) = connection
        .query_row(
            "SELECT MAX(sequence), MIN(sequence) FROM cluster_audit_events",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| storage_error(format!("read audit outbox bounds: {error}")))?;
    let mut statement = connection
        .prepare(
            "SELECT sequence, incarnation, kind, subject, tenant_id, actor, detail_json,
                    recorded_at, previous_sha256, event_sha256, signature_hex
             FROM cluster_audit_events WHERE sequence > ?1 ORDER BY sequence LIMIT ?2",
        )
        .map_err(|error| storage_error(format!("prepare audit page: {error}")))?;
    let rows = statement
        .query_map(
            params![
                i64::try_from(after_sequence).unwrap_or(i64::MAX),
                limit.clamp(1, MAX_EVENT_PAGE) as i64
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                ))
            },
        )
        .map_err(|error| storage_error(format!("read audit page: {error}")))?;
    let mut events = Vec::new();
    for row in rows {
        let (
            sequence,
            event_incarnation,
            kind,
            subject,
            tenant_id,
            actor,
            detail,
            at,
            prev,
            digest,
            signature,
        ) = row.map_err(|error| storage_error(format!("read audit event: {error}")))?;
        let sequence = sequence as u64;
        let mut event = ClusterAuditEvent {
            event_id: format!("{}/{event_incarnation}/{sequence}", identity.node_id),
            node_id: identity.node_id.clone(),
            incarnation: event_incarnation,
            sequence,
            kind,
            subject,
            tenant_id,
            actor,
            detail: serde_json::from_str(&detail)
                .map_err(|error| storage_error(format!("invalid audit detail: {error}")))?,
            recorded_at: DateTime::parse_from_rfc3339(&at)
                .map_err(|error| storage_error(format!("invalid audit time: {error}")))?
                .with_timezone(&Utc),
            previous_sha256: prev,
            event_sha256: digest,
            signature_hex: signature,
            redacted: false,
        };
        if tenant.is_some() && event.tenant_id.as_deref() != tenant {
            redact(&mut event);
        }
        events.push(event);
    }
    Ok(ClusterAuditPage {
        node_id: identity.node_id.clone(),
        public_key: identity.public_key.clone(),
        incarnation: incarnation.into(),
        head_sequence: head.unwrap_or(0) as u64,
        retained_from: floor.unwrap_or(1) as u64,
        events,
    })
}

fn redact(event: &mut ClusterAuditEvent) {
    event.kind = String::new();
    event.subject = String::new();
    event.tenant_id = None;
    event.actor = String::new();
    event.detail = serde_json::Value::Null;
    event.redacted = true;
}

/// Digest that chains authority events in quorum sequence order. Every
/// replica derives the same chain from its replicated receipts, so two nodes
/// that disagree are visible to a collector.
pub fn authority_event_sha256(previous_sha256: &str, event: &AuthorityAuditEvent) -> String {
    let mut payload = AUTHORITY_EVENT_DOMAIN.to_vec();
    field(&mut payload, previous_sha256);
    field(&mut payload, &event.cluster_id);
    payload.extend_from_slice(&event.sequence.to_be_bytes());
    payload.extend_from_slice(&event.authority_term.to_be_bytes());
    payload.extend_from_slice(&event.leader_node_id.to_be_bytes());
    payload.extend_from_slice(&event.log_index.to_be_bytes());
    field(&mut payload, &event.operation_id);
    field(&mut payload, &event.command_sha256);
    sha256_hex(&payload)
}

/// Redact authority events another tenant may not read. Operation id and
/// command digest stay so the chain remains verifiable.
pub(crate) fn redact_authority(event: &mut AuthorityAuditEvent) {
    event.command = String::new();
    event.principal_id = None;
    event.tenant_id = None;
    event.subject = None;
    event.redacted = true;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::cluster_control::{ClusterControl, NodeAvailability};

    fn open(path: &std::path::Path) -> ClusterControl {
        let store = Arc::new(SqliteContextManager::new_without_storage_lease(path).unwrap());
        ClusterControl::new(store).unwrap()
    }

    fn all(control: &ClusterControl, tenant: Option<&str>) -> ClusterAuditPage {
        control.audit_events(0, MAX_EVENT_PAGE, tenant).unwrap()
    }

    fn assert_chain(page: &ClusterAuditPage) {
        let mut previous = None::<&ClusterAuditEvent>;
        for event in &page.events {
            assert!(verify_event(event, &page.public_key), "{event:?}");
            if let Some(previous) = previous {
                assert_eq!(event.sequence, previous.sequence + 1);
                assert_eq!(event.previous_sha256, previous.event_sha256);
            }
            previous = Some(event);
        }
    }

    #[test]
    fn events_share_the_mutation_commit_and_keep_identity_across_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("node.db");
        let control = open(&path);
        control
            .transition(
                NodeAvailability::Draining,
                0,
                "operator",
                "drain secret-token-123",
            )
            .unwrap();
        assert!(control
            .transition(NodeAvailability::Active, 0, "operator", "stale generation")
            .is_err());
        let first = all(&control, None);
        assert_eq!(
            first.head_sequence, 2,
            "a rejected mutation records no event"
        );
        assert_eq!(first.events[0].kind, "node_started");
        assert_eq!(first.events[0].previous_sha256, GENESIS_SHA256);
        assert_eq!(first.events[1].kind, "node_control");
        assert_eq!(first.events[1].detail["availability"], "draining");
        assert_chain(&first);
        let serialized = serde_json::to_string(&first).unwrap();
        assert!(
            !serialized.contains("secret-token-123"),
            "operator reasons are recorded only as digests"
        );
        let incarnation = control.incarnation().to_string();
        drop(control);

        let restarted = open(&path);
        assert_ne!(restarted.incarnation(), incarnation);
        let second = all(&restarted, None);
        assert_eq!(
            second.events[..2],
            first.events[..2],
            "event ids are stable"
        );
        assert_eq!(second.events[2].kind, "node_started");
        assert_eq!(second.events[2].incarnation, restarted.incarnation());
        assert_eq!(
            second.events[2].event_id,
            format!(
                "{}/{}/3",
                restarted.identity().node_id,
                restarted.incarnation()
            )
        );
        assert_chain(&second);

        let mut forged = second.events[1].clone();
        forged.actor = "someone-else".into();
        assert!(!verify_event(&forged, &second.public_key));
        let other = open(&directory.path().join("other.db"));
        assert!(!verify_event(
            &second.events[1],
            &other.identity().public_key
        ));
    }

    #[test]
    fn retention_prunes_the_oldest_events_and_reports_the_floor() {
        let directory = tempfile::tempdir().unwrap();
        let control = open(&directory.path().join("node.db"));
        for generation in 0..10 {
            let availability = if generation % 2 == 0 {
                NodeAvailability::Draining
            } else {
                NodeAvailability::Active
            };
            control
                .transition(availability, generation, "operator", "cycle")
                .unwrap();
        }
        let page = all(&control, None);
        assert_eq!(page.head_sequence, 11);
        assert_eq!(page.retained_from, 11 - MAX_RETAINED_EVENTS + 1);
        assert_eq!(page.events.len() as u64, MAX_RETAINED_EVENTS);
        assert_chain(&page);
        let tail = control.audit_events(9, 1, None).unwrap();
        assert_eq!(tail.events.len(), 1);
        assert_eq!(tail.events[0].sequence, 10);
    }

    #[tokio::test]
    async fn tenant_pages_redact_other_tenants_without_breaking_the_chain() {
        let kernel = crate::AgentKernelImpl::new().unwrap();
        let owner = kernel.cluster_control.identity().node_id.clone();
        let mut agents = Vec::new();
        for name in ["alpha", "beta"] {
            let tenant = kernel.create_tenant(name).await.unwrap();
            let agent = kernel
                .create_agent_for_tenant(
                    &tenant,
                    crate::AgentConfig {
                        name: name.into(),
                        task: "audit".into(),
                        llm_provider: "stub".into(),
                        permission_profile: "standard".into(),
                        priority: crate::Priority::default(),
                        sandbox_config: None,
                    },
                )
                .await
                .unwrap();
            kernel
                .cluster_control
                .install_agent_mutation_fence(
                    &agent.id.to_string(),
                    "00000000-0000-0000-0000-000000000005",
                    &owner,
                    1,
                    1,
                    1,
                    Utc::now() + chrono::Duration::seconds(60),
                    "system",
                    "credential=sk-live-abc fence",
                )
                .unwrap();
            agents.push((tenant, agent.id.to_string()));
        }
        let system = all(&kernel.cluster_control, None);
        let fences = system
            .events
            .iter()
            .filter(|event| event.kind == "fence_installed")
            .collect::<Vec<_>>();
        assert_eq!(fences.len(), 2);
        assert!(!serde_json::to_string(&system)
            .unwrap()
            .contains("sk-live-abc"));
        let (alpha, alpha_agent) = &agents[0];
        let scoped = all(&kernel.cluster_control, Some(alpha));
        assert_eq!(scoped.events.len(), system.events.len());
        assert_chain(&scoped);
        for event in &scoped.events {
            if event.tenant_id.as_deref() == Some(alpha) {
                assert_eq!(&event.subject, alpha_agent);
            } else {
                assert!(event.redacted);
                assert!(event.subject.is_empty() && event.detail.is_null());
                assert!(!serde_json::to_string(event).unwrap().contains(&agents[1].1));
            }
        }
    }
}
