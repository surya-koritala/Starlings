//! Actual shipped CLI formation, secure endpoint selection and receipt replay.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use kernel::auth::Role;
use kernel::syscall_server::{Syscall, SyscallReply, SyscallServer};
use kernel::AgentKernelImpl;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair, KeyUsagePurpose};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use uuid::Uuid;

const TOKEN: &str = "offline-cluster-operator-fixture";

struct Server {
    address: String,
    hostname: String,
    kernel: Arc<AgentKernelImpl>,
    task: tokio::task::JoinHandle<Result<(), std::io::Error>>,
    reload: Option<kernel::syscall_server::TlsReloadHandle>,
    fingerprint: Option<String>,
    principal: Option<(String, String, std::path::PathBuf)>,
}

fn ca() -> CertifiedIssuer<'static, KeyPair> {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
    ];
    CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
}

fn certificate_config(
    ca: &CertifiedIssuer<'static, KeyPair>,
    hostname: &str,
) -> (rustls::ServerConfig, String) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let key = KeyPair::generate().unwrap();
    let certificate = CertificateParams::new(vec![hostname.into()])
        .unwrap()
        .signed_by(&key, ca)
        .unwrap();
    let fingerprint = ring::digest::digest(&ring::digest::SHA256, certificate.der().as_ref())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
    (config, fingerprint)
}

fn tls_config(ca: &CertifiedIssuer<'static, KeyPair>, hostname: &str) -> rustls::ServerConfig {
    certificate_config(ca, hostname).0
}

impl Server {
    async fn start(
        path: &std::path::Path,
        hostname: &str,
        ca: &CertifiedIssuer<'static, KeyPair>,
    ) -> Self {
        let kernel = Arc::new(AgentKernelImpl::with_db_path(path).unwrap());
        let (config, fingerprint) = certificate_config(ca, hostname);
        let server = SyscallServer::bind_tls(kernel.clone(), "127.0.0.1:0", config)
            .await
            .unwrap()
            .with_auth_token(TOKEN);
        let address = server.local_addr().unwrap().to_string();
        let reload = server.tls_reload_handle();
        Self {
            address,
            hostname: hostname.into(),
            kernel,
            task: tokio::spawn(server.serve()),
            reload,
            fingerprint: Some(fingerprint),
            principal: None,
        }
    }

