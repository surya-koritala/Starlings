# Release-candidate SLO qualification

Every release candidate gets a report; only complete target evidence gets an
eligible report. The published target for each SLO, and the window it is
measured over, is in [SUPPORT_POLICY.md](SUPPORT_POLICY.md#service-level-objectives);
`scripts/verify_support_policy.py` fails CI if those values and the evaluator's
`TARGET_CONTRACT` differ. The evaluator recalculates all nine SLOs from raw counts and
measurements. It does not trust an input `passed` field, and it never turns a
fixture, smoke run, dirty checkout, short window, low-volume sample, mixed
commit, or mixed environment into production evidence.

## Required evidence drop

The protected `starlings-capacity` runner reads five regular, non-symlink JSON
files from the fixed directory configured by the
`STARLINGS_SLO_EVIDENCE_DIR` repository environment variable:

| File | Required origin |
| --- | --- |
| `slo-observation.json` | Export from the intended target deployment for the exact release-candidate commit |
| `resource-soak.json` | Eligible 24-hour `target_resource_soak` report for the same commit and environment |
| `incident-drill.json` | Passing automated incident-control report for the same clean commit |
| `game-day.json` | Eligible bounded human game-day report for the same exact release candidate, clean commit, and environment |
| `key-rotation.json` | Passing automated key-rotation report (`automated_key_rotation_drill`, every key class covered) for the same clean commit, from `incident-drill-qualification.yml` |

The workflow never uploads these raw files. It retains only the bounded
calculated report and their SHA-256 digests. Keep the raw evidence in the
operator's controlled evidence store.

The observation has this top-level schema:

```json
{
  "schema_version": 1,
  "qualification_class": "target_release_candidate_slo_observation",
  "release_candidate": "v1.0.0-rc.1",
  "source": {"commit": "<40 lowercase hex>", "dirty": false},
  "environment": {
    "environment_id": "staging-x64-8cpu-32g",
    "deployment_mode": "single-node",
    "os": "linux",
    "arch": "x86_64",
    "hardware": "8cpu-32g-nvme",
    "provider": "operator-approved-provider",
    "model": "operator-approved-model",
    "configuration_sha256": "<64 lowercase hex>",
    "dataset_sha256": "<64 lowercase hex>"
  },
  "window": {
    "start": "2026-01-01T00:00:00Z",
    "end": "2026-01-31T00:00:00Z"
  },
  "alert_firings": [],
  "slis": {}
}
```

`slis` must contain exactly the nine identifiers below. Unknown and missing
fields are errors, all counters are non-negative integers, measurements must be
finite, timestamps must be UTC, and each claimed sub-window must fit inside the
30-day observation envelope.

| SLI object | Raw fields | Eligibility gate |
| --- | --- | --- |
| `availability` | `window_seconds`, `success`, `failed`, `timed_out`, `cancelled` | 30 days, at least 100,000 eligible requests, at least 99.5% success |
| `syscall_latency` | `window_seconds`, control/agent p95 seconds and request counts | 24 hours, at least 10,000 control and 1,000 agent requests, p95 below 1s/30s |
| `queue_wait` | `window_seconds`, `wait_seconds_delta`, `admissions_delta`, `starvation_delta` | 24 hours, at least 10,000 admissions, mean below 250ms, zero starvation |
| `llm_success` | `window_seconds`, `success`, `failed`, `timed_out`, `cancelled`, `policy_quota_rejected`, live-provider pass and artifact SHA-256 | 24 hours, at least 1,000 eligible requests, at least 99% success, live-provider qualification passes |
| `tool_success` | `window_seconds`, `success`, `failed`, `timed_out`, `cancelled`, `policy_quota_rejected` | 24 hours, at least 1,000 eligible requests, at least 99.5% success |
| `auth_sandbox_denial` | `adversarial_attempts`, `unexpected_allows` | at least 100 attempts, zero unexpected allows |
| `data_durability` | healthy/unhealthy ledger seconds, verified-backup age, restore result | 30 healthy days, zero unhealthy seconds, backup no older than 25h, restore passes |
| `checkpoint_recovery` | `attempted`, `recovered`, `safe_rejected`, cross-tenant recoveries | at least 100 fully accounted attempts, zero cross-tenant recovery |
| `tenant_isolation` | adversarial attempts, confirmed violations, game-day result and evidence SHA-256 | at least 100 attempts, zero violations, eligible independently reviewed game day with an exact report-hash binding |

Policy and quota rejections are recorded but excluded from LLM/tool success
denominators. Every alert firing must be listed with its bounded name, severity,
UTC firing time, and UTC resolution time. An unresolved alert blocks
eligibility.

## Target deployment and synthetic load

The observation comes from one long-lived deployment, identified by a stable
`environment_id` such as `target-linux-rootless-1`, that runs the **exact RC
commit for the whole window**. The evaluator requires `source.commit` to equal
the RC commit with `source.dirty: false`, so cut the signed RC tag before the
window opens and never redeploy during it: a code, image, config or workload
change restarts the 30 days.

[`deploy/slo/`](../deploy/slo) holds the deployment:

| File | Role |
| --- | --- |
| `compose.yml` | `starlings-server` built from the checkout with the `org.opencontainers.image.revision` label, Ollama, Prometheus (`--storage.tsdb.retention.time=40d`; at least 35 days are required), Alertmanager and the load driver, all `restart: unless-stopped`. Prometheus, Alertmanager and the driver share the server's network namespace, so the wire server and its metrics listen on loopback only. |
| `server.toml` | The frozen server config, installed as `$SLO_ROOT/frozen/config.toml`: Ollama provider, hourly verified backups, required SQLCipher storage. Its SHA-256 is `environment.configuration_sha256`. |
| `prometheus.yml`, `alertmanager.yml`, `slo-load-rules.yml` | Scrape of `127.0.0.1:9464`, the checked-in `observability/prometheus-rules.yml` (the rules `scripts/run_promtool_tests.sh` exercises) plus deployment-only pages when the load falls below the SLO rates or the scrape stops, and an operator webhook receiver with resolution notices. |
| `deploy.sh RC_TAG ENVIRONMENT_ID` | Refuses anything but a clean checkout of the annotated RC tag on Linux, freezes the config and workload manifest under `$SLO_ROOT/frozen`, resolves and pins the third-party images by digest, builds and checks the revision label, generates the server token, pulls the model, starts the stack and writes `$SLO_ROOT/deployment.json` (commit, image IDs and digests, both input digests). |
| `pin-check.sh` | Run hourly (cron or a systemd timer). Appends `{checked_at, commit, image, ok}` to `$SLO_ROOT/evidence/pin-log.jsonl` and exits non-zero on any drift; `slo_observation.py --pin-log` rejects a window the log does not cover with the RC commit. |
| `restore-drill.sh` | Verifies the newest scheduled backup with the deployment's storage key and restores it into a scratch database. Run it at least once inside the window; it writes `evidence/restore-drill.json`. |

The load driver is `slo-load-driver` (`benchmarks/src/slo_driver.rs`, shipped in
the image). Its frozen workload is
[`benchmarks/slo-workload.toml`](../benchmarks/slo-workload.toml); the digest of
that file is `environment.dataset_sha256`, and `--validate` refuses a manifest
below any SLO volume.

```bash
# On the target host, from a clean clone:
git checkout v0.4.0-rc.1
SLO_ALERT_WEBHOOK=https://alerts.example/hook \
  deploy/slo/deploy.sh v0.4.0-rc.1 target-linux-rootless-1
# hourly: deploy/slo/pin-check.sh
# once the steady load has run for a while, the per-release campaign:
docker compose --project-directory deploy/slo run --rm load-driver \
  campaign --manifest /etc/starlings/slo-workload.toml \
  --report /evidence/campaign.json
deploy/slo/restore-drill.sh
```

`steady` runs until stopped under the compose restart policy and reuses its
`slo-load-*` agents after a restart. `campaign` runs once: 120
authorization/sandbox probes (gate dry runs of tools a read-only agent lacks
the capability for, and administrator or system operations under a user-role
tenant key), 120 tenant-boundary probes (tenant A's key against tenant B's
agent, non-destructive operations only), 100 real pause/resume checkpoint
recoveries and 20 resumes of unknown or tenant-B checkpoints on a paused
tenant-A agent. Every probe goes through `qualification_probe`, which the
compose file enables with `STARLINGS_SERVER_QUALIFICATION_PROBES=1`. The
campaign report records the driver's own counts and the server-side counter
increases, and exits non-zero on any unexpected allow.

### Volume arithmetic

| SLI | Evaluator minimum | Workload rate | 24 hours | 30 days |
| --- | --- | --- | --- | --- |
| `syscall_latency` control | 10,000 in 24 h | 12 control requests/min | 17,280 | 518,400 |
| `queue_wait` admissions | 10,000 in 24 h | 9 agent turns/min | 12,960 | 388,800 |
| `syscall_latency` agent | 1,000 in 24 h | 9 turns + 2 tool calls/min | 15,840 | 475,200 |
| `llm_success` | 1,000 in 24 h | at least one provider call per turn | >= 12,960 | >= 388,800 |
| `tool_success` | 1,000 in 24 h | 2 tool calls/min | 2,880 | 86,400 |
| `availability` | 100,000 in 30 days | 23 requests/min in total | 33,120 | 993,600 |
| `auth_sandbox_denial`, `tenant_isolation` | 100 each per release | campaign | 120 each | |
| `checkpoint_recovery` | 100 per release | campaign | 120 | |
| `data_durability` | 30 healthy days, backup <= 25 h | hourly backups, one-second ledger poll | | |

The binding constraint is the 24-hour block (about 7 control requests and 7
turn admissions a minute), not availability's 2.3 requests a minute. The
24-hour sub-windows must lie inside the 30-day envelope.

### Provider spend

The checked-in workload sends every turn to Ollama on the deployment host, so
the provider spend of the window is zero and the cost is the host itself.
About 12,960 provider calls a day (388,800 in 30 days) is the volume a hosted
provider would have to absorb. Measure the real tokens per call in the 24-hour
trial (`increase(starlings_tokens_consumed_total[24h])` divided by
`increase(starlings_llm_requests_total[24h])`) before routing any share to a
hosted provider: its daily cost is calls per day x tokens per call x the
provider's price per token. The live-provider evidence bound into
`llm_success` comes from the separate live-provider workflow, not from this
load.

### 24-hour trial

Before opening the window, run the stack for 24 hours and export with the
trial bounds; every 24-hour minimum must already hold (only availability's
100,000 requests and durability's 30 days need the full window). The trial
needs a live host and model; it has not been run.

```bash
python3 scripts/slo_observation.py --trial --window-start <T0> --window-end <T0+24h> ... \
  --output /tmp/trial.json   # --trial skips the 30-day check; never evidence
jq '.slis | {availability, syscall_latency, queue_wait, llm_success, tool_success}' /tmp/trial.json
```

## Produce the observation

[`scripts/slo_observation.py`](../scripts/slo_observation.py) writes
`slo-observation.json` from the target deployment's Prometheus (telemetry
contract v2, see [OBSERVABILITY.md](OBSERVABILITY.md#release-sli-sources-contract-v2))
and Alertmanager. Run it on a host that can reach both, after the window has
closed:

```bash
python3 scripts/slo_observation.py \
  --prometheus http://127.0.0.1:9091 --alertmanager http://127.0.0.1:9093 \
  --window-start 2026-06-01T00:00:00Z --window-end 2026-07-01T00:00:00Z \
  --release-candidate v0.4.0-rc.1 --commit "$RC_COMMIT" \
  --environment-id target-linux-rootless-1 \
  --hardware 8cpu-32g-nvme --provider ollama --model llama3.2 \
  --config /srv/starlings-slo/frozen/config.toml \
  --workload-manifest /srv/starlings-slo/frozen/slo-workload.toml \
  --live-provider-evidence /evidence/provider-ollama.json \
  --game-day /evidence/game-day.json \
  --restore-drill /srv/starlings-slo/evidence/restore-drill.json \
  --pin-log /srv/starlings-slo/evidence/pin-log.jsonl \
  --output /evidence/slo-observation.json
```

- Every count is a Prometheus `increase()` over its window, so process
  restarts (counter resets) are handled. The 30-day SLIs use the whole window;
  the 24-hour SLIs use the 24 hours ending at `--day-end` (default: the window
  end), which must lie inside the window.
- Syscall latency is the p95 of `starlings_request_class_duration_seconds`
  for `class="control"` and `class="agent"`, excluding `rejected` requests.
  LLM `policy_quota_rejected` is the increase of
  `starlings_quota_denied_total{dimension="requests"}`; tool
  `policy_quota_rejected` is the tool subsystem's `rejected` outcome.
- `alert_firings` is rebuilt from Prometheus' `ALERTS{alertstate="firing"}`
  history for the whole window (one-minute resolution) and cross-checked
  against Alertmanager's active alerts. A firing still active at the window
  end is written with `resolved_at: null`, printed as `UNRESOLVED ALERT`, and
  the producer exits 2; the evaluator then reports `unresolved_alerts`. The
  checked-in rules' `page` and `ticket` severities are reported as `critical`
  and `warning`; any other severity fails the export.
- `configuration_sha256` and `dataset_sha256` are the SHA-256 of the exact
  frozen config and workload-manifest files, so anyone holding the files can
  recompute them.
- `llm_success.live_provider_evidence_sha256` is the digest of the given
  `provider-<id>.json`, which must report `"status": "passed"`;
  `tenant_isolation.game_day_evidence_sha256` is the digest of the exact
  `game-day.json` bytes. Without `--game-day` or `--restore-drill` the
  corresponding SLI is written as not completed.
- `--pin-log` checks that the deployment reported the RC commit, and only it,
  at least every two hours across the window; a different commit fails the
  export because a code change restarts the window.
- A missing source fails loudly: the deployment must export contract v2 for
  the whole window, and a family with no samples or a latency class without
  requests is an error, never a zero.

`python3 scripts/slo_observation.py --validate` builds a schema-complete,
zero-filled observation and runs it through this evaluator's own schema check;
`scripts/tests/test_slo_observation.py` locks a generated observation to
`_validate_observation` and proves that an unknown key is rejected.

## Run and interpret

Dispatch `Release candidate SLO qualification` from the exact existing
`vX.Y.Z-rc.N` or `vX.Y.Z` tag. The workflow proves that the tag resolves to the
checked-out commit before it reads evidence.

For an offline review of an already controlled evidence drop:

```bash
python3 scripts/release_slo_qualification.py \
  --observation /controlled/evidence/slo-observation.json \
  --resource-soak /controlled/evidence/resource-soak.json \
  --incident-drill /controlled/evidence/incident-drill.json \
  --game-day /controlled/evidence/game-day.json \
  --key-rotation /controlled/evidence/key-rotation.json \
  --expected-commit 0123456789abcdef0123456789abcdef01234567 \
  --expected-environment staging-x64-8cpu-32g \
  --release-candidate v1.0.0-rc.1 \
  --output target/qualification/release-slo-report.json \
  --require-eligible
```

The output sets `report_generated: true` whenever all input schemas are valid.
Target failures produce a report with `release_slo_proof_eligible: false` and
named blockers; `--require-eligible` then exits non-zero. Malformed or
misclassified evidence fails before a report can be trusted.

The human game-day prerequisite is independently rechecked for its exact
scenario inventory, one-hour minimum and staffed roles, RPO/RTO and runbook
measurements, tenant-boundary outcomes, separate approved review, child
evidence hashes, and zero findings. See
[Human incident game-day qualification](GAME_DAY_QUALIFICATION.md).

Even an eligible SLO report keeps `production_claim_allowed: false`. Release
publication, supported-platform gates, external Alertmanager delivery, security
qualification, and independent reviewer approval remain separate requirements.
Missing target infrastructure or evidence is `not_run`/failed, never a pass.
