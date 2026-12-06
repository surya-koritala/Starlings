import contextlib
import datetime as dt
import hashlib
import io
import json
import re
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import release_slo_qualification as evaluator  # noqa: E402
import slo_observation  # noqa: E402
from test_release_slo_qualification import (  # noqa: E402
    valid_game_day,
    valid_incident,
    valid_key_rotation,
    valid_soak,
)

COMMIT = "a" * 40
ENVIRONMENT = "staging-x64-8cpu-32g"
RELEASE_CANDIDATE = "v1.0.0-rc.1"
START = dt.datetime(2026, 1, 1, tzinfo=dt.timezone.utc)
END = START + dt.timedelta(days=30)

# Window increases a passing deployment reports, keyed by metric and selector.
HEALTHY = {
    ("starlings_requests_total", 'outcome="success"'): 199_100,
    ("starlings_requests_total", 'outcome="failed"'): 500,
    ("starlings_requests_total", 'outcome="timed_out"'): 200,
    ("starlings_requests_total", 'outcome="cancelled"'): 200,
    ("starlings_request_class_duration_seconds_count", 'class="control",outcome!="rejected"'): 20_000,
    ("starlings_request_class_duration_seconds_count", 'class="agent",outcome!="rejected"'): 2_000,
    ("starlings_turn_wait_nanoseconds_total", ""): 1_000 * 1e9,
    ("starlings_turn_admitted_total", ""): 10_000,
    ("starlings_turn_starvation_total", ""): 0,
    ("starlings_llm_requests_total", 'outcome="success"'): 1_990,
    ("starlings_llm_requests_total", 'outcome="failed"'): 10,
    ("starlings_llm_requests_total", 'outcome="timed_out"'): 0,
    ("starlings_llm_requests_total", 'outcome="cancelled"'): 0,
    ("starlings_quota_denied_total", 'dimension="requests"'): 50,
    ("starlings_requests_total", 'subsystem="tool",outcome="success"'): 1_995,
    ("starlings_requests_total", 'subsystem="tool",outcome="failed"'): 5,
    ("starlings_requests_total", 'subsystem="tool",outcome="timed_out"'): 0,
    ("starlings_requests_total", 'subsystem="tool",outcome="cancelled"'): 0,
    ("starlings_requests_total", 'subsystem="tool",outcome="rejected"'): 25,
    ("starlings_adversarial_attempts_total", 'target="auth_sandbox"'): 120,
    ("starlings_unexpected_allows_total", 'target="auth_sandbox"'): 0,
    ("starlings_adversarial_attempts_total", 'target="tenant_boundary"'): 110,
    ("starlings_unexpected_allows_total", 'target="tenant_boundary"'): 0,
    # Extrapolation can overshoot the window; the producer clamps it.
    ("starlings_quota_storage_healthy_seconds_total", ""): 2_592_010.4,
    ("starlings_quota_storage_unhealthy_seconds_total", ""): 0,
    ("starlings_checkpoint_recovery_total", 'outcome="recovered"'): 99.6,
    ("starlings_checkpoint_recovery_total", 'outcome="safe_rejected"'): 3.2,
    ("starlings_checkpoint_recovery_total", 'outcome="failed"'): 0,
    ("starlings_checkpoint_cross_tenant_recovery_total", 'result="recovered"'): 0,
}
INCREASE = re.compile(r"increase\((\w+)\{(.*?)\}\[(\d+)s\]\)")


class FakeSource:
    def __init__(self, values=None, firing=(), active=(), contract=True):
        self.values = dict(HEALTHY, **(values or {}))
        self.firing = firing
        self.active = list(active)
        self.contract = contract

    def query(self, promql, at):
        if "starlings_telemetry_contract_info" in promql:
            current = 'version="2"' in promql
            return [{"metric": {}, "value": [at, "1"]}] if current == self.contract else []
        if "starlings_backup_last_success_unixtime_seconds" in promql:
            return [{"metric": {}, "value": [at, str(at - 3_600)]}]
        if promql.startswith("histogram_quantile"):
            return [{"metric": {}, "value": [at, "0.25" if 'class="control"' in promql else "12"]}]
        metric, selector, _ = INCREASE.search(promql).groups()
        key = (metric, selector)
        if key not in self.values:
            return []
        return [{"metric": {}, "value": [at, str(self.values[key])]}]

    def query_range(self, promql, start, end, step):
        series = []
        for labels, first, last in self.firing:
            points = [
                [moment, "1"]
                for moment in range(int(first), int(last) + 1, step)
                if start <= moment <= end
            ]
            if points:
                series.append({"metric": dict(labels), "values": points})
        return series

    def active_alerts(self):
        return self.active