    async fn close(self) {
        let weak = Arc::downgrade(&self.kernel);
        self.task.abort();
        let stopped = tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .unwrap();
        assert!(
            stopped.err().is_some_and(|error| error.is_cancelled()),
            "fixture listener must remain live until stopped"
        );
        drop(self.kernel);
        tokio::time::timeout(Duration::from_secs(5), async {
            while weak.upgrade().is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("all listener handlers must release their kernel refs");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_real_mutation_reply_is_replayed_after_server_restart_without_a_second_audit_row() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ambiguous.db");
    let kernel = Arc::new(AgentKernelImpl::with_db_path(&path).unwrap());
    let server = SyscallServer::bind(kernel.clone(), "127.0.0.1:0")
        .await
        .unwrap()
        .with_auth_token(TOKEN);
    let backend = server.local_addr().unwrap().to_string();
    let task = tokio::spawn(server.serve());
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap().to_string();
    let target = backend.clone();
    let proxy_task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(15), async {
            let (front, _) = proxy.accept().await.unwrap();
            let back = TcpStream::connect(target).await.unwrap();
            let (front_read, mut front_write) = front.into_split();
            let (back_read, mut back_write) = back.into_split();
            let mut front_read = BufReader::new(front_read);
            let mut back_read = BufReader::new(back_read);
            loop {
                let mut request = String::new();
                assert!(front_read.read_line(&mut request).await.unwrap() > 0);
                let mutation = matches!(
                    serde_json::from_str::<Syscall>(&request).unwrap(),
                    Syscall::SetNodeAvailability { .. }
                );
                back_write.write_all(request.as_bytes()).await.unwrap();
                let mut response = String::new();
                assert!(back_read.read_line(&mut response).await.unwrap() > 0);
                if mutation {
                    assert!(matches!(
                        serde_json::from_str::<SyscallReply>(&response).unwrap(),
                        SyscallReply::NodeControlUpdated { .. }
                    ));
                    front_write.shutdown().await.unwrap();
                    break;
                }
                front_write.write_all(response.as_bytes()).await.unwrap();
            }
        })
        .await
        .expect("bounded response-loss proxy");
    });
    let id = Uuid::new_v4().to_string();
    let write = args(&[
        "cluster",
        "node-availability",
        "draining",
        "lost committed reply",
        "--generation",
        "0",
        "--operation-id",
        &id,
    ]);
    let lost = binary(&address, TOKEN, None, None, &write).await;
    assert!(!lost.success);
    assert!(lost.stdout.is_empty());
    assert!(String::from_utf8_lossy(&lost.stderr).contains(&id));
    proxy_task.await.unwrap();
    let audit = binary(
        &backend,
        TOKEN,
        None,
        None,
        &args(&["node-control-audit", "10"]),
    )
    .await;
    assert!(audit.success);
    assert_eq!(
        serde_json::from_slice::<Value>(&audit.stdout)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let original = Server {
        address: backend,
        hostname: String::new(),
        kernel,
        task,
        reload: None,
        fingerprint: None,
        principal: None,
    };
    original.close().await;
    let kernel = Arc::new(AgentKernelImpl::with_db_path(&path).unwrap());
    let server = SyscallServer::bind(kernel.clone(), "127.0.0.1:0")
        .await
        .unwrap()
        .with_auth_token(TOKEN);
    let address = server.local_addr().unwrap().to_string();
    let task = tokio::spawn(server.serve());
    let replayed = binary(&address, TOKEN, None, None, &write).await;
    assert!(
        replayed.success,
        "{}",
        String::from_utf8_lossy(&replayed.stderr)
    );
    let record: Value = serde_json::from_slice(&replayed.stdout).unwrap();
    assert_eq!(record["operation_id"], id);
    assert_eq!(record["record"]["generation"], 1);
    let audit = binary(
        &address,
        TOKEN,
        None,
        None,
        &args(&["node-control-audit", "10"]),
    )
    .await;
    assert!(audit.success);
    assert_eq!(
        serde_json::from_slice::<Value>(&audit.stdout)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Server {
        address,
        hostname: String::new(),
        kernel,
        task,
        reload: None,
        fingerprint: None,
        principal: None,
    }
    .close()
    .await;
    root.close().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_cli_distinguishes_identity_change_and_never_registers_the_changed_node() {
    let root = tempfile::tempdir().unwrap();
    let issuer = ca();
    let ca_path = root.path().join("ca.pem");
    std::fs::write(&ca_path, issuer.pem()).unwrap();
    let authority = Server::start(
        &root.path().join("authority.db"),
        "authority.starlings.test",
        &issuer,
    )
    .await;
    let old = Arc::new(AgentKernelImpl::with_db_path(&root.path().join("old.db")).unwrap());
    let changed = Arc::new(AgentKernelImpl::with_db_path(&root.path().join("changed.db")).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node_addr = listener.local_addr().unwrap().to_string();
    let config = tls_config(&issuer, "changing.starlings.test");
    let node_task = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(15), async {
            let (socket, _) = listener.accept().await.unwrap();
            let socket = tokio_rustls::TlsAcceptor::from(Arc::new(config))
                .accept(socket)
                .await
                .unwrap();
            let (read, mut write) = tokio::io::split(socket);
            let mut read = BufReader::new(read);
            let mut authenticated = false;
            loop {
                let mut frame = String::new();
                if read.read_line(&mut frame).await.unwrap() == 0 {
                    break;
                }
                let call: Syscall = serde_json::from_str(&frame).unwrap();
                let reply = match call {
                    Syscall::Authenticate { token } => {
                        assert_eq!(token, TOKEN);
                        authenticated = true;
                        SyscallReply::Authenticated
                    }
                    Syscall::Hello { .. } => kernel::syscall_server::dispatch(&old, call).await,
                    Syscall::NodeInfo => {
                        assert!(authenticated);
                        kernel::syscall_server::dispatch(&old, call).await
                    }
                    Syscall::ProveNodeIdentity { .. } => {
                        assert!(authenticated);
                        kernel::syscall_server::dispatch(&changed, call).await
                    }
                    _ => panic!("unexpected node mutation during identity-change fixture"),
                };
                let mut reply = serde_json::to_vec(&reply).unwrap();
                reply.push(b'\n');
                write.write_all(&reply).await.unwrap();
            }
            write.shutdown().await.unwrap();
        })
        .await
        .expect("bounded identity-change endpoint");
    });
    let denied = binary(
        &authority.address,
        TOKEN,
        Some(&ca_path),
        Some(&authority.hostname),
        &args(&[
            "cluster",
            "join",
            "--authority",
            &authority.address,
            "--node",
            &node_addr,
            "--node-server-name",
            "changing.starlings.test",
            "--reason",
            "identity changes must fail closed",
        ]),
    )
    .await;
    assert!(!denied.success);
    assert!(denied.stdout.is_empty());
    assert!(String::from_utf8_lossy(&denied.stderr)
        .contains("node identity changed while completing cluster admission"));
    node_task.await.unwrap();
    let membership = run(&authority, &ca_path, &args(&["cluster", "members"])).await;
    assert!(membership["members"].as_array().unwrap().is_empty());
    authority.close().await;
    root.close().unwrap();
}

struct Output {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn binary(
    address: &str,
    token: &str,
    ca: Option<&std::path::Path>,
    name: Option<&str>,
    args: &[String],
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_starlingsctl"));
    command
        .args(["--addr", address, "--token", token])
        .args(args)
        .env_remove("STARLINGS_SERVER_TOKEN")
        .env_remove("AGENT_SERVER_TOKEN")
        .env_remove("STARLINGS_ADDR")
        .env_remove("AGENTOS_ADDR")
        .env_remove("STARLINGS_TLS_CA")
        .env_remove("AGENTOS_TLS_CA")
        .env_remove("STARLINGS_TLS_SERVER_NAME")
        .env_remove("AGENTOS_TLS_SERVER_NAME")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(ca) = ca {
        command.env("STARLINGS_TLS_CA", ca);
    }
    if let Some(name) = name {
        command.env("STARLINGS_TLS_SERVER_NAME", name);
    }
    let mut child = command.spawn().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        let mut stdout = stdout.take(1024 * 1024 + 1);
        let mut stderr = stderr.take(1024 * 1024 + 1);
        let mut out = Vec::new();
        let mut err = Vec::new();
        let (status, captured_out, captured_err) = tokio::join!(
            child.wait(),
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err)
        );
        captured_out.unwrap();
        captured_err.unwrap();
        let status = status.unwrap();
        assert!(
            out.len() <= 1024 * 1024 && err.len() <= 1024 * 1024,
            "bounded CLI output"
        );
        Output {
            success: status.success(),
            stdout: out,
            stderr: err,
        }
    })
    .await;
    match result {
        Ok(output) => output,
        Err(_) => {
            child.start_kill().unwrap();
            tokio::time::timeout(Duration::from_secs(5), child.wait())
                .await
                .expect("bounded killed process reclamation")
                .unwrap();
            panic!("starlingsctl exceeded its bounded fixture deadline");
        }
    }
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

