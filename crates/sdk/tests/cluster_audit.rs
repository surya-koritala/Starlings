//! Durable cluster audit collection: cursors, gaps, divergence and authenticity
//! against real node outboxes (#433). Set STARLINGS_AUDIT_ARTIFACT_DIR to keep
//! the complete and intentionally incomplete collection reports.

use std::path::Path;
use std::sync::Arc;

use kernel::cluster_control::{ClusterControl, NodeAvailability};
use kernel::context::SqliteContextManager;
use kernel::syscall_server::SyscallServer;
use kernel::AgentKernelImpl;
use starlings_sdk::cluster_audit::{
    collect_node, node_source, AuditCollectionError, AuditCollectionReport, AuditCollector,
};
use starlings_sdk::KernelClient;

fn open(path: &Path) -> ClusterControl {
    ClusterControl::new(Arc::new(SqliteContextManager::new(path).unwrap())).unwrap()
}

fn transitions(control: &ClusterControl, count: u64) {
    let start = control.status().unwrap().generation;
    for generation in start..start + count {
        let availability = if generation % 2 == 0 {
            NodeAvailability::Draining
        } else {
            NodeAvailability::Active
        };
        control
            .transition(availability, generation, "operator", "audit fixture")
            .unwrap();
    }
}

fn collect_all(control: &ClusterControl, collector: &mut AuditCollector) {
    let page = control
        .audit_events(
            collector.next_after(&node_source(&control.identity().node_id)),
            1_000,
            None,
        )
        .unwrap();
    collector
        .ingest_node_page(&page, Some(&control.identity().public_key))
        .unwrap();
}

fn keep_artifact(name: &str, report: &AuditCollectionReport) {
    if let Some(directory) = std::env::var_os("STARLINGS_AUDIT_ARTIFACT_DIR") {
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            Path::new(&directory).join(name),
            serde_json::to_vec_pretty(report).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn duplicate_and_reordered_delivery_converge_to_a_complete_history() {
    let directory = tempfile::tempdir().unwrap();
    let control = open(&directory.path().join("node.db"));
    transitions(&control, 4);
    let key = control.identity().public_key.clone();
    let source = node_source(&control.identity().node_id);
    let late = control.audit_events(2, 3, None).unwrap();
    let early = control.audit_events(0, 2, None).unwrap();
    let mut collector = AuditCollector::default();

    assert_eq!(collector.ingest_node_page(&late, Some(&key)).unwrap(), 3);
    let report = collector.report(std::slice::from_ref(&source));
    assert!(!report.complete, "a reordered page leaves a reported gap");
    assert_eq!(report.sources[0].missing, vec![(1, 2)]);

    assert_eq!(collector.ingest_node_page(&early, Some(&key)).unwrap(), 2);
    assert_eq!(collector.ingest_node_page(&late, Some(&key)).unwrap(), 0);
    let report = collector.report(std::slice::from_ref(&source));
    assert!(report.complete, "{report:?}");
    assert_eq!(report.sources[0].cursor, 5);
    keep_artifact("complete-history.json", &report);
}

#[test]
fn forged_untrusted_and_revoked_sources_fail_closed() {
    let directory = tempfile::tempdir().unwrap();
    let control = open(&directory.path().join("node.db"));
    let other = open(&directory.path().join("other.db"));
    transitions(&control, 2);
    let key = control.identity().public_key.clone();
    let page = control.audit_events(0, 100, None).unwrap();
    let mut collector = AuditCollector::default();

    let mut forged = page.clone();
    forged.events[1].actor = "attacker".into();
    assert_eq!(
        collector.ingest_node_page(&forged, Some(&key)),
        Err(AuditCollectionError::Forged(
            forged.events[1].event_id.clone()
        ))
    );
    let mut swapped = page.clone();
    swapped.public_key.clone_from(&other.identity().public_key);
    assert!(matches!(
        collector.ingest_node_page(&swapped, Some(&key)),
        Err(AuditCollectionError::UntrustedSource(_))
    ));
    assert!(matches!(
        collector.ingest_node_page(&page, None),
        Err(AuditCollectionError::UntrustedSource(_))
    ));
    assert!(matches!(
        collector.ingest_node_page(&page, Some(&other.identity().public_key)),
        Err(AuditCollectionError::UntrustedSource(_))
    ));
    assert!(collector.sources.is_empty(), "refused pages change nothing");
}

#[test]
fn restart_restore_and_outage_are_reported_instead_of_completeness() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("node.db");
    let state = directory.path().join("collector.json");
    let backup = directory.path().join("node-backup.db");
    let (node_id, key) = {
        let control = open(&database);
        transitions(&control, 2);
        let mut collector = AuditCollector::default();
        collect_all(&control, &mut collector);
        collector.save(&state).unwrap();
        (
            control.identity().node_id.clone(),
            control.identity().public_key.clone(),
        )
    };
    std::fs::copy(&database, &backup).unwrap();
    let source = node_source(&node_id);

    {
        let control = open(&database);
        transitions(&control, 1);
        let mut collector = AuditCollector::load(&state).unwrap();
        assert_eq!(
            collector.next_after(&source),
            3,
            "the cursor survives a collector restart"
        );
        collect_all(&control, &mut collector);
        let report = collector.report(std::slice::from_ref(&source));
        assert!(report.complete, "{report:?}");
        assert_eq!(report.sources[0].restarts.len(), 1);
        assert_eq!(report.sources[0].restarts[0].0, 4);
        collector.save(&state).unwrap();
    }

    // Restoring the older database reuses sequence numbers under a new
    // incarnation; the collector reports divergence instead of merging it.
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", database.display()));
    }
    std::fs::copy(&backup, &database).unwrap();
    let restored = open(&database);
    transitions(&restored, 2);
    let mut collector = AuditCollector::load(&state).unwrap();
    collect_all(&restored, &mut collector);
    let other = "node:00000000-0000-0000-0000-00000000beef".to_string();
    collector.mark_unreachable(&other);
    let report = collector.report(&[source.clone(), other.clone()]);
    assert!(!report.complete);
    let node = report
        .sources
        .iter()
        .find(|report| report.source == source)
        .unwrap();
    assert!(!node.divergences.is_empty(), "{node:?}");
    let unreachable = report
        .sources
        .iter()
        .find(|report| report.source == other)
        .unwrap();
    assert!(!unreachable.reachable && !unreachable.complete);
    assert_eq!(restored.identity().public_key, key);
    keep_artifact("incomplete-history.json", &report);
}

#[tokio::test]
async fn wire_collection_pages_the_live_outbox_to_its_head() {
    let kernel = Arc::new(AgentKernelImpl::new().unwrap());
    transitions(&kernel.cluster_control, 3);
    let server = SyscallServer::bind(kernel.clone(), "127.0.0.1:0")
        .await
        .unwrap()
        .with_auth_token("audit-collector");
    let address = server.local_addr().unwrap().to_string();
    let task = tokio::spawn(server.serve());
    let mut client = KernelClient::connect(&address).await.unwrap();
    client.authenticate("audit-collector").await.unwrap();
    let identity = kernel.cluster_control.identity().clone();
    let mut collector = AuditCollector::default();
    collect_node(
        &mut client,
        &mut collector,
        &identity.node_id,
        Some(&identity.public_key),
    )
    .await
    .unwrap();
    let report = collector.report(&[node_source(&identity.node_id)]);
    assert!(report.complete, "{report:?}");
    assert_eq!(report.sources[0].cursor, 4);
    client.close().await.unwrap();
    task.abort();
}