class Workspace:
    def __init__(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.config = self.root / "config.toml"
        self.config.write_text("[server]\nfrozen = true\n", encoding="utf-8")
        self.manifest = self.root / "workload.json"
        self.manifest.write_text('{"schema_version": 1}\n', encoding="utf-8")
        self.provider = self.root / "provider-ollama.json"
        self.provider.write_text(json.dumps({"status": "passed"}), encoding="utf-8")
        self.game_day = self.root / "game-day.json"
        self.game_day.write_text(json.dumps(valid_game_day()), encoding="utf-8")
        self.restore = self.root / "restore-drill.json"
        self.restore.write_text(
            json.dumps(
                {
                    "passed": True,
                    "completed_at": "2026-01-20T00:00:00Z",
                    "source": {"commit": COMMIT, "dirty": False},
                }
            ),
            encoding="utf-8",
        )
        self.output = self.root / "slo-observation.json"

    def argv(self, *extra):
        return [
            "--window-start", "2026-01-01T00:00:00Z",
            "--window-end", "2026-01-31T00:00:00Z",
            "--release-candidate", RELEASE_CANDIDATE,
            "--commit", COMMIT,
            "--environment-id", ENVIRONMENT,
            "--hardware", "8cpu-32g-nvme",
            "--provider", "ollama",
            "--model", "llama3.2",
            "--config", str(self.config),
            "--workload-manifest", str(self.manifest),
            "--live-provider-evidence", str(self.provider),
            "--game-day", str(self.game_day),
            "--restore-drill", str(self.restore),
            "--output", str(self.output),
            *extra,
        ]

    def run(self, source, *extra):
        stderr = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(stderr):
            code = slo_observation.main(self.argv(*extra), source=source)
        return code, stderr.getvalue()

    def evaluate(self):
        soak = self.root / "soak.json"
        incident = self.root / "incident.json"
        rotation = self.root / "key-rotation.json"
        soak.write_text(json.dumps(valid_soak()), encoding="utf-8")
        incident.write_text(json.dumps(valid_incident()), encoding="utf-8")
        rotation.write_text(json.dumps(valid_key_rotation()), encoding="utf-8")
        return evaluator.evaluate(
            self.output,
            soak,
            incident,
            self.game_day,
            rotation,
            expected_commit=COMMIT,
            expected_environment=ENVIRONMENT,
            release_candidate=RELEASE_CANDIDATE,
        )


def labels(name, severity="warning"):
    return {"alertname": name, "alertstate": "firing", "severity": severity}


class SloObservationTests(unittest.TestCase):
    def setUp(self):
        self.workspace = Workspace()

    def tearDown(self):
        self.workspace.temporary.cleanup()

    def test_validate_round_trips_through_the_evaluator(self):
        output = self.workspace.root / "example.json"
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(slo_observation.main(["--validate", "--output", str(output)]), 0)
        example = json.loads(output.read_text(encoding="utf-8"))
        slo_observation.validate_against_evaluator(example)
        self.assertEqual(set(example["slis"]), set(evaluator.TARGET_IDS))

    def test_generated_observation_is_accepted_for_every_field(self):
        code, stderr = self.workspace.run(FakeSource())
        self.assertEqual(code, 0, stderr)
        observation = json.loads(self.workspace.output.read_text(encoding="utf-8"))
        _, targets = evaluator._validate_observation(
            observation, COMMIT, ENVIRONMENT, RELEASE_CANDIDATE
        )
        self.assertEqual([target["target_id"] for target in targets], list(evaluator.TARGET_IDS))
        report = self.workspace.evaluate()
        self.assertEqual(report["eligibility_blockers"], [])
        self.assertTrue(report["release_slo_proof_eligible"])

        slis = observation["slis"]
        self.assertEqual(slis["data_durability"]["continuous_ledger_healthy_seconds"], 2_592_000)
        self.assertEqual(slis["data_durability"]["latest_verified_backup_age_seconds"], 3_600)
        self.assertEqual(slis["checkpoint_recovery"]["attempted"], 103)
        self.assertEqual(
            slis["checkpoint_recovery"]["recovered"] + slis["checkpoint_recovery"]["safe_rejected"],
            slis["checkpoint_recovery"]["attempted"],
        )
        self.assertEqual(slis["queue_wait"]["wait_seconds_delta"], 1_000.0)
        environment = observation["environment"]
        self.assertEqual(environment["os"], "linux")
        self.assertEqual(
            environment["configuration_sha256"],
            hashlib.sha256(self.workspace.config.read_bytes()).hexdigest(),
        )
        self.assertEqual(
            environment["dataset_sha256"],
            hashlib.sha256(self.workspace.manifest.read_bytes()).hexdigest(),
        )
        self.assertEqual(
            slis["tenant_isolation"]["game_day_evidence_sha256"],
            hashlib.sha256(self.workspace.game_day.read_bytes()).hexdigest(),
        )

    def test_unknown_extra_keys_are_rejected(self):
        self.assertEqual(self.workspace.run(FakeSource())[0], 0)
        for path in ((), ("slis", "availability"), ("environment",)):
            observation = json.loads(self.workspace.output.read_text(encoding="utf-8"))
            target = observation
            for key in path:
                target = target[key]
            target["unexpected"] = 1
            with self.assertRaisesRegex(evaluator.QualificationError, "keys differ"):
                evaluator._validate_observation(
                    observation, COMMIT, ENVIRONMENT, RELEASE_CANDIDATE
                )

    def test_alert_history_covers_the_window_and_unresolved_firing_blocks(self):
        day = 86_400
        start = START.timestamp()
        source = FakeSource(
            firing=[
                # Two separate firings of one rule.
                (labels("StarlingsBackupFailures"), start + day, start + day + 600),
                (labels("StarlingsBackupFailures"), start + 3 * day, start + 3 * day + 120),
                # Still firing when the window ends.
                (labels("StarlingsQuotaLedgerUnhealthy", "page"), END.timestamp() - 300, END.timestamp()),
            ]
        )
        code, stderr = self.workspace.run(source)
        self.assertEqual(code, slo_observation.UNRESOLVED_EXIT)
        self.assertIn("UNRESOLVED ALERT: StarlingsQuotaLedgerUnhealthy", stderr)
        firings = json.loads(self.workspace.output.read_text(encoding="utf-8"))["alert_firings"]
        self.assertEqual(
            firings,
            [
                {
                    "name": "StarlingsBackupFailures",
                    "severity": "warning",
                    "fired_at": "2026-01-02T00:00:00Z",
                    "resolved_at": "2026-01-02T00:11:00Z",
                },
                {
                    "name": "StarlingsBackupFailures",
                    "severity": "warning",
                    "fired_at": "2026-01-04T00:00:00Z",
                    "resolved_at": "2026-01-04T00:03:00Z",
                },
                {
                    "name": "StarlingsQuotaLedgerUnhealthy",
                    "severity": "critical",
                    "fired_at": "2026-01-30T23:55:00Z",
                    "resolved_at": None,
                },
            ],
        )
        report = self.workspace.evaluate()
        self.assertIn("unresolved_alerts", report["eligibility_blockers"])

    def test_alertmanager_active_alert_is_reported_unresolved(self):
        source = FakeSource(
            active=[
                {
                    "labels": {"alertname": "StarlingsTurnQueueSaturated", "severity": "warning"},
                    "startsAt": "2026-01-29T10:00:00.123Z",
                }
            ]
        )
        self.assertEqual(self.workspace.run(source)[0], slo_observation.UNRESOLVED_EXIT)
        firings = json.loads(self.workspace.output.read_text(encoding="utf-8"))["alert_firings"]
        self.assertEqual(firings[0]["resolved_at"], None)
        self.assertEqual(firings[0]["fired_at"], "2026-01-29T10:00:00Z")

    def test_missing_sources_fail_loudly(self):
        code, stderr = self.workspace.run(FakeSource(contract=False))
        self.assertEqual(code, 1)
        self.assertIn("telemetry contract v2", stderr)
        values = dict(HEALTHY)
        del values[("starlings_llm_requests_total", 'outcome="failed"')]
        source = FakeSource()
        source.values = values
        code, stderr = self.workspace.run(source)
        self.assertEqual(code, 1)
        self.assertIn("starlings_llm_requests_total", stderr)
        code, stderr = self.workspace.run(
            FakeSource(firing=[(labels("Bad", "info"), START.timestamp() + 60, START.timestamp() + 120)])
        )
        self.assertEqual(code, 1)
        self.assertIn("unsupported severity", stderr)

    def test_pin_log_must_show_the_rc_commit_for_the_whole_window(self):
        pin_log = self.workspace.root / "pin.jsonl"

        def write(commit_at):
            moments = [START + dt.timedelta(hours=hour) for hour in range(0, 30 * 24 + 1)]
            pin_log.write_text(
                "".join(
                    json.dumps(
                        {
                            "checked_at": slo_observation.rfc3339(moment),
                            "commit": commit_at(moment),
                        }
                    )
                    + "\n"
                    for moment in moments
                ),
                encoding="utf-8",
            )

        write(lambda moment: COMMIT)
        self.assertEqual(self.workspace.run(FakeSource(), "--pin-log", str(pin_log))[0], 0)
        write(lambda moment: "b" * 40 if moment.day == 15 else COMMIT)
        code, stderr = self.workspace.run(FakeSource(), "--pin-log", str(pin_log))
        self.assertEqual(code, 1)
        self.assertIn("restarts the window", stderr)

    def test_trial_export_is_written_but_never_evidence(self):
        argv = self.workspace.argv("--trial")
        argv[argv.index("--window-end") + 1] = "2026-01-02T00:00:00Z"
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(slo_observation.main(argv, source=FakeSource()), 0)
        trial = json.loads(self.workspace.output.read_text(encoding="utf-8"))
        self.assertEqual(trial["slis"]["availability"]["window_seconds"], 86_400)
        with self.assertRaisesRegex(evaluator.QualificationError, "30 days"):
            evaluator._validate_observation(trial, COMMIT, ENVIRONMENT, RELEASE_CANDIDATE)

    def test_day_window_must_fit_inside_the_envelope(self):
        code, stderr = self.workspace.run(FakeSource(), "--day-end", "2026-02-01T00:00:00Z")
        self.assertEqual(code, 1)
        self.assertIn("24-hour SLI window", stderr)


if __name__ == "__main__":
    unittest.main()
