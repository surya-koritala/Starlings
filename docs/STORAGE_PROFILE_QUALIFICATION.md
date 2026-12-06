# Destructive storage profile qualification

Starlings has deterministic SQLite, process-exit, disposable-filesystem
`ENOSPC`, and immutable remote-backup tests. Those tests cannot prove recovery
from real host power loss, block-level torn writes, or storage-device loss. The
destructive storage profile gate validates separately collected evidence for
those three events without pretending that a CI fixture is equivalent.

No eligible target exercise has been published yet. The gate and its
regressions are implemented; production qualification remains false until an
exact release-candidate exercise passes and receives independent review.

## Supported v1 profile and objectives

The first qualification contract is deliberately narrow:

- profile: `single-node-linux-rootless-container-cli`;
- target host: Linux x86_64;
- RPO: no more than 300 seconds;
- RTO: no more than 3,600 seconds; and
- recovery for torn-write and device-loss scenarios: an exact immutable remote
  backup, not a local copy in the same failure domain.

The report records the specific filesystem type, filesystem-configuration
digest, storage-stack identifier, object-store service identifier, and complete
non-secret configuration digest. A result applies only to that declared target
profile. Other filesystems and storage stacks require their own evidence.

## Safety and evidence custody

The workflow never injects a destructive fault. An operator-owned external
harness performs the exercise using the platform's out-of-band controller and
places two bounded JSON summaries in a protected evidence directory:

- `storage-observation.json`, produced after all three faults; and
- `storage-review.json`, produced by a reviewer who is not the operator or
  harness identity and is bound to the exact observation SHA-256.

Raw controller logs, device telemetry, installation secrets, storage keys,
operator identity records, and reviewer identity attestation stay in a
separately governed evidence store. The GitHub artifact contains only the
bounded hash-linked report. A JSON assertion cannot authenticate a person or
hardware by itself; protected runner access, environment approval, and external
attestation custody are part of the qualification control.

Never perform these scenarios on a production installation or shared storage.
Use an isolated, restorable target environment with an approved destructive
test plan.

## Required observation

Both evidence files use schema version 1, reject duplicate or unknown JSON
keys, must be regular non-symlink files, and may not exceed 512 KiB.

The observation contains:

- `qualification_class`:
  `destructive_storage_profile_observation`;
- the exact release tag and clean 40-character commit;
- target environment, profile, and exercise identities;
- exercise start/end time, operator identifier, and external harness
  identifier; and
- exactly these scenarios in order: `host-power-loss`, `torn-write`,
  `device-loss`.

Every scenario supplies the start, last acknowledged write, fault injection,
recovery start, newest recovered write, and healthy-service timestamps. The
validator recalculates:

```text
RPO = last acknowledged write - newest recovered write
RTO = service healthy - fault injected
```

It also requires the exact fault mechanism, recovery source, hashed pre/post
boot IDs, observed expected fault, SQLite `quick_check=ok`, installation
identity verification, recovery-artifact verification, re-armed enforcement,
zero unexpected tenant access, and a raw-evidence digest.

Eligible mechanisms are fixed:

| Scenario | Required mechanism | Eligible recovery |
|---|---|---|
| `host-power-loss` | `out_of_band_power_cut` | local journal or immutable remote backup; boot ID must change |
| `torn-write` | `block_level_torn_write` | immutable remote backup |
| `device-loss` | `storage_device_detached` | immutable remote backup |

SIGKILL, a synthetic SQLite failure, loopback storage, and a disposable CI
filesystem are not substitutes for these observations.

## Required independent review

The review uses qualification class
`independent_destructive_storage_review`. It repeats the exact release,
commit, environment, profile, and scenario inventory; binds the observation
SHA-256; records an external attestation digest; and must occur after the
exercise but within 30 days.

An eligible decision is `approved`, has no open findings, and affirms all seven
checks: the three physical fault mechanisms, recovery identity/integrity,
RPO/RTO calculations, exact target-profile match, and retained raw evidence.
The reviewer identifier must differ from both operator and harness identifiers.

## Protected workflow

Configure a protected GitHub environment named
`destructive-storage-qualification`, a dedicated self-hosted runner labeled
`starlings-destructive-storage`, and the environment variable
`STARLINGS_STORAGE_PROFILE_EVIDENCE_DIR`. The directory must be outside the
checkout and readable only by the qualification principal.

