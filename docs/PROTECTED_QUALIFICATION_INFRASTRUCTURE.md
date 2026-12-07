# Protected qualification infrastructure

The external qualification workflows use repository-owned runners, protected
environments, provisioned models, target object stores, or human evidence.
GitHub-hosted fixtures cannot substitute for those systems.

Every protected workflow starts with a GitHub-hosted dispatch preflight. The
preflight always retains a small exact-source JSON report and fails before a
self-hosted job is queued unless the corresponding repository variable is
exactly `true`.

`status: ready` means only that an operator explicitly enabled dispatch. It
does **not** prove that a runner is online, an environment is configured, a
secret exists, or a qualification passed. Every preflight report therefore
sets:

- `readiness_scope` to `dispatch_configuration_only`;
- `infrastructure_verified` to `false`; and
- `production_claim_allowed` to `false`.

The protected job remains responsible for validating its inputs, binding its
result to the exact source commit or release-candidate tag, and publishing
eligible evidence.

## Dispatch gates

| Profiles | Repository enable variable | Protected environment | Required runner label |
| --- | --- | --- | --- |
| Capacity baseline, resource soak, target remote backup, release SLO, game day, Phase 1 promotion | `STARLINGS_CAPACITY_QUALIFICATION_ENABLED` | `capacity-qualification` | `starlings-capacity` |
| Phase 1 independent review | `STARLINGS_PHASE1_REVIEW_ENABLED` | `phase1-review` | `starlings-review` |
| Real GGUF/on-device model | `STARLINGS_MODEL_QUALIFICATION_ENABLED` | `model-qualification` | `starlings-model` |
| Destructive target-storage profile | `STARLINGS_DESTRUCTIVE_STORAGE_QUALIFICATION_ENABLED` | `destructive-storage-qualification` | `starlings-destructive-storage` |
| External deletion and retention | `STARLINGS_EXTERNAL_DATA_QUALIFICATION_ENABLED` | `external-data-qualification` | `starlings-external-data` |

The retained preflight report lists the required environment variable and
secret **names** for its selected profile. It never reads, renders, or uploads
secret values, model paths, evidence-directory contents, or credentials.

## Provisioning order

1. Create the protected environment named in the table.
2. Register a repository-owned Linux x64 runner with every label listed in the
   selected profile's preflight report.
3. Configure the environment variables and secrets named in that report.
4. Apply required reviewers and deployment-branch restrictions to the
   environment.
5. Set the repository enable variable to the exact lowercase value `true`.
6. Dispatch the qualification for an immutable source commit or existing
   release-candidate tag and review the resulting protected artifact.
7. Set the enable variable back to `false` when the runner or protected inputs
   are intentionally unavailable.

The `phase1-review` environment and `starlings-review` runner are a separate
trust boundary. Set `STARLINGS_PHASE1_REVIEW_DIR` to a reviewer-controlled
directory containing only `phase1-review-observation.json`. The separately
authenticated campaign workflow supplies the signed `campaign.json` and its
bounded reports. The authenticated GitHub actor who dispatches the review must
be distinct from every `operator_id` derived from the campaign and underlying
evidence workflows. A rerun is deliberately rejected; a failed review must use
a fresh dispatch so the actor and attempt cannot become ambiguous.

Do not set an enable flag merely to make a workflow advance. If the protected
job then waits for a runner or approval, that is unverified external state, not
production evidence.

## Local contract checks

Validate the checked-in profile catalog:

```bash
python3 scripts/protected_qualification_plan.py --validate
```

Generate a disabled preflight example without contacting external systems:

```bash
python3 scripts/protected_qualification_plan.py \
  --profile capacity-baseline \
  --enabled false \
  --commit 0000000000000000000000000000000000000000 \
  --output /tmp/starlings-protected-qualification-plan.json
```

The example must report `not_run`; it is not qualification evidence.

## AWS deployment (runbook)

