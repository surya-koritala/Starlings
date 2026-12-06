# Release-candidate SLO qualification

Every release candidate gets a report; only complete target evidence gets an
eligible report. The evaluator recalculates all nine SLOs from raw counts and
measurements. It does not trust an input `passed` field, and it never turns a
fixture, smoke run, dirty checkout, short window, low-volume sample, mixed
commit, or mixed environment into production evidence.

## Required evidence drop

The protected `starlings-capacity` runner reads four regular, non-symlink JSON
files from the fixed directory configured by the
`STARLINGS_SLO_EVIDENCE_DIR` repository environment variable:

| File | Required origin |
| --- | --- |
| `slo-observation.json` | Export from the intended target deployment for the exact release-candidate commit |
| `resource-soak.json` | Eligible 24-hour `target_resource_soak` report for the same commit and environment |
| `incident-drill.json` | Passing automated incident-control report for the same clean commit |
| `game-day.json` | Eligible bounded human game-day report for the same exact release candidate, clean commit, and environment |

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