Dispatch `.github/workflows/storage-profile-qualification.yml` with:

- `release_candidate`: an existing `vX.Y.Z-rc.N` or `vX.Y.Z` tag that points
  exactly to the workflow commit; and
- `environment_id`: the same stable non-secret target identifier recorded in
  both evidence files.

The workflow validates the checked-in contract, tag/commit binding, clean
source, evidence bounds, exact scenario inventory, independently approved
review, and RPO/RTO objectives. It retains the non-secret report for 90 days
and deliberately sets `production_claim_allowed` to `false`; whole-product
approval still requires every independent release gate.

The portable non-destructive contract check is:

```bash
python3 scripts/storage_profile_qualification.py --validate
```

## Physical mechanisms on AWS

The qualification platform is two EC2 instances in one VPC:

- the **victim** (`Role=storage-victim`): Ubuntu 22.04 x86_64, the supported
  Linux CLI release profile, with a dedicated gp3 EBS **data volume** at
  `/dev/sdf` tagged `StarlingsStorage=data`. Starlings runs there as the
  unprivileged `starlings` user with SQLCipher storage and signed backups;
  `data_dir` and the backup root live on the data volume, so SQLite's WAL and
  the ext4 journal (the local journal) share its failure domain. Keys,
  configuration, recovery anchors and the torn-write quarantine live on the
  root volume.
- the **controller** (`Role=destructive-storage`): the
  `starlings-destructive-storage` self-hosted runner. It survives every fault,
  reaches the victim over SSH with an operator-supplied key, and calls the EC2
  API through an instance role that can only stop/start the victim and
  detach/attach its data volume (`scripts/aws/storage/controller-policy.json`).

The data volume is stacked as EBS NVMe (resolved by its serial,
`/dev/disk/by-id/nvme-Amazon_Elastic_Block_Store_vol…`) → device-mapper device
`starlings-data` → ext4 mounted at `/srv/starlings`. The table is `linear`
except during the torn write. The same stack is used for all three scenarios
and is declared as `storage_stack_id` `aws-ebs-gp3-nvme-dm-linear-ext4`.

| Scenario | Mechanism | Exact action | `expected_fault_observed` requires |
|---|---|---|---|
| `host-power-loss` | hypervisor hard stop | `aws ec2 stop-instances --instance-ids VICTIM --skip-os-shutdown --force`, wait `stopped`, `start-instances` | the boot ID changed; no orderly-shutdown marker for the old boot; the old boot's journal has no shutdown target; and journald reports the journal "uncleanly shut down" or ext4 reports journal "recovery complete" |
| `torn-write` | device-mapper table swap under the mounted filesystem | `dmsetup load starlings-data --table "0 SECTORS flakey DEV 0 0 3600 1 drop_writes"`, `dmsetup suspend --nolockfs --noflush`, `dmsetup resume` | the live table read back from the kernel is `flakey … drop_writes`, and at least one write acknowledged after the swap is absent when the media is read back through the `linear` table (or the filesystem or database no longer opens) |
| `device-loss` | EBS force detach | `aws ec2 detach-volume --volume-id DATA --instance-id VICTIM --force` | the NVMe device node disappears on the victim and EC2 reports the volume `available` |

`--force` alone is not a power cut: the EC2 API first attempts a graceful OS
shutdown and only forces the stop on timeout. `--skip-os-shutdown` bypasses
the OS. The victim's `starlings-clean-shutdown.service` writes
`/var/lib/starlings-victim/clean-shutdown/BOOT_ID` only during an orderly
shutdown, so a graceful stop is detected and reported as not observed.

During the torn write the swap uses `--nolockfs --noflush`, so the filesystem
is neither frozen nor flushed: in-flight and later writes reach dm-flakey and
are acknowledged but dropped. After the window the harness kills the server,
unmounts, drops the page cache, swaps the `linear` table back, runs
`fsck.ext4 -fn`, copies the torn database to a root-volume quarantine with its
SHA-256, and starts Starlings on it to list which acknowledged writes survived.
The exact `flakey` and `linear` tables are recorded from `dmsetup table`.

## Exercise and measurement

`scripts/storage_fault_harness.py` runs on the controller and performs the
three scenarios in `SCENARIO_CONTRACT` order. For each scenario it:

1. wipes the data volume (`starlings-data reset`: new dm `linear` table and a
   fresh ext4), starts a fresh installation, and creates two tenants, a
   read-only probe agent and a tenant-B sentinel;
