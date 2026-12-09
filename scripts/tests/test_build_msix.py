import sys
import tempfile
import unittest
import xml.etree.ElementTree as ElementTree
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_msix import ASSETS, MsixError, msix_version, render_manifest, stage

NS = "{http://schemas.microsoft.com/appx/manifest/foundation/windows10}"


class MsixTests(unittest.TestCase):
    def test_versions_map_to_four_numeric_parts(self):
        self.assertEqual(msix_version("1.2.3"), "1.2.3.0")
        self.assertEqual(msix_version("0.4.0-rc.1"), "0.4.0.0")
        for bad in ("1.2", "v1.2.3", "1.2.70000"):
            with self.assertRaises(MsixError):
                msix_version(bad)

    def test_manifest_binds_publisher_version_and_existing_assets(self):
        manifest = render_manifest("1.2.3", 'CN=Example Corp, O=Example Corp, C=US', "A & B")
        root = ElementTree.fromstring(manifest)
        identity = root.find(f"{NS}Identity")
        self.assertEqual(identity.get("Publisher"), "CN=Example Corp, O=Example Corp, C=US")
        self.assertEqual(identity.get("Version"), "1.2.3.0")
        self.assertEqual(root.find(f"{NS}Applications/{NS}Application").get("Executable"), "Starlings.exe")
        for name in ("StoreLogo.png", "Square44x44Logo.png", "Square150x150Logo.png"):
            self.assertIn(f"Assets\\{name}", manifest)
            self.assertTrue((ASSETS / name).is_file())
        with self.assertRaises(MsixError):
            render_manifest("1.2.3", "Example Corp", "x")

    def test_stage_requires_executable_and_license_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            exe = root / "tauri-app.exe"
            exe.write_bytes(b"exe")
            with self.assertRaisesRegex(MsixError, "missing resource"):
                stage(root / "layout", exe, root, "<Package/>")
            for name in ("LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt"):
                (root / name).write_text(name)
            stage(root / "layout2", exe, root, "<Package/>")
            self.assertTrue((root / "layout2/Starlings.exe").is_file())
            self.assertTrue((root / "layout2/Assets/StoreLogo.png").is_file())
            self.assertTrue((root / "layout2/NOTICE").is_file())


if __name__ == "__main__":
    unittest.main()