async fn replicated_authority(
    root: &std::path::Path,
    server: &mut Server,
    issuer: &CertifiedIssuer<'static, KeyPair>,
) -> kernel::cluster_runtime::ClusterRaftRuntime {
    use kernel::cluster_runtime::{start_configured_cluster_runtime, ClusterRaftTls};
    use kernel::config::{ClusterRaftConfig, ClusterRaftMemberConfig};
    use rcgen::ExtendedKeyUsagePurpose;
    use ring::signature::KeyPair as _;
    let document =
        ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let principal_key = ring::signature::Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap();
    let principal_id = Uuid::new_v4().to_string();
    let principal_path = root.join("operator-principal.pk8");
    kernel::config::write_owner_only_atomic(&principal_path, document.as_ref()).unwrap();
    let principal = kernel::cluster_principal::AuthorityPrincipal {
        principal_id: principal_id.clone(),
        public_key: principal_key
            .public_key()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        kind: kernel::cluster_principal::AuthorityPrincipalKind::Operator,
        tenant_id: None,
        allowed_command_classes: [
            kernel::cluster_principal::AuthorityCommandClass::Membership,
            kernel::cluster_principal::AuthorityCommandClass::Ownership,
            kernel::cluster_principal::AuthorityCommandClass::PrincipalAdmin,
            kernel::cluster_principal::AuthorityCommandClass::TransportAdmin,
        ]
        .into_iter()
        .collect(),
        generation: 1,
        revoked: false,
        expires_at: None,
    };
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserved.local_addr().unwrap();
    drop(reserved);
    let hostname = "raft-authority.starlings.test";
    let server_key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec![hostname.into()]).unwrap();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let certificate = params.signed_by(&server_key, issuer).unwrap();
    let client_key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::default();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let client = params.signed_by(&client_key, issuer).unwrap();
    let tls = ClusterRaftTls::from_pem(
        certificate.pem().as_bytes(),
        server_key.serialize_pem().as_bytes(),
        client.pem().as_bytes(),
        client_key.serialize_pem().as_bytes(),
        issuer.pem().as_bytes(),
    )
    .unwrap();
    let server_cert = root.join("raft-server.pem");
    let server_private = root.join("raft-server-key.pem");
    let client_cert = root.join("raft-client.pem");
    let client_private = root.join("raft-client-key.pem");
    let peer_ca = root.join("raft-ca.pem");
    for (path, material) in [
        (&server_cert, certificate.pem()),
        (&server_private, server_key.serialize_pem()),
        (&client_cert, client.pem()),
        (&client_private, client_key.serialize_pem()),
        (&peer_ca, issuer.pem()),
    ] {
        kernel::config::write_owner_only_atomic(path, material.as_bytes()).unwrap();
    }
    let identity = server.kernel.cluster_control.identity();
    let authority_cluster_id = Uuid::new_v4().to_string();
    let config = ClusterRaftConfig {
        enabled: true,
        bootstrap: true,
        node_id: 1,
        authority_cluster_id: authority_cluster_id.clone(),
        authority_genesis_principals: vec![principal],
        destination_authority: Some(kernel::config::DestinationAuthorityMode::OnlineQuorum),
        listen_addr: address.to_string(),
        cluster_name: "offline-cli-certificate-proof".into(),
        members: vec![ClusterRaftMemberConfig {
            node_id: 1,
            application_node_id: identity.node_id.clone(),
            application_endpoint: server.address.clone(),
            application_tls_server_certificate_sha256: server.fingerprint.clone(),
            endpoint: address.to_string(),
            server_name: hostname.into(),
            tls_certificate_sha256: tls.server_certificate_sha256().into(),
            tls_certificate_sha256_overlap: Vec::new(),
            tls_client_certificate_sha256: tls.client_certificate_sha256().into(),
            tls_client_certificate_sha256_overlap: Vec::new(),
            identity_public_key: identity.public_key.clone(),
        }],
        server_certificate_path: Some(server_cert),
        server_private_key_path: Some(server_private),
        client_certificate_path: Some(client_cert),
        client_private_key_path: Some(client_private),
        peer_ca_path: Some(peer_ca),
        heartbeat_interval_ms: 50,
        election_timeout_min_ms: 200,
        election_timeout_max_ms: 400,
        ..Default::default()
    };
    let runtime = tokio::time::timeout(
        Duration::from_secs(15),
        start_configured_cluster_runtime(server.kernel.context_manager.clone(), &config),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    server
        .kernel
        .install_cluster_authority(runtime.authority_handle())
        .unwrap();
    server.principal = Some((authority_cluster_id, principal_id, principal_path));
    runtime
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_cli_drives_certificate_prepare_abort_activate_and_finalize_on_live_replicated_authority(
) {
    let root = tempfile::tempdir().unwrap();
    let issuer = ca();
    let ca_path = root.path().join("ca.pem");
    std::fs::write(&ca_path, issuer.pem()).unwrap();
    let mut authority = Server::start(
        &root.path().join("authority.db"),
        "authority.starlings.test",
        &issuer,
    )
    .await;
    let node = Server::start(
        &root.path().join("workload.db"),
        "workload.starlings.test",
        &issuer,
    )
    .await;
    let runtime = replicated_authority(root.path(), &mut authority, &issuer).await;
    let before_denial = runtime
        .authority_handle()
        .linearizable_view()
        .await
        .unwrap();
    let (_, principal_id, principal_path) = authority.principal.as_ref().unwrap();
    let wrong_cluster = binary(
        &authority.address,
        TOKEN,
        Some(&ca_path),
        Some(&authority.hostname),
        &args(&[
            "cluster",
            "join",
            "--authority",
            &authority.address,
            "--node",
            &node.address,
            "--node-server-name",
            &node.hostname,
            "--reason",
            "explicit cluster identity refusal",
            "--principal-id",
            principal_id,
            "--principal-generation",
            "1",
            "--principal-key",
            principal_path.to_str().unwrap(),
            "--principal-cluster-id",
            &Uuid::new_v4().to_string(),
        ]),
    )
    .await;
    assert!(!wrong_cluster.success);
    assert!(String::from_utf8_lossy(&wrong_cluster.stderr)
        .contains("authority cluster does not match the explicit principal signing profile"));
    let denied = binary(
        &authority.address,
        TOKEN,
        Some(&ca_path),
        Some(&authority.hostname),
        &args(&[
            "cluster",
            "join",
            "--authority",
            &authority.address,
            "--node",
            &node.address,
            "--node-server-name",
            &node.hostname,
            "--reason",
            "node-token-only must fail closed",
        ]),
    )
    .await;
    assert!(!denied.success);
    assert!(String::from_utf8_lossy(&denied.stderr)
        .contains(&kernel::cluster_principal::PrincipalProofError::Missing.to_string()));
    let after_denial = runtime
        .authority_handle()
        .linearizable_view()
        .await
        .unwrap();
    assert_eq!(
        after_denial.membership.members,
        before_denial.membership.members
    );
    assert_eq!(
        after_denial.membership.generation,
        before_denial.membership.generation
    );
    assert_eq!(
        after_denial.membership_audit,
        before_denial.membership_audit
    );
    assert!(after_denial.principal_audit.is_empty());
    let admitted = run(
        &authority,
        &ca_path,
        &args(&[
            "cluster",
            "join",
            "--authority",
            &authority.address,
            "--node",
            &node.address,
            "--node-server-name",
            &node.hostname,
            "--reason",
            "certificate fixture membership",
        ]),
    )
    .await;
    let node_id = admitted["record"]["member"]["node_id"].as_str().unwrap();
    let generation = admitted["record"]["member"]["generation"]
        .as_u64()
        .unwrap()
        .to_string();
    let (_, candidate_fingerprint) = certificate_config(&issuer, &node.hostname);
    let first_id = Uuid::new_v4().to_string();
    let prepare = args(&[
        "cluster",
        "cert-prepare",
        "--authority",
        &authority.address,
        "--node",
        &node.address,
        "--node-server-name",
        &node.hostname,
        "--candidate-fingerprint",
        &candidate_fingerprint,
        "--generation",
        &generation,
        "--prepare-ttl",
        "30",
        "--minimum-overlap",
        "5",
        "--reason",
        "staged candidate proof",
        "--operation-id",
        &first_id,
    ]);
    let prepared = run(&authority, &ca_path, &prepare).await;
    assert_eq!(prepared["record"]["rollout"]["phase"], "prepared");
    assert_eq!(run(&authority, &ca_path, &prepare).await, prepared);
    let generation = prepared["record"]["member"]["generation"]
        .as_u64()
        .unwrap()
        .to_string();
    let abort_id = Uuid::new_v4().to_string();
    let abort = args(&[
        "cluster",
        "cert-abort",
        node_id,
        "--generation",
        &generation,
        "--reason",
        "candidate abort proof",
        "--operation-id",
        &abort_id,
    ]);
    let aborted = run(&authority, &ca_path, &abort).await;
    assert_eq!(aborted["record"].as_object().unwrap().len(), 1);
    let after_abort = run(&authority, &ca_path, &args(&["cluster", "members"])).await;
    assert!(after_abort
        .get("certificate_rollouts")
        .is_none_or(|rollouts| rollouts.as_array().unwrap().is_empty()));
    assert_eq!(run(&authority, &ca_path, &abort).await, aborted);
    let previous_candidate = candidate_fingerprint;
    let (candidate_config, candidate_fingerprint) = certificate_config(&issuer, &node.hostname);
    assert_ne!(
        candidate_fingerprint, previous_candidate,
        "an aborted leaf remains in the immutable rollout history"
    );
    let generation = aborted["record"]["member"]["generation"]
        .as_u64()
        .unwrap()
        .to_string();
    let second_id = Uuid::new_v4().to_string();
    let prepare = args(&[
        "cluster",
        "cert-prepare",
        "--authority",
        &authority.address,
        "--node",
        &node.address,
        "--node-server-name",
        &node.hostname,
        "--candidate-fingerprint",
        &candidate_fingerprint,
        "--generation",
        &generation,
        "--prepare-ttl",
        "30",
        "--minimum-overlap",
        "5",
        "--reason",
        "fresh candidate proof",
        "--operation-id",
        &second_id,
    ]);
    let prepared = run(&authority, &ca_path, &prepare).await;
    node.reload
        .as_ref()
        .unwrap()
        .reload(candidate_config)
        .unwrap();
    let generation = prepared["record"]["member"]["generation"]
        .as_u64()
        .unwrap()
        .to_string();
    let activate_id = Uuid::new_v4().to_string();
    let activate = args(&[
        "cluster",
        "cert-activate",
        "--authority",
        &authority.address,
        "--node",
        &node.address,
        "--node-server-name",
        &node.hostname,
        "--generation",
        &generation,
        "--reason",
        "verified candidate activation",
        "--operation-id",
        &activate_id,
    ]);
    let activated = run(&authority, &ca_path, &activate).await;
    assert_eq!(
        activated["record"]["member"]["tls_server_certificate_fingerprint"],
        candidate_fingerprint
    );
    assert_eq!(run(&authority, &ca_path, &activate).await, activated);
    let membership = run(&authority, &ca_path, &args(&["cluster", "members"])).await;
    let rollout = membership["certificate_rollouts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rollout| rollout["node_id"] == node_id)
        .unwrap();
    assert_eq!(rollout["phase"], "activated");
    let deadline =
        chrono::DateTime::parse_from_rfc3339(rollout["retire_previous_after"].as_str().unwrap())
            .unwrap()
            .with_timezone(&Utc);
    let remaining =
        (deadline - Utc::now()).to_std().unwrap_or_default() + Duration::from_millis(500);
    assert!(
        remaining <= Duration::from_secs(8),
        "real minimum overlap remains bounded"
    );
    tokio::time::sleep(remaining).await;
    let generation = activated["record"]["member"]["generation"]
        .as_u64()
        .unwrap()
        .to_string();
    let finalize_id = Uuid::new_v4().to_string();
    let finalize = args(&[
        "cluster",
        "cert-finalize",
        node_id,
        "--generation",
        &generation,
        "--reason",
        "expired overlap finalized",
        "--operation-id",
        &finalize_id,
    ]);
    let finalized = run(&authority, &ca_path, &finalize).await;
    assert_eq!(finalized["record"].as_object().unwrap().len(), 1);
    let after_finalize = run(&authority, &ca_path, &args(&["cluster", "members"])).await;
    assert!(after_finalize
        .get("certificate_rollouts")
        .is_none_or(|rollouts| rollouts.as_array().unwrap().is_empty()));
    assert_eq!(run(&authority, &ca_path, &finalize).await, finalized);
    tokio::time::timeout(Duration::from_secs(10), runtime.shutdown())
        .await
        .unwrap()
        .unwrap();
    node.close().await;
    authority.close().await;
    root.close().unwrap();
}

async fn run(server: &Server, ca: &std::path::Path, values: &[String]) -> Value {
    let mut values = values.to_vec();
    if matches!(
        values.get(1).map(String::as_str),
        Some(
            "join"
                | "cert-activate"
                | "cert-prepare"
                | "cert-abort"
                | "cert-finalize"
                | "member-state"
                | "reconfigure-voters"
                | "reconfigure-trust"
        )
    ) {
        if let Some((cluster_id, id, path)) = &server.principal {
            values.extend([
                "--principal-id".into(),
                id.clone(),
                "--principal-generation".into(),
                "1".into(),
                "--principal-cluster-id".into(),
                cluster_id.clone(),
                "--principal-key".into(),
                path.to_str().unwrap().into(),
            ]);
        }
    }
    let output = binary(
        &server.address,
        TOKEN,
        Some(ca),
        Some(&server.hostname),
        &values,
    )
    .await;
    assert!(
        output.success,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains(TOKEN));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_cli_reconfigures_live_voters_and_trust_without_restart() {
    let root = tempfile::tempdir().unwrap();
    let issuer = ca();
    let ca_path = root.path().join("ca.pem");
    std::fs::write(&ca_path, issuer.pem()).unwrap();
    let mut authority = Server::start(
        &root.path().join("authority.db"),
        "authority.starlings.test",
        &issuer,
    )
    .await;
    let runtime = replicated_authority(root.path(), &mut authority, &issuer).await;
    let status = run(
        &authority,
        &ca_path,
        &args(&["cluster", "reconfiguration-status"]),
    )
    .await;
    assert_eq!(
        status["voter_set_generation"],
        runtime.voter_set_generation()
    );
    assert_eq!(status["voter_ids"], json!(runtime.voter_ids()));
    assert_eq!(
        status["transport_trust_generation"],
        runtime.transport_trust_generation()
    );
    assert_eq!(status["transport_trust_overlap_not_after"], Value::Null);
    assert_eq!(
        status["transport_catalog_sha256"],
        runtime.transport_catalog_sha256()
    );
    assert_eq!(status["settled"], true);

    let operation = Uuid::new_v4().to_string();
    let voters = args(&[
        "cluster",
        "reconfigure-voters",
        "--voters",
        "1",
        "--expected-generation",
        "0",
        "--reason",
        "live voter generation",
        "--operation-id",
        &operation,
    ]);
    let changed = run(&authority, &ca_path, &voters).await;
    assert_eq!(changed["operation_id"], operation);
    assert_eq!(changed["record"]["voter_set_generation"], 1);
    assert_eq!(changed["record"]["settled"], true);
    assert_eq!(runtime.voter_set_generation(), 1, "no restart was needed");
    let replayed = run(&authority, &ca_path, &voters).await;
    assert_eq!(replayed["record"], changed["record"]);

    let (cluster_id, principal_id, key) = authority.principal.clone().unwrap();
    let skipped = binary(
        &authority.address,
        TOKEN,
        Some(&ca_path),
        Some(&authority.hostname),
        &args(&[
            "cluster",
            "reconfigure-voters",
            "--voters",
            "1",
            "--expected-generation",
            "7",
            "--reason",
            "skip",
            "--principal-id",
            &principal_id,
            "--principal-generation",
            "1",
            "--principal-cluster-id",
            &cluster_id,
            "--principal-key",
            key.to_str().unwrap(),
        ]),
    )
    .await;
    assert!(!skipped.success);
    assert!(
        String::from_utf8_lossy(&skipped.stderr).contains("reconfiguration generation skip"),
        "{}",
        String::from_utf8_lossy(&skipped.stderr)
    );

    let mut catalog: serde_json::Map<String, Value> =
        serde_json::from_value(changed["record"]["members"].clone()).unwrap();
    let ca_fingerprint = ring::digest::digest(&ring::digest::SHA256, issuer.der())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut learner = catalog["1"].clone();
    learner["endpoint"] = json!("127.0.0.1:9");
    learner["server_name"] = json!("learner.starlings.test");
    learner["tls_certificate_sha256"] = json!("a".repeat(64));
    learner["tls_client_certificate_sha256"] = json!("b".repeat(64));
    learner["identity_public_key"] = json!("c".repeat(64));
    catalog.insert("2".into(), learner);
    for entry in catalog.values_mut() {
        entry["transport_peer_ca_sha256"] = json!([ca_fingerprint]);
    }
    let catalog_path = root.path().join("catalog.json");
    std::fs::write(&catalog_path, Value::Object(catalog.clone()).to_string()).unwrap();
    let added = run(
        &authority,
        &ca_path,
        &args(&[
            "cluster",
            "reconfigure-trust",
            "--catalog",
            catalog_path.to_str().unwrap(),
            "--expected-generation",
            "0",
            "--reason",
            "add a non-voter learner",
        ]),
    )
    .await;
    let record = &added["record"];
    assert_eq!(record["transport_trust_generation"], 1);
    assert_eq!(record["voter_ids"], json!([1]));
    assert!(record["members"].get("2").is_some());
    assert_eq!(
        record["transport_catalog_sha256"],
        runtime.transport_catalog_sha256()
    );
    catalog.remove("2");
    std::fs::write(&catalog_path, Value::Object(catalog).to_string()).unwrap();
    let removed = run(
        &authority,
        &ca_path,
        &args(&[
            "cluster",
            "reconfigure-trust",
            "--catalog",
            catalog_path.to_str().unwrap(),
            "--expected-generation",
            "1",
            "--reason",
            "remove the learner",
        ]),
    )
    .await;
    assert_eq!(removed["record"]["transport_trust_generation"], 2);
    assert!(removed["record"]["members"].get("2").is_none());
    runtime.shutdown().await.unwrap();
    authority.close().await;
}

#[tokio::test]
async fn cluster_help_and_dependency_failures_are_offline_and_honest() {
    let help = binary(
        "127.0.0.1:1",
        TOKEN,
        None,
        None,
        &args(&["cluster", "--help"]),
    )
    .await;
    assert!(help.success);
    let text = String::from_utf8(help.stdout).unwrap();
    for name in [
        "node-availability",
        "node-profile",
        "join",
        "members",
        "member-state",
        "cert-prepare",
        "cert-activate",
        "cert-abort",
        "cert-finalize",
        "ownerships",
        "fence-install",
        "fence-retire",
        "fence-show",
        "reconfigure-voters",
        "reconfigure-trust",
        "reconfiguration-status",
        "drain-node",
        "upgrade-node",
        "remove-node",
        "migrate-agent",
    ] {
        assert!(text.contains(name), "missing help command {name}");
    }
    for (name, dependency) in [
        ("reconfigure-voters", "principal signing options"),
        ("drain-node", "#314"),
        ("migrate-agent", "#310"),
    ] {
        let output = binary("127.0.0.1:1", TOKEN, None, None, &args(&["cluster", name])).await;
        assert!(!output.success);
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(dependency));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("could not connect"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn older_server_without_receipts_is_refused_before_any_mutation() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(15), async {
            let (socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.into_split();
            let mut read = BufReader::new(read);
            let mut operations = Vec::new();
            loop {
                let mut frame = String::new();
                if read.read_line(&mut frame).await.unwrap() == 0 {
                    break;
                }
                let call: Syscall = serde_json::from_str(&frame).unwrap();
                let reply = match call {
                    Syscall::Hello { .. } => {
                        operations.push("hello");
                        SyscallReply::Hello {
                            protocol_version: starlings_sdk::PROTOCOL_VERSION,
                            min_protocol_version: 1,
                            server_version: "older-receiptless-fixture".into(),
                            features: Vec::new(),
                        }
                    }
                    Syscall::Authenticate { token } => {
                        assert_eq!(token, TOKEN);
                        operations.push("authenticate");
                        SyscallReply::Authenticated
                    }
                    _ => panic!("a receiptless server must receive no mutation"),
                };
                let mut reply = serde_json::to_vec(&reply).unwrap();
                reply.push(b'\n');
                write.write_all(&reply).await.unwrap();
            }
            write.shutdown().await.unwrap();
            operations
        })
        .await
        .expect("bounded receiptless endpoint capture")
    });
    let id = Uuid::new_v4().to_string();
    let output = binary(
        &address,
        TOKEN,
        None,
        None,
        &args(&[
            "cluster",
            "node-availability",
            "draining",
            "must refuse ignored ids",
            "--generation",
            "0",
            "--operation-id",
            &id,
        ]),
    )
    .await;
    assert!(!output.success);
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("refusing ignored operation IDs"));
    assert_eq!(server.await.unwrap(), ["hello", "authenticate", "hello"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_cli_forms_three_signed_tls_members_and_replays_durable_node_member_and_fence_writes(
) {
    let root = tempfile::tempdir().unwrap();
    let issuer = ca();
    let ca_path = root.path().join("ca.pem");
    std::fs::write(&ca_path, issuer.pem()).unwrap();
    let authority = Server::start(
        &root.path().join("authority.db"),
        "authority.starlings.test",
        &issuer,
    )
    .await;
    let node_two = Server::start(&root.path().join("two.db"), "two.starlings.test", &issuer).await;
    let node_three = Server::start(
        &root.path().join("three.db"),
        "three.starlings.test",
        &issuer,
    )
    .await;
    let mut members = Vec::new();
    for node in [&authority, &node_two, &node_three] {
        let id = Uuid::new_v4().to_string();
        let join = args(&[
            "cluster",
            "join",
            "--authority",
            &authority.address,
            "--node",
            &node.address,
            "--node-server-name",
            &node.hostname,
            "--reason",
            "CLI formation proof",
            "--operation-id",
            &id,
        ]);
        let record = run(&authority, &ca_path, &join).await;
        assert_eq!(record["operation_id"], id);
        assert_ne!(record["record"]["challenge_operation_id"], id);
        let member = record["record"]["member"].clone();
        assert_eq!(member["endpoint"], node.address);
        assert_eq!(member["state"], "active");
        assert!(member["tls_server_certificate_fingerprint"]
            .as_str()
            .is_some());
        assert_eq!(
            run(&authority, &ca_path, &join).await,
            record,
            "same ID and payload must replay without another registration"
        );
        members.push(member);
    }
    let formed = run(&authority, &ca_path, &args(&["cluster", "members"])).await;
    assert_eq!(formed["members"].as_array().unwrap().len(), 3);
    let ids = formed["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| member["node_id"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 3);
    assert_eq!(formed["generation"], 3);

    let generation_id = Uuid::new_v4().to_string();
    let availability = args(&[
        "cluster",
        "node-availability",
        "draining",
        "CLI generation proof",
        "--generation",
        "0",
        "--operation-id",
        &generation_id,
    ]);
    let changed = run(&node_two, &ca_path, &availability).await;
    assert_eq!(changed["record"]["generation"], 1);
    assert_eq!(run(&node_two, &ca_path, &availability).await, changed);
    let conflict = args(&[
        "cluster",
        "node-availability",
        "quarantined",
        "CLI generation proof",
        "--generation",
        "0",
        "--operation-id",
        &generation_id,
    ]);
    let denied = binary(
        &node_two.address,
        TOKEN,
        Some(&ca_path),
        Some(&node_two.hostname),
        &conflict,
    )
    .await;
    assert!(!denied.success);
    assert!(denied.stdout.is_empty());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("conflict"));

    let profile_id = Uuid::new_v4().to_string();
    let profile = args(&[
        "cluster",
        "node-profile",
        "{\"region\":\"offline-ci\"}",
        "--generation",
        "1",
        "--reason",
        "placement proof",
        "--operation-id",
        &profile_id,
    ]);
    let profiled = run(&node_two, &ca_path, &profile).await;
    assert_eq!(profiled["record"]["generation"], 2);
    assert_eq!(run(&node_two, &ca_path, &profile).await, profiled);

    let member_id = members[2]["node_id"].as_str().unwrap();
    let state_id = Uuid::new_v4().to_string();
    let left = args(&[
        "cluster",
        "member-state",
        member_id,
        "left",
        "CLI member state proof",
        "--generation",
        "1",
        "--operation-id",
        &state_id,
    ]);
    let state = run(&authority, &ca_path, &left).await;
    assert_eq!(state["record"]["generation"], 2);
    assert_eq!(run(&authority, &ca_path, &left).await, state);
    let empty = run(
        &authority,
        &ca_path,
        &args(&["cluster", "ownerships", "--limit", "10"]),
    )
    .await;
    assert_eq!(empty, json!([]));

    let agent_id = Uuid::new_v4().to_string();
    let proof = json!({"cluster_id":formed["cluster_id"], "owner_node_id":members[0]["node_id"], "authority_term":1, "authority_generation":1, "fencing_token":1, "proof_expires_at":(Utc::now()+chrono::Duration::seconds(120)).to_rfc3339()}).to_string();
    let install_id = Uuid::new_v4().to_string();
    let install = args(&[
        "cluster",
        "fence-install",
        &agent_id,
        &proof,
        "--reason",
        "exact fence proof",
        "--operation-id",
        &install_id,
    ]);
    let installed = run(&authority, &ca_path, &install).await;
    assert_eq!(run(&authority, &ca_path, &install).await, installed);
    let retire_id = Uuid::new_v4().to_string();
    let retire = args(&[
        "cluster",
        "fence-retire",
        &agent_id,
        &proof,
        "--reason",
        "exact retirement proof",
        "--operation-id",
        &retire_id,
    ]);
    let retired = run(&authority, &ca_path, &retire).await;
    assert_eq!(retired["record"]["state"], "retired");
    assert_eq!(run(&authority, &ca_path, &retire).await, retired);
    assert_eq!(
        run(&authority, &ca_path, &install).await,
        installed,
        "receipt returns original outcome without reactivating a retired fence"
    );
    assert_eq!(
        run(
            &authority,
            &ca_path,
            &args(&["cluster", "fence-show", &agent_id])
        )
        .await["state"],
        "retired"
    );

    let tenant = authority
        .kernel
        .create_tenant("foreign-receipt-reader")
        .await
        .unwrap();
    let user = authority
        .kernel
        .register_user(&tenant, "admin", "admin@foreign.test", Role::Admin)
        .await
        .unwrap();
    let tenant_token = authority
        .kernel
        .issue_api_key(&user, "denied-cluster-receipt")
        .await
        .unwrap();
    for token in [&tenant_token, "incorrect-operator-token"] {
        let denied = binary(
            &authority.address,
            token,
            Some(&ca_path),
            Some(&authority.hostname),
            &install,
        )
        .await;
        assert!(!denied.success);
        assert!(denied.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&denied.stderr).contains("exact fence proof"));
        assert!(!String::from_utf8_lossy(&denied.stderr).contains(&proof));
    }

    node_two.close().await;
    node_three.close().await;
    authority.close().await;
    let restarted = Server::start(
        &root.path().join("authority.db"),
        "authority.starlings.test",
        &issuer,
    )
    .await;
    assert_eq!(run(&restarted, &ca_path, &left).await, state);
    assert_eq!(
        run(
            &restarted,
            &ca_path,
            &args(&["cluster", "fence-show", &agent_id])
        )
        .await["state"],
        "retired"
    );
    restarted.close().await;
    root.close().unwrap();
}

async fn signed(
    client: &mut starlings_sdk::KernelClient,
    server: &Server,
    command: starlings_sdk::AuthorityCommand,
) -> Result<starlings_sdk::AuthorityResponse, starlings_sdk::SdkError> {
    let (cluster_id, principal_id, path) = server.principal.as_ref().unwrap();
    let document = kernel::config::read_private_principal_key(path).unwrap();
    let key = ring::signature::Ed25519KeyPair::from_pkcs8(&document).unwrap();
    client
        .submit_authority_command_with_signer(command, cluster_id, principal_id, 1, |payload| {
            Ok(key.sign(payload).as_ref().to_vec())
        })
        .await
}

fn reservation(node_id: &str, agent_id: &str, name: &str) -> starlings_sdk::AuthorityCommand {
    starlings_sdk::AuthorityCommand::ReserveAgentIdentity {
        operation_id: Uuid::new_v4().to_string(),
        agent_id: agent_id.into(),
        tenant_id: None,
        creation_sha256: starlings_sdk::agent_creation_sha256(
            None, name, "task", "stub", "standard", 3,
        ),
        owner_node_id: node_id.into(),
        ttl_seconds: 60,
        actor: format!("system-node:{node_id}"),
        reason: "replicated identity fixture".into(),
        proposed_at: Utc::now(),
    }
}

fn reserved_proof(
    cluster_id: &str,
    response: starlings_sdk::AuthorityResponse,
) -> starlings_sdk::AgentMutationFenceProof {
    let starlings_sdk::AuthorityResponse::AgentIdentityUpdated {
        ownership: Some(ownership),
        ..
    } = response
    else {
        panic!("reservation did not commit a lease: {response:?}")
    };
    starlings_sdk::AgentMutationFenceProof {
        cluster_id: cluster_id.into(),
        owner_node_id: ownership.owner_node_id,
        authority_term: ownership.authority_term,
        authority_generation: ownership.generation,
        fencing_token: ownership.fencing_token,
        proof_expires_at: ownership.lease_expires_at,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replicated_identity_is_reserved_verified_published_and_never_adopted_twice() {
    use starlings_sdk::{AgentIdentityState, AuthorityCommand, AuthorityResponse};
    let root = tempfile::tempdir().unwrap();
    let issuer = ca();
    let ca_path = root.path().join("ca.pem");
    std::fs::write(&ca_path, issuer.pem()).unwrap();
    let mut server = Server::start(
        &root.path().join("authority.db"),
        "authority.starlings.test",
        &issuer,
    )
    .await;
    let runtime = replicated_authority(root.path(), &mut server, &issuer).await;
    let cluster_id = server.principal.as_ref().unwrap().0.clone();
    let node_id = server.kernel.cluster_control.identity().node_id.clone();
    let mut profile = starlings_sdk::ConnectionProfile::plaintext(&server.address);
    profile.transport = starlings_sdk::ConnectionTransport::Tls {
        ca_certificates: ca_path.clone(),
        server_name: server.hostname.clone(),
    };
    let mut client = profile.connect(Some(TOKEN)).await.unwrap();
    let reservation_for = |agent: &starlings_sdk::AgentMutationFenceProof, id: &str| {
        starlings_sdk::ReservedAgentIdentity {
            agent_id: id.into(),
            ownership_proof: agent.clone(),
        }
    };

    // Reserve, pre-fence, verify the exact request, create once, publish.
    let agent = Uuid::new_v4().to_string();
    let reserve = reservation(&node_id, &agent, "identity");
    let first = signed(&mut client, &server, reserve.clone()).await.unwrap();
    let replay = signed(&mut client, &server, reserve).await.unwrap();
    assert!(matches!(
        replay,
        AuthorityResponse::AgentIdentityUpdated { replayed: true, .. }
    ));
    let proof = reserved_proof(&cluster_id, first);
    client
        .install_agent_mutation_fence_with_operation_id(
            Uuid::new_v4().to_string(),
            &agent,
            proof.clone(),
            "identity fence",
        )
        .await
        .unwrap();
    let mismatched = client
        .create_reserved_agent(
            reservation_for(&proof, &agent),
            "different",
            "task",
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(mismatched
        .to_string()
        .contains("does not match the committed identity digest"));
    assert!(client.list_agents().await.unwrap().is_empty());
    let (created, receipt) = client
        .create_reserved_agent(
            reservation_for(&proof, &agent),
            "identity",
            "task",
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(created, agent);
    let receipt = receipt.expect("replicated destination signs its creation receipt");
    let (_, retried) = client
        .create_reserved_agent(
            reservation_for(&proof, &agent),
            "identity",
            "task",
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        retried.as_ref(),
        Some(&receipt),
        "exact retry is idempotent"
    );
    assert_eq!(client.list_agents().await.unwrap().len(), 1);
    let published = signed(
        &mut client,
        &server,
        AuthorityCommand::PublishAgentIdentity {
            operation_id: Uuid::new_v4().to_string(),
            agent_id: agent.clone(),
            receipt: receipt.clone(),
            actor: format!("system-node:{node_id}"),
            reason: "publish verified creation".into(),
            proposed_at: Utc::now(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        published,
        AuthorityResponse::AgentIdentityUpdated { ref identity, .. }
            if identity.state == AgentIdentityState::Active
                && identity.creation_receipt.as_ref() == Some(&receipt)
    ));
    assert_eq!(
        client.agent_creation_receipt(&agent).await.unwrap(),
        receipt
    );

    // An abandoned reservation becomes a permanent tombstone.
    let abandoned = Uuid::new_v4().to_string();
    let abandoned_proof = reserved_proof(
        &cluster_id,
        signed(
            &mut client,
            &server,
            reservation(&node_id, &abandoned, "identity"),
        )
        .await
        .unwrap(),
    );
    let aborted = signed(
        &mut client,
        &server,
        AuthorityCommand::AbortAgentIdentity {
            operation_id: Uuid::new_v4().to_string(),
            agent_id: abandoned.clone(),
            owner_node_id: node_id.clone(),
            fencing_token: abandoned_proof.fencing_token,
            actor: format!("system-node:{node_id}"),
            reason: "abandon reservation".into(),
            proposed_at: Utc::now(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        aborted,
        AuthorityResponse::AgentIdentityUpdated { ref identity, .. }
            if identity.state == AgentIdentityState::Aborted
    ));
    assert!(signed(
        &mut client,
        &server,
        reservation(&node_id, &abandoned, "identity")
    )
    .await
    .is_err());
    assert!(client
        .install_agent_mutation_fence(
            &abandoned,
            &abandoned_proof.cluster_id,
            &abandoned_proof.owner_node_id,
            abandoned_proof.authority_term,
            abandoned_proof.authority_generation,
            abandoned_proof.fencing_token,
            abandoned_proof.proof_expires_at,
            "tombstone fence",
        )
        .await
        .is_err());

    // A pre-existing local row with the reserved UUID is never adopted.
    let local = client
        .create_agent("local", "unrelated", None, None, None)
        .await
        .unwrap();
    let local_proof = reserved_proof(
        &cluster_id,
        signed(
            &mut client,
            &server,
            reservation(&node_id, &local, "identity"),
        )
        .await
        .unwrap(),
    );
    client
        .install_agent_mutation_fence_with_operation_id(
            Uuid::new_v4().to_string(),
            &local,
            local_proof.clone(),
            "foreign row fence",
        )
        .await
        .unwrap();
    let refused = client
        .create_reserved_agent(
            reservation_for(&local_proof, &local),
            "identity",
            "task",
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("does not match"), "{refused}");
    assert!(client.agent_creation_receipt(&local).await.is_err());

    // The managed SDK client drives the same contract with its own signer.
    let mut roots = rustls::RootCertStore::empty();
    roots.add(issuer.der().clone()).unwrap();
    let mut cluster = starlings_sdk::ClusterClient::connect_discovered_tls_authenticated(
        &server.address,
        &server.hostname,
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
        TOKEN,
    )
    .await
    .unwrap();
    let (_, principal_id, path) = server.principal.clone().unwrap();
    let document = kernel::config::read_private_principal_key(&path).unwrap();
    let key = ring::signature::Ed25519KeyPair::from_pkcs8(&document).unwrap();
    cluster
        .set_authority_signer(starlings_sdk::AuthoritySigner::new(
            principal_id,
            1,
            None,
            move |payload| key.sign(payload).as_ref().to_vec(),
        ))
        .unwrap();
    let placed = cluster
        .create_agent(
            "managed",
            "task",
            None,
            None,
            None,
            starlings_sdk::Placement::LeastLoaded,
        )
        .await
        .unwrap();
    let view = runtime
        .authority_handle()
        .linearizable_view()
        .await
        .unwrap();
    let identity = &view.agent_identities[&placed.agent_id];
    assert_eq!(identity.state, AgentIdentityState::Active);
    assert_eq!(identity.owner_node_id, node_id);
    assert_eq!(
        cluster
            .reconcile_agent_identity(&placed.agent_id)
            .await
            .unwrap(),
        AgentIdentityState::Active,
        "reconciliation republishes the same receipt idempotently"
    );
    drop(cluster);
    client.close().await.unwrap();
    runtime.shutdown().await.unwrap();
    server.close().await;
}

/// Hosts for a formation run. `STARLINGS_CLUSTER_HOSTS` names a JSON file to
/// target real servers (for example EC2 instances); without it the test starts
/// three in-process TLS servers. The first node is the authority.
#[derive(serde::Deserialize)]
struct ClusterHosts {
    ca: std::path::PathBuf,
    token: String,
    nodes: Vec<ClusterHost>,
    /// Required when the authority runs `[cluster_raft]`.
    #[serde(default)]
    principal: Option<ClusterHostPrincipal>,
}

#[derive(serde::Deserialize)]
struct ClusterHost {
    address: String,
    server_name: String,
}

#[derive(serde::Deserialize)]
struct ClusterHostPrincipal {
    cluster_id: String,
    id: String,
    generation: u64,
    key: std::path::PathBuf,
}

async fn host_cli(hosts: &ClusterHosts, values: Vec<String>) -> Output {
    let authority = &hosts.nodes[0];
    binary(
        &authority.address,
        &hosts.token,
        Some(hosts.ca.as_path()),
        Some(&authority.server_name),
        &values,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn configured_hosts_form_a_cluster_with_starlingsctl_only() {
    let root = tempfile::tempdir().unwrap();
    let mut servers = Vec::new();
    let hosts: ClusterHosts = match std::env::var_os("STARLINGS_CLUSTER_HOSTS") {
        Some(path) => serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap(),
        None => {
            let issuer = ca();
            let ca_path = root.path().join("ca.pem");
            std::fs::write(&ca_path, issuer.pem()).unwrap();
            for name in ["one", "two", "three"] {
                servers.push(
                    Server::start(
                        &root.path().join(format!("{name}.db")),
                        &format!("{name}.starlings.test"),
                        &issuer,
                    )
                    .await,
                );
            }
            ClusterHosts {
                ca: ca_path,
                token: TOKEN.into(),
                nodes: servers
                    .iter()
                    .map(|server| ClusterHost {
                        address: server.address.clone(),
                        server_name: server.hostname.clone(),
                    })
                    .collect(),
                principal: None,
            }
        }
    };
    let authority = &hosts.nodes[0];
    for node in &hosts.nodes {
        let mut values = args(&[
            "cluster",
            "join",
            "--authority",
            &authority.address,
            "--node",
            &node.address,
            "--node-server-name",
            &node.server_name,
            "--reason",
            "configured host formation",
        ]);
        if let Some(principal) = &hosts.principal {
            values.extend(args(&[
                "--principal-id",
                &principal.id,
                "--principal-generation",
                &principal.generation.to_string(),
                "--principal-cluster-id",
                &principal.cluster_id,
                "--principal-key",
                principal.key.to_str().unwrap(),
            ]));
        }
        let joined = host_cli(&hosts, values).await;
        assert!(
            joined.success,
            "join {}: {}",
            node.address,
            String::from_utf8_lossy(&joined.stderr)
        );
        let record: Value = serde_json::from_slice(&joined.stdout).unwrap();
        assert_eq!(record["record"]["member"]["endpoint"], node.address);
        assert_eq!(record["record"]["member"]["state"], "active");
    }
    let listed = host_cli(&hosts, args(&["cluster", "members"])).await;
    assert!(
        listed.success,
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let members: Value = serde_json::from_slice(&listed.stdout).unwrap();
    for node in &hosts.nodes {
        assert!(
            members["members"].as_array().unwrap().iter().any(|member| {
                member["endpoint"] == node.address.as_str() && member["state"] == "active"
            }),
            "{} is not an active member",
            node.address
        );
    }
    for server in servers {
        server.close().await;
    }
}