2. runs a writer that creates one agent (`w-SCENARIO-N`) every 0.5 s with
   tenant A's key and reports each acknowledgement to the controller;
3. after 20 acknowledged writes, creates a signed backup through the server,
   anchors it, and publishes it with `starlingsctl backup-remote-publish` to the
   Object Lock bucket in `COMPLIANCE` mode under
   `qualifications/storage-profile/EXERCISE/SCENARIO`; the receipt, anchor and
   public trust root are copied to the controller's evidence store;
4. keeps writing for 30 s, records the boot ID, and injects the fault while the
   writer runs;
5. recovers: `host-power-loss` from the local journal (the boot units
   reassemble the volume, ext4 replays its journal and Starlings replays the
   WAL; if that does not produce a healthy server it falls back to the remote
   backup and says so), `torn-write` and `device-loss` from the immutable remote
   backup (`backup-remote-fetch` with the controller's receipt, anchor and
   trust root onto a wiped data volume, then `backup-disaster-recover`). For
   device loss the same volume is re-attached as the replacement device and
   wiped first, so no local data can be used.
6. declares the service healthy when the recovered server answers tenant A,
   tenant B's key sees none of tenant A's agents and cannot read the probe
   agent, and the read-only probe agent's `write_file` call is denied with the
   gate's `denied_capability` counter increasing.

Every timestamp is taken on the controller's clock and written as whole UTC
seconds (healthy and exercise end rounded up). An acknowledgement is the time
the controller received the writer's `ack` line. `last_acknowledged_write_at`
is the last acknowledgement at or before the fault. `newest_recovered_write_at`
ends the recovered prefix: the last acknowledged write such that every earlier
acknowledged write is present after recovery, so a lost write is never hidden by
a later survivor. Writes acknowledged during the torn-write window are lost by
construction; they are recorded as the observed fault, not as RPO.

After the healthy time the harness creates a verification backup of the live
recovered database and runs `backup-verify --require-signature` on it: that
path executes SQLite `quick_check` and schema verification, and its manifest
gives the installation ID compared with the pre-fault backup.
`sqlite_quick_check` is `ok` only when that verification succeeds.
`recovery_artifact_verified` requires the fetched and restored manifests to
match the published one (remote recovery) or, for the local-journal recovery,
the pre-fault immutable recovery point to be fetched and verified with its
anchor in addition to the verification backup. The observation has one
`recovery_source` per scenario, so `host-power-loss` records `local-journal`
and its raw evidence records the immutable-remote-backup verification.

The evidence directory holds `storage-observation.json` (written once, mode
0600), `raw/SCENARIO.json` (whose SHA-256 is `evidence_sha256`),
`custody/` (publication receipts, anchors and the public trust root),
`harness.log`, and the SSH `known_hosts`. Tokens, API keys, storage keys and
signing keys never enter it.

## Provision the platform

The provisioning files are in `scripts/aws/storage/`; `scripts/aws/ci_hosts.py`
launches the hosts.

1. Create the two instance roles and profiles (trust policy
   `ec2-trust.json`): `starlings-ci-storage-controller` with
   `controller-policy.json`, and `starlings-ci-storage-victim` with
   `victim-policy.json` after replacing `@BUCKET@` with the Object Lock bucket.
   The controller policy grants describe calls (EC2 cannot scope them),
   stop/start/detach/attach only on an instance tagged
   `Project=starlings-ci, Role=storage-victim`, detach/attach only on a volume
   also tagged `StarlingsStorage=data`, and explicitly denies `CreateTags` and
   `DeleteTags` so the role cannot move those tags onto another resource. If
   EBS default encryption is ever switched to a customer-managed key, the
   controller also needs `kms:CreateGrant` on it to start the victim.
2. Create security group `starlings-ci-storage-victim` that allows TCP 22 only
   from the controller's security group.
3. Launch the victim from `victim.json`: Ubuntu 22.04 AMI, `c7i.xlarge`, 40 GiB
   root and a 20 GiB data disk at `/dev/sdf`, the victim instance profile and
   security group, and `victim-cloud-init.sh` as user data with
   `@CONTROLLER_SSH_PUBKEY@` replaced by the public half of the operator's
   harness key (cloud-init fails if it is not replaced). Then tag only the data
   volume: `aws ec2 create-tags --resources DATA_VOLUME --tags
   Key=StarlingsStorage,Value=data`.
