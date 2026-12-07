//! Multi-node chaos harness (#315): real `starlings-server` processes over
//! mutual TLS, seeded faults and continuously checked invariants.
//!
//! Local mode (default, Linux): every node is a real server process with its
//! own data directory and Raft listener on `127.0.0.(10+id)`. Peers reach a
//! node through a fault proxy on the same address; with
//! `bind_outbound_to_listen_ip` the proxy identifies the calling peer by its
//! source address, so partitions, one-way partitions and latency are applied
//! per directed link. Clock skew and jumps use libfaketime when it is
//! installed. Hosts mode (`STARLINGS_CHAOS_HOSTS=hosts.json`) runs the same
//! scenarios against provisioned hosts; faults run
//! `scripts/chaos/starlings-chaos.sh` over SSH (iptables, tc netem, date,
//! systemd). See docs/CLUSTER_CHAOS.md.
//!
//! The short profile runs in `cargo test --workspace`; set
//! `STARLINGS_CHAOS_PROFILE=long` for more seeded iterations and longer fault
//! windows. A failure prints `STARLINGS_CHAOS_SEED=<seed>` to reproduce it.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Utc;
use kernel::cluster_consensus::{AuthorityCommand, AuthorityResponse};
use kernel::cluster_principal::{
    sign_authority_principal, AuthorityCommandClass, AuthorityPrincipal, AuthorityPrincipalKind,
};
use kernel::config::{ClusterRaftConfig, ClusterRaftMemberConfig, Config};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde::Deserialize;
use starlings_sdk::{AgentMutationFenceProof, KernelClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TOKEN: &str = "cluster-chaos-operator";
const CLUSTER_ID: &str = "00000000-0000-0000-0000-00000000c4a0";

// ── Seeds ────────────────────────────────────────────────────────────────────

/// splitmix64: a tiny deterministic generator, reproducible from its seed.
#[derive(Clone)]
pub(crate) struct ChaosRng(u64);

impl ChaosRng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }

    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.below(values.len() as u64) as usize]
    }
}

/// Prints the reproduction seed if the scenario panics.
pub(crate) struct SeedGuard {
    scenario: &'static str,
    seed: u64,
}

impl Drop for SeedGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "cluster chaos scenario {} failed; reproduce with STARLINGS_CHAOS_SEED={}",
                self.scenario, self.seed
            );
        }
    }
}

pub(crate) fn seeded(scenario: &'static str) -> (ChaosRng, SeedGuard) {
    let seed = std::env::var("STARLINGS_CHAOS_SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| {
            u64::from_be_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into().unwrap())
        });
    eprintln!("cluster chaos scenario {scenario} seed {seed}");
    (ChaosRng(seed), SeedGuard { scenario, seed })
}

fn long_profile() -> bool {
    std::env::var("STARLINGS_CHAOS_PROFILE").is_ok_and(|profile| profile == "long")
}

/// Chaos clusters are heavy; one scenario runs at a time.
pub(crate) async fn exclusive() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

// ── Operator principal ──────────────────────────────────────────────────────

#[derive(Clone)]
pub(crate) struct Principal {
    pub(crate) cluster_id: String,
    pub(crate) id: String,
    pub(crate) generation: u64,
    pub(crate) key: Arc<Ed25519KeyPair>,
}

impl Principal {
    fn generate() -> (Self, AuthorityPrincipal) {
        let document =
            Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).expect("key");
        let key = Ed25519KeyPair::from_pkcs8(document.as_ref()).expect("parse key");
        let record = AuthorityPrincipal {
            principal_id: "00000000-0000-0000-0000-00000000c4a1".into(),
            public_key: hex(key.public_key().as_ref()),
            kind: AuthorityPrincipalKind::Operator,
            tenant_id: None,
            allowed_command_classes: BTreeSet::from([
                AuthorityCommandClass::Membership,
                AuthorityCommandClass::Ownership,
                AuthorityCommandClass::PrincipalAdmin,
                AuthorityCommandClass::TransportAdmin,
            ]),
            generation: 1,
            revoked: false,
            expires_at: None,
        };
        (
            Self {
                cluster_id: CLUSTER_ID.into(),
                id: record.principal_id.clone(),
                generation: 1,
                key: Arc::new(key),
            },
            record,
        )
    }

    pub(crate) fn sign(&self, command: AuthorityCommand) -> AuthorityCommand {
        sign_authority_principal(
            command,
            &self.cluster_id,
            &self.id,
            self.generation,
            Utc::now(),
            |payload| Ok(self.key.sign(payload).as_ref().to_vec()),
        )
        .expect("sign chaos command")
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

// ── Backend contract ────────────────────────────────────────────────────────

/// One cluster node as the harness sees it.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ChaosNode {
    pub raft_id: u64,
    /// Application (syscall) address.
    pub address: String,
    pub application_node_id: String,
    #[serde(default = "voter")]
    pub voter: bool,
}

fn voter() -> bool {
    true
}

/// Fault injection over one cluster. Local and hosts modes implement it so
/// every scenario runs unchanged against either.
#[async_trait]
pub(crate) trait Faults: Send + Sync {
    fn nodes(&self) -> &[ChaosNode];
    fn principal(&self) -> &Principal;
    fn token(&self) -> &str;
    /// SHA-256 fingerprints of the Raft CA roots for a trust generation.
    fn peer_ca_sha256(&self) -> Vec<String>;
    async fn kill(&mut self, node: u64);
    async fn restart(&mut self, node: u64);
    /// Drop connections from every node in `from` to every node in `to`.
    async fn block(&self, from: &[u64], to: &[u64]);
    async fn delay(&self, to: u64, base: Duration, jitter: Duration);
    async fn heal(&self);
    /// Offset `node`'s wall clock; `false` when the host cannot fake time.
    async fn set_clock_offset(&self, node: u64, seconds: i64) -> bool;
}

async fn connect(address: &str, token: &str) -> Option<KernelClient> {
    let attempt = async {
        let mut client = KernelClient::connect(address).await.ok()?;
        client.authenticate(token).await.ok()?;
        Some(client)
    };
    tokio::time::timeout(Duration::from_secs(5), attempt)
        .await
        .ok()
        .flatten()
}

