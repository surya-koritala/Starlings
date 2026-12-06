# Distributed control-plane consistency contract

This document is the normative consistency and failure contract for the
multi-node foundation tracked by issue #122. It describes the implementation
that exists now and the invariants a production distributed kernel must add.
It is not a production-readiness claim.

## Operating a cluster with starlingsctl

`starlingsctl cluster --help` lists the existing kernel-backed operator commands and
the tracked commands whose backends remain unavailable. The operator uses the
normal authenticated `KernelClient` boundary. No Rust program is required to
admit nodes or inspect the resulting membership.

Configure `STARLINGS_SERVER_TOKEN` for the authorized operator connection and the
shared verified TLS profile with `STARLINGS_TLS_CA` and
`STARLINGS_TLS_SERVER_NAME`. Joining a node requires both live connections:

```sh
starlingsctl cluster join --authority 127.0.0.1:7777 --node 127.0.0.1:7777 \
  --node-server-name authority.example --reason "initial authority membership"
starlingsctl cluster join --authority 127.0.0.1:7777 --node 127.0.0.1:7778 \
  --node-server-name node-two.example --reason "admit second node"
starlingsctl cluster join --authority 127.0.0.1:7777 --node 127.0.0.1:7779 \
  --node-server-name node-three.example --reason "admit third node"
starlingsctl --addr 127.0.0.1:7777 cluster members
```

