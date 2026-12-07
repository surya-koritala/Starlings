import os
import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEPLOY = ROOT / "deploy" / "slo"


class SloDeploymentTests(unittest.TestCase):
    def setUp(self):
        self.compose = (DEPLOY / "compose.yml").read_text(encoding="utf-8")
        self.prometheus = (DEPLOY / "prometheus.yml").read_text(encoding="utf-8")

    def test_prometheus_keeps_at_least_35_days(self):
        retention = re.search(r"--storage\.tsdb\.retention\.time=(\d+)d", self.compose)
        self.assertIsNotNone(retention)
        self.assertGreaterEqual(int(retention.group(1)), 35)

    def test_prometheus_scrapes_the_server_and_evaluates_the_checked_in_rules(self):
        metrics = re.search(r"STARLINGS_SERVER_METRICS_ADDR: (\S+)", self.compose).group(1)
        self.assertTrue(metrics.startswith("127.0.0.1:"))
        self.assertIn(f'targets: ["{metrics}"]', self.prometheus)
        self.assertIn(
            "../../observability/prometheus-rules.yml:/etc/prometheus/rules/starlings.yml:ro",
            self.compose,
        )
        self.assertIn("/etc/prometheus/rules/starlings.yml", self.prometheus)
        self.assertIn("./slo-load-rules.yml:/etc/prometheus/rules/slo-load.yml:ro", self.compose)
        self.assertIn("/etc/prometheus/rules/slo-load.yml", self.prometheus)
        rules = (DEPLOY / "slo-load-rules.yml").read_text(encoding="utf-8")
        # The producer maps page/ticket to the evaluator's critical/warning.
        self.assertEqual(set(re.findall(r"severity: (\w+)", rules)), {"page"})
        self.assertTrue((DEPLOY / "../../observability/prometheus-rules.yml").resolve().is_file())

    def test_server_is_pinned_loopback_and_probe_enabled(self):
        self.assertIn('command: ["starlings-server", "127.0.0.1:7777"]', self.compose)
        self.assertIn('STARLINGS_SERVER_QUALIFICATION_PROBES: "1"', self.compose)
        self.assertIn("org.opencontainers.image.revision: ${RC_COMMIT}", self.compose)
        self.assertNotIn("ALLOW_INSECURE_REMOTE", self.compose)
        self.assertIn("restart: unless-stopped", self.compose)
        for service in ("prometheus", "alertmanager", "load-driver"):
            block = self.compose.split(f"\n  {service}:\n", 1)[1].split("\n\n", 1)[0]
            self.assertIn("network_mode: service:starlings-server", block, service)

    def test_hashed_inputs_are_the_frozen_files(self):
        deploy = (DEPLOY / "deploy.sh").read_text(encoding="utf-8")
        self.assertIn('"$HERE/server.toml" "$SLO_ROOT/frozen/config.toml"', deploy)
        self.assertIn('benchmarks/slo-workload.toml" "$SLO_ROOT/frozen/slo-workload.toml"', deploy)
        self.assertIn("${SLO_ROOT}/frozen/config.toml:/etc/starlings/config.toml:ro", self.compose)
        self.assertIn(
            "${SLO_ROOT}/frozen/slo-workload.toml:/etc/starlings/slo-workload.toml:ro",
            self.compose,
        )

    def test_scripts_parse_and_reject_bad_targets_before_touching_docker(self):
        for script in ("deploy.sh", "pin-check.sh", "restore-drill.sh", "key-rotation-drill.sh"):
            subprocess.run(["bash", "-n", str(DEPLOY / script)], check=True)
        environment = {**os.environ, "SLO_ALERT_WEBHOOK": "http://127.0.0.1:1/hook"}
        for arguments, message in (
            (["main", "target-1"], "RC_TAG"),
            (["v1.0.0-rc.1", "Fixture"], "stable target identifier"),
        ):
            result = subprocess.run(
                ["bash", str(DEPLOY / "deploy.sh"), *arguments],
                env=environment,
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn(message, result.stderr)


if __name__ == "__main__":
    unittest.main()
