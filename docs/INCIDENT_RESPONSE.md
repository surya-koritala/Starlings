# Incident response

This runbook covers the six release-blocking incident classes in issue #125
and the key-rotation procedure #127 requires.
Its commands and technical controls apply to the supported single-node Linux
release candidate. Distributed failover, external alert delivery, provider
status APIs, legal notification duties, and organization-specific contacts
must be supplied by the deploying operator.

The priorities are always:

1. Protect people and prevent cross-tenant or credential misuse.
2. Stop unsafe writes and new admission without destroying evidence.
3. Preserve a UTC timeline, exact code SHA, configuration, audit data, database
   and sidecars, logs, relevant provider receipts, and host/runtime metadata.
4. Recover only from authenticated, independently anchored material.
5. Re-open admission only after the incident-specific verification passes.

Never paste credentials, prompts, tenant data, database contents, or signing
keys into a public issue or CI log. Use the deployment's restricted evidence
store and record hashes plus custody instead. Declare an incident commander,
scribe, operations lead, security lead, and communications owner. One person
may fill several roles on a small team, but the commander must authorize every
containment and recovery transition.

## Severity and common procedure

Treat a confirmed tenant boundary violation, active credential exploitation,
malicious signed package, unauthenticated recovery, or loss of storage
integrity as **SEV-1**. Treat a credible but unconfirmed version of those events,
complete node loss without a qualified recovery point, or sustained provider
failure with no safe route as **SEV-2**. Lower-impact contained degradation may
be **SEV-3**.

For every incident:

- Record detection time, declaration time, commander, affected deployment,
  exact SHA, tenant scope, and the evidence-store location.
- Freeze unrelated changes. Capture current metrics and redacted structured
  logs before restarting. Use `starlingsctl` storage and backup verification
  commands from [DURABILITY.md](DURABILITY.md); never edit SQLite directly.
- Prefer drain/revoke/deny controls over deleting state. Preserve originals
  before recovery. Do not weaken tenant authorization, package verification,
  storage integrity, or sandbox policy to restore service.
- State what is known, unknown, contained, and next due time. Notify affected
  parties and regulators according to the operator's jurisdiction and policy;
  this repository cannot decide those obligations.
- After recovery, retain the timeline, evidence hashes, actions, test results,
  residual risk, root cause, and corrective owners. A reviewer other than the
  incident commander must approve closure.

## Credential compromise

**Trigger:** a leaked token/key, unexpected authentication use, abnormal
authorization failures, provider notification, or evidence that a credential
was copied. Declare SEV-1 if misuse is confirmed or tenant/system authority may
be exposed.

**Containment**

1. Revoke the affected Starlings credential immediately and block its identity.
   If scope is uncertain, stop new admission for the affected tenant or node.
2. Rotate external provider credentials at the provider, then update the
   deployment through its secret manager. Do not put replacement secrets in
   config files, shell history, logs, or tickets.
3. Preserve credential audit events, tenant authorization events, bounded
   request metrics, provider access records, and the last known-good config
   hash. Do not preserve plaintext secret values.

**Recovery and verification**

1. Issue a least-privilege replacement only after identifying the owning user,
   tenant, scopes, and suspected exposure window.
2. Prove that an already-connected revoked session loses authority and that
   revocation survives restart:

   ```bash
   cargo test -p starlings-kernel \
     syscall_server::tests::revoked_tenant_session_loses_authority_without_reconnect \
     --locked -- --exact
   cargo test -p integration-tests \
     tenancy_props::credential_revocation_survives_restart \
     --locked -- --exact
   ```

3. Review all actions during the exposure window for unexpected allows,
   package changes, storage access, and provider usage. Re-open only the
   verified scope. Record any downstream provider revocation separately.

## Tenant data leak

**Trigger:** a tenant reports foreign data, an authorization trace shows an
unexpected allow, an export contains another tenant, or storage/audit
reconciliation cannot establish ownership. Treat credible cross-tenant access
as SEV-1.

**Containment**

1. Stop new admission and exports for the suspected tenant boundary. If the
   affected boundary is unknown, drain the node.
2. Preserve the database/WAL/SHM, storage inventory, authorization and erasure
   audits, request correlation timeline, export hashes, and exact deployment
   configuration. Do not query or copy more tenant content than investigation
   requires.
3. Do not “test” the leak in production with another tenant's credentials and
   do not erase evidence before scope and notification duties are established.

**Recovery and verification**

1. Identify the first violating operation, affected ownership classes, tenants,
   duration, and whether content left the system. Rotate implicated credentials.
2. Patch the boundary and prove both durable state isolation and authorization
   of every ID-addressed foreign operation:

   ```bash
   cargo test -p integration-tests \
     tenancy_props::cross_tenant_state_reads_are_impossible \
     --locked -- --exact
   cargo test -p starlings-kernel \
     syscall_server::tests::tenant_authorizer_denies_every_foreign_agent_operation \
     --locked -- --exact
   ```

