import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import protected_qualification_plan as plan  # noqa: E402

spec = importlib.util.spec_from_file_location("ci_hosts", ROOT / "scripts" / "aws" / "ci_hosts.py")
ci_hosts = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ci_hosts)


def bash_ok(script):
    with tempfile.NamedTemporaryFile("w", suffix=".sh", delete=False) as f:
        f.write(script)
    return subprocess.run(["bash", "-n", f.name], capture_output=True).returncode == 0


class CiHostsTest(unittest.TestCase):
    def test_runner_labels_match_the_protected_catalog(self):
        catalog = {label for p in plan.PROFILE_CONFIGS for label in p["runner_labels"]
                   if label.startswith("starlings-")}
        hosted = {h["label"] for h in ci_hosts.HOSTS.values() if "label" in h}
        # The review runner is a separate trust boundary administered by another person.
        self.assertEqual(hosted, catalog - {"starlings-review"})

    def test_runner_setup_registers_one_named_runner(self):
        script = ci_hosts.runner_setup("model", "starlings-model", "TOKEN", "2.330.0", ci_hosts.model_setup())
        self.assertTrue(bash_ok(script))
        self.assertIn("--name starlings-model-1 --labels starlings-model", script)
        self.assertIn("--default-toolchain 1.97.1", script)
        self.assertIn("install -d -o runner -g runner -m 700 /opt/starlings-models", script)

    def test_provider_proxy_exposes_only_the_secret_paths(self):
        script = ci_hosts.providers_setup("1-2-3-4.sslip.io", "SECRET", "KEY")
        self.assertTrue(bash_ok(script))
        self.assertIn("handle_path /SECRET/ollama/*", script)
        self.assertIn("handle_path /SECRET/vllm/*", script)
        self.assertIn("respond 404", script)
        self.assertIn("-p 127.0.0.1:8000:8000", script)  # vLLM is never published directly


class IdleGuardTest(unittest.TestCase):
    def test_guard_script_is_valid_shell_with_the_idle_limit(self):
        body = ci_hosts.IDLE_GUARD.split("<<'GUARD'\n")[1].split("\nGUARD\n")[0]
        script = body.replace("IDLE_MINUTES", str(ci_hosts.IDLE_MINUTES))
        self.assertIn(f"limit=$(({ci_hosts.IDLE_MINUTES} * 60))", script)
        self.assertEqual(subprocess.run(["bash", "-n"], input=script, text=True).returncode, 0)
        self.assertIn("systemctl enable --now ci-idle-stop.timer", ci_hosts.IDLE_GUARD)


if __name__ == "__main__":
    unittest.main()
