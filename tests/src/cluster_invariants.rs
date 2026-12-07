//! Placement and ownership invariants under concurrent membership change
//! (#316), on the chaos harness's real server processes (#315).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use chrono::Utc;
use kernel::cluster_consensus::{AuthorityCommand, AuthorityResponse};
use starlings_sdk::{AuthoritySigner, ClusterMemberState, ClusterOwnershipState, SdkError};

use crate::cluster_chaos::{client, cluster, exclusive, seeded, Monitor};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn membership_changes_never_grant_ownership_to_a_departed_member() {
    let _lock = exclusive().await;
    let (mut rng, _guard) = seeded("membership_invariants");
    let Some(faults) = cluster(3, 3).await else {
        return;
    };
    let monitor = Monitor::start(faults.as_ref(), &mut rng);
    monitor.wait_for_commits(3, Duration::from_secs(30)).await;
    let principal = faults.principal().clone();
    let departed = faults.nodes()[2].clone();
    let mut operator = client(faults.as_ref(), 1).await;

    // A live voter change and a revocation commit while ownership grants run.
    let signer = {
        let key = principal.key.clone();
        AuthoritySigner::new(
            principal.id.clone(),
            principal.generation,
            None,
            move |payload| key.sign(payload).as_ref().to_vec(),
        )
    };
    let status = operator.cluster_reconfiguration_status().await.unwrap();
    operator
        .propose_cluster_voter_change(
            BTreeSet::from([1, 2]),
            status.voter_set_generation,
            "retire the departing node from voting",
            &principal.cluster_id,
            &signer,
        )
        .await
        .expect("live voter change");
    // A voter removed while leading hands over by election; retry the
    // retryable gap with the same operation id.
    let operation_id = uuid::Uuid::new_v4().to_string();
    let actor = format!("system-node:{}", faults.nodes()[0].application_node_id);
    let deadline = Instant::now() + Duration::from_secs(30);
    let response = loop {
        let attempt = async {
            let member = operator
                .cluster_membership()
                .await?
                .members
                .into_iter()
                .find(|member| member.node_id == departed.application_node_id)
                .expect("departing member");
            operator
                .submit_signed_authority_command(principal.sign(AuthorityCommand::SetMemberState {
                    operation_id: operation_id.clone(),
                    node_id: member.node_id.clone(),
                    state: ClusterMemberState::Revoked,
                    expected_generation: member.generation,
                    actor: actor.clone(),
                    reason: "revoke while grants race".into(),
                    proposed_at: Utc::now(),
                }))
                .await
        };
        match attempt.await {
            Ok(response) => break response,
            Err(SdkError::Wire {
                retryable: true, ..
            }) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(error) => panic!("revoke the departing member: {error}"),
        }
    };
    let AuthorityResponse::MemberUpdated {
        sequence: revoked_at,
        ..
    } = response
    else {
        panic!("revocation did not commit: {response:?}");
    };
    monitor.wait_for_commits(3, Duration::from_secs(30)).await;

    for (sequence, owner) in monitor.acknowledged_owners() {
        assert!(
            owner != departed.application_node_id || sequence < revoked_at,
            "ownership granted to revoked member at {sequence} after revocation at {revoked_at}"
        );
    }
    for ownership in operator
        .cluster_agent_ownerships(None, 1_000)
        .await
        .unwrap()
    {
        assert!(
            ownership.owner_node_id != departed.application_node_id
                || ownership.state != ClusterOwnershipState::Active,
            "revocation left an active lease for {}",
            ownership.agent_id
        );
    }
    let _ = operator.close().await;
    monitor.finish(faults.as_ref()).await;
}
