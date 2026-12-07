import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from verify_desktop_publication import IDENTITIES, REPORT, validate


ROOT = Path(__file__).resolve().parents[2]
TAG, COMMIT, REPO = "v1.2.3", "a" * 40, "owner/repo"
PLATFORMS = ("linux-x86_64", "linux-aarch64", "macos-x86_64", "macos-aarch64", "windows-x86_64")
ACCEPT = [sys.executable, "-c", "import sys; sys.exit(0)"]
REJECT = [sys.executable, "-c", "import sys; print('bad bundle', file=sys.stderr); sys.exit(1)"]


class DesktopPublicationEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        for name in (
            ".github/workflows/release.yml", "docs/SUPPORTED_PLATFORMS.md",
            "crates/tauri-app/tauri.conf.json", "README.md", "RELEASING.md",
            "docs/DESKTOP_DISTRIBUTION.md",
        ):
            destination = self.root / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, destination)
        self.evidence = self.root / "evidence"
        self.evidence.mkdir()
        self.report = {"schema": "starlings-desktop-lifecycle/v1", "tag": TAG, "commit": COMMIT, "platforms": {
            platform: {
                "native_signature": "passed", "install": "passed", "upgrade": "passed",
                "failed_update": "passed", "rollback": "passed",
                **({"notarization": "passed"} if platform.startswith("macos") else {}),
            } for platform in PLATFORMS
        }}
        self.environment = {variable: "configured" for variable in IDENTITIES.values()}
        self.write_report()

    def tearDown(self):
        self.temporary.cleanup()

    def write_report(self):
        (self.evidence / REPORT).write_text(json.dumps(self.report), encoding="utf-8")
        (self.evidence / f"{REPORT}.sigstore.json").write_text("{}", encoding="utf-8")

    def failures(self, cosign=ACCEPT):
        return validate(self.root, TAG, COMMIT, REPO, self.evidence, self.environment, cosign)

    def test_complete_signed_evidence_passes(self):
        self.assertEqual(self.failures(), [])

    def test_precondition_1_native_signing(self):
        del self.environment["STARLINGS_WINDOWS_SIGNING_IDENTITY"]
        self.report["platforms"]["linux-aarch64"]["native_signature"] = "failed"
        self.write_report()
        failures = self.failures()
        self.assertIn("precondition 1: no windows native signing identity (STARLINGS_WINDOWS_SIGNING_IDENTITY is not set)", failures)
        self.assertIn("precondition 1: linux-aarch64 installer native signature was not verified", failures)

    def test_precondition_2_notarization(self):
        del self.report["platforms"]["macos-aarch64"]["notarization"]
        self.write_report()
        self.assertEqual(self.failures(), ["precondition 2: macos-aarch64 notarization and stapling were not verified"])

    def test_precondition_3_lifecycle_report_signature_and_binding(self):
        self.report["platforms"]["windows-x86_64"]["rollback"] = "failed"
        self.report["commit"] = "b" * 40
        self.write_report()
        failures = self.failures(REJECT)
        self.assertIn("precondition 3: windows-x86_64 rollback did not pass", failures)
        self.assertTrue(any("not v1.2.3@" + COMMIT in item for item in failures), failures)
        self.assertTrue(any("signature does not verify: bad bundle" in item for item in failures), failures)
        (self.evidence / REPORT).unlink()
        self.assertTrue(any("no desktop-lifecycle.json" in item for item in self.failures()))

    def test_precondition_4_platform_matrix(self):
        del self.report["platforms"]["linux-x86_64"]
        self.write_report()
        document = self.root / "docs/SUPPORTED_PLATFORMS.md"
        text = document.read_text(encoding="utf-8")
        row = next(line for line in text.splitlines() if line.startswith("| Desktop |"))
        document.write_text(text.replace(row, ""), encoding="utf-8")
        failures = self.failures()
        self.assertIn("precondition 4: report does not cover documented platform linux-x86_64", failures)
        self.assertTrue(any(item.startswith("precondition 4: release matrix has undocumented artifact") for item in failures))


if __name__ == "__main__":
    unittest.main()
