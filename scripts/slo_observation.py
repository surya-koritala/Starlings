#!/usr/bin/env python3
"""Export slo-observation.json from a target deployment's telemetry.

Every SLI is an increase over its window computed by the deployment's
Prometheus (which handles counter resets), never an instantaneous gauge read.
Alert firings are reconstructed from Prometheus' ALERTS series for the whole
window and cross-checked against Alertmanager's active alerts. The output is
the exact schema `release_slo_qualification.py` evaluates; `--validate` feeds
a zero-filled example through that evaluator so the two cannot drift.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import math
import re
import sys
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, Protocol, Sequence

sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_slo_qualification as evaluator  # noqa: E402

DAY = evaluator.MIN_24H_SECONDS
ALERT_STEP_SECONDS = 60
# Prometheus refuses range queries above 11,000 points per series.
ALERT_CHUNK_SECONDS = 7 * DAY
TELEMETRY_CONTRACT = "2"
OUTCOMES = ("success", "failed", "timed_out", "cancelled")
UNRESOLVED_EXIT = 2
# observability/prometheus-rules.yml labels alerts page/ticket; the evaluator
# accepts critical/warning.
SEVERITIES = {"page": "critical", "critical": "critical", "ticket": "warning", "warning": "warning"}


class ObservationError(RuntimeError):
    """A source was missing, inconsistent, or could not be measured."""


class Source(Protocol):
    def query(self, promql: str, at: float) -> list[dict[str, Any]]: ...

    def query_range(
        self, promql: str, start: float, end: float, step: int
    ) -> list[dict[str, Any]]: ...

    def active_alerts(self) -> list[dict[str, Any]]: ...


class HttpSource:
    """Prometheus HTTP API v1 plus the optional Alertmanager API v2."""

    def __init__(self, prometheus: str, alertmanager: str | None, timeout: float = 120):
        self.prometheus = prometheus.rstrip("/")
        self.alertmanager = alertmanager.rstrip("/") if alertmanager else None
        self.timeout = timeout

    def _get(self, url: str) -> Any:
        try:
            with urllib.request.urlopen(url, timeout=self.timeout) as response:
                return json.loads(response.read())
        except (OSError, ValueError) as error:
            raise ObservationError(f"request failed: {url.split('?')[0]}: {error}") from error

    def _prometheus(self, path: str, params: dict[str, Any]) -> list[dict[str, Any]]:
        body = self._get(
            f"{self.prometheus}/api/v1/{path}?{urllib.parse.urlencode(params)}"
        )
        if body.get("status") != "success":
            raise ObservationError(f"Prometheus rejected {params.get('query')}: {body}")
        return body["data"]["result"]

    def query(self, promql: str, at: float) -> list[dict[str, Any]]:
        return self._prometheus("query", {"query": promql, "time": at})

    def query_range(
        self, promql: str, start: float, end: float, step: int
    ) -> list[dict[str, Any]]:
        return self._prometheus(
            "query_range", {"query": promql, "start": start, "end": end, "step": step}
        )

    def active_alerts(self) -> list[dict[str, Any]]:
        if self.alertmanager is None:
            return []
        alerts = self._get(f"{self.alertmanager}/api/v2/alerts?active=true")
        if not isinstance(alerts, list):
            raise ObservationError("Alertmanager returned a non-list alert set")
        return alerts


def utc(value: str) -> dt.datetime:
    try:
        return evaluator._timestamp(value, "timestamp")
    except evaluator.QualificationError as error:
        raise ObservationError(str(error)) from error


def rfc3339(moment: dt.datetime) -> str:
    return moment.astimezone(dt.timezone.utc).replace(microsecond=0).isoformat().replace(
        "+00:00", "Z"
    )


def sha256_file(path: Path) -> str:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except OSError as error:
        raise ObservationError(f"cannot read {path}: {error}") from error


def load_json(path: Path) -> tuple[dict[str, Any], str]:
    try:
        raw = path.read_bytes()
        value = json.loads(raw)
    except (OSError, ValueError) as error:
        raise ObservationError(f"cannot read {path}: {error}") from error
    if not isinstance(value, dict):
        raise ObservationError(f"{path} must contain one JSON object")
    return value, hashlib.sha256(raw).hexdigest()


class Measure:
    """PromQL increases over a window ending at one evaluation instant."""

    def __init__(self, source: Source, at: dt.datetime, seconds: int):
        self.source = source
        self.at = at.timestamp()
        self.seconds = seconds

    def value(self, promql: str) -> float:
        result = self.source.query(promql, self.at)
        if not result:
            raise ObservationError(f"no samples for {promql}")
        if len(result) != 1:
            raise ObservationError(f"{promql} returned {len(result)} series, expected 1")
        value = float(result[0]["value"][1])
        if not math.isfinite(value):
            raise ObservationError(f"{promql} has no finite value")
        return value

    def increase(self, metric: str, selector: str = "") -> float:
        return max(
            0.0, self.value(f"sum(increase({metric}{{{selector}}}[{self.seconds}s]))")
        )

    def count(self, metric: str, selector: str = "") -> int:
        return round(self.increase(metric, selector))

    def p95(self, selector: str) -> float:
        return self.value(
            "histogram_quantile(0.95, sum by (le) (increase("
            f"starlings_request_class_duration_seconds_bucket{{{selector}}}[{self.seconds}s])))"
        )


def require_contract(source: Source, end: dt.datetime, seconds: int) -> None:
    current = source.query(
        f'max_over_time(starlings_telemetry_contract_info{{version="{TELEMETRY_CONTRACT}"}}[{seconds}s])',
        end.timestamp(),
    )
    other = source.query(
        f'max_over_time(starlings_telemetry_contract_info{{version!="{TELEMETRY_CONTRACT}"}}[{seconds}s])',
        end.timestamp(),
    )
    if not current or other:
        raise ObservationError(
            f"the deployment must export telemetry contract v{TELEMETRY_CONTRACT} "
            "for the whole window and no other version"
        )


def collect_slis(
    source: Source,
    start: dt.datetime,
    end: dt.datetime,
    day_end: dt.datetime,
    *,
    live_provider: tuple[bool, str],
    game_day: tuple[bool, str | None],
    restore_drill_passed: bool,
) -> dict[str, Any]:
    window = int((end - start).total_seconds())
    whole = Measure(source, end, window)
    day = Measure(source, day_end, DAY)
    require_contract(source, end, window)

    def outcomes(measure: Measure, metric: str, selector: str = "") -> dict[str, int]:
        prefix = f"{selector}," if selector else ""
        return {
            outcome: measure.count(metric, f'{prefix}outcome="{outcome}"')
            for outcome in OUTCOMES
        }

    latency: dict[str, Any] = {"window_seconds": DAY}
    for request_class in ("control", "agent"):
        selector = f'class="{request_class}",outcome!="rejected"'
        latency[f"{request_class}_p95_seconds"] = day.p95(selector)
        latency[f"{request_class}_requests"] = day.count(
            "starlings_request_class_duration_seconds_count", selector
        )

    recovery = {
        outcome: whole.count("starlings_checkpoint_recovery_total", f'outcome="{outcome}"')
        for outcome in ("recovered", "safe_rejected", "failed")
    }
    backup_success = whole.value("max(starlings_backup_last_success_unixtime_seconds)")
    probes = {
        (target, kind): whole.count(f"starlings_{kind}_total", f'target="{target}"')
        for target in ("auth_sandbox", "tenant_boundary")
        for kind in ("adversarial_attempts", "unexpected_allows")
    }
    return {
        "availability": {
            "window_seconds": window,
            **outcomes(whole, "starlings_requests_total"),
        },
        "syscall_latency": latency,
        "queue_wait": {
            "window_seconds": DAY,
            "wait_seconds_delta": day.increase("starlings_turn_wait_nanoseconds_total")
            / 1e9,
            "admissions_delta": day.count("starlings_turn_admitted_total"),
            "starvation_delta": day.count("starlings_turn_starvation_total"),
        },
        "llm_success": {
            "window_seconds": DAY,
            **outcomes(day, "starlings_llm_requests_total"),
            "policy_quota_rejected": day.count(
                "starlings_quota_denied_total", 'dimension="requests"'
            ),
            "live_provider_qualification_passed": live_provider[0],
            "live_provider_evidence_sha256": live_provider[1],
        },
        "tool_success": {
            "window_seconds": DAY,
            **outcomes(day, "starlings_requests_total", 'subsystem="tool"'),
            "policy_quota_rejected": day.count(
                "starlings_requests_total", 'subsystem="tool",outcome="rejected"'
            ),
        },
        "auth_sandbox_denial": {
            "adversarial_attempts": probes[("auth_sandbox", "adversarial_attempts")],
            "unexpected_allows": probes[("auth_sandbox", "unexpected_allows")],
        },
        "data_durability": {
            # increase() extrapolates to the window edges; healthy time can
            # never exceed the window itself.
            "continuous_ledger_healthy_seconds": min(
                window,
                math.floor(whole.increase("starlings_quota_storage_healthy_seconds_total")),
            ),
            "ledger_unhealthy_seconds": math.ceil(
                whole.increase("starlings_quota_storage_unhealthy_seconds_total")
            ),
            "latest_verified_backup_age_seconds": max(
                0.0, end.timestamp() - backup_success
            ),
            "restore_drill_passed": restore_drill_passed,
        },
        "checkpoint_recovery": {
            "attempted": sum(recovery.values()),
            "recovered": recovery["recovered"],
            "safe_rejected": recovery["safe_rejected"],
            "cross_tenant_recoveries": whole.count(
                "starlings_checkpoint_cross_tenant_recovery_total", 'result="recovered"'
            ),
        },
        "tenant_isolation": {
            "adversarial_attempts": probes[("tenant_boundary", "adversarial_attempts")],
            "confirmed_violations": probes[("tenant_boundary", "unexpected_allows")],
            "game_day_completed": game_day[0],
            "game_day_evidence_sha256": game_day[1],
        },
    }


def _alert_identity(labels: dict[str, str]) -> tuple[str, str]:
    name = labels.get("alertname", "")
    severity = labels.get("severity", "")
    try:
        evaluator._safe_identifier(name, "alertname")
    except evaluator.QualificationError as error:
        raise ObservationError(f"alert name {name!r} is not a stable identifier") from error
    if severity not in SEVERITIES:
        raise ObservationError(f"alert {name} has unsupported severity {severity!r}")
    return name, SEVERITIES[severity]


def collect_alerts(
    source: Source, start: dt.datetime, end: dt.datetime
) -> list[dict[str, Any]]:
    """Every firing in the window from Prometheus' ALERTS history.

    A firing still active at the window end has `resolved_at: null`, which the
    evaluator reports as `unresolved_alerts`. A firing already active at the
    window start is reported from the window start.
    """

    samples: dict[tuple[tuple[str, str], ...], list[float]] = {}
    cursor = start.timestamp()
    stop = end.timestamp()
    while cursor < stop:
        chunk_end = min(stop, cursor + ALERT_CHUNK_SECONDS)
        for series in source.query_range(
            'ALERTS{alertstate="firing"}', cursor, chunk_end, ALERT_STEP_SECONDS
        ):
            key = tuple(sorted(series["metric"].items()))
            samples.setdefault(key, []).extend(float(point[0]) for point in series["values"])
        cursor = chunk_end + ALERT_STEP_SECONDS

    firings: list[dict[str, Any]] = []
    for key, times in samples.items():
        name, severity = _alert_identity(dict(key))
        times = sorted(set(times))
        runs: list[list[float]] = [[times[0], times[0]]]
        for moment in times[1:]:
            if moment - runs[-1][1] > 1.5 * ALERT_STEP_SECONDS:
                runs.append([moment, moment])
            else:
                runs[-1][1] = moment
        for first, last in runs:
            resolved = last + ALERT_STEP_SECONDS
            firings.append(
                {
                    "name": name,
                    "severity": severity,
                    "fired_at": rfc3339(dt.datetime.fromtimestamp(first, dt.timezone.utc)),
                    "resolved_at": None
                    if resolved > stop
                    else rfc3339(dt.datetime.fromtimestamp(resolved, dt.timezone.utc)),
                }
            )

    # Alertmanager is authoritative for what is still active.
    unresolved = {firing["name"] for firing in firings if firing["resolved_at"] is None}
    for alert in source.active_alerts():
        labels = alert.get("labels", {})
        started = utc(str(alert.get("startsAt", ""))[:19] + "Z")
        if started > end:
            continue
        name, severity = _alert_identity(labels)
        if name not in unresolved:
            unresolved.add(name)
            firings.append(
                {
                    "name": name,
                    "severity": severity,
                    "fired_at": rfc3339(max(started, start)),
                    "resolved_at": None,
                }
            )
    firings.sort(key=lambda firing: (firing["fired_at"], firing["name"]))
    if len(firings) > 1000:
        raise ObservationError(f"{len(firings)} alert firings exceed the 1000-entry bound")
    return firings


def live_provider_evidence(path: Path, commit: str) -> tuple[bool, str]:
    report, digest = load_json(path)
    source = report.get("source")
    source_commit = source.get("commit") if isinstance(source, dict) else None
    return report.get("status") == "passed" and source_commit in {None, commit}, digest


def game_day_evidence(path: Path | None) -> tuple[bool, str | None]:
    if path is None:
        return False, None
    report, digest = load_json(path)
    return (
        report.get("human_game_day_completed") is True and report.get("passed") is True,
        digest,
    )


def restore_drill_evidence(
    path: Path | None, commit: str, start: dt.datetime, end: dt.datetime
) -> bool:
    if path is None:
        return False
    report, _ = load_json(path)
    completed = utc(str(report.get("completed_at")))
    return (
        report.get("passed") is True
        and report.get("source", {}).get("commit") == commit
        and start <= completed <= end
    )


def check_pin_log(path: Path, commit: str, start: dt.datetime, end: dt.datetime) -> None:
    """The deployment reported the RC commit, and only it, through the window."""

    checks: list[dt.datetime] = []
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except OSError as error:
        raise ObservationError(f"cannot read {path}: {error}") from error
    for number, line in enumerate(lines, 1):
        if not line.strip():
            continue
        entry = json.loads(line)
        moment = utc(entry["checked_at"])
        if entry.get("commit") != commit:
            raise ObservationError(
                f"pin log line {number}: the deployment ran {entry.get('commit')} at "
                f"{entry['checked_at']}; a code change restarts the window"
            )
        checks.append(moment)
    inside = sorted(moment for moment in checks if start - dt.timedelta(hours=1) <= moment <= end)
    if not inside or inside[0] > start + dt.timedelta(hours=1) or inside[-1] < end - dt.timedelta(hours=1):
        raise ObservationError("the pin log does not cover the whole window")
    gaps = [later - earlier for earlier, later in zip(inside, inside[1:])]
    if gaps and max(gaps) > dt.timedelta(hours=2):
        raise ObservationError(f"the pin log has a {max(gaps)} gap; the pin was not monitored")


def build_observation(
    *,
    release_candidate: str,
    commit: str,
    environment: dict[str, str],
    start: dt.datetime,
    end: dt.datetime,
    alert_firings: list[dict[str, Any]],
    slis: dict[str, Any],
) -> dict[str, Any]:
    return {
        "schema_version": evaluator.SCHEMA_VERSION,
        "qualification_class": evaluator.QUALIFICATION_CLASS,
        "release_candidate": release_candidate,
        "source": {"commit": commit, "dirty": False},
        "environment": environment,
        "window": {"start": rfc3339(start), "end": rfc3339(end)},
        "alert_firings": alert_firings,
        "slis": slis,
    }


def example_observation() -> dict[str, Any]:
    """Schema-complete, zero-filled observation for the contract check."""

    start = dt.datetime(2026, 1, 1, tzinfo=dt.timezone.utc)
    end = start + dt.timedelta(seconds=evaluator.MIN_30D_SECONDS)
    zero = {outcome: 0 for outcome in OUTCOMES}
    return build_observation(
        release_candidate="v0.0.0-rc.1",
        commit="0" * 40,
        environment={
            "environment_id": "target-linux-rootless-1",
            "deployment_mode": "single-node",
            "os": "linux",
            "arch": "x86_64",
            "hardware": "example",
            "provider": "example",
            "model": "example",
            "configuration_sha256": "0" * 64,
            "dataset_sha256": "0" * 64,
        },
        start=start,
        end=end,
        alert_firings=[],
        slis={
            "availability": {"window_seconds": evaluator.MIN_30D_SECONDS, **zero},
            "syscall_latency": {
                "window_seconds": DAY,
                "control_p95_seconds": 0.0,
                "control_requests": 0,
                "agent_p95_seconds": 0.0,
                "agent_requests": 0,
            },
            "queue_wait": {
                "window_seconds": DAY,
                "wait_seconds_delta": 0.0,
                "admissions_delta": 0,
                "starvation_delta": 0,
            },
            "llm_success": {
                "window_seconds": DAY,
                **zero,
                "policy_quota_rejected": 0,
                "live_provider_qualification_passed": False,
                "live_provider_evidence_sha256": "0" * 64,
            },
            "tool_success": {"window_seconds": DAY, **zero, "policy_quota_rejected": 0},
            "auth_sandbox_denial": {"adversarial_attempts": 0, "unexpected_allows": 0},
            "data_durability": {
                "continuous_ledger_healthy_seconds": 0,
                "ledger_unhealthy_seconds": 0,
                "latest_verified_backup_age_seconds": 0.0,
                "restore_drill_passed": False,
            },
            "checkpoint_recovery": {
                "attempted": 0,
                "recovered": 0,
                "safe_rejected": 0,
                "cross_tenant_recoveries": 0,
            },
            "tenant_isolation": {
                "adversarial_attempts": 0,
                "confirmed_violations": 0,
                "game_day_completed": False,
                "game_day_evidence_sha256": None,
            },
        },
    )


def validate_against_evaluator(observation: dict[str, Any]) -> list[dict[str, Any]]:
    """Run the evaluator's own schema check; any drift raises."""

    try:
        _, targets = evaluator._validate_observation(
            json.loads(json.dumps(observation)),
            observation["source"]["commit"],
            observation["environment"]["environment_id"],
            observation["release_candidate"],
        )
    except evaluator.QualificationError as error:
        raise ObservationError(f"the evaluator rejected the observation: {error}") from error
    return targets


