//! Quorum-allocated immutable agent identity.
//!
//! A managed agent's UUID, tenant, creating principal and exact creation
//! request digest are committed by a majority before any destination creates a
//! local row. The record is never removed: aborted and retired identities stay
//! as tombstones so a UUID cannot be allocated twice. The destination's local
//! SQLite row and this replicated record remain two databases; publication is a
//! verified, reconcilable step, not a distributed atomic transaction.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const CREATION_SPEC_DOMAIN: &[u8] = b"Starlings agent creation spec v1";
const CREATION_RECEIPT_DOMAIN: &[u8] = b"Starlings agent creation receipt v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentIdentityState {
    /// Allocated and leased to one destination; no work is granted yet.
    Reserved,
    /// The destination returned a verified creation receipt.
    Active,
    /// Creation was abandoned before publication. Permanent tombstone.
    Aborted,
    /// The published agent was deleted. Permanent tombstone.
    Retired,
}

/// Destination-signed evidence that it created exactly the reserved agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentCreationReceipt {
    pub node_id: String,
    pub signature_hex: String,
}

/// Replicated, immutable identity binding for one managed agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterAgentIdentity {
    pub agent_id: String,
    /// `None` is the untenanted (system) scope.
    pub tenant_id: Option<String>,
    pub creator_principal_id: String,
    pub operation_id: String,
    pub creation_sha256: String,
    pub owner_node_id: String,
    pub reservation_fencing_token: u64,
    pub state: AgentIdentityState,
    pub reserved_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub creation_receipt: Option<AgentCreationReceipt>,
}

fn append(payload: &mut Vec<u8>, value: &[u8]) {
    payload.extend_from_slice(&(value.len() as u64).to_be_bytes());
    payload.extend_from_slice(value);
}

/// Digest of the exact creation request a destination must reproduce. The
/// tenant is part of the digest so a request cannot be replayed into another
/// tenant's scope.
pub fn agent_creation_sha256(
    tenant_id: Option<&str>,
    name: &str,
    task: &str,
    provider: &str,
    profile: &str,
    priority: u8,
) -> String {
    let mut payload = CREATION_SPEC_DOMAIN.to_vec();
    for value in [tenant_id.unwrap_or(""), name, task, provider, profile] {
        append(&mut payload, value.as_bytes());
    }
    payload.push(priority);
    crate::cluster_control::sha256_hex(&payload)
}

/// Bytes a destination signs with its durable node identity after it created
/// the reserved agent.
pub fn agent_creation_receipt_payload(
    cluster_id: &str,
    agent_id: &str,
    tenant_id: Option<&str>,
    creation_sha256: &str,
    node_id: &str,
) -> Vec<u8> {
    let mut payload = CREATION_RECEIPT_DOMAIN.to_vec();
    for value in [
        cluster_id,
        agent_id,
        tenant_id.unwrap_or(""),
        creation_sha256,
        node_id,
    ] {
        append(&mut payload, value.as_bytes());
    }
    payload
}

/// Local tenant label of an identity scope.
pub fn local_tenant(tenant_id: Option<&str>) -> &str {
    tenant_id.unwrap_or(crate::context::DEFAULT_TENANT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_digest_binds_tenant_and_every_request_field() {
        let base = agent_creation_sha256(Some("t"), "n", "task", "stub", "standard", 3);
        assert_eq!(
            base,
            agent_creation_sha256(Some("t"), "n", "task", "stub", "standard", 3)
        );
        for other in [
            agent_creation_sha256(None, "n", "task", "stub", "standard", 3),
            agent_creation_sha256(Some("u"), "n", "task", "stub", "standard", 3),
            agent_creation_sha256(Some("t"), "n2", "task", "stub", "standard", 3),
            agent_creation_sha256(Some("t"), "n", "task2", "stub", "standard", 3),
            agent_creation_sha256(Some("t"), "n", "task", "other", "standard", 3),
            agent_creation_sha256(Some("t"), "n", "task", "stub", "restricted", 3),
            agent_creation_sha256(Some("t"), "n", "task", "stub", "standard", 4),
            agent_creation_sha256(Some("t"), "ntask", "", "stub", "standard", 3),
        ] {
            assert_ne!(base, other);
        }
    }
}