The runners, the provider endpoint and the object store run in one AWS
account (`908494155939`, region `us-east-1`), administered by the repository
owner (`surya-koritala`). `scripts/aws/ci_hosts.py` creates and manages every
host; each one is tagged `Project=starlings-ci` and found again by its `Role`
tag, so the script keeps no local state except the provider host's secrets
(mode 0600 under `~/.starlings-ci/`).

```bash
python3 scripts/aws/ci_hosts.py status                 # hosts, state, hourly price, runner status
python3 scripts/aws/ci_hosts.py up capacity            # launch, install the toolchain, register the runner
python3 scripts/aws/ci_hosts.py stop capacity          # idle: stays registered (offline), EBS still billed
python3 scripts/aws/ci_hosts.py start capacity         # before a dispatch; the runner reconnects
python3 scripts/aws/ci_hosts.py down capacity          # deregister the runner and terminate the host
```

| Runner | Labels | Host | Owner |
|---|---|---|---|
| `starlings-capacity-1` | `self-hosted, linux, x64, starlings-capacity` | EC2 `c7i.2xlarge`, 300 GB gp3, Ubuntu 24.04 | repository owner |
| `starlings-model-1` | `self-hosted, linux, x64, starlings-model` | EC2 `c7i.2xlarge`, 100 GB gp3, Ubuntu 24.04, GGUF under `/opt/starlings-models` (mode 0700, runner user) | repository owner |
| `starlings-external-data-1` | `self-hosted, linux, x64, starlings-external-data` | EC2 `t3.large`, 60 GB gp3, Ubuntu 24.04 | repository owner |
| `starlings-destructive-storage-1` | `self-hosted, linux, x64, starlings-destructive-storage` | not yet provisioned: it controls a separate victim instance (hypervisor force-stop, volume detach) | repository owner |
| `starlings-review-1` | `self-hosted, linux, x64, starlings-review` | not provisioned: must be administered by the independent reviewer, a different person | reviewer |

Every runner host installs Rust 1.97.1 (with clippy and rustfmt), `python3`,
`jq`, `gh`, `git`, Docker and bubblewrap, and registers one repository runner
as a systemd service running as an unprivileged `runner` user. Instance
metadata requires IMDSv2. The security group admits no inbound traffic.

Every host stops itself after 30 idle minutes (`ci-idle-stop.timer`, checked
every 5 minutes): idle means no Cargo, rustc, rsync, runner job, `starlings`
or package process, a one-minute load below 0.5, and GPU utilization at or
below 5%. A stopped runner's queued job waits until the host is started again
(`python3 scripts/aws/ci_hosts.py start NAME`). `scripts/aws/remote_check.sh`
starts the build box on demand; `ci_hosts.py guard NAME` installs the idle stop
on a host created before it existed.

The provider host (`Role=providers`, EC2 `g6e.xlarge` with an NVIDIA L40S) is not
a runner. It serves Ollama and vLLM on loopback behind Caddy on an Elastic IP,
with an automatic certificate for its `sslip.io` name. Only two secret path
prefixes are proxied; every other path returns 404, and vLLM also requires its
API key. The base URLs and the key exist only as `provider-qualification`
environment secrets (`OLLAMA_BASE_URL`, `VLLM_BASE_URL`, `VLLM_API_KEY`).

Environments (all restricted to `main` and tags matching `v*-rc.*`):

| Environment | Required reviewers |
|---|---|
| `capacity-qualification` | repository owner |
| `model-qualification` | repository owner |
| `destructive-storage-qualification` | repository owner |
| `external-data-qualification` | repository owner |
| `provider-qualification` | repository owner (the nightly live-provider run now waits for approval) |
| `phase1-review` | none yet: the independent reviewer, who may appear on no other environment |

Enable variables set to `true`: `STARLINGS_CAPACITY_QUALIFICATION_ENABLED`,
`STARLINGS_MODEL_QUALIFICATION_ENABLED`,
`STARLINGS_EXTERNAL_DATA_QUALIFICATION_ENABLED`. The destructive-storage and
review variables stay unset until those runners exist.
