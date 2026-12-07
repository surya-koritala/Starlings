# Cluster chaos harness

`tests/src/cluster_chaos.rs` (#315) runs real `starlings-server` processes over
mutual TLS, injects seeded faults and checks invariants while the faults are
active. The same scenarios run in two modes.

## Scenarios and invariants

| Test | Faults | Asserts |
|---|---|---|
| `cluster_chaos_kill_and_restart_keeps_one_leader_and_every_commit` | SIGKILL of the leader or a random voter, restart | a survivor leads, the majority keeps committing, the restarted node catches up |
| `cluster_chaos_partitions_isolate_the_minority_and_stale_clients` | bidirectional partition of one voter; one-way partition leader → follower | the majority commits; a client connected before the partition gets neither a quorum read nor a write through the isolated node |
| `cluster_chaos_latency_and_clock_faults_keep_authority_time_monotonic` | 5–15 ms latency with 10 ms jitter per forwarded chunk on every peer link (each Raft RPC is a fresh TLS connection, so this is several delayed round trips); +45 s skew of a follower; −120 s jump of the leader | commits continue under latency and skew; replicated authority time never regresses |
| `cluster_chaos_revoked_raft_certificate_is_refused_mid_flight` | live transport-trust change that removes a running learner's certificate | the revoked peer can no longer reach the quorum; voters keep committing |
| `cluster_chaos_five_nodes_survive_two_failures` | five voters, two killed | the remaining three elect a leader and commit |
| `cluster_chaos_compromised_node_cannot_act_without_a_principal` | a node with valid transport and API credentials | unsigned or unenrolled-principal mutations and cross-tenant reservations fail closed |

During every run a monitor polls each node's local Raft view
(`get_cluster_raft_metrics`) and destination fences, and one workload client
per node claims and renews agent ownership through the quorum and installs the
exact fence on the owner. An isolated leader keeps its role and holds a
client's request until it rejoins, so only that node's workload client waits;
the majority's clients keep committing. Violations fail the scenario: a node
whose committed leader goes back (OpenRaft names a leader by term and node id
and lets the higher node id win a contested term, so two nodes may lead one
term in turn, but a node's committed vote never moves back), a destination
whose fencing token goes backwards, a destination admitting a foreign owner,
and, at the end, any quorum-acknowledged write missing from a node's
authority event chain (#433).

Each scenario prints its seed. A failure prints
`STARLINGS_CHAOS_SEED=<seed>`; set it to replay the same victim choice,
latencies and each node's workload order.

The compromised-node policy-epoch case ("cannot enforce a policy epoch lower
than the committed one") has no kernel feature to test yet: a quorum-committed
tenant policy epoch does not exist. It stays open with that dependency.

## Profiles

- **Short** (default): one iteration with 4 s fault windows. It runs inside
  `cargo test --workspace --exclude tauri-app` on Linux. On macOS and Windows,
  local mode prints a skip notice because it needs the `127.0.0.0/8` loopback
  range; hosts mode works from any Unix runner.
- **Long**: `STARLINGS_CHAOS_PROFILE=long` with
  `STARLINGS_CHAOS_ITERATIONS` (default 5) and 20 s fault windows. The
  `cluster-chaos` workflow runs it with libfaketime installed.

```sh
cargo test -p integration-tests cluster_chaos
STARLINGS_CHAOS_PROFILE=long STARLINGS_CHAOS_ITERATIONS=10 cargo test -p integration-tests cluster_chaos
STARLINGS_CHAOS_SEED=1234 cargo test -p integration-tests cluster_chaos_partitions
```

## Local mode

Node `n` listens for Raft on `127.0.0.(10+n)` and binds its outbound peer
connections to that address (`bind_outbound_to_listen_ip = true`). Peers reach
it through an in-test fault proxy that identifies the caller by source address,
so faults apply per directed link. SIGKILL and restart act on the real process.
Ports come from below the kernel's ephemeral range, and a node counts as
started only when its own application identity answers on its address.
Clock faults need libfaketime (`apt install faketime`, or set
`STARLINGS_LIBFAKETIME`); without it the clock part of that scenario prints a
skip notice. Every node rereads its timestamp file on each clock call, so the
harness replaces the file atomically: libfaketime 0.9.10+2024 exits a process
that reads a half-written file. The harness uses `STARLINGS_SERVER_BIN`, else
`target/<profile>/starlings-server`, building it when missing.

## Hosts mode

Set `STARLINGS_CHAOS_HOSTS` to a hosts file and the scenarios run against
provisioned machines; faults run `starlings-chaos` over SSH. Run the harness
from a machine inside the same network (for example the CI build box), because
it connects to each node's application port on the private address.

### What each host needs

- Ubuntu 22.04/24.04 (x86_64 or arm64) with systemd, `iptables`, `iproute2`
  (`tc`) and the `sch_netem` module (`linux-modules-extra-$(uname -r)` on EC2
  kernels), `timedatectl`, and OpenSSH.
- An SSH user with key authentication and passwordless `sudo`.
- Ports: TCP 7443 (application syscalls) open to the harness runner; TCP 8788
  (Raft mTLS) open between the cluster hosts. Nothing else.
- The Linux `starlings-server` and `starlingsctl` binaries and
  `scripts/chaos/starlings-chaos.sh` installed as `/usr/local/bin/starlings-chaos`.
- TLS material under `/etc/starlings/raft/`: the Raft CA (`ca.pem`), the node's
  server leaf with `serverAuth` and DNS SAN `node-<id>.starlings.chaos`
  (`server.pem`, `server-key.pem`), and its `clientAuth` leaf (`client.pem`,
  `client-key.pem`); keys are root-owned `0600`.
- `/etc/starlings/config.toml` with `[cluster_raft]` and the complete member
  catalog, `/etc/starlings/server.env` with `STARLINGS_SERVER_TOKEN`,
  `STARLINGS_SERVER_CONFIG` and `STARLINGS_SERVER_ALLOW_INSECURE_REMOTE=1`
  (plaintext application traffic, acceptable only on a private test network),
  and the `starlings-server` unit with `Restart=no` so a SIGKILL stays down
  until the harness restarts it.

`scripts/chaos/provision_cluster.py` does all of this from a plan, issuing the
CA, leaves and an Ed25519 operator principal (`transport_admin` included) with
OpenSSL 1.1.1+:

```json
{
  "ssh": {"user": "ubuntu", "key": "~/.ssh/chaos.pem", "options": ["-o", "StrictHostKeyChecking=accept-new"]},
  "binaries": {"server": "target/release/starlings-server", "ctl": "target/release/starlingsctl"},
  "application_port": 7443,
  "raft_port": 8788,
  "nodes": [
    {"raft_id": 1, "ssh_host": "203.0.113.11", "private_ip": "10.0.0.11"},
    {"raft_id": 2, "ssh_host": "203.0.113.12", "private_ip": "10.0.0.12"},
    {"raft_id": 3, "ssh_host": "203.0.113.13", "private_ip": "10.0.0.13"},
    {"raft_id": 4, "ssh_host": "203.0.113.14", "private_ip": "10.0.0.14", "voter": false},
    {"raft_id": 5, "ssh_host": "203.0.113.15", "private_ip": "10.0.0.15"}
  ]
}
```

```sh
python3 scripts/chaos/provision_cluster.py plan.json chaos-out
STARLINGS_CHAOS_HOSTS=$PWD/chaos-out/hosts.json cargo test -p integration-tests cluster_chaos
```

Five hosts cover every scenario: the five-node scenario needs five voters, and
the revocation scenario needs one learner (`"voter": false`), so provision it
once with five voters and once with four voters plus a learner, or skip one. A
scenario the hosts cannot satisfy prints a skip notice. The revocation scenario
changes live trust and leaves every `config.toml` at the pre-change
generation, so in hosts mode it runs only with
`STARLINGS_CHAOS_ALLOW_TRUST_CHANGE=1`; run it last and reprovision afterwards:

```sh
STARLINGS_CHAOS_HOSTS=$PWD/chaos-out/hosts.json STARLINGS_CHAOS_ALLOW_TRUST_CHANGE=1 \
  cargo test -p integration-tests cluster_chaos_revoked
```

### Hosts file

```json
{
  "token": "<STARLINGS_SERVER_TOKEN>",
  "principal": {"cluster_id": "<authority_cluster_id>", "id": "<principal uuid>", "generation": 1,
                "key": "/abs/path/principal.pk8"},
  "ssh": {"user": "ubuntu", "key": "/abs/path/key.pem", "options": [], "script": "/usr/local/bin/starlings-chaos"},
  "peer_ca_sha256": ["<sha256 of the Raft CA DER>"],
  "nodes": [
    {"raft_id": 1, "address": "10.0.0.11:7443", "application_node_id": "<uuid>", "voter": true,
     "ssh_host": "203.0.113.11", "raft_ip": "10.0.0.11"}
  ]
}
```

Nodes are listed in `raft_id` order starting at 1. The principal key is an
owner-only Ed25519 PKCS#8 v2 DER file.
