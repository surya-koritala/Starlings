import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_release_evidence import SECTIONS, EvidenceError, render, tag_key


SOURCES = {
    "crates/kernel/src/syscall_server.rs": (
        "pub const PROTOCOL_VERSION: u32 = 2;\npub const MIN_PROTOCOL_VERSION: u32 = 1;\n"
    ),
    "protocol/v2/requests.json": json.dumps([{"op": "hello"}, {"op": "create_agent"}]),
    "tests/fixtures/storage/releases.toml": (
        '[[release]]\ntag = "v0.1.0"\nsql_file = "v0.1.0.sql"\nlegacy_schema_version = 0\n'
        '[[release]]\ntag = "v0.2.0"\nsql_file = "v0.2.0.sql"\nlegacy_schema_version = 3\n'
    ),
    "docs/DURABILITY.md": "Intro.\n\nThere is no supported in-place downgrade. Restore a\nverified backup.\n\nMore.\n",
    "docs/capabilities.toml": (
        '[[capability]]\nid = "kept"\nmaturity = "integrated"\nlimitations = ["No live soak."]\n'
        '[[capability]]\nid = "done"\nmaturity = "production-qualified"\nlimitations = ["None."]\n'
    ),
    ".github/workflows/release.yml": (
        "SHA256SUMS\ncosign sign-blob\ncyclonedx-json\nspdx-json\nattest-build-provenance@x\n"
    ),
}


class ReleaseEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.git("init", "-q")
        self.write("CHANGELOG.md", "## [0.1.0] - 2026-01-01\n\n- First.\n")
        self.git("add", "-A")
        self.git("commit", "-qm", "first")
        self.git("tag", "v0.1.0")
        self.write("CHANGELOG.md", "## [0.2.0] - 2026-02-01\n\n- Second.\n\n## [0.1.0] - 2026-01-01\n\n- First.\n")
        for path, text in SOURCES.items():
            self.write(path, text)
        self.git("add", "-A")
        self.git("commit", "-qm", "second")
        self.git("tag", "v0.2.0")

    def tearDown(self):
        self.temporary.cleanup()

    def git(self, *args):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.test", *args],
                       cwd=self.root, check=True, capture_output=True)

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")

    def test_preview_and_rc_tags_order_before_their_release(self):
        ordered = ["v0.3.0", "v0.4.0-preview.1", "v0.4.0-preview.2", "v0.4.0-rc.1", "v0.4.0", "v0.10.0-preview.1"]
        self.assertEqual(sorted(reversed(ordered), key=tag_key), ordered)
        with self.assertRaises(EvidenceError):
            tag_key("v0.4.0-beta.1")

    def test_every_section_is_derived_from_the_tag_tree(self):
        text = render(self.root, "v0.2.0", "v0.2.0", None, {}, False, None)
        for title in SECTIONS:
            self.assertIn(f"\n## {title}\n", text)
        self.assertIn("- Second.", text)
        self.assertNotIn("- First.", text.split("## Compatibility")[0])
        self.assertIn("accepts versions 1 through 2", text)
        self.assertIn("Previous release tag: `v0.1.0`", text)
        self.assertIn("- v0.1.0 (fixture `v0.1.0.sql`", text)
        self.assertIn("own database layout is pinned as the `v0.2.0` fixture", text)
        self.assertIn("There is no supported in-place downgrade. Restore a verified backup.", text)
        self.assertIn("- `kept` (integrated): No live soak.", text)
        self.assertNotIn("`done`", text)
        self.assertIn("| Release SLO report | not provided for this commit |", text)

    def test_a_missing_source_fails_unless_backfilling(self):
        with self.assertRaisesRegex(EvidenceError, "Compatibility"):
            render(self.root, "v0.1.0", "v0.1.0", None, {}, False, None)
        text = render(self.root, "v0.1.0", "v0.1.0", None, {}, True, 0)
        self.assertIn("Backfilled after the release", text)
        self.assertIn("had 0 assets", text)
        self.assertIn("Not recorded at the time: `docs/capabilities.toml`", text)
        self.assertIn("Not produced: the release workflow at this tag had no SHA256SUMS", text)
        with self.assertRaisesRegex(EvidenceError, "no section for 0.3.0"):
            render(self.root, "v0.3.0", "v0.2.0", None, {}, False, None)

    def test_reports_must_be_bound_to_the_commit_and_are_digested(self):
        commit = subprocess.run(["git", "rev-parse", "v0.2.0"], cwd=self.root,
                                capture_output=True, text=True, check=True).stdout.strip()
        bound = self.root / "slo.json"
        bound.write_text(json.dumps({"commit": commit}), encoding="utf-8")
        text = render(self.root, "v0.2.0", "v0.2.0", None, {"slo": bound}, False, None)
        self.assertRegex(text, r"\| Release SLO report \| `[0-9a-f]{64}` \|")
        bound.write_text(json.dumps({"commit": "0" * 40}), encoding="utf-8")
        with self.assertRaisesRegex(EvidenceError, "not bound to commit"):
            render(self.root, "v0.2.0", "v0.2.0", None, {"slo": bound}, False, None)

    def test_dist_assets_are_listed(self):
        dist = self.root / "dist"
        dist.mkdir()
        for name in ("starlings-v0.2.0-x86_64-unknown-linux-gnu.zip", "starlings-v0.2.0-x86_64-unknown-linux-gnu.cdx.json"):
            (dist / name).write_text("x", encoding="utf-8")
        text = render(self.root, "v0.2.0", "v0.2.0", dist, {}, False, None)
        self.assertIn("- `starlings-v0.2.0-x86_64-unknown-linux-gnu.zip`", text)
        self.assertIn("- `starlings-v0.2.0-x86_64-unknown-linux-gnu.cdx.json`", text.split("## SBOMs")[1])


if __name__ == "__main__":
    unittest.main()