pub(crate) async fn client(faults: &dyn Faults, node: u64) -> KernelClient {
    let address = &faults.nodes()[node as usize - 1].address;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(client) = connect(address, faults.token()).await {
            return client;
        }
        assert!(
            Instant::now() < deadline,
            "node {node} application listener unavailable"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

// ── Local backend: real processes on loopback addresses ─────────────────────

struct LocalNode {
    spec: ChaosNode,
    config_path: PathBuf,
    clock_file: PathBuf,
    child: Option<tokio::process::Child>,
}

#[derive(Default)]
struct LinkRules {
    blocked: BTreeSet<(u64, u64)>,
    delays: BTreeMap<u64, (Duration, Duration)>,
}

struct LocalCluster {
    _root: tempfile::TempDir,
    nodes: Vec<ChaosNode>,
    local: Vec<LocalNode>,
    principal: Principal,
    peer_ca_sha256: Vec<String>,
    rules: Arc<Mutex<LinkRules>>,
    proxies: Vec<tokio::task::JoinHandle<()>>,
    faketime: Option<PathBuf>,
}

fn raft_ip(raft_id: u64) -> Ipv4Addr {
    Ipv4Addr::new(127, 0, 0, 10 + raft_id as u8)
}

/// Reserve a free port below the kernel's ephemeral range (32768 and up on
/// Linux), so no outbound connection or `bind(0)` takes it while its node
/// starts or restarts; `held` keeps it bound until the cluster's ports are
/// all chosen.
async fn free_port(ip: Ipv4Addr, held: &mut Vec<TcpListener>) -> u16 {
    loop {
        let port = 10_000 + (uuid::Uuid::new_v4().as_u128() % 22_000) as u16;
        if let Ok(listener) = TcpListener::bind((ip, port)).await {
            held.push(listener);
            return port;
        }
    }
}

fn server_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("STARLINGS_SERVER_BIN") {
        return path.into();
    }
    let profile_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent()?.parent().map(Path::to_path_buf))
        .expect("test binary lives in target/<profile>/deps");
    let binary = profile_dir.join(format!("starlings-server{}", std::env::consts::EXE_SUFFIX));
    if !binary.exists() {
        let status = std::process::Command::new(env!("CARGO"))
            .args(["build", "-p", "starlings-cli", "--bin", "starlings-server"])
            .status()
            .expect("build starlings-server");
        assert!(status.success(), "could not build starlings-server");
    }
    binary
}

fn libfaketime() -> Option<PathBuf> {
    std::env::var_os("STARLINGS_LIBFAKETIME")
        .map(PathBuf::from)
        .into_iter()
        .chain(
            [
                "/usr/lib/x86_64-linux-gnu/faketime/libfaketime.so.1",
                "/usr/lib/aarch64-linux-gnu/faketime/libfaketime.so.1",
                "/usr/lib/faketime/libfaketime.so.1",
                "/usr/local/lib/faketime/libfaketime.so.1",
            ]
            .map(PathBuf::from),
        )
        .find(|path| path.exists())
}

struct Issued {
    server_pem: String,
    server_key: String,
    client_pem: String,
    client_key: String,
    server_sha256: String,
    client_sha256: String,
}

fn issue(ca: &rcgen::CertifiedIssuer<'_, rcgen::KeyPair>, server_name: &str) -> Issued {
    use rcgen::{CertificateParams, ExtendedKeyUsagePurpose, KeyPair};
    let server_key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec![server_name.into()]).unwrap();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let server = params.signed_by(&server_key, ca).unwrap();
    let client_key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let client = params.signed_by(&client_key, ca).unwrap();
    Issued {
        server_sha256: sha256_hex(server.der()),
        client_sha256: sha256_hex(client.der()),
        server_pem: server.pem(),
        server_key: server_key.serialize_pem(),
        client_pem: client.pem(),
        client_key: client_key.serialize_pem(),
    }
}