The node inherits the authority's verified TLS CA profile. Use `--node-ca` and
`--node-server-name` together for a distinct trust profile, and `--node-token`
when the node uses a different credential. The full challenged admission checks
the node information, negotiated protocol and live signature before registration;
an identity change during that sequence fails closed with a distinct diagnostic.
Joining does not change Raft voters or peer transport trust; those change live
through `reconfigure-voters` and `reconfigure-trust` (see [To change
voters](#to-change-voters)), and bootstrap stays in startup configuration.

Node availability and profile changes require the reviewed `--generation`:

```sh
starlingsctl --addr 127.0.0.1:7778 cluster node-availability draining \
  "stop new placement" --generation 0 --operation-id 550e8400-e29b-41d4-a716-446655440000
starlingsctl --addr 127.0.0.1:7777 cluster member-state NODE_ID left \
  "clean leave" --generation 1
starlingsctl --addr 127.0.0.1:7777 cluster ownerships --limit 100
```

Other backed verbs are `node-profile`, `cert-prepare`, `cert-activate`,
`cert-abort`, `cert-finalize`, `fence-install`, `fence-retire` and `fence-show`.
Certificate staging/abort/finalization require the configured replicated
authority. Activation reconnects to the candidate leaf and runs the challenged
re-admission at the exact returned member generation. Fence mutations consume
the exact JSON ownership proof, retaining its term, generation, token and expiry;
they do not manufacture ownership or weaken the destination admission barrier.

Every write prints its attempted UUID before network I/O and returns the UUID
with the actual kernel record on success. Supply `--operation-id` to retain one
before the first attempt and reuse the exact generation, reason and payload on
retry. Challenged writes derive a distinct stable challenge UUID from that
mutation UUID, or accept an explicit `--challenge-operation-id`. Read verbs print
JSON directly. New writes refuse a server that lacks
`cluster-operation-receipts-v1`, because older local servers could ignore UUIDs.

The schema-v16 local operator ledger binds canonical UUID, request digest and
the admitted principal/node scope after current authorization. It reserves
bounded reply capacity before dispatch, retains at most 4,096 receipts and
64 MiB of reply/reservation bytes, and never automatically evicts an unresolved
entry. Completed replies are historical outcomes; replay does not restore an old
node generation or reactivate a retired fence. Read current state before using
the record for another operation. Autonomous ownership claim/renew/release
retain their existing replicated receipt behavior; this operator ledger does
not add a lifetime quota to lease maintenance or promise local lease replay.

An interrupted operation can leave a durable `pending` receipt before or after
the underlying mutation commits. Reusing that UUID returns a non-retryable
conflict requiring explicit state/audit reconciliation, without re-executing the
mutation. A successfully persisted reply can be replayed after restart or a lost
network response. This is bounded at-most-once admission with fail-closed
ambiguity, not an atomic exactly-once mutation-and-receipt transaction or the
distributed side-effect guarantee tracked in #316. Shared-secret connections
remain trusted-system actors; independent end-user authority delegation remains
a separate control-plane requirement.

`draining` already rejects new work at the destination and in placement. It
does not relocate existing agents, report completed drain, or prove safe stop.
`reconfiguration-status`, `reconfigure-voters` and `reconfigure-trust` are
backed by the live reconfiguration syscalls (#306). `migrate-agent` remains
unavailable under #310, and `drain-node`, `upgrade-node` and `remove-node`
under #314, which depends on #310. They are listed in help and fail with a
nonzero exit until their kernels exist. Issue #307 retains that complete
dependency scope and must not close merely because the currently backed
commands can land first.

## Current maturity and authority model

The default, single-node configuration retains the original designated
SQLite authority for compatibility. When the strict, default-off
`[cluster_raft]` mode is enabled, public membership and ownership mutations are
instead committed through an OpenRaft majority, and their reads pass an
OpenRaft linearizability barrier. A request received by a follower is forwarded
to the elected leader over the same identity-pinned mTLS transport. A minority
or isolated former leader cannot commit or locally apply an authority mutation.
This provides product authority election and failover for the operations moved
behind that mode; it does not make the whole distributed kernel production
ready.

The kernel now contains a durable OpenRaft storage-v2 substrate and an
executable peer runtime with separate generation-fenced transport-trust and
voter plans. Votes, committed and purged pointers,
consecutive log entries, deterministic
membership and ownership state, idempotency receipts, applied state and
membership, and current snapshots share the existing SQLCipher-capable SQLite
database, WAL,
`synchronous=FULL`, backup/restore, and process-lease boundary. Open validates
all serialized state and fails closed on corruption. The upstream OpenRaft
storage conformance suite plus restart, idempotency, and malformed-record
regressions qualify that storage contract.

`cluster_runtime` supplies bounded, versioned AppendEntries, Vote, and snapshot
RPCs over mutual TLS. CA validation is necessary but not sufficient: outbound
connections verify the exact member server leaf, inbound connections bind the
exact client leaf to the claimed stable node ID, and the authenticated source
must match the vote identity inside each RPC. Configuration rejects duplicate
endpoints, certificate fingerprints, and identity keys. The internal protocol
also carries delegated authority writes and linearizable reads for follower
forwarding. Every external write includes a 30-second, domain-separated
Ed25519 proof from the source node's durable application identity. The proof
binds the caller-stable operation UUID, semantic command digest, canonical
system-node actor, issuance, and expiration. Both the origin and leader require
that identity to match the authenticated Raft source and an active replicated
application member. The leader then replaces only the forwarded mutation's
proposed timestamp with its own clock and rejects internal
initialization/barrier/clock commands on that path, so a follower cannot force a
future authority time. A
three-node regression proves election, application
state replication, majority failover, follower forwarding, durable restart
catch-up, old-term fencing, and that authority writes fail closed without a
quorum. Separate regressions reject
certificate/node spoofing, embedded vote spoofing, wrong-but-CA-valid server
leaves, oversized frames, and invalid bounds.

Configured Raft peers can no longer forward a bare external command or claim
another node's actor: the leader independently verifies the application-node
delegation described above. Each external mutation additionally requires an
independent operator or tenant Ed25519 signature over that same canonical
command digest. A token or system-node label cannot substitute for this proof.
The origin and leader check the current replicated public-key registry,
principal generation, allowed command class, cluster, operation UUID, digest,
signature and bounded expiration. Replicated application repeats the check
before new execution or receipt replay; a revoked principal cannot replay an
old proof. Proof generation, issuance and signature are authentication envelope
fields, so a newly authorized proof can replay the same principal/operation/body
without changing the durable semantic request identity.

Membership, principal enrollment/revocation and transport administration are
operator classes. Tenant principals have ownership permission only, tied to
one canonical tenant and immutable ownership-directory scope. They cannot
adopt foreign or legacy unscoped ownership records. A fresh tenant claim binds
an unused authority UUID to that tenant; it does not establish a distributed
atomic destination creation transaction. Authority membership, certificate
and ownership audit actors record `principal:<verified-id>`; older actor-string
rows remain readable. No node stores the operator/tenant private key. The SDK
signing callback stays on the caller side, and token-only mutable quorum paths
fail closed. Legacy single-node authority remains the separate disabled-mode
compatibility path.

For `starlingsctl cluster join`, `member-state`, and certificate mutations in
replicated mode, provide `--principal-id UUID --principal-generation N
--principal-cluster-id UUID --principal-key PATH`. The explicit cluster UUID
must match the authority before any signing or mutation, so a target cannot
select a different cluster for a reused principal key. The file is Ed25519 PKCS#8 DER,
limited to 4 KiB and verified as a current-owner-only regular file through the
same no-follow Unix or Windows ACL/reparse boundary as private operator
storage. Key bytes are read only by the client, never sent to a node or printed.
The client signs the exact challenge and mutation commands; the API token still
authenticates the connection. Retries retain the challenge/mutation UUIDs and
body, while each attempt carries a fresh independently verified proof.

A host compromise that exposes both the Raft and application private keys
does not supply an enrolled principal signature. Production state machines pin
the immutable operator public-key genesis even on pristine snapshot receivers.
Incoming snapshots cannot replace applied receipts, the seed or the known
clock floor, and signed projections are reproduced from verified committed
history. This implements independent command authorization; external
compromised-host, partition and clock qualification remains required by #122.

`starlings-server` constructs and owns this runtime when `[cluster_raft].enabled`
is true. Startup reads bounded no-follow PEM inputs, requires owner-only private
keys on Unix and validates the local certificate fingerprints against the
exact trusted peer record. A pristine store requires explicit `bootstrap =
true`; the same setting is restart-safe because an already initialized node is
verified instead of reinitialized. Omitting `voter_ids` at generation zero
preserves the original all-members-are-voters behavior; an explicit
generation-zero subset is also supported. Bootstrap commits the complete
transport catalog and its digest even when some trusted peers begin as
learners. A later voter change must advance the durable generation by one. The
current leader first commits the exact generation and target digest into
OpenRaft membership, catches up every incoming voter as a learner, and then
completes joint consensus while retaining non-voters as learners. Startup
resumes only the matching intent or joint configuration and rejects stale,
skipped, conflicting, foreign-node, transport-catalog, and transport-identity
state. A transport-trust change separately advances its own generation and
atomically replaces the complete peer map while preserving every current
voter. The target may add learners, remove only non-voters, change endpoints,
or rotate exact server/client leaves and accepted CA roots. A node accepts
OpenRaft metadata only from the complete digest-verified durable prior catalog
or the exact configured target. Multiple roots or old-leaf overlap require an
absolute expiration no more than 30 days away; every fresh RPC checks that
deadline before accepting an overlap leaf. SIGINT/SIGTERM closes the peer
listener and OpenRaft task cleanly.
Startup also verifies that the
local application UUID and Ed25519 public key match the durable node identity
before the process can join the quorum. When durable authority state already
exists, application endpoint/TLS validation waits for a linearizable quorum
read that advances the replicated clock; a restarted minority cannot use stale
persisted time to extend a rollout window.

All voters supply one identical immutable application genesis document and
initial operator public-key set on the first bootstrap. Operator seeds must
have generation one, principal-admin permission, no revocation/expiry, unique
canonical IDs/keys, and keys distinct from application-node identities. Live
enrollment and revocation are majority-committed commands; they cannot change
the original configured seed. Nodes refuse missing seeds or mismatched seed
keys/permissions rather than inventing machine-derived principal credentials.
Later transport changes continue to publish that exact seed
separately from the complete current challenged application membership and the
current Raft transport subset. The replicated state machine owns challenged
join, membership generation and audit, leave/revocation, bounded
application-listener certificate rollout and audit, ownership
claim/renew/release, a monotonic authority clock, and exact caller-stable
operation receipts. The SDK exposes explicit operation-ID variants for safe
replay after an ambiguous authority response. An application endpoint
certificate fingerprint is independent from the Raft transport certificate and
may be omitted only when that application listener does not use TLS.

Application-listener rotation is a replicated prepare/activate/finalize state
machine. Prepare authorizes a new challenged leaf only until a replicated
deadline while retaining the current leaf. Activation requires another fresh
challenged registration and retains the previous leaf only for a bounded
replicated overlap. Abort is prepared-only; finalize is rejected until the
overlap ends. Discovery and startup use replicated authority time, and retired
or aborted candidate fingerprints cannot be reused. Thus a stalled rollout
automatically narrows trust instead of leaving an unbounded extra leaf.

The OpenRaft voter set can remove or promote peers already present in the
current transport-trust catalog. Its target is generation-fenced, incoming
voters catch up as learners, OpenRaft performs joint consensus, and the pinned
catalog digest rejects additions or identity changes disguised as voter
updates. Separate trust generations replace the complete catalog, add learners,
remove only former non-voters, and rotate exact server/client leaves plus CA
roots through an expiring overlap. Exact restart,
stale/skipped/conflicting-generation, mixed voter/trust, catalog-drift,
addition/removal, and retired-credential regressions cover both transitions.
A peer removed only from voting remains a replicated learner and stays trusted
until a later transport generation explicitly removes it.

Every replicated ownership revision now records the OpenRaft leader term from
its committed log ID. The managed client copies that term and the lease's exact
expiry into the destination proof. A workload node durably binds
cluster/owner/term/generation/token/expiry, rejects lower terms and stale or
conflicting revisions, and stops admitting new mutations at the exact expiry
boundary. Proof installation also rejects an expiry more than the maximum
five-minute lease plus 30 seconds ahead of the destination clock, and mutation
admission fails if the clock moves behind the fence's installation time. This
gives a partitioned destination a bounded local stop condition and permanently
fences a term after a newer term is installed. Before a quorum-enabled
destination installs or retires a fence, it performs its own linearizable
authority read and requires the exact active
cluster/owner/term/generation/token/expiry revision. The presenting client is
therefore no longer the source of truth for installation. This is online
quorum verification, not a self-contained offline quorum certificate:
installation fails when no majority can serve the read. It is the explicit
production contract described in [Destination authority contract: online
quorum](#destination-authority-contract-online-quorum); a standalone node keeps
its legacy trusted-system path only for requests that do not require that
contract.

Each workload node owns a separate SQLite database under the existing
single-process storage lease. Agent state is not replicated between nodes.
An explicitly addressed `ClusterClient` remains an unmanaged compatibility
client: it reconstructs an in-memory owner map by listing every connected node
and refuses duplicate agent identifiers. A client built through authenticated
authority discovery instead retains its authority connection. Creation reserves
a UUID at the authority, preinstalls its exact destination fence, creates only
while that proof remains active, and publishes the route last. Before every
managed mutation the client re-reads the authority record, rejects expired or
changed ownership, and installs a same-owner renewal generation before using
it. Managed routes can be renewed explicitly or by an opt-in maintenance worker
that uses fresh authenticated connections, republishes exact fences, and
exposes bounded health.

In enabled mode the authority directory is quorum-replicated. A client with an
enrolled principal signer allocates a quorum-committed immutable identity
before creation (see [Quorum-allocated agent identity](#quorum-allocated-agent-identity)).
The destination row and the replicated record remain two databases, so
creation plus publication is not atomic across databases. It
is durably reconcilable: the
authority exposes a stable paginated ownership directory, reserved-ID creation
cannot cross a retired fence, and discovery or `reconcile_routes` repairs an
expired lease/fence for an exact local agent. An incomplete expired reservation
is first advanced to a newer token, installed at the destination, checked again,
retired, and only then released. Unknown outcomes are reported with the exact
agent id and never blindly replayed.

Consequently, the current multi-node foundation is appropriate for controlled
development and qualification. Authority writes are majority-safe, but
destination execution, placement, migration, Raft trust rotation, quotas, and
workload state are not fully partition tolerant. This must not be advertised
as a production distributed kernel.

## Starting the internal Raft runtime

Each node uses the same exact current transport member list, complete
application-authority catalog, immutable genesis seed, and cluster name, while
`node_id`, `listen_addr`, and private-key paths identify that local process.
Certificate fingerprints are lowercase SHA-256 hex for the leaf certificate
in the corresponding PEM. Paths must be absolute; private keys must be regular,
owner-only files on Unix and no TLS input may be a symbolic link.

```toml
[cluster_raft]
enabled = true
bootstrap = true
node_id = 1
authority_cluster_id = "2d1b98c1-6caf-4ed4-b87f-55acde52d1ee"
listen_addr = "10.0.0.11:8788"
cluster_name = "production-starlings"
# Required: the only destination contract (no offline certificate mode).
destination_authority = "online_quorum"
voter_ids = [1, 2, 3]
voter_set_generation = 0
transport_trust_generation = 0
# Required only during a bounded overlap generation:
# transport_trust_overlap_not_after = "2026-08-15T00:00:00Z"
server_certificate_path = "/etc/starlings/raft/node-1-server.pem"
server_private_key_path = "/etc/starlings/raft/node-1-server-key.pem"
client_certificate_path = "/etc/starlings/raft/node-1-client.pem"
client_private_key_path = "/etc/starlings/raft/node-1-client-key.pem"
peer_ca_path = "/etc/starlings/raft/peer-ca.pem"

[[cluster_raft.members]]
node_id = 1
application_node_id = "558b5ce5-10a9-4274-9984-f209f0945c89"
application_endpoint = "10.0.0.11:7443"
application_tls_server_certificate_sha256 = "<64 lowercase hex characters>"
endpoint = "10.0.0.11:8788"
server_name = "node-1.internal.example"
tls_certificate_sha256 = "<64 lowercase hex characters>"
# During rotation, the primary value above is the replacement leaf and the
# retired leaf is accepted only until transport_trust_overlap_not_after:
# tls_certificate_sha256_overlap = ["<old 64-character fingerprint>"]
tls_client_certificate_sha256 = "<64 lowercase hex characters>"
# tls_client_certificate_sha256_overlap = ["<old 64-character fingerprint>"]
identity_public_key = "<64 lowercase hex characters>"
```

Add one `[[cluster_raft.members]]` table for every trusted Raft transport peer
in the current generation. `voter_ids` must be a non-empty subset; omitting it
preserves the legacy behavior in which every trusted peer votes. Set `bootstrap = true`
on the first start of every pristine node using generation zero and the
identical catalog. After the membership is durable, operators may set it to
`false`; a pristine or mismatched store then fails startup rather than silently
forming another cluster. Every node must use the same
`authority_cluster_id`, application identity records, transport catalog, voter
target, voter generation, and transport-trust generation. Omit
`application_tls_server_certificate_sha256` only for a non-TLS application
listener; never substitute the Raft transport leaf for a different application
certificate. This configuration moves public membership and ownership
authority into the quorum, but does not replicate agent state or make all agent
operations partition-safe.

At bootstrap, leave `authority_genesis_members` and `authority_members` empty;
both are derived from the exact transport member list. Once challenged
application membership or the transport subset diverges, every node must
publish both catalogs explicitly:

```toml
[[cluster_raft.authority_genesis_members]]
application_node_id = "558b5ce5-10a9-4274-9984-f209f0945c89"
application_endpoint = "10.0.0.11:7443"
application_tls_server_certificate_sha256 = "<64 lowercase hex characters>"
identity_public_key = "<64 lowercase hex characters>"

[[cluster_raft.authority_members]]
application_node_id = "558b5ce5-10a9-4274-9984-f209f0945c89"
application_endpoint = "10.0.0.11:7443"
application_tls_server_certificate_sha256 = "<64 lowercase hex characters>"
identity_public_key = "<64 lowercase hex characters>"
```

Repeat the genesis table for every identity in the original immutable seed.
Its node id and public key remain immutable; its endpoint and TLS field must
track the current challenged binding accepted by the authority.
Repeat the authority-members table for every current durable challenged
identity, including an identity whose Raft transport entry was later removed.
Every current transport entry must exactly match its authority-members record.
Startup compares the immutable seed and complete application catalog with the
replicated quorum state before any Raft membership mutation; a missing, extra,
forged, or stale application identity fails closed.

### To change voters

The primary path is live. An enrolled operator principal with the
`transport_admin` class signs the change; no node restarts:

```sh
starlingsctl --addr 10.0.0.11:7443 cluster reconfiguration-status
starlingsctl --addr 10.0.0.11:7443 cluster reconfigure-voters --voters 1,2 \
  --expected-generation 0 --reason "retire node 3 from voting" \
  --principal-id UUID --principal-generation N --principal-cluster-id UUID \
  --principal-key PATH
```

`--expected-generation` is the durable voter generation from
`reconfiguration-status`. The node submits one signed `ReconfigureRaft`
authority command (`propose_cluster_voter_change` on the wire). The replicated
state machine admits it deterministically against the applied OpenRaft
membership: a stale expected generation (`reconfiguration generation
mismatch`), a skipped one (`reconfiguration generation skip`), a generation
already authorized for a different target (`reconfiguration generation
reuse`), and a change while another voter or trust change has not settled
(`concurrent voter and trust reconfiguration`) are distinct `conflict` errors.
Every node then derives the identical target from the authorization and the
durable membership; the current leader runs the unchanged intent, learner
catch-up and joint-consensus path, and a new leader resumes the exact
authorized target after failover. A removed voter remains a trusted learner
and continues receiving replicated authority state; if the removed voter was
the leader, a remaining voter takes over by election. The reply is the node's
status once the change has settled, or `settled: false` while the leader is
still executing it. A retry with the same `--operation-id` replays the
retained quorum receipt and never authorizes a second change.

Live administration never rewrites `config.toml`. Before the next restart of
any node, set its `voter_ids` and `voter_set_generation` to the converged
values that `reconfiguration-status` reports. A node restarted with the
pre-change generation fails startup ("configured voter-set generation is
stale"), exactly as after a configuration-driven change.

Configuration remains the bootstrap path. Pristine generation-zero clusters
start from it, and the earlier coordinated restart still works: set the same
target `voter_ids` on every participating process, increment
`voter_set_generation` by one and restart enough current voters together for
one of them to lead. Do not remove a peer from `members` or change its
endpoint, identity, certificate fingerprints, server name, or CA in the same
operation; those require a separate transport-trust generation.

### To change transport trust

The primary path is live as well:

```sh
starlingsctl --addr 10.0.0.11:7443 cluster reconfigure-trust \
  --catalog catalog.json --expected-generation 0 \
  --reason "add node 4 as a learner" [--overlap-not-after RFC3339] \
  --principal-id UUID --principal-generation N --principal-cluster-id UUID \
  --principal-key PATH
```

`catalog.json` is the complete target: a JSON object from Raft node id to its
transport entry (`endpoint`, `server_name`, `tls_certificate_sha256`,
`tls_client_certificate_sha256`, their `_overlap` lists,
`identity_public_key` and `transport_peer_ca_sha256`). Start from the
`members` of `reconfiguration-status`. Generation, overlap expiry, catalog
digest and voter metadata are derived exactly as configuration derives them,
so the pinned digest is the same either way. The quorum rejects a target that
omits a current voter, replaces a retained node's identity, or breaks leaf or
CA continuity, with the same rules as the configuration path; then the leader
commits `ReplaceAllNodes`. A newly added node starts pristine with the target
catalog as its configuration, is not in `voter_ids`, and waits for the leader
to replicate it as a learner; admit its challenged application identity
first. Remove a node from voting in a prior voter generation before removing
it from the catalog.

Live trust changes change what each node accepts. Key material is still read
at process start: install a new CA bundle or leaf files, then restart nodes
one at a time with the converged configuration (a rolling restart keeps the
quorum because the generation does not change). Update every node's
`config.toml` to the converged catalog and `transport_trust_generation`
before its next restart; a node restarted with the pre-change generation
fails startup ("configured transport-trust generation is stale").

For the configuration path, keep `voter_ids` and `voter_set_generation`
exactly at their durable values, set the same complete target `members`
catalog on every participating process, and increment
`transport_trust_generation` by one. Restart enough current voters with the
exact target configuration for a leader to form. Before adding a transport
peer, admit its challenged application identity through the existing quorum,
retain the original seed in `authority_genesis_members`, and put the complete
resulting durable membership in `authority_members`; every non-pristine node
preflights those exact catalogs before changing Raft membership. Keep a
removed node's durable application record in `authority_members` until a
separate challenged application-membership protocol has removed it from the
replicated authority.

Rotate Raft leaves or CAs in two transport-trust generations:

1. Build `peer_ca_path` with the old and replacement roots. Put each
   replacement server/client leaf in the primary fingerprint field and each old
   leaf in the corresponding `_overlap` list. Set
   `transport_trust_overlap_not_after` to an absolute instant no more than 30
   days away. Nodes may temporarily run either listed leaf, but overlap leaves
   fail every new RPC after that instant.
2. Move every retained node to the replacement credentials. In the next
   transport-trust generation, remove the old leaves, old CA, overlap lists, and
   expiration. The exact final catalog then rejects the retired credentials.

Live and configured trust changes share the same rules. Trust and voter
generations cannot advance together, generations cannot be skipped or reused
for a different digest, and
retained peers must preserve an application identity, server/client leaf, and
(after generation zero) CA continuity bridge. An expired overlap configuration
cannot start. Successful daemon startup
prints the converged voter generation, transport-trust generation, optional
overlap expiration, exact voter IDs, and pinned catalog digest;
`get_cluster_reconfiguration_status` returns the same values live.

`starlings-server` reads the platform config path by default. A service manager may
set `STARLINGS_SERVER_CONFIG` to an explicit absolute `config.toml` path; relative
paths are rejected.

## Consistency by object

| Object | System of record now | Current consistency | Production requirement |
|---|---|---|---|
| Cluster identity and membership | Replicated authority state when `[cluster_raft]` is enabled; designated SQLite authority otherwise | Enabled mode commits mutations through a majority, requires independent principal key proof plus short-lived application-node delegation, binds the machine to the authenticated Raft source and active membership, and uses linearizable reads; principal enroll/revoke is quorum-backed; application leaves use bounded prepare/activate/finalize trust generations; voter changes use learner catch-up and joint consensus; separate digest-pinned transport-trust generations add/remove learners and rotate exact peer leaves/CA roots; both change live through operator-signed, quorum-admitted syscalls | Independently qualified compromised-host isolation and external partition/clock qualification |
| Node identity | Node-local Ed25519 key plus authority membership certificate fingerprint | Stable across restart; fresh challenges sign application-listener prepare and activation; candidate and previous leaf acceptance expire against replicated time; Raft peer leaves and roots use separately bounded trust epochs | Independent compromised-node and multi-host partition/clock qualification |
| Node availability and placement profile | Node-local SQLite database | Generation-fenced on one node; discovery reads a point-in-time value | Signed or quorum-observed liveness/capacity with staleness bounds |
| Agent identity | Replicated identity record when `[cluster_raft]` is enabled, plus the owning-node SQLite row | A majority allocates each UUID once and binds tenant, creating principal, operation and creation digest immutably; the destination verifies the exact reservation online before creating and returns a signed receipt that publication verifies; aborted/retired identities are permanent tombstones; exact retries return the same receipt and a mismatched local row is never adopted | Migration-aware placement record (#310) and external multi-host backup/restore and partition qualification (#315/#316) |
| Agent ownership and routing | Quorum authority lease registry in enabled mode, destination fence tombstones, plus `ClusterClient` in-memory routes | Ownership mutations and reads are quorum-backed in enabled mode; a destination linearly confirms the exact active revision before fence install/retire; authority-discovered clients reserve, pre-fence, create, and publish exact routes; paginated reconciliation repairs or safely retires partial creation; every mutation revalidates exact term/generation/token/expiry agreement; expiry stops new destination admission; opt-in maintenance renews idle routes; a per-agent admission barrier prevents fence changes or expiry checks from crossing admitted work | Migration-aware ownership transfer (#310) and external partition/clock qualification of the online-only destination contract |
| Agent state and checkpoints | Owning node SQLite database | Transactional on one node; no cross-node replica or migration transaction | Checkpoint/handoff protocol with one committed owner, rollback point, and side-effect boundary |
| Package metadata and trust roots | Node-local package registry and policy | Transactional per node; no cluster convergence guarantee | Versioned trust epoch distributed atomically or by a documented monotonic convergence protocol |
| Authorization policy | Node-local kernel configuration and durable policy state | Enforced consistently across local entry points; not synchronized cluster-wide | Tenant policy epoch included in placement and mutation admission |
| Quotas and accounting | Node-local durable quota ledger | Restart-safe per node; the same tenant can consume limits independently on several nodes | Cluster-wide reservation/commit protocol or conservatively partitioned quota grants |
| Audit | Each node's signed, hash-chained audit outbox; the replicated authority's retained receipts | Node events commit in the transaction of the mutation they describe and carry node id, process incarnation, sequence and an Ed25519 signature; authority events carry quorum sequence, leader term and log index, verified principal and tenant; tenant callers see other tenants' events redacted to identity and chain; collectors report gaps, retention floors, divergence, restarts and unreachable sources | External multi-host collection qualification (#315/#316) and audit coverage of further node-local mutations |
| IPC and delegation | Owning-node kernel | Authorized locally; no cross-node delivery protocol | End-to-end principal/namespace propagation, ordering scope, idempotency key, and delivery guarantee |

## Cluster audit events

Every cluster audit event has an immutable, globally attributable identity
(#433). Two streams exist:

- **Node events.** Each node appends to its `cluster_audit_events` outbox
  inside the same SQLite transaction as the mutation the event describes:
  process start (`node_started`), node availability/profile changes
  (`node_control`) and destination fence installation/retirement
  (`fence_installed`, `fence_retired`). The id is
  `<node_id>/<incarnation>/<sequence>`: the sequence is durable and monotonic,
  and the incarnation is a fresh UUID per process start, so a database
  restored from backup that reuses a sequence still yields a new id. Each event
  chains the previous event's SHA-256 and is signed by the node's durable
  Ed25519 identity key, which is independent of TLS leaf and CA rotation.
  Free-text reasons are recorded only as `reason_sha256`; no secret, prompt or
  tool payload is stored. A rolled-back mutation leaves no event, and the
  crash-injection regression proves the event shares the mutation's commit.
  The newest 65,536 events are retained; pages report `retained_from`, so
  pruning appears to a collector as an explicit retention gap.
- **Authority events.** The replicated state machine commits each accepted
  external authority command and its receipt in one transaction. The event id
  is `<cluster_id>/authority/<sequence>`; the dense quorum sequence, OpenRaft
  leader term and log index, verified principal, tenant scope and command
  digest are chained in sequence order. Every replica serves the identical
  chain, so a lying member is visible as a mismatch.

`list_cluster_audit_events` and `list_cluster_authority_audit_events` page the
two streams by `after_sequence` (read-only access; the authority stream first
passes a linearizable barrier). A tenant caller receives other tenants' events
with identity, chain digests and signature but no kind, subject, actor or
detail, so the chain stays verifiable without disclosure.

The SDK `cluster_audit::AuditCollector` is the user-space collector. It
verifies every node event against the node key from current authority
membership (an unknown, left or revoked source, a key mismatch, a forged event
or a broken authority chain is refused without changing state), ignores exact
duplicates, accepts late events that fill a gap, and persists its cursors
atomically. Its report is `complete` only when every expected source was
reached and verified to its reported head with no missing interval, retention
gap or divergence. Restarts are listed; a source whose head falls behind the
cursor or whose new events do not chain to collected history (for example a
backup restore) is reported as divergence. A failed pull marks the source
unreachable. Collection never blocks or rolls back a committed mutation: the
outbox is the durable evidence, and a collector outage only delays collection.

Collected evidence is retained by the collector; a node's outbox keeps the
newest 65,536 events. Backups and restores copy the outbox with the rest of the
node database, and a restore is detectable as divergence as described above.
The CI job `cluster-audit-evidence` keeps one complete and one intentionally
incomplete collection report as artifacts. They are in-process evidence;
multi-host collection is qualified with the chaos harness (#315).

The [destination authority contract #432](https://github.com/surya-koritala/Starlings/issues/432)
(online-only) and [quorum-allocated immutable agent identity #434](https://github.com/surya-koritala/Starlings/issues/434)
are implemented with in-process CI evidence, as is [globally attributable
durable audit #433](https://github.com/surya-koritala/Starlings/issues/433);
their external multi-host qualification remains open. Neither these nor independent principal proof complete epic #122.

## Current operation semantics

- In enabled mode, a challenged join, clean leave, or identity revocation
  succeeds only after a majority commits the member row, authority generation,
  and audit evidence. Disabled mode retains the single-node transaction path.
- Authenticated discovery reads one atomic membership snapshot, connects to
  every active endpoint, proves the advertised identity and fingerprint, and
  re-reads membership. Any change during assembly returns a retryable conflict.
- Placement considers the load and declared constraints reported by connected
  active nodes. Capacity is advisory and has no signed freshness guarantee.
- Managed agent creation allocates a UUID, commits an expiring authority
  reservation for that UUID/node, preinstalls the exact destination fence,
  creates the local agent while holding a shared fence guard, verifies the
  returned UUID, and publishes the route. A delayed create with a stale or
  retired proof is rejected before local state is created.
- Agent turns, tool calls, cancellation, memory writes, storage writes,
  checkpoint writes, and lifecycle mutations are authorized and committed by
  the owning node. An operator/control-plane client can install a durable
  highest-term/token destination fence; after installation, unfenced calls and
  stale, expired, retired, foreign-cluster, or cross-agent proofs fail closed.
  Term, generation, token, and expiry must all match the durable record.
  Verification and the complete protected operation share one per-agent read
  barrier, while install and retirement take its exclusive side. A newer fence
  therefore waits for an admitted operation instead of crossing a
  verify-to-execute gap. Expiry is checked at admission and does not cancel or
  roll back a side effect admitted before the deadline. The typed SDK covers
  fenced lifecycle, turn, stream, cancellation, and tool calls. A fenced stream
  holds the same barrier for its complete lifetime; ordinary streams remain
  rejected after fence installation. Its cancellation registration is bound to
  the exact proof, so an old owner can drain its admitted stream even when a
  handoff writer is queued, but a delayed cancel cannot signal a later
  request-id reuse under a new fence.
- Ownership claims are system-scoped authority operations. A new record starts
  at token 1; renewal preserves the token; release retains a tombstone; and
  transfer after release or expiry requires the exact old token and allocates a
  strictly greater token. Unknown, inactive, or revoked owner nodes fail closed.
  Clean leave is blocked while an unexpired lease remains; terminal member
  revocation releases every owned record in the same authority transaction.
- Rebuilding routing lists durable agents on every connected node and pages the
  complete authority ownership directory in stable agent-id order. A managed
  rebuild requires each local agent to match one authority record. Exact local
  state can recover an expired lease and missing/stale fence; an unexpired
  pre-creation reservation remains pending; an expired reservation without a
  local agent is fenced with a newer token, rechecked, retired, and released.
  A released tombstone with local state, an unknown record, missing authority
  evidence, or a duplicate local identifier is a fail-closed conflict.
- Automatic maintenance is explicit opt-in because it retains an authenticated
  connector and performs background authority/destination mutations. Its TTL
  and interval are validated to leave a retry window. Each cycle renews known
  routes and republishes exact fences; per-route failures remain visible in
  `maintenance_status`. Dropping the `ClusterClient` aborts the worker.

## Failure and retry semantics

| Event | Required current behavior | What remains before production |
|---|---|---|
| Membership authority loss | Enabled mode elects a replacement while a majority remains; a minority or isolated old leader rejects authority writes and linearizable reads; exact voter and transport-trust changes are restart-safe, and a new leader resumes the exact quorum-authorized live change | Externally qualified partition/latency behavior |
| Workload node loss | Calls to that node fail; another node must not recreate or resume its agents automatically; authority leases expire but workload state stays on the failed node | Durable replica/checkpoint and explicit recovery policy |
| Network partition | Only the authority majority can mutate membership/ownership. Fence installation/retirement requires a linearizable quorum read; after installation a destination admits only its exact installed term/generation/token/expiry and stops new admission at expiry; an already-admitted operation retains its guard through completion | The online-only contract is chosen and enforced; external multi-host partition, delay, and clock qualification remains |
| Duplicate agent ownership | Reconciliation compares every node with the durable authority directory, returns a conflict, and publishes neither arbitrary copy | Quorum-backed repair procedure and replicated workload evidence |
| Stale route | In enabled mode a managed client receives a linearizable authority ownership read before each mutation, rejects released/expired/different ownership, propagates the committed authority term and same-owner renewal generation/expiry, and requires exact destination agreement before use; explicit reconciliation repairs exact same-owner evidence | Durable owner request identity and external partition qualification |
| Client retry before visible output | Authority mutations accept a caller-stable UUID and return the original retained successful quorum result for an exact retry; reusing that retained ID for a different command fails closed. Rejections are not retained and never count as success. Local workload APIs remain safe only where their contract documents idempotency | Durable request identity and deduplication at each workload owner |
| Retry after a side effect or partial model/tool output | Must not happen automatically. Every wire operation declares a delivery contract ([DELIVERY_CONTRACTS.md](DELIVERY_CONTRACTS.md)); a fenced agent mutation with a caller-stable `operation_id` is journaled at the destination under its fence guard, so a retry replays the recorded outcome, a pending entry is refused, and a fence handoff never re-executes it | Journaled side effects across migration (#310) and external effects beyond the destination (tool-level idempotency keys); multi-host qualification of the journal (#315/#316) |
| Clock skew | Join challenge and ownership expiry use authority time. Destination installation permits at most the five-minute lease horizon plus 30 seconds, rejects already-expired proofs, fails on rollback behind installation, and stops admission at the exact stored expiry | Supported-host clock discipline, alerting, and external skew/jump qualification |
| Authority restart | Each voter restores its log, snapshots, immutable genesis, membership, ownership, receipts, and audit; a quorum elects a leader and catches up a restarted node | Cross-host disaster-recovery procedure and external qualification |
| Workload restart | The same node database restores its agents and highest-token/retired destination tombstones; managed reconstruction recovers exact same-owner leases/fences and rejects ambiguous evidence | Checkpoint replication and quorum takeover publication |

Unknown outcomes are not successes. A timeout, broken connection, or authority
change must be surfaced as an explicit retryable or terminal error according to
whether replay can duplicate visible work.

## Destination authority contract: online quorum

Starlings implements an explicit online-only destination contract. There is
no self-contained offline quorum certificate: a destination never accepts a
proof it cannot confirm with a live majority.

Mode and discovery. `[cluster_raft]` requires
`destination_authority = "online_quorum"` when `enabled = true`; a missing
value refuses to start and any other value is a configuration parse error.
`node_info` reports `destination_authority: "online_quorum"` on a replicated
node and omits it on a standalone node. Protocol v2 advertises the
`destination_authority_online_quorum` feature. `install_agent_mutation_fence`
and `retire_agent_mutation_fence` accept `authority_mode: "online_quorum"`; a
standalone destination refuses such a request with non-retryable
`incompatible_version` instead of admitting it under its local single-node
authority. The SDK's `install_agent_mutation_fence_online`, used by managed
identity creation and reconciliation, refuses a server that does not advertise
the feature, because an older destination would ignore the mode.

Verification sources and fields. Before it installs or retires a fence, the
destination performs its own linearizable read of the replicated authority
(an OpenRaft read barrier at the current leader) and requires all of:

| Field | Verification source |
|---|---|
| cluster | replicated membership cluster id |
| owner, committing term, generation, fencing token, expiry | the exact active ownership revision; the authority clock must be before expiry |
| immutable agent identity | the replicated identity record, if any, must be `reserved` or `active` |
| tenant | the identity tenant, or the ownership tenant scope, must equal the local agent's tenant when that row exists |
| authorizing principal | the principal recorded on the current ownership generation must be enrolled, unrevoked and unexpired (install only) |

The caller's API token and the node's own keys cannot substitute for this read;
every fence syscall is trusted-system only, and reserved creation repeats the
read for the identity (see [Quorum-allocated agent identity](#quorum-allocated-agent-identity)).
Retirement skips the principal check so that revocation never blocks stopping
work under the exact revision.

Admitted work, renewal and revocation. After installation the destination
admits work under the exact installed fence without a quorum read per call,
until the committed expiry (at most the five-minute lease horizon plus 30
seconds of clock allowance; managed clients use 30 seconds). Renewal is a new
committed generation that must be installed through the same online check.
Releasing the lease, retiring the identity or revoking the authorizing
principal stops new installs at once; already-installed fences stop admitting
at their expiry, and an admitted operation keeps its guard to completion. Exact
retries of an install keep the admitted-work ownership.

Quorum loss, partition and clocks. Without a majority the read fails or times
out, so a partitioned destination cannot install, renew or retire; it stops new
admission at the installed expiry. Lease and clock limits are not extended:
installation still rejects expired proofs and proofs beyond the lease horizon,
and admission fails if the local clock moves behind the installation time.

Restart, failover and rotation. Fences and retirement tombstones are durable in
the destination store; identity, ownership and principal state are restored from
the Raft log and snapshots. A new leader serves the same linearizable view.
Principal rotation is enrol-new then revoke-old; the revocation takes effect
for new installs at its commit. Mixed versions refuse rather than downgrade:
Raft wire version 3 refuses older peers, stores record minimum reader 17, and
the SDK refuses destinations without the feature.

The CI evidence is in-process: single-voter and three-voter OpenRaft fixtures
over mTLS, including an isolated leader that cannot complete the read.
Multi-host partition, latency and clock qualification (#315/#316) is external.

## Quorum-allocated agent identity

In replicated mode a managed agent's identity is allocated by the quorum, not
by the client or the destination. `ReserveAgentIdentity` commits, in one
majority entry, a never-used UUID, its tenant scope (`None` for the system
scope), the verified creating principal, the operation id, the SHA-256 of the
exact creation request (tenant, name, task, provider, profile and priority),
and the destination's first ownership lease. A UUID that already has an
identity or ownership record is refused, so a UUID is allocated once and its
tenant, creator and digest never change. A tenant principal can reserve only
in its own tenant; the tenant scope also binds later lease commands.

The record moves `reserved -> active -> retired` or `reserved -> aborted`.
Aborted and retired identities are permanent tombstones: a later reservation
or `ClaimOwnership` of that UUID fails closed. A reserved identity cannot renew
its lease; only publication allows renewal, so a destination admits work for
an unpublished row for at most the reservation lease.

Creation and publication:

1. An enrolled principal reserves the identity; the client installs the exact
   destination fence.
2. `create_agent` with the reserved UUID and fence makes the destination run
   its own linearizable read and require a `reserved` identity owned by this
   node whose tenant equals the connection's tenant and whose digest equals the
   request. Only then is the local row created. The reply carries
   `creation_receipt`: an Ed25519 signature by the destination's node identity
   over cluster, agent, tenant, digest and node.
3. `PublishAgentIdentity` verifies that signature against the replicated
   member key and requires the reserved destination's active lease before the
   identity becomes `active`. Republishing the identical receipt is idempotent.

Retries and recovery: an exact creation retry returns the same receipt and
writes no second row. A local row that does not reproduce the committed tenant
and digest is refused and never adopted. `get_agent_creation_receipt` re-signs
only for a local row that matches exactly. `ClusterClient::reconcile_agent_identity`
publishes such a row, leaves an unexpired reservation pending, or recovers an
expired reservation to a newer token, checks the destination again, retires
the fence and aborts the identity. Each crash point leaves one recoverable
identity: before the reservation commits nothing is allocated; after it, the
identity is reserved with no row and is aborted after expiry; after local
creation, the matching row is published by reconciliation; after publication
it is active.

The transaction boundary is honest: the replicated identity and the
destination SQLite row are two databases, and publication is a verified,
reconcilable step after local creation, not a distributed atomic transaction.
The identity record is part of the replicated authority state, so it survives
restart, leader failover and snapshot installation under the existing
snapshot continuity checks. Migration (#310) and multi-host backup/restore,
partition and side-effect qualification (#315/#316) are not covered by CI.

## Production ownership invariant

The current destination-admission subset enforces the term/token/expiry portion
of this invariant. Migration and every external side-effect boundary must still
carry it before the complete invariant is production-qualified:

> At most one non-expired authority term can grant the highest fencing token
> for an agent, and every mutable agent operation must be rejected by the
> destination node unless it presents that exact owner, term, and token.

An ownership transfer must:

1. stop new work under the old token and drain or explicitly cancel admitted
   work;
2. persist a recoverable checkpoint and side-effect boundary;
3. commit the new owner and a strictly greater fencing token through quorum;
4. make the destination durably reject every older token before resuming; and
5. publish the new route only after destination admission succeeds.

Lease expiry alone is insufficient: a paused or partitioned old owner can wake
up later, so the monotonically increasing token must reach every mutable
resource boundary. Operations that cannot propagate a fence must remain
non-migratable.

## Required implementation sequence

1. Independent operator/tenant principal proof, the online-only destination
   contract and quorum-allocated agent identity are implemented; external
   multi-host qualification of all three remains.
2. Checkpointed drain/migration with rollback and side-effect classifications.
3. Cross-node IPC/delegation with end-to-end authorization and audit.
4. Cluster quota reservations and monotonic policy/package trust epochs.
5. Rolling upgrades, partition/clock-skew chaos qualification, and disaster
   recovery. Application-listener and Raft peer trust rotation now have bounded
   generation-fenced sequencing.

[The cluster chaos harness](CLUSTER_CHAOS.md) (#315) runs real server
processes over mTLS with kill/restart, partition, one-way partition, latency,
clock skew/jump, live certificate revocation and stale-client faults, in
process on Linux or against provisioned hosts. Its in-process runs are
evidence for the harness; multi-host qualification is a run of hosts mode.

The unchecked criteria in issue #122 remain unchecked until their implementation
and exact-commit evidence exist. Documentation, a client-side route map, or a
passing single-node test is never accepted as substitute evidence.

## Implementation references

- Membership, identity, ownership leases, generations, and audit:
  `crates/kernel/src/cluster_control.rs`
- Durable OpenRaft storage-v2 log, replicated membership/ownership authority,
  operation receipts, and snapshots: `crates/kernel/src/cluster_consensus.rs`
- Strict operator configuration: `crates/kernel/src/config.rs`
- Bounded mTLS Raft peer RPCs, exact certificate/node binding,
  generation-fenced voter changes, daemon lifecycle, and quorum regressions:
  `crates/kernel/src/cluster_runtime.rs` and
  `crates/cli/src/bin/starlings-server.rs`
- Durable cluster tables and single-process storage lease:
  `crates/kernel/src/context.rs` and `crates/kernel/src/storage.rs`
- Authenticated discovery, placement, and owner reconstruction:
  `crates/sdk/src/cluster.rs`
- Node admission and all wire mutation paths:
  `crates/kernel/src/syscall_server.rs`
- Local quotas and accounting: `crates/kernel/src/cgroups.rs`,
  `crates/kernel/src/rate_limit.rs`, and `crates/kernel/src/context.rs`
