# Support, compatibility and deprecation policy

This page states how long a release line is supported, what an upgrade is
promised to accept, which service levels a release must hold, and how much
notice a removal gets. [SECURITY.md](../SECURITY.md) repeats the
supported versions table; [RELEASING.md](../RELEASING.md#after-10) applies the
rules when a release is cut. `scripts/verify_support_policy.py` fails CI when this page, the
security policy, the storage upgrade fixtures or the SLO evaluator disagree.

> **Owner decisions.** Every value marked *Owner decision (proposed)* was
> proposed on 2026-12-06 and takes effect when the owner approves it (#370).
> Until then the pre-1.0 rules in [RELEASING.md](../RELEASING.md) govern.

## Support window

| Promise | Value | Status |
| --- | --- | --- |
| v1.0 support window | 18 months from the v1.0.0 release date: bug and security fixes on the 1.0 line | Owner decision (proposed) |
| Security-fix window | 24 months from the v1.0.0 release date: security fixes only after the support window ends | Owner decision (proposed) |
| Protocol versions served after 1.0 | at least 2: every 1.x server keeps `MIN_PROTOCOL_VERSION` <= `PROTOCOL_VERSION` - 1 | Owner decision (proposed) |
| Database versions an upgrade accepts after 1.0 | every release of the 3 previous minor lines and every 1.x release, each proven by an upgrade fixture | Owner decision (proposed) |
| Pre-1.0 releases | only the latest 0.x release and `main` get fixes; no backports | In force |

## Supported versions

| Version | Security fixes | Other fixes |
| --- | --- | --- |
| `main` | Yes | Yes |
| Latest 0.x release | Yes | Yes |
| Older 0.x releases | No | No |
| 1.x (after 1.0.0) | 24 months from the v1.0.0 release date | 18 months from the v1.0.0 release date |

## Database upgrade sources

A database written by each of these releases is upgraded in place by the
current tree. Each row is proven by the durability suite from a fixture in
`tests/fixtures/storage/` ([DURABILITY.md](DURABILITY.md)); removing a fixture
for a listed release fails CI.

| Release | Upgrade fixture |
| --- | --- |
| `v0.1.0` | `tests/fixtures/storage/v0.1.0.sql` |
| `v0.2.0` | `tests/fixtures/storage/v0.2.0.sql` |
| `v0.3.0` | `tests/fixtures/storage/v0.3.0.sql` |
| `v0.4.0-rc.1` | `tests/fixtures/storage/v0.4.0-rc.1.sql` |

There is no supported in-place downgrade; rollback is an offline restore of a
verified pre-upgrade backup ([DURABILITY.md](DURABILITY.md)).

## Service level objectives

A release candidate must meet every target below, measured over the stated
window, before a production-qualified release; the same targets are what an
operator can hold a supported release line to for its support window. The
values are the evaluator's own contract (`TARGET_CONTRACT` in
`scripts/release_slo_qualification.py`); how they are measured is in
[RELEASE_SLO_QUALIFICATION.md](RELEASE_SLO_QUALIFICATION.md).

| SLI | Target | Window | Minimum volume |
| --- | --- | --- | --- |
| `availability` | >= 99.5% | rolling 30 days | 100000 eligible requests |
| `syscall_latency` | control p95 < 1s and agent p95 < 30s | rolling 24 hours | 10000 control and 1000 agent requests |
| `queue_wait` | mean < 250ms and zero starvation increments | rolling 24 hours | 10000 admissions |
| `llm_success` | >= 99%, excluding policy/quota rejection | rolling 24 hours | 1000 eligible requests |
| `tool_success` | >= 99.5% after allowed admission | rolling 24 hours | 1000 eligible requests |
| `auth_sandbox_denial` | zero unexpected allows | per release | 100 adversarial attempts |
| `data_durability` | ledger continuously healthy, backup <= 25h, restore passes | rolling 30 days and per release | 30 days of ledger observation |
| `checkpoint_recovery` | 100% recovered or safe rejection; zero cross-tenant recovery | per release | 100 attempts |
| `tenant_isolation` | zero confirmed violations and game day completed | per release | 100 adversarial attempts |

No release has yet produced an eligible SLO report: these are targets, not
measured results.

## Deprecation policy

| Removal | Minimum deprecation notice | Status |
| --- | --- | --- |
| Syscall variant or wire field (after 1.0) | 2 minor releases and 6 months, and only in a release that bumps `PROTOCOL_VERSION` | Owner decision (proposed) |
| CLI flag or subcommand (after 1.0) | 2 minor releases and 6 months | Owner decision (proposed) |
| Config key (after 1.0) | 2 minor releases and 6 months | Owner decision (proposed) |
| Anything before 1.0 | 1 minor release | Owner decision (proposed) |

A deprecation is announced in the `### Deprecated` group of `CHANGELOG.md` and
in that release's notes, naming the replacement and the earliest release that
may remove it. Wire deprecations are also recorded in
[PROTOCOL.md](PROTOCOL.md). The notice period counts from the first release that
carries the announcement.