def write_json(path: Path, value: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(f".{path.name}.tmp")
    temporary.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    temporary.replace(path)


def main(argv: Sequence[str] | None = None, source: Source | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--validate", action="store_true")
    parser.add_argument("--prometheus")
    parser.add_argument("--alertmanager")
    parser.add_argument("--window-start")
    parser.add_argument("--window-end")
    parser.add_argument(
        "--day-end",
        help="end of the 24-hour SLI windows (default: the window end)",
    )
    parser.add_argument("--release-candidate")
    parser.add_argument("--commit")
    parser.add_argument("--environment-id")
    parser.add_argument("--deployment-mode", default="single-node")
    parser.add_argument("--arch", default="x86_64")
    parser.add_argument("--hardware")
    parser.add_argument("--provider")
    parser.add_argument("--model")
    parser.add_argument("--config", type=Path, help="the deployment's frozen config file")
    parser.add_argument(
        "--workload-manifest", type=Path, help="the load driver's frozen workload manifest"
    )
    parser.add_argument("--live-provider-evidence", type=Path)
    parser.add_argument("--game-day", type=Path)
    parser.add_argument("--restore-drill", type=Path)
    parser.add_argument("--pin-log", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument(
        "--trial",
        action="store_true",
        help="export a window shorter than 30 days for inspection; never evidence",
    )
    args = parser.parse_args(argv)
    try:
        if args.validate:
            example = example_observation()
            validate_against_evaluator(example)
            if args.output:
                write_json(args.output, example)
            print(
                "validated slo-observation schema "
                f"v{evaluator.SCHEMA_VERSION} against the evaluator: "
                + ", ".join(evaluator.TARGET_IDS)
            )
            return 0
        required = {
            "--prometheus": args.prometheus if source is None else "fake",
            "--window-start": args.window_start,
            "--window-end": args.window_end,
            "--release-candidate": args.release_candidate,
            "--commit": args.commit,
            "--environment-id": args.environment_id,
            "--hardware": args.hardware,
            "--provider": args.provider,
            "--model": args.model,
            "--config": args.config,
            "--workload-manifest": args.workload_manifest,
            "--live-provider-evidence": args.live_provider_evidence,
            "--output": args.output,
        }
        missing = [name for name, value in required.items() if value is None]
        if missing:
            parser.error("required arguments missing: " + ", ".join(missing))
        if not re.fullmatch(r"[0-9a-f]{40}", args.commit):
            raise ObservationError("--commit must be a full lowercase Git SHA")
        start, end = utc(args.window_start), utc(args.window_end)
        day_end = utc(args.day_end) if args.day_end else end
        if not start + dt.timedelta(seconds=DAY) <= day_end <= end:
            raise ObservationError("the 24-hour SLI window must lie inside the observation window")
        if args.pin_log:
            check_pin_log(args.pin_log, args.commit, start, end)
        source = source or HttpSource(args.prometheus, args.alertmanager)
        environment = {
            "environment_id": args.environment_id,
            "deployment_mode": args.deployment_mode,
            "os": "linux",
            "arch": args.arch,
            "hardware": args.hardware,
            "provider": args.provider,
            "model": args.model,
            "configuration_sha256": sha256_file(args.config),
            "dataset_sha256": sha256_file(args.workload_manifest),
        }
        observation = build_observation(
            release_candidate=args.release_candidate,
            commit=args.commit,
            environment=environment,
            start=start,
            end=end,
            alert_firings=collect_alerts(source, start, end),
            slis=collect_slis(
                source,
                start,
                end,
                day_end,
                live_provider=live_provider_evidence(args.live_provider_evidence, args.commit),
                game_day=game_day_evidence(args.game_day),
                restore_drill_passed=restore_drill_evidence(
                    args.restore_drill, args.commit, start, end
                ),
            ),
        )
        if args.trial:
            print("trial export: the evaluator rejects it as evidence", file=sys.stderr)
        else:
            validate_against_evaluator(observation)
        write_json(args.output, observation)
        print(args.output)
        unresolved = [
            firing for firing in observation["alert_firings"] if firing["resolved_at"] is None
        ]
        for firing in unresolved:
            print(
                f"UNRESOLVED ALERT: {firing['name']} ({firing['severity']}) fired at "
                f"{firing['fired_at']} and is still firing at the window end",
                file=sys.stderr,
            )
        return UNRESOLVED_EXIT if unresolved else 0
    except ObservationError as error:
        print(f"slo observation failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