3. Run the complete tenant adversarial suite and reconcile affected exports.
   Restore service tenant by tenant only after zero unexpected allows. The
   communications owner handles customer and legal notifications.

## Malicious package

**Trigger:** signature/checksum failure, unexpected publisher key, dependency
confusion, package privilege escalation, transparency discrepancy, or a
package executing behavior outside its manifest. Confirmed execution is SEV-1.

**Containment**

1. Stop new package installs and agent admission for the package. Quarantine
   the exact package bytes, manifest, signature, publisher chain, dependency
   graph, install audit, hash, and affected agent IDs in restricted evidence.
2. Revoke the publisher/key and affected package version through the governed
   package controls. Do not delete the only sample or “fix” its manifest.
3. Inspect affected tenants, tool calls, storage writes, credentials, provider
   usage, and sandbox events. Rotate any credential the package could access.

**Recovery and verification**

1. Remove or roll back only through the package lifecycle, using a trusted
   signed version and verified dependency graph.
2. Prove recomputed checksums cannot bypass signatures and confusion/escalation
   fails closed:

   ```bash
   cargo test -p starlings-kernel \
     package::tests::recomputed_checksum_cannot_bypass_signature_verification \
     --locked -- --exact
   cargo test -p starlings-kernel \
     package::tests::dependency_confusion_and_privilege_escalation_fail_closed \
     --locked -- --exact
   ```

3. Re-run package supply-chain and sandbox qualification before admitting the
   replacement. Publish revocation/affected-version guidance without exposing
   tenant evidence.

## Node or process loss

**Trigger:** process crash, host loss, unavailable disk, unexpected reboot, or
loss of node identity/availability. Treat loss without an authenticated recent
recovery point as SEV-2 or higher.

**Containment**

1. Fence the failed node from traffic and prevent two kernels from owning the
   same database. Preserve host, volume, database/WAL/SHM, process, and audit
   evidence. Do not attach the same writable store to another live owner.
2. Establish the last confirmed write, backup status, independently retained
   recovery anchor, storage key availability, and external side effects.
3. For the single-node v1 candidate, recovery means restart or authenticated
   fresh-host restore; it does not claim automatic failover.

**Recovery and verification**

1. Prefer restart on intact storage. If the host/store is lost, follow the
   exact anchored fresh-host restore in [DURABILITY.md](DURABILITY.md).
2. Prove abrupt committed-state recovery and stable private-key possession:

   ```bash
   cargo test -p integration-tests \
     persistence_props::crash_recovery_restores_everything \
     --locked -- --exact
   cargo test -p starlings-kernel \
     cluster_control::tests::identity_is_stable_and_proves_private_key_possession \
     --locked -- --exact
   ```

3. Verify health, installation identity, persisted agents, enforcement,
   accounting integrity, backup status, and external side-effect reconciliation
   before clearing the fence. Record measured RPO/RTO; repository tests are not
   measured deployment recovery evidence.

## Corrupt database

**Trigger:** SQLite integrity failure, accounting-root mismatch, unreadable
page, invalid schema/migration state, corrupt key material, or startup refusing
storage integrity. Treat confirmed integrity loss as SEV-1.

**Containment**

1. Stop all writes and admission. Copy the exact database/WAL/SHM and relevant
   journal/key metadata to restricted forensic storage with hashes and custody.
2. Do not run manual SQL repair, discard sidecars, replace integrity roots, or
   repeatedly boot the only copy. Preserve the corrupt original even after a
   candidate restore.
3. Obtain the independently retained signing trust, exact recovery anchor,
   expected installation UUID, and storage key through separate custody.

**Recovery and verification**

1. Use confirmed offline `starlingsctl backup-corruption-recover` according to
   [DURABILITY.md](DURABILITY.md). It must quarantine originals, verify exact
   trusted backup identity, boot a candidate, and roll back on qualification
   failure.
2. Prove preservation, qualification, and rollback behavior:

   ```bash
   cargo test -p starlings-kernel \
     storage::tests::corrupt_recovery_preserves_original_files_and_qualifies_backup \
     --locked -- --exact
   cargo test -p starlings-kernel \
     storage::tests::corrupt_recovery_qualification_failure_restores_original_and_keeps_candidate \
     --locked -- --exact
   ```

3. Verify full storage integrity, installation identity, agents, authorization,
   quota/accounting state, backup status, and forensic quarantine before
   admission. Retain the failed and recovered hashes.

## Provider outage

**Trigger:** provider timeouts/5xx, circuit open, quota or authentication
failure, DNS/TLS/network failure, or materially degraded latency. Escalate if
all safe routes fail or external side effects cannot be reconciled.

**Containment**

