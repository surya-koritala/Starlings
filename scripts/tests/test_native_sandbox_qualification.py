"""The collector that credits native process sandbox checks only to passing tests."""

import importlib.util
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "native_sandbox_qualification",
    Path(__file__).resolve().parents[1] / "native_sandbox_qualification.py",
)
qualification = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(qualification)
COMMIT = "0123456789abcdef0123456789abcdef01234567"


def log(platform, *, override=None, extra=""):
    tests = {**qualification.COMMON_CHECKS, **qualification.PLATFORM_CHECKS[platform]}.values()
    lines = [f"test {test} ... {(override or {}).get(test, 'ok')}" for test in tests]
    return "\n".join(lines) + "\n" + extra


class NativeSandboxQualification(unittest.TestCase):
    def test_every_check_passing_yields_a_non_production_report(self):
        for platform in ("macos", "windows"):
            report = qualification.report(platform, log(platform, extra="SKIP clipboard sub-check: none\n"), COMMIT, False)
            self.assertFalse(report["production_claim_allowed"])
            self.assertEqual(report["source"], {"commit": COMMIT, "dirty": False})
            self.assertTrue(all(check["passed"] for check in report["checks"]))
            self.assertEqual(report["skipped_subchecks"], ["clipboard sub-check: none"])

    def test_a_failed_missing_or_skipped_test_is_refused(self):
        test = "network_is_refused"
        for broken in (
            log("macos", override={test: "FAILED"}),
            log("macos").replace(f"test {test} ... ok\n", ""),
            log("macos", extra=f"SKIP {test}: unavailable\n"),
        ):
            with self.assertRaises(ValueError):
                qualification.report("macos", broken, COMMIT, False)

    def test_dirty_or_malformed_source_is_refused(self):
        with self.assertRaises(ValueError):
            qualification.report("windows", log("windows"), COMMIT, True)
        with self.assertRaises(ValueError):
            qualification.report("windows", log("windows"), "HEAD", False)


if __name__ == "__main__":
    unittest.main()