4. Launch the controller as the `destructive-storage` runner with the
   controller instance profile and `controller-extra.sh` as the runner's extra
   setup (AWS CLI v2, SSH client, `/home/runner/storage-evidence`). It needs no
   data disk.
5. Configure the protected `destructive-storage-qualification` environment
   variable `STARLINGS_STORAGE_PROFILE_EVIDENCE_DIR` to the exercise's evidence
   directory, an absolute path outside the runner workspace.

Cloud-init installs the build tools, Rust 1.97.1, `dmsetup`, `dm-flakey`, a
persistent journal, the `starlings-data` helper, the `starlings-s3-env`
credential helper (instance-role credentials for `starlingsctl`'s S3
commands), and the `starlings-data`, `starlings` and
`starlings-clean-shutdown` units; it writes
`/var/lib/starlings-victim/ready` last.

## Run or re-run the exercise

On the controller, from a clean checkout of the exact release-candidate tag:

```bash
git checkout --detach v0.4.0-rc.1
python3 scripts/storage_fault_harness.py \
  --victim-instance-id i-VICTIM --data-volume-id vol-DATA \
  --ssh-key /path/to/operator-supplied-key \
  --bucket OBJECT_LOCK_BUCKET --region us-east-1 \
  --release-candidate v0.4.0-rc.1 --environment-id target-linux-rootless-1 \
  --operator-id operator-1 \
  --evidence-dir /home/runner/storage-evidence/v0.4.0-rc.1-1
```

Before any fault the harness checks the clean source and tag, the evidence
directory, the victim's state and tags, that the data volume is not the root
volume, the controller role's stop, start and detach permissions with EC2
`--dry-run` (attach is not pre-checked), cloud-init
completion and `dm-flakey`, and that the controller is not the victim. It then
ships `git archive` of the exact commit to the victim and builds
`starlings-server` and `starlingsctl` there (`cargo build --release --locked`);
their SHA-256 digests enter the configuration digest. A re-run needs a new
evidence directory; each scenario starts from a wiped data volume, so the victim
needs no manual reset. Tuning flags (`--write-interval`, `--seed-writes`, `--post-backup-seconds`,
`--torn-window-seconds`, `--retention-days`) are part of the configuration
digest.

## What the independent reviewer must check

The reviewer did not operate the exercise and writes `storage-review.json`
bound to the observation's SHA-256. Each check maps to retained raw evidence:

- `actual_out_of_band_power_cut_reviewed`: `raw/host-power-loss.json`
  `recovery.ec2_stop` and `ec2_after_stop`, the changed boot ID, the absent
  clean-shutdown marker, zero shutdown entries for the old boot, and the
  journald/ext4 unclean records; the CloudTrail `StopInstances` event from the
  controller role carries the skip-OS-shutdown and force parameters.
- `block_level_torn_write_reviewed`: `recovery.fault_table` is the `flakey …
  drop_writes` table on the data volume's device, `readback` shows the
  `linear` table restored and the quarantined database digests, and
  `acknowledged_during_fault_lost` is non-empty.
- `storage_device_detachment_reviewed`: CloudTrail `DetachVolume` with `force`
  on the tagged data volume, `device_absent_at`, `volume_state_after_detach`,
  and the kernel NVMe removal lines in `os_after_detach`.
- `recovery_identity_and_integrity_reviewed`: the publication receipts and
  anchors in `custody/` match the S3 object versions, the fetch and
  disaster-recovery manifests match them, the verification backup's
  installation ID matches the pre-fault backup, and the tenant and enforcement
  probes passed.
- `rpo_rto_measurements_reviewed`: recompute the timestamps from
  `workload.acknowledged`, `recovered_sequences` and `measured`.
- `target_profile_matches_release_contract`: the victim AMI, instance type,
  kernel, binary digests, `config_toml` (SQLCipher required, signed backups)
  and storage stack in the configuration match the release profile. The
  victim does not install the agent sandbox's rootless container runtime; no
  storage path depends on it.
- `raw_evidence_retained`: every `evidence_sha256` matches its raw file and the
  evidence directory, CloudTrail events and S3 versions are retained.

## What remains open

This gate makes a real target result reviewable; it does not create that result.
Issue #123 remains open until eligible evidence is actually collected for the
supported profile, independently reviewed, and accepted together with target
remote-backup qualification, external deletion/retention verification, and the
remaining release-level evidence.
