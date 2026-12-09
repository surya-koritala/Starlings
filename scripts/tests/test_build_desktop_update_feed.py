import base64
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_desktop_update_feed import build_feed
from build_desktop_update_manifest import ManifestError
from collect_desktop_assets import FORMATS, UNSIGNED_FORMATS, asset_name


SIGNATURE = base64.b64encode(
    b"untrusted comment: signature from tauri secret key\nfixture-signature\n"
).decode("ascii")


class DesktopUpdateFeedTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)

    def tearDown(self):
        self.temporary.cleanup()

    def dist(self, tag):
        dist = self.root / tag
        dist.mkdir()
        for platform, suffixes in FORMATS.items():
            for suffix in suffixes:
                asset = dist / asset_name(tag, platform, suffix)
                asset.write_bytes(b"fixture")
                if suffix not in UNSIGNED_FORMATS:
                    Path(f"{asset}.sig").write_text(SIGNATURE, encoding="utf-8")
        return dist

    def build(self, version, dist=None):
        tag = f"v{version}"
        return build_feed(self.root / "feed", dist or self.dist(tag), version, tag,
                          "owner/repo", "Notes", "2026-12-01T00:00:00Z")

    def test_stable_release_feeds_both_channels(self):
        written = self.build("1.2.3")
        self.assertEqual(
            [path.relative_to(self.root / "feed").as_posix() for path in written],
            ["stable/latest.json", "preview/latest.json"],
        )
        stable, preview = (json.loads(path.read_text()) for path in written)
        self.assertEqual(stable, preview)
        self.assertEqual(stable["version"], "1.2.3")
        self.assertEqual(stable["notes"], "Notes")
        self.assertEqual(stable["platforms"]["windows-x86_64-msi"]["signature"], SIGNATURE)
        self.assertTrue(stable["platforms"]["darwin-aarch64"]["url"].endswith(
            "/v1.2.3/starlings-v1.2.3-desktop-macos-aarch64.app.tar.gz"))
        self.assertNotIn(".msix", json.dumps(stable))

    def test_preview_release_feeds_only_the_preview_channel(self):
        written = self.build("1.3.0-preview.2")
        self.assertEqual([path.parent.name for path in written], ["preview"])
        self.assertFalse((self.root / "feed/stable").exists())
        self.assertEqual(json.loads(written[0].read_text())["version"], "1.3.0-preview.2")

    def test_refuses_a_missing_signature_and_writes_nothing(self):
        dist = self.dist("v1.2.3")
        Path(f"{dist / asset_name('v1.2.3', 'windows-x86_64', '-setup.exe')}.sig").unlink()
        with self.assertRaisesRegex(ManifestError, "signature for.*windows-x86_64-setup.exe"):
            self.build("1.2.3", dist)
        self.assertFalse((self.root / "feed").exists())

    def test_refuses_other_prereleases(self):
        with self.assertRaisesRegex(ManifestError, "neither a stable nor a preview"):
            self.build("1.2.3-rc.1")


if __name__ == "__main__":
    unittest.main()