1. Classify the failure before retrying. Stop retries for authentication,
   policy, quota, incompatible residency, partial visible output, or unknown
   side-effect state. Reduce admission when queues approach their qualified
   bounds.
2. Preserve bounded provider health/circuit/retry metrics, request correlation
   IDs, provider status and request IDs, configuration hash, and outage
   timeline. Never log prompts, provider credentials, or response content.
3. Fail over only to a preconfigured compatible provider whose model,
   residency, credential, budget, and cancellation policy is qualified.

**Recovery and verification**

1. Confirm provider health outside Starlings, then allow the circuit's normal
   probe/recovery path. Reconcile duplicate or uncertain external side effects.
2. Exercise typed outage classification, bounded retries, drainage, and
   control-plane availability:

   ```bash
   cargo run --release --locked --package os-benchmark \
     --bin resilience-qualification -- \
     --scenario provider-outage \
     --output target/qualification/provider-outage.json
   ```

3. Restore normal admission gradually while watching waiting/active turns,
   permits, latency, error budget, quota receipts, and circuit state.

## Key rotation

**Trigger:** a scheduled rotation, a custody change (an operator leaves, a host
or secret store changes hands), suspected exposure of key material, or a
[credential compromise](#credential-compromise) that reached a key. A rotation
forced by exposure is at least SEV-2; follow the credential-compromise
containment first.

Rules for every key class:

- Generate new material with the commands below; never reuse or derive it
  from the old material. Keep secrets out of config files that are hashed or
  committed, shell history, logs and tickets.
- Record, in the evidence store, the UTC time, operator, key ids and the
  SHA-256 of the old and new key *files* (public trust roots and certificates
  may be recorded whole). Never record key material.
- Keep the old material, access-restricted, until everything it protects has
  expired; it is what the rollback step uses.
- After every rotation prove the kernel boots and the gate is armed again:
  `slo-load-driver enforcement-check` (in the image) creates a read-only agent
  and requires its `list_directory` to succeed and its `write_file` to be
  refused by the kernel.
- On the release-SLO deployment a rotation restarts the server and changes
  key or config files: run it after the 30-day window closes, or on a second
  instance of the same RC, never inside the window.

`deploy/slo/key-rotation-drill.sh` runs a dated exercise of every class on a
scratch instance of the exact RC image and writes the evidence record (see the
end of this section). The automated controls run with
`python3 scripts/incident_drill_qualification.py --report key-rotation`.

### Storage encryption key

1. **Detect.** The key file at `[storage_encryption] key_path` is due, exposed
   or changed custody. `starlings_storage_encryption_enabled` must read 1
   before and after.
2. **Rotate.** Drain and stop the server. Then:

   ```bash
   starlingsctl storage-key-generate storage-2 /keys/storage-2.json
   starlingsctl storage-key-rotate /data/share/starlings/starlings.db \
     /keys/storage.json /keys/storage-2.json --confirm-offline
   ```

   Point `key_path` at the new key and add the old file to
   `retired_key_paths` (`STARLINGS_STORAGE_RETIRED_KEY_PATHS` in the
   container) so backups taken under it still verify, restore and expire.
   Start the server.
3. **Verify.** The server boots against the rotated database, the enforcement
   check passes, a new backup verifies with
   `starlingsctl backup-verify DIR --storage-key /keys/storage-2.json`, and an
   older backup still verifies with the retired key. The automated control is
   `storage_encryption::tests::offline_plaintext_migration_and_rotation_preserve_identity_and_fail_closed`.
4. **Roll back.** Stop the server and rotate back with the retained key
   (`storage-key-rotate DATABASE /keys/storage-2.json /keys/storage.json
   --confirm-offline`), restore the previous `key_path`, start. A rotation
   that fails leaves the database under its current key; keep using it.

### Backup signing key

1. **Detect.** The signing key at `[backup] signing_key_path` is due, exposed
   or changed custody, or a backup fails signature verification.
2. **Rotate.** `starlingsctl backup-key-generate backup-2 /keys/backup-2.pk8
   /trust/backup-2.json`. Publish the new public trust root to the independent
   trust store first, then set `signing_key_path`/`signing_key_id` (or
   `STARLINGS_BACKUP_SIGNING_KEY_PATH`/`_ID`) and restart.
3. **Verify.** Take a backup; `starlingsctl backup-verify DIR
   --require-signature /trust/backup-2.json` passes and fails against the old
   trust root, while earlier backups still verify against the retained old
   root. Control:
   `storage::tests::signed_backup_requires_the_independently_retained_matching_trust_root`.
4. **Roll back.** Restore the previous `signing_key_path`/`signing_key_id` and
   restart. Keep both trust roots published until every backup signed by the
   abandoned key has expired.

### Backup recovery anchor

1. **Detect.** The signing key rotated, the anchored backup aged out of
   retention, or the anchor's custody changed.
2. **Rotate.** For the first backup signed by the current key:
   `starlingsctl backup-anchor-create DIR /trust/backup-2.json
   /anchors/anchor-2.json --storage-key KEY`, and move the anchor to
   independent custody. Anchors are never overwritten.
3. **Verify.** `starlingsctl backup-verify DIR --require-signature
   /trust/backup-2.json --require-anchor /anchors/anchor-2.json` passes and a
   different backup is rejected under that anchor. Control:
   `storage::tests::recovery_anchor_pins_one_exact_signed_backup_and_never_overwrites`.
4. **Roll back.** Keep using the previous anchor, which still pins its own
   backup; destroy the new anchor only if its backup is withdrawn.

### Provider API credentials

1. **Detect.** The provider reports exposure, the credential is due, or usage
   appears outside the deployment's own traffic.
2. **Rotate.** Issue the new credential at the provider, store it in the
   secret manager, update the deployment's environment (for example
   `OPENAI_API_KEY`; provider keys are never in `config.toml`) and restart.
   Revoke the old credential at the provider only after the next step.
