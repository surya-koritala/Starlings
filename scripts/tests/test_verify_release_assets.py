import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_cli_archive import BINARIES, LICENSE_FILES
from verify_release_assets import asset_classes, check, omission_notes


ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
VERSION = "v1.2.3"


def signed(names):
    return set(names) | {f"{name}.sigstore.json" for name in names}


class ReleaseAssetTests(unittest.TestCase):
    def setUp(self):
        self.required, self.optional = asset_classes(WORKFLOW, VERSION)
        self.base = set().union(*self.required.values())

    def test_cli_container_and_evidence_release_names_omitted_desktop(self):
        failures, omitted = check(signed(self.base), WORKFLOW, VERSION, stable=True)
        self.assertEqual(failures, [])
        self.assertEqual(omitted[:2], ["desktop", "linux-signatures"])
        self.assertIn("cli-x86_64-unknown-linux-musl", omitted)
        self.assertIn("builds this release from source", omission_notes(omitted))
        self.assertIn("starlings-v1.2.3-x86_64-unknown-linux-gnu.zip", self.base)
        self.assertIn("starlings-v1.2.3-aarch64-apple-darwin.cdx.json", self.base)
        notes = omission_notes(omitted)
        self.assertIn("Omitted asset classes", notes)
        self.assertIn("latest.json", notes)

    def test_complete_desktop_release_needs_linux_signatures_when_stable(self):
        names = self.base | self.optional["desktop"]
        failures, _ = check(signed(names), WORKFLOW, VERSION, stable=True)
        self.assertIn("a stable release with desktop packages requires Linux GPG signatures", failures)
        self.assertEqual(check(signed(names), WORKFLOW, VERSION, stable=False)[0], [])
        names |= self.optional["linux-signatures"]
        failures, omitted = check(signed(names), WORKFLOW, VERSION, stable=True)
        self.assertEqual(failures, [])
        self.assertTrue(all(label.startswith("cli-") for label in omitted), omitted)
        self.assertIn("starlings-v1.2.3-desktop-linux-aarch64.AppImage.asc", names)
        self.assertIn("starlings-v1.2.3-desktop-macos-x86_64.app.tar.gz.sig", names)

    def test_releases_carry_both_installers_and_previews_carry_no_desktop_installers(self):
        self.assertEqual(self.required["installer"], {"install.sh", "install.ps1"})
        missing = signed(self.base - {"install.ps1"})
        self.assertIn("required installer asset install.ps1 is missing", check(missing, WORKFLOW, VERSION, True)[0])
        self.assertEqual(check(signed(self.base), WORKFLOW, VERSION, False, preview=True)[0], [])
        names = self.base | self.optional["desktop"] | self.optional["linux-signatures"]
        self.assertIn(
            "a preview build must not carry desktop installers",
            check(signed(names), WORKFLOW, VERSION, False, preview=True)[0],
        )

    def test_empty_partial_unsigned_and_unexpected_assets_fail(self):
        self.assertEqual(check(set(), WORKFLOW, VERSION, stable=True)[0], ["the release has no assets"])
        partial = self.base | {"latest.json"}
        self.assertTrue(any("desktop assets are incomplete" in item for item in check(signed(partial), WORKFLOW, VERSION, False)[0]))
        missing = signed(self.base - {"SHA256SUMS"})
        self.assertIn("required evidence asset SHA256SUMS is missing", check(missing, WORKFLOW, VERSION, False)[0])
        unsigned = signed(self.base) - {"RELEASE-EVIDENCE.md.sigstore.json"}
        self.assertIn("RELEASE-EVIDENCE.md has no adjacent .sigstore.json bundle", check(unsigned, WORKFLOW, VERSION, False)[0])
        extra = signed(self.base | {"notes.txt"})
        self.assertIn("unexpected release asset notes.txt", check(extra, WORKFLOW, VERSION, False)[0])
        orphan = signed(self.base) | {"gone.zip.sigstore.json"}
        self.assertIn("gone.zip.sigstore.json signs no asset in the release", check(orphan, WORKFLOW, VERSION, False)[0])

    def test_archives_must_contain_the_license_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            dist = Path(temporary)
            for name in signed(self.base):
                (dist / name).write_bytes(b"x")
            for name in self.required["cli"]:
                if name.endswith(".zip"):
                    extension = ".exe" if "windows" in name else ""
                    with zipfile.ZipFile(dist / name, "w") as archive:
                        for entry in [binary + extension for binary in BINARIES] + list(LICENSE_FILES):
                            archive.writestr(entry, "x")
            names = {path.name for path in dist.iterdir()}
            self.assertEqual(check(names, WORKFLOW, VERSION, True, dist)[0], [])
            target = dist / "starlings-v1.2.3-x86_64-pc-windows-msvc.zip"
            with zipfile.ZipFile(target, "w") as archive:
                for entry in [binary + ".exe" for binary in BINARIES] + ["LICENSE"]:
                    archive.writestr(entry, "x")
            failures = check(names, WORKFLOW, VERSION, True, dist)[0]
            self.assertTrue(any("missing ['NOTICE', 'THIRD-PARTY-LICENSES.txt']" in item for item in failures), failures)


    def test_musl_and_android_archives_are_optional_one_target_at_a_time(self):
        musl = self.optional["cli-x86_64-unknown-linux-musl"]
        self.assertEqual(musl, {"starlings-v1.2.3-x86_64-unknown-linux-musl.zip", "starlings-v1.2.3-x86_64-unknown-linux-musl.cdx.json"})
        self.assertIn("cli-aarch64-linux-android", self.optional)
        failures, omitted = check(signed(self.base | musl), WORKFLOW, VERSION, stable=True)
        self.assertEqual(failures, [])
        self.assertNotIn("cli-x86_64-unknown-linux-musl", omitted)
        half = signed(self.base | {"starlings-v1.2.3-x86_64-unknown-linux-musl.zip"})
        self.assertTrue(any("cli-x86_64-unknown-linux-musl assets are incomplete" in item for item in check(half, WORKFLOW, VERSION, True)[0]))

if __name__ == "__main__":
    unittest.main()