fn write_private(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// Replace a libfaketime timestamp file atomically. With `FAKETIME_NO_CACHE`
/// every clock read rereads it, and libfaketime 0.9.10+2024 exits the process
/// when a read lands between an in-place truncate and write.
fn write_clock(path: &Path, offset: &str) -> std::io::Result<()> {
    let staged = path.with_extension("next");
    std::fs::write(&staged, offset)?;
    std::fs::rename(staged, path)
}

impl LocalCluster {
    /// `voters` of `size` nodes vote; the rest start as learners.
    async fn start(size: u64, voters: u64) -> Self {
        let root = tempfile::tempdir().unwrap();
        let ca = {
            use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};
            let mut params = CertificateParams::default();
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            params.key_usages = vec![
                KeyUsagePurpose::DigitalSignature,
                KeyUsagePurpose::KeyCertSign,
                KeyUsagePurpose::CrlSign,
            ];
            rcgen::CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
        };
        let ca_path = root.path().join("ca.pem");
        std::fs::write(&ca_path, ca.pem()).unwrap();
        let (principal, record) = Principal::generate();
        let faketime = libfaketime();
        let mut members = Vec::new();
        let mut prepared = Vec::new();
        let mut reserved = Vec::new();
        for raft_id in 1..=size {
            let ip = raft_ip(raft_id);
            let directory = root.path().join(format!("node-{raft_id}"));
            std::fs::create_dir_all(directory.join("data")).unwrap();
            let identity = {
                let kernel = kernel::AgentKernelImpl::with_db_path(
                    &directory.join("data").join("starlings.db"),
                )
                .unwrap();
                kernel.cluster_control.identity().clone()
            };
            let server_name = format!("node-{raft_id}.chaos.starlings.test");
            let issued = issue(&ca, &server_name);
            for (name, contents, private) in [
                ("server.pem", &issued.server_pem, false),
                ("server-key.pem", &issued.server_key, true),
                ("client.pem", &issued.client_pem, false),
                ("client-key.pem", &issued.client_key, true),
            ] {
                if private {
                    write_private(&directory.join(name), contents);
                } else {
                    std::fs::write(directory.join(name), contents).unwrap();
                }
            }
            let listen = SocketAddr::new(IpAddr::V4(ip), free_port(ip, &mut reserved).await);
            let proxy = SocketAddr::new(IpAddr::V4(ip), free_port(ip, &mut reserved).await);
            let application = format!(
                "127.0.0.1:{}",
                free_port(Ipv4Addr::LOCALHOST, &mut reserved).await
            );
            members.push(ClusterRaftMemberConfig {
                node_id: raft_id,
                application_node_id: identity.node_id.clone(),
                application_endpoint: application.clone(),
                application_tls_server_certificate_sha256: None,
                endpoint: proxy.to_string(),
                server_name,
                tls_certificate_sha256: issued.server_sha256,
                tls_certificate_sha256_overlap: Vec::new(),
                tls_client_certificate_sha256: issued.client_sha256,
                tls_client_certificate_sha256_overlap: Vec::new(),
                identity_public_key: identity.public_key,
            });
            prepared.push((directory, listen, proxy, application, identity.node_id));
        }
        drop(reserved);
        let rules = Arc::new(Mutex::new(LinkRules::default()));
        let mut nodes = Vec::new();
        let mut local = Vec::new();
        let mut proxies = Vec::new();
        for (index, (directory, listen, proxy, application, application_node_id)) in
            prepared.into_iter().enumerate()
        {
            let raft_id = index as u64 + 1;
            let config = Config {
                data_dir: directory.join("data"),
                cluster_raft: ClusterRaftConfig {
                    enabled: true,
                    bootstrap: raft_id <= voters,
                    node_id: raft_id,
                    authority_cluster_id: CLUSTER_ID.into(),
                    authority_genesis_principals: vec![record.clone()],
                    destination_authority: Some(
                        kernel::config::DestinationAuthorityMode::OnlineQuorum,
                    ),
                    listen_addr: listen.to_string(),
                    cluster_name: "starlings-chaos".into(),
                    voter_ids: (1..=voters).collect(),
                    members: members.clone(),
                    server_certificate_path: Some(directory.join("server.pem")),
                    server_private_key_path: Some(directory.join("server-key.pem")),
                    client_certificate_path: Some(directory.join("client.pem")),
                    client_private_key_path: Some(directory.join("client-key.pem")),
                    peer_ca_path: Some(ca_path.clone()),
                    heartbeat_interval_ms: 100,
                    election_timeout_min_ms: 600,
                    election_timeout_max_ms: 1_200,
                    bind_outbound_to_listen_ip: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            let config_path = directory.join("config.toml");
            config.save_to(&config_path).unwrap();
            let clock_file = directory.join("faketime");
            std::fs::write(&clock_file, "+0").unwrap();
            proxies.push(tokio::spawn(fault_proxy(
                proxy,
                listen,
                raft_id,
                rules.clone(),
            )));
            nodes.push(ChaosNode {
                raft_id,
                address: application,
                application_node_id,
                voter: raft_id <= voters,
            });
            local.push(LocalNode {
                spec: nodes.last().unwrap().clone(),
                config_path,
                clock_file,
                child: None,
            });
        }
        let mut cluster = Self {
            _root: root,
            nodes,
            local,
            principal,
            peer_ca_sha256: vec![sha256_hex(ca.der())],
            rules,
            proxies,
            faketime,
        };
        for raft_id in 1..=size {
            cluster.spawn(raft_id);
        }
        for raft_id in 1..=size {
            cluster.wait_ready(raft_id).await;
        }
        cluster
    }

    fn spawn(&mut self, raft_id: u64) {
        let binary = server_binary();
        let node = &mut self.local[raft_id as usize - 1];
        let mut command = tokio::process::Command::new(binary);
        command
            .arg(&node.spec.address)
            .env("STARLINGS_SERVER_CONFIG", &node.config_path)
            .env("STARLINGS_SERVER_TOKEN", TOKEN)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(library) = &self.faketime {
            command
                .env("LD_PRELOAD", library)
                .env("FAKETIME_TIMESTAMP_FILE", &node.clock_file)
                .env("FAKETIME_NO_CACHE", "1")
                .env("FAKETIME_DONT_FAKE_MONOTONIC", "1");
        }
        node.child = Some(command.spawn().expect("spawn starlings-server"));
    }

    /// Bootstrap is restart-safe: a node that exits while the others are
    /// still starting (startup deadline under load) is started again.
    async fn wait_ready(&mut self, raft_id: u64) {
        let spec = self.nodes[raft_id as usize - 1].clone();
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut respawns = 0;
        loop {
            if let Some(mut client) = connect(&spec.address, TOKEN).await {
                // Only this node counts: when its bind fails, another process
                // may be answering on the address.
                let ours = client
                    .node_info()
                    .await
                    .ok()
                    .and_then(|info| info.control)
                    .is_some_and(|control| control.identity.node_id == spec.application_node_id);
                if ours && client.cluster_raft_metrics().await.is_ok() {
                    return;
                }
            }
            if let Some(child) = self.local[raft_id as usize - 1].child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    assert!(
                        respawns < 2,
                        "node {raft_id} exited during startup with {status}"
                    );
                    eprintln!("cluster chaos: node {raft_id} exited during startup ({status}); restarting");
                    respawns += 1;
                    self.spawn(raft_id);
                }
            }
            assert!(Instant::now() < deadline, "node {raft_id} did not start");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

impl Drop for LocalCluster {
    fn drop(&mut self) {
        for node in &mut self.local {
            if let Some(child) = node.child.as_mut() {
                let _ = child.start_kill();
            }
        }
        for proxy in &self.proxies {
            proxy.abort();
        }
    }
}

#[async_trait]
impl Faults for LocalCluster {
    fn nodes(&self) -> &[ChaosNode] {
        &self.nodes
    }

    fn principal(&self) -> &Principal {
        &self.principal
    }

    fn token(&self) -> &str {
        TOKEN
    }

    fn peer_ca_sha256(&self) -> Vec<String> {
        self.peer_ca_sha256.clone()
    }

    async fn kill(&mut self, node: u64) {
        if let Some(mut child) = self.local[node as usize - 1].child.take() {
            child.kill().await.expect("SIGKILL node");
        }
    }

    async fn restart(&mut self, node: u64) {
        self.kill(node).await;
        self.spawn(node);
        self.wait_ready(node).await;
    }

    async fn block(&self, from: &[u64], to: &[u64]) {
        let mut rules = self.rules.lock().unwrap();
        for source in from {
            for target in to {
                rules.blocked.insert((*source, *target));
            }
        }
    }

    async fn delay(&self, to: u64, base: Duration, jitter: Duration) {
        self.rules.lock().unwrap().delays.insert(to, (base, jitter));
    }

    async fn heal(&self) {
        *self.rules.lock().unwrap() = LinkRules::default();
        for node in &self.local {
            let _ = write_clock(&node.clock_file, "+0");
        }
    }

    async fn set_clock_offset(&self, node: u64, seconds: i64) -> bool {
        if self.faketime.is_none() {
            return false;
        }
        write_clock(
            &self.local[node as usize - 1].clock_file,
            &format!("{seconds:+}"),
        )
        .is_ok()
    }
}

/// One node's Raft endpoint. A connection whose source loopback address maps
/// to a blocked link is dropped; delayed links hold every chunk.
async fn fault_proxy(
    listen: SocketAddr,
    upstream: SocketAddr,
    target: u64,
    rules: Arc<Mutex<LinkRules>>,
) {
    let listener = TcpListener::bind(listen).await.expect("bind fault proxy");
    loop {
        let Ok((inbound, peer)) = listener.accept().await else {
            continue;
        };
        let source = match peer.ip() {
            IpAddr::V4(ip) if ip.octets()[..3] == [127, 0, 0] && ip.octets()[3] > 10 => {
                u64::from(ip.octets()[3] - 10)
            }
            _ => 0,
        };
        let (blocked, delay) = {
            let rules = rules.lock().unwrap();
            (
                rules.blocked.contains(&(source, target)),
                rules.delays.get(&target).copied(),
            )
        };
        if blocked {
            drop(inbound);
            continue;
        }
        tokio::spawn(async move {
            let Ok(outbound) = TcpStream::connect(upstream).await else {
                return;
            };
            let mut jitter = ChaosRng(peer.port() as u64 ^ target);
            let (inbound_read, inbound_write) = inbound.into_split();
            let (outbound_read, outbound_write) = outbound.into_split();
            let mut rng = jitter.clone();
            let _ = tokio::join!(
                pump(inbound_read, outbound_write, delay, &mut jitter),
                pump(outbound_read, inbound_write, delay, &mut rng),
            );
        });
    }
}

async fn pump(
    mut reader: tokio::net::tcp::OwnedReadHalf,
    mut writer: tokio::net::tcp::OwnedWriteHalf,
    delay: Option<(Duration, Duration)>,
    rng: &mut ChaosRng,
) {
    let mut buffer = vec![0u8; 16 * 1024];
    while let Ok(read) = reader.read(&mut buffer).await {
        if read == 0 {
            break;
        }
        if let Some((base, jitter)) = delay {
            let extra = rng.below(jitter.as_millis() as u64 + 1);
            tokio::time::sleep(base + Duration::from_millis(extra)).await;
        }
        if writer.write_all(&buffer[..read]).await.is_err() {
            break;
        }
    }
    let _ = writer.shutdown().await;
}

// ── Hosts backend: provisioned machines driven over SSH ─────────────────────

/// `STARLINGS_CHAOS_HOSTS` file. See docs/CLUSTER_CHAOS.md.
#[derive(Deserialize)]
struct HostsFile {
    token: String,
    principal: HostPrincipal,
    ssh: HostSsh,
    peer_ca_sha256: Vec<String>,
    nodes: Vec<HostNode>,
}

#[derive(Deserialize)]
struct HostPrincipal {
    cluster_id: String,
    id: String,
    generation: u64,
    key: PathBuf,
}

#[derive(Deserialize)]
struct HostSsh {
    user: String,
    key: PathBuf,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default = "chaos_script")]
    script: String,
}

fn chaos_script() -> String {
    "/usr/local/bin/starlings-chaos".into()
}

#[derive(Deserialize)]
struct HostNode {
    #[serde(flatten)]
    node: ChaosNode,
    ssh_host: String,
    /// Address peers use for Raft; partitions block it.
    raft_ip: String,
}

struct HostCluster {
    hosts: HostsFile,
    nodes: Vec<ChaosNode>,
    principal: Principal,
}

impl HostCluster {
    fn load(path: &Path) -> Self {
        let hosts: HostsFile =
            serde_json::from_slice(&std::fs::read(path).expect("read hosts file"))
                .expect("parse hosts file");
        let document =
            kernel::config::read_private_principal_key(&hosts.principal.key).expect("principal");
        let principal = Principal {
            cluster_id: hosts.principal.cluster_id.clone(),
            id: hosts.principal.id.clone(),
            generation: hosts.principal.generation,
            key: Arc::new(Ed25519KeyPair::from_pkcs8(&document).expect("Ed25519 PKCS#8")),
        };
        let nodes = hosts.nodes.iter().map(|host| host.node.clone()).collect();
        Self {
            hosts,
            nodes,
            principal,
        }
    }

    async fn run(&self, node: u64, arguments: &[String]) -> bool {
        let host = &self.hosts.nodes[node as usize - 1];
        let mut command = tokio::process::Command::new("ssh");
        command
            .args(["-o", "BatchMode=yes", "-i"])
            .arg(&self.hosts.ssh.key)
            .args(&self.hosts.ssh.options)
            .arg(format!("{}@{}", self.hosts.ssh.user, host.ssh_host))
            .arg("sudo")
            .arg(&self.hosts.ssh.script)
            .args(arguments);
        let status = command.status().await.expect("run ssh");
        status.success()
    }

    fn raft_ip(&self, node: u64) -> String {
        self.hosts.nodes[node as usize - 1].raft_ip.clone()
    }
}

#[async_trait]
impl Faults for HostCluster {
    fn nodes(&self) -> &[ChaosNode] {
        &self.nodes
    }

    fn principal(&self) -> &Principal {
        &self.principal
    }

    fn token(&self) -> &str {
        &self.hosts.token
    }

    fn peer_ca_sha256(&self) -> Vec<String> {
        self.hosts.peer_ca_sha256.clone()
    }

    async fn kill(&mut self, node: u64) {
        assert!(self.run(node, &["kill".into()]).await, "kill node {node}");
    }

    async fn restart(&mut self, node: u64) {
        assert!(
            self.run(node, &["restart".into()]).await,
            "restart node {node}"
        );
        let address = self.nodes[node as usize - 1].address.clone();
        let deadline = Instant::now() + Duration::from_secs(90);
        while connect(&address, self.token()).await.is_none() {
            assert!(Instant::now() < deadline, "node {node} did not restart");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn block(&self, from: &[u64], to: &[u64]) {
        for source in from {
            for target in to {
                let outbound = self
                    .run(*source, &["block-to".into(), self.raft_ip(*target)])
                    .await;
                let inbound = self
                    .run(*target, &["block-from".into(), self.raft_ip(*source)])
                    .await;
                assert!(outbound && inbound, "block {source} -> {target}");
            }
        }
    }

    async fn delay(&self, to: u64, base: Duration, jitter: Duration) {
        assert!(
            self.run(
                to,
                &[
                    "delay".into(),
                    base.as_millis().to_string(),
                    jitter.as_millis().to_string()
                ]
            )
            .await,
            "delay node {to}"
        );
    }

    async fn heal(&self) {
        for node in 1..=self.nodes.len() as u64 {
            assert!(self.run(node, &["heal".into()]).await, "heal node {node}");
        }
    }

    async fn set_clock_offset(&self, node: u64, seconds: i64) -> bool {
        self.run(node, &["clock".into(), seconds.to_string()]).await
    }
}

/// Hosts mode when `STARLINGS_CHAOS_HOSTS` names a hosts file, else a local
/// cluster of `size` nodes with `voters` voters. `None` when neither can run.
pub(crate) async fn cluster(size: u64, voters: u64) -> Option<Box<dyn Faults>> {
    if let Some(path) = std::env::var_os("STARLINGS_CHAOS_HOSTS") {
        let hosts = HostCluster::load(Path::new(&path));
        if hosts.nodes.len() < size as usize
            || hosts.nodes.iter().filter(|node| node.voter).count() < voters as usize
        {
            eprintln!(
                "cluster chaos: hosts file has fewer than {size} nodes / {voters} voters; scenario skipped"
            );
            return None;
        }
        return Some(Box::new(hosts));
    }
    if !cfg!(target_os = "linux") {
        eprintln!(
            "cluster chaos: local mode needs Linux 127.0.0.0/8 loopback addresses; scenario skipped (use STARLINGS_CHAOS_HOSTS)"
        );
        return None;
    }
    Some(Box::new(LocalCluster::start(size, voters).await))
}

// ── Workload and continuous invariants ──────────────────────────────────────

#[derive(Default)]
struct Ledger {
    violations: Vec<String>,
    /// Highest committed leader `(term, node)` each node has reported.
    leaders: BTreeMap<u64, (u64, u64)>,
    acknowledged: BTreeMap<u64, String>,
    owners: BTreeMap<u64, String>,
    fence_tokens: BTreeMap<(u64, String), u64>,
    commits: usize,
}

/// Background observers and an authority workload sharing one ledger.
pub(crate) struct Monitor {
    ledger: Arc<Mutex<Ledger>>,
    stop: tokio::sync::watch::Sender<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

const AGENTS: [&str; 2] = [
    "00000000-0000-0000-0000-00000000a001",
    "00000000-0000-0000-0000-00000000a002",
];

impl Monitor {
    pub(crate) fn start(faults: &dyn Faults, rng: &mut ChaosRng) -> Self {
        let ledger = Arc::new(Mutex::new(Ledger::default()));
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let nodes = faults.nodes().to_vec();
        let token = faults.token().to_string();
        let mut tasks = Vec::new();
        for node in nodes.clone() {
            let (ledger, token, mut stopped) = (ledger.clone(), token.clone(), stopped.clone());
            tasks.push(tokio::spawn(async move {
                while !*stopped.borrow() {
                    if let Some(mut client) = connect(&node.address, &token).await {
                        observe(&mut client, &node, &ledger).await;
                    }
                    let _ =
                        tokio::time::timeout(Duration::from_millis(150), stopped.changed()).await;
                }
            }));
        }
        // One workload client per node: an isolated leader holds a request
        // until it rejoins, which must stall only that node's client.
        let principal = faults.principal().clone();
        let mut seeds = ChaosRng(rng.next());
        for node in nodes {
            let (ledger, token, principal, mut stopped) = (
                ledger.clone(),
                token.clone(),
                principal.clone(),
                stopped.clone(),
            );
            let mut workload_rng = ChaosRng(seeds.next());
            tasks.push(tokio::spawn(async move {
                while !*stopped.borrow() {
                    let agent = workload_rng.pick(&AGENTS);
                    if let Some(mut client) = connect(&node.address, &token).await {
                        workload_step(&mut client, &principal, &node, agent, &ledger).await;
                    }
                    let _ =
                        tokio::time::timeout(Duration::from_millis(100), stopped.changed()).await;
                }
            }));
        }
        Self {
            ledger,
            stop,
            tasks,
        }
    }

    fn commits(&self) -> usize {
        self.ledger.lock().unwrap().commits
    }

    /// Authority sequence -> owner of every acknowledged ownership write.
    pub(crate) fn acknowledged_owners(&self) -> BTreeMap<u64, String> {
        self.ledger.lock().unwrap().owners.clone()
    }

    pub(crate) async fn wait_for_commits(&self, more: usize, within: Duration) {
        // Coverage instrumentation (cargo-llvm-cov sets LLVM_PROFILE_FILE) slows
        // every node several times over; liveness is still required, just slower.
        let within = if std::env::var_os("LLVM_PROFILE_FILE").is_some() {
            within * 5
        } else {
            within
        };
        let target = self.commits() + more;
        let deadline = Instant::now() + within;
        while self.commits() < target {
            assert!(
                Instant::now() < deadline,
                "the majority stopped committing ({} of {target})",
                self.commits()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Stop, then require every acknowledged write on every node's chain
    /// and report every violation observed during the run.
    pub(crate) async fn finish(self, faults: &dyn Faults) {
        let _ = self.stop.send(true);
        for task in self.tasks {
            let _ = task.await;
        }
        let ledger = Arc::try_unwrap(self.ledger)
            .ok()
            .expect("observers stopped")
            .into_inner()
            .unwrap();
        assert!(
            ledger.violations.is_empty(),
            "chaos invariants violated: {:#?}",
            ledger.violations
        );
        for node in faults.nodes() {
            let mut client = client(faults, node.raft_id).await;
            let deadline = Instant::now() + Duration::from_secs(30);
            let events = loop {
                match collect_authority(&mut client).await {
                    Some(events) => break events,
                    None => {
                        assert!(
                            Instant::now() < deadline,
                            "node {} did not catch up",
                            node.raft_id
                        );
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            };
            for (sequence, operation_id) in &ledger.acknowledged {
                assert_eq!(
                    events.get(sequence),
                    Some(operation_id),
                    "acknowledged write {operation_id} at {sequence} is missing on node {}",
                    node.raft_id
                );
            }
            let _ = client.close().await;
        }
    }
}

async fn collect_authority(client: &mut KernelClient) -> Option<BTreeMap<u64, String>> {
    let mut events = BTreeMap::new();
    loop {
        let after = events.keys().next_back().copied().unwrap_or(0);
        let page = client
            .cluster_authority_audit_events(after, 1_000)
            .await
            .ok()?;
        let done = page.events.is_empty();
        for event in page.events {
            events.insert(event.sequence, event.operation_id);
        }
        if done || events.len() as u64 >= page.head_sequence {
            return Some(events);
        }
    }
}

async fn observe(client: &mut KernelClient, node: &ChaosNode, ledger: &Mutex<Ledger>) {
    if let Ok(metrics) = client.cluster_raft_metrics().await {
        // OpenRaft names a leader by (term, node id), and the higher node id
        // wins a contested term, so two nodes may lead one term in turn. A
        // node's committed leader is its persisted vote: it never goes back.
        if let Some(leader) = metrics.current_leader {
            let seen = (metrics.current_term, leader);
            let mut ledger = ledger.lock().unwrap();
            let highest = *ledger.leaders.entry(node.raft_id).or_insert(seen);
            if seen < highest {
                let violation = format!(
                    "node {} went back from leader {} of term {} to leader {} of term {}",
                    node.raft_id, highest.1, highest.0, seen.1, seen.0
                );
                ledger.violations.push(violation);
            } else {
                ledger.leaders.insert(node.raft_id, seen);
            }
        }
    }
    for agent in AGENTS {
        let Ok(Some(fence)) = client.agent_mutation_fence(agent).await else {
            continue;
        };
        let mut ledger = ledger.lock().unwrap();
        let key = (node.raft_id, agent.to_string());
        let highest = ledger
            .fence_tokens
            .get(&key)
            .copied()
            .unwrap_or(fence.fencing_token);
        if fence.fencing_token < highest {
            let violation = format!(
                "node {} regressed agent {agent} from token {highest} to {}",
                node.raft_id, fence.fencing_token
            );
            ledger.violations.push(violation);
        }
        ledger
            .fence_tokens
            .insert(key, highest.max(fence.fencing_token));
        if fence.owner_node_id != node.application_node_id {
            let violation = format!(
                "node {} admitted agent {agent} for foreign owner {}",
                node.raft_id, fence.owner_node_id
            );
            ledger.violations.push(violation);
        }
    }
}

/// Claim or renew one agent for `node` through the quorum and install its
/// exact fence there. Only quorum-acknowledged results enter the ledger.
async fn workload_step(
    client: &mut KernelClient,
    principal: &Principal,
    node: &ChaosNode,
    agent: &str,
    ledger: &Mutex<Ledger>,
) {
    let actor = format!("system-node:{}", node.application_node_id);
    let current = client
        .cluster_agent_ownership(agent)
        .await
        .ok()
        .flatten()
        .filter(|ownership| {
            ownership.state == kernel::cluster_control::ClusterOwnershipState::Active
                && ownership.lease_expires_at > Utc::now()
        });
    let command = match &current {
        Some(ownership) if ownership.owner_node_id == node.application_node_id => {
            AuthorityCommand::RenewOwnership {
                operation_id: uuid::Uuid::new_v4().to_string(),
                agent_id: agent.into(),
                owner_node_id: node.application_node_id.clone(),
                fencing_token: ownership.fencing_token,
                ttl_seconds: 15,
                actor,
                reason: "chaos workload renewal".into(),
                proposed_at: Utc::now(),
            }
        }
        Some(_) => return,
        None => AuthorityCommand::ClaimOwnership {
            operation_id: uuid::Uuid::new_v4().to_string(),
            agent_id: agent.into(),
            owner_node_id: node.application_node_id.clone(),
            ttl_seconds: 15,
            expected_fencing_token: client
                .cluster_agent_ownership(agent)
                .await
                .ok()
                .flatten()
                .map(|ownership| ownership.fencing_token),
            actor,
            reason: "chaos workload claim".into(),
            proposed_at: Utc::now(),
        },
    };
    let operation_id = command.operation_id().to_string();
    let Ok(AuthorityResponse::OwnershipUpdated {
        ownership,
        sequence,
        ..
    }) = client
        .submit_signed_authority_command(principal.sign(command))
        .await
    else {
        return;
    };
    {
        let mut ledger = ledger.lock().unwrap();
        ledger.acknowledged.insert(sequence, operation_id);
        ledger
            .owners
            .insert(sequence, ownership.owner_node_id.clone());
        ledger.commits += 1;
    }
    let _ = client
        .install_agent_mutation_fence_online(
            agent,
            AgentMutationFenceProof {
                cluster_id: principal.cluster_id.clone(),
                owner_node_id: ownership.owner_node_id,
                authority_term: ownership.authority_term,
                authority_generation: ownership.generation,
                fencing_token: ownership.fencing_token,
                proof_expires_at: ownership.lease_expires_at,
            },
            "chaos workload fence",
        )
        .await;
}

async fn leader(faults: &dyn Faults, among: &[u64]) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        for node in among {
            let address = &faults.nodes()[*node as usize - 1].address;
            if let Some(mut client) = connect(address, faults.token()).await {
                if let Ok(metrics) = client.cluster_raft_metrics().await {
                    if metrics.state == "Leader" && among.contains(&metrics.node_id) {
                        return metrics.node_id;
                    }
                }
            }
        }
        assert!(Instant::now() < deadline, "no leader among {among:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn voters(faults: &dyn Faults) -> Vec<u64> {
    faults
        .nodes()
        .iter()
        .filter(|node| node.voter)
        .map(|node| node.raft_id)
        .collect()
}

fn fault_window() -> Duration {
    if long_profile() {
        Duration::from_secs(20)
    } else {
        Duration::from_secs(4)
    }
}

fn iterations() -> usize {
    if long_profile() {
        std::env::var("STARLINGS_CHAOS_ITERATIONS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(5)
    } else {
        1
    }
}

// ── Scenarios ───────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_chaos_kill_and_restart_keeps_one_leader_and_every_commit() {
    let _lock = exclusive().await;
    let (mut rng, _guard) = seeded("kill_restart");
    let Some(mut faults) = cluster(3, 3).await else {
        return;
    };
    let monitor = Monitor::start(faults.as_ref(), &mut rng);
    monitor.wait_for_commits(2, Duration::from_secs(30)).await;
    for _ in 0..iterations() {
        let all = voters(faults.as_ref());
        let victim = if rng.below(2) == 0 {
            leader(faults.as_ref(), &all).await
        } else {
            rng.pick(&all)
        };
        faults.kill(victim).await;
        let survivors = all
            .iter()
            .copied()
            .filter(|node| *node != victim)
            .collect::<Vec<_>>();
        leader(faults.as_ref(), &survivors).await;
        monitor.wait_for_commits(2, Duration::from_secs(30)).await;
        tokio::time::sleep(fault_window()).await;
        faults.restart(victim).await;
    }
    monitor.wait_for_commits(1, Duration::from_secs(30)).await;
    monitor.finish(faults.as_ref()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_chaos_partitions_isolate_the_minority_and_stale_clients() {
    let _lock = exclusive().await;
    let (mut rng, _guard) = seeded("partition");
    let Some(faults) = cluster(3, 3).await else {
        return;
    };
    let monitor = Monitor::start(faults.as_ref(), &mut rng);
    monitor.wait_for_commits(2, Duration::from_secs(30)).await;
    for _ in 0..iterations() {
        let all = voters(faults.as_ref());
        let isolated = rng.pick(&all);
        let majority = all
            .iter()
            .copied()
            .filter(|node| *node != isolated)
            .collect::<Vec<_>>();
        // A client connected before the partition keeps its connection.
        let mut stale = client(faults.as_ref(), isolated).await;
        faults.block(&[isolated], &majority).await;
        faults.block(&majority, &[isolated]).await;
        leader(faults.as_ref(), &majority).await;
        monitor.wait_for_commits(2, Duration::from_secs(30)).await;
        let read = tokio::time::timeout(
            Duration::from_secs(10),
            stale.cluster_authority_audit_events(0, 1),
        )
        .await;
        assert!(
            !matches!(read, Ok(Ok(_))),
            "a stale client on the isolated node obtained a quorum read"
        );
        let isolated_node = faults.nodes()[isolated as usize - 1].clone();
        let mut stale = client(faults.as_ref(), isolated).await;
        let write = tokio::time::timeout(
            Duration::from_secs(10),
            stale.submit_signed_authority_command(faults.principal().sign(
                AuthorityCommand::ClaimOwnership {
                    operation_id: uuid::Uuid::new_v4().to_string(),
                    agent_id: uuid::Uuid::new_v4().to_string(),
                    owner_node_id: isolated_node.application_node_id.clone(),
                    ttl_seconds: 15,
                    expected_fencing_token: None,
                    actor: format!("system-node:{}", isolated_node.application_node_id),
                    reason: "stale minority write".into(),
                    proposed_at: Utc::now(),
                },
            )),
        )
        .await;
        assert!(
            !matches!(write, Ok(Ok(_))),
            "the isolated minority committed a write"
        );

        // One-way: the majority leader cannot reach one follower, which still
        // reaches the leader; no node's committed leader goes back.
        faults.heal().await;
        let current = leader(faults.as_ref(), &all).await;
        let follower = rng.pick(
            &all.iter()
                .copied()
                .filter(|node| *node != current)
                .collect::<Vec<_>>(),
        );
        faults.block(&[current], &[follower]).await;
        tokio::time::sleep(fault_window()).await;
        monitor.wait_for_commits(1, Duration::from_secs(30)).await;
        faults.heal().await;
    }
    monitor.wait_for_commits(1, Duration::from_secs(30)).await;
    monitor.finish(faults.as_ref()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_chaos_latency_and_clock_faults_keep_authority_time_monotonic() {
    let _lock = exclusive().await;
    let (mut rng, _guard) = seeded("latency_clock");
    let Some(faults) = cluster(3, 3).await else {
        return;
    };
    let monitor = Monitor::start(faults.as_ref(), &mut rng);
    monitor.wait_for_commits(2, Duration::from_secs(30)).await;
    for node in voters(faults.as_ref()) {
        faults
            .delay(
                node,
                Duration::from_millis(5 + rng.below(10)),
                Duration::from_millis(10),
            )
            .await;
    }
    monitor.wait_for_commits(3, Duration::from_secs(60)).await;
    faults.heal().await;

    // A skewed follower's delegations fall outside the bounded validity
    // window, so its writes fail closed while the others keep committing; a
    // leader whose clock jumps back may refuse fresh proofs, but the
    // replicated authority clock never regresses and no commit is lost.
    let all = voters(faults.as_ref());
    let current = leader(faults.as_ref(), &all).await;
    let skewed = rng.pick(
        &all.iter()
            .copied()
            .filter(|node| *node != current)
            .collect::<Vec<_>>(),
    );
    if faults.set_clock_offset(skewed, 45).await {
        monitor.wait_for_commits(2, Duration::from_secs(30)).await;
        assert!(faults.set_clock_offset(current, -120).await, "clock jump");
        tokio::time::sleep(fault_window()).await;
        faults.heal().await;
        monitor.wait_for_commits(2, Duration::from_secs(60)).await;
        let mut reader = client(faults.as_ref(), current).await;
        let mut committed = Vec::new();
        let mut after = 0;
        loop {
            let page = reader
                .cluster_authority_audit_events(after, 1_000)
                .await
                .expect("authority events");
            let Some(last) = page.events.last() else {
                break;
            };
            after = last.sequence;
            committed.extend(page.events.iter().filter_map(|event| event.committed_at));
        }
        assert!(
            committed.windows(2).all(|pair| pair[0] <= pair[1]),
            "replicated authority time regressed across clock skew and a jump"
        );
        let _ = reader.close().await;
    } else {
        eprintln!(
            "cluster chaos: clock skew and jump need libfaketime (install faketime or set STARLINGS_LIBFAKETIME); clock faults skipped"
        );
    }
    monitor.wait_for_commits(1, Duration::from_secs(30)).await;
    monitor.finish(faults.as_ref()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_chaos_revoked_raft_certificate_is_refused_mid_flight() {
    let _lock = exclusive().await;
    let (mut rng, _guard) = seeded("revocation");
    if std::env::var_os("STARLINGS_CHAOS_HOSTS").is_some()
        && std::env::var_os("STARLINGS_CHAOS_ALLOW_TRUST_CHANGE").is_none()
    {
        eprintln!(
            "cluster chaos: the revocation scenario changes live trust on the hosts; run it last with STARLINGS_CHAOS_ALLOW_TRUST_CHANGE=1"
        );
        return;
    }
    let Some(faults) = cluster(4, 3).await else {
        return;
    };
    let learner = faults
        .nodes()
        .iter()
        .find(|node| !node.voter)
        .expect("a learner node")
        .raft_id;
    let monitor = Monitor::start(faults.as_ref(), &mut rng);
    monitor.wait_for_commits(2, Duration::from_secs(30)).await;
    let mut revoked = client(faults.as_ref(), learner).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while revoked.cluster_authority_audit_events(0, 1).await.is_err() {
        assert!(
            Instant::now() < deadline,
            "learner never served a quorum read"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    let voter = voters(faults.as_ref())[0];
    let mut operator = client(faults.as_ref(), voter).await;
    let status = operator.cluster_reconfiguration_status().await.unwrap();
    let mut catalog = status.members.clone();
    catalog.remove(&learner);
    for node in catalog.values_mut() {
        node.transport_peer_ca_sha256 = faults.peer_ca_sha256();
    }
    let signer = {
        let key = faults.principal().key.clone();
        starlings_sdk::AuthoritySigner::new(
            faults.principal().id.clone(),
            faults.principal().generation,
            None,
            move |payload| key.sign(payload).as_ref().to_vec(),
        )
    };
    let changed = operator
        .propose_cluster_trust_change(
            catalog,
            None,
            status.transport_trust_generation,
            "revoke the learner's Raft certificate",
            &faults.principal().cluster_id,
            &signer,
        )
        .await
        .expect("live trust change");
    assert!(changed.settled && !changed.members.contains_key(&learner));
    let refused = tokio::time::timeout(
        Duration::from_secs(40),
        revoked.cluster_authority_audit_events(0, 1),
    )
    .await;
    assert!(
        !matches!(refused, Ok(Ok(_))),
        "the revoked peer still reached the quorum"
    );
    monitor.wait_for_commits(2, Duration::from_secs(30)).await;
    let _ = revoked.close().await;
    let _ = operator.close().await;
    let _ = monitor.stop.send(true);
    for task in monitor.tasks {
        let _ = task.await;
    }
    assert!(monitor.ledger.lock().unwrap().violations.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_chaos_five_nodes_survive_two_failures() {
    let _lock = exclusive().await;
    let (mut rng, _guard) = seeded("five_node");
    let Some(mut faults) = cluster(5, 5).await else {
        return;
    };
    let monitor = Monitor::start(faults.as_ref(), &mut rng);
    monitor.wait_for_commits(2, Duration::from_secs(30)).await;
    let mut all = voters(faults.as_ref());
    let first = rng.pick(&all);
    all.retain(|node| *node != first);
    let second = rng.pick(&all);
    all.retain(|node| *node != second);
    faults.kill(first).await;
    faults.kill(second).await;
    leader(faults.as_ref(), &all).await;
    monitor.wait_for_commits(3, Duration::from_secs(45)).await;
    faults.restart(first).await;
    faults.restart(second).await;
    monitor.wait_for_commits(1, Duration::from_secs(30)).await;
    monitor.finish(faults.as_ref()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cluster_chaos_compromised_node_cannot_act_without_a_principal() {
    let _lock = exclusive().await;
    let (_rng, _guard) = seeded("compromised_node");
    let Some(faults) = cluster(3, 3).await else {
        return;
    };
    let target = faults.nodes()[1].clone();
    let mut node = client(faults.as_ref(), 1).await;
    // (a) Transport and application credentials alone cannot mutate
    // membership or ownership.
    let unsigned = node
        .set_cluster_member_state(
            target.application_node_id.clone(),
            starlings_sdk::ClusterMemberState::Revoked,
            1,
            "compromised node revocation attempt",
        )
        .await
        .unwrap_err();
    assert!(unsigned.to_string().contains("principal"), "{unsigned}");
    let forged_principal = Principal {
        id: uuid::Uuid::new_v4().to_string(),
        ..Principal::generate().0
    };
    let forged = node
        .submit_signed_authority_command(forged_principal.sign(AuthorityCommand::ClaimOwnership {
            operation_id: uuid::Uuid::new_v4().to_string(),
            agent_id: uuid::Uuid::new_v4().to_string(),
            owner_node_id: target.application_node_id.clone(),
            ttl_seconds: 15,
            expected_fencing_token: None,
            actor: format!("system-node:{}", faults.nodes()[0].application_node_id),
            reason: "unenrolled principal claim".into(),
            proposed_at: Utc::now(),
        }))
        .await
        .unwrap_err();
    assert!(forged.to_string().contains("not enrolled"), "{forged}");

    // (b) A tenant principal cannot act for another tenant.
    let tenant_document = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let tenant_key = Ed25519KeyPair::from_pkcs8(tenant_document.as_ref()).unwrap();
    let tenant = AuthorityPrincipal {
        principal_id: uuid::Uuid::new_v4().to_string(),
        public_key: hex(tenant_key.public_key().as_ref()),
        kind: AuthorityPrincipalKind::Tenant,
        tenant_id: Some(uuid::Uuid::new_v4().to_string()),
        allowed_command_classes: BTreeSet::from([AuthorityCommandClass::Ownership]),
        generation: 1,
        revoked: false,
        expires_at: None,
    };
    let actor = format!("system-node:{}", faults.nodes()[0].application_node_id);
    node.submit_signed_authority_command(faults.principal().sign(
        AuthorityCommand::EnrollPrincipal {
            operation_id: uuid::Uuid::new_v4().to_string(),
            principal: tenant.clone(),
            expected_generation: None,
            actor: actor.clone(),
            reason: "chaos tenant principal".into(),
            proposed_at: Utc::now(),
        },
    ))
    .await
    .expect("enroll tenant principal");
    let tenant_signer = Principal {
        cluster_id: faults.principal().cluster_id.clone(),
        id: tenant.principal_id.clone(),
        generation: 1,
        key: Arc::new(tenant_key),
    };
    let foreign = node
        .submit_signed_authority_command(tenant_signer.sign(
            AuthorityCommand::ReserveAgentIdentity {
                operation_id: uuid::Uuid::new_v4().to_string(),
                agent_id: uuid::Uuid::new_v4().to_string(),
                tenant_id: Some(uuid::Uuid::new_v4().to_string()),
                creation_sha256: "0".repeat(64),
                owner_node_id: target.application_node_id.clone(),
                ttl_seconds: 15,
                actor,
                reason: "cross-tenant reservation".into(),
                proposed_at: Utc::now(),
            },
        ))
        .await
        .unwrap_err();
    assert!(foreign.to_string().contains("tenant scope"), "{foreign}");
    // (c) A committed tenant policy epoch does not exist yet; see
    // docs/CLUSTER_CHAOS.md for the blocked scenario.
    let _ = node.close().await;
}