3. **Verify.** `starlingsctl providers` lists the provider as available, a
   governed live turn succeeds, and the enforcement check passes. A revoked or
   wrong key must fail as a typed `authentication` error that is never retried
   or leaked: control
   `streaming_conformance_tests::cancelled_native_attempt_makes_no_request_and_http_errors_stay_typed`.
4. **Roll back.** While the old credential is not yet revoked, restore it in
   the secret manager and restart. After revocation, roll forward with a third
   credential instead.

### Server TLS material

1. **Detect.** The certificate nears expiry, the private key is exposed, or the
   client CA or CRL changes.
2. **Rotate.** Write the new certificate and key over the files named by
   `STARLINGS_SERVER_TLS_CERT`/`STARLINGS_SERVER_TLS_KEY` (atomically, by
   rename), then change the file named by
   `STARLINGS_SERVER_TLS_RELOAD_TRIGGER`. The server reloads live; old
   sessions drain.
3. **Verify.** A client trusting only the new certificate connects
   (`STARLINGS_TLS_CA=new.pem slo-load-driver enforcement-check`), one pinned to
   the old certificate is refused, and the SDK's
   `tls_peer_certificate_fingerprint` shows the new fingerprint. Control:
   `syscall_server::tests::live_tls_reload_rotates_certificates_revokes_old_clients_and_drains_sessions`.
4. **Roll back.** Restore the previous certificate and key files and change
   the trigger again.

### Recorded exercise

`deploy/slo/key-rotation-drill.sh RC_COMMIT` (on the RC host, with the
`starlings-slo:RC_COMMIT` image built by `deploy.sh`) boots a scratch server
with the first generation of every key, takes and anchors a signed backup,
rotates the TLS material live, then rotates the storage key, backup signing
key, recovery anchor and server credential, boots again, and checks
enforcement, the new backup chain and the old one. It writes
`key-rotation-exercise-<UTC date>.json` with the RC commit, before/after
digests per class and every check. Provider API credentials are rotated at the
provider by the operator; the record holds their before/after digests when
the operator passes the two key files, and marks the class operator-verified.

## Automated drill and evidence boundary

Validate or execute the fixed six-playbook technical-control catalog:

```bash
python3 scripts/incident_drill_qualification.py --validate
python3 scripts/incident_drill_qualification.py \
  --output target/qualification/incident-drill.json
python3 scripts/incident_drill_qualification.py --report key-rotation \
  --output target/qualification/key-rotation.json
```

Key rotation is a separate report, `key-rotation.json`
(`qualification_class = automated_key_rotation_drill`), with at least one
automated control per key class. Keeping it out of the six-scenario tuple
leaves the incident-drill and human game-day schemas, and any evidence already
collected under them, unchanged; the release-SLO evaluator consumes it
alongside `incident-drill.json`.

The scheduled `Incident drill qualification` workflow runs the exact commands,
rejects empty test filters and malformed child evidence, binds the report to a
clean Git SHA, and retains it for 90 days. The report stores command IDs and
results, not raw command output.

Even a passing artifact has
`qualification_class = automated_incident_drill_fixture`,
`human_game_day_completed = false`, `game_day_proof_eligible = false`, and
`production_claim_allowed = false`. It does not prove alerts reached an
operator, roles were staffed, decisions and communications were correct, or
RPO/RTO targets were met. The
[human game-day qualification](GAME_DAY_QUALIFICATION.md) now defines and
validates that protected evidence, including exact-RC/environment binding,
staffed roles, UTC timelines, recalculated outcomes, and a separate review.
Issue #125's game-day proof remains open until people actually run that gate on
the target deployment and retain an eligible artifact; the checked-in
validator does not claim that exercise has happened.
