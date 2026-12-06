import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from computer_use_qualification import TEST, build_report  # noqa: E402

COMMIT = "b" * 40
PASSING = (
    "computer_use_live: cycle ok display=1280x800 screenshot_bytes=4000 processes_started=3\n"
    "computer_use_live: PASS no session process or file is left\n"
    f"test {TEST} ... ok\n"
).encode()


class ComputerUseQualificationTests(unittest.TestCase):
    def test_a_passing_run_is_recorded_without_a_production_claim(self):
        report = build_report(PASSING, COMMIT, "2026-12-06T00:00:00Z")
        self.assertTrue(report["passed"])
        self.assertIs(report["production_claim_allowed"], False)
        self.assertEqual(len(report["log"]["sha256"]), 64)

    def test_a_skipped_or_failed_run_does_not_pass(self):
        skipped = f"SKIPPED {TEST}: `Xvfb` is not on PATH\ntest {TEST} ... ok\n".encode()
        self.assertFalse(build_report(skipped, COMMIT, "t")["passed"])
        failed = PASSING.replace(b"... ok", b"... FAILED")
        self.assertFalse(build_report(failed, COMMIT, "t")["passed"])

    def test_the_commit_must_be_exact(self):
        with self.assertRaises(ValueError):
            build_report(PASSING, "main", "t")


if __name__ == "__main__":
    unittest.main()
