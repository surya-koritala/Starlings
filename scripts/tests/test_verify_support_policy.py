import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from verify_support_policy import validate


ROOT = Path(__file__).resolve().parents[2]


class SupportPolicyTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        for name in ("docs/SUPPORT_POLICY.md", "SECURITY.md", "RELEASING.md",
                     "docs/RELEASE_SLO_QUALIFICATION.md"):
            destination = self.root / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, destination)
        shutil.copytree(ROOT / "tests/fixtures/storage", self.root / "tests/fixtures/storage")

    def tearDown(self):
        self.temporary.cleanup()

    def change(self, name, before, after):
        path = self.root / name
        text = path.read_text(encoding="utf-8")
        self.assertIn(before, text)
        path.write_text(text.replace(before, after, 1), encoding="utf-8")

    def test_repository_policy_agrees(self):
        self.assertEqual(validate(self.root), [])

    def test_removing_a_supported_schema_fixture_fails(self):
        (self.root / "tests/fixtures/storage/v0.2.0.sql").unlink()
        self.assertIn(
            "supported upgrade source v0.2.0 has no upgrade fixture at tests/fixtures/storage/v0.2.0.sql",
            validate(self.root),
        )
        self.change("tests/fixtures/storage/releases.toml", 'tag = "v0.3.0"', 'tag = "v0.3.9"')
        self.assertIn(
            "supported upgrade source v0.3.0 has no entry in tests/fixtures/storage/releases.toml",
            validate(self.root),
        )

    def test_security_table_and_slo_targets_cannot_drift(self):
        self.change("SECURITY.md", "| Older 0.x releases | No | No |", "| Older 0.x releases | Yes | No |")
        self.change("docs/SUPPORT_POLICY.md", "| `availability` | >= 99.5% |", "| `availability` | >= 99.9% |")
        failures = validate(self.root)
        self.assertIn("SECURITY.md and docs/SUPPORT_POLICY.md supported versions tables differ", failures)
        self.assertTrue(any(item.startswith("SLO availability: declared") for item in failures), failures)

    def test_policy_phrases_and_post_1_0_section_are_required(self):
        self.change("RELEASING.md", "## After 1.0", "## Later")
        self.change("RELEASING.md", "Deprecation notice.", "Removal.")
        self.change("RELEASING.md", "deprecation notice of", "notice of")
        failures = validate(self.root)
        self.assertIn("RELEASING.md must carry the post-1.0 section", failures)
        self.assertIn("RELEASING.md must state the deprecation notice", failures)


if __name__ == "__main__":
    unittest.main()
