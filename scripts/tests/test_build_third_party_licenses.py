import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_third_party_licenses import ManifestError, crate_closure, npm_packages, render


def package(root, name, license="MIT", files=None, authors=None, member=False):
    directory = root / name
    directory.mkdir()
    for file_name, text in (files or {}).items():
        (directory / file_name).write_text(text, encoding="utf-8")
    source = None if member else "registry+https://github.com/rust-lang/crates.io-index"
    return {
        "id": f"{name}-id", "name": name, "version": "1.0.0", "license": license,
        "license_file": None, "authors": authors or [], "repository": f"https://example.test/{name}",
        "manifest_path": str(directory / "Cargo.toml"), "source": source,
    }


def dep(name, kind=None):
    return {"name": name, "pkg": f"{name}-id", "dep_kinds": [{"kind": kind, "target": None}]}


class ThirdPartyLicenseTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        mit = "MIT License\n\nCopyright (c) 2020 Alice Example\n\nPermission is hereby granted...\n"
        apache = "Apache License\n\nCopyright [yyyy] [name of copyright owner]\ncopyright license to reproduce\n"
        self.packages = [
            package(self.root, "app", member=True),
            package(self.root, "alpha", "MIT OR Apache-2.0", {"LICENSE-MIT": mit, "LICENSE-APACHE": apache}),
            package(self.root, "beta", "Apache-2.0", {"LICENSE": apache}, authors=["Bob <b@example.test>"]),
            package(self.root, "macro", "MIT", {"LICENSE": mit}),
            package(self.root, "devonly", "MIT", {"LICENSE": mit}),
        ]
        self.meta = {
            "packages": self.packages,
            "workspace_members": ["app-id"],
            "resolve": {"nodes": [
                {"id": "app-id", "deps": [dep("alpha"), dep("macro"), dep("devonly", "dev")]},
                {"id": "alpha-id", "deps": [dep("beta")]},
                {"id": "beta-id", "deps": []},
                {"id": "macro-id", "deps": []},
                {"id": "devonly-id", "deps": []},
            ]},
        }

    def tearDown(self):
        self.temporary.cleanup()

    def test_closure_follows_normal_dependencies_only(self):
        names = [item["name"] for item in crate_closure(self.meta, ["app"])]
        self.assertEqual(names, ["alpha", "beta", "macro"])
        with self.assertRaisesRegex(ManifestError, "unknown workspace packages: missing"):
            crate_closure(self.meta, ["missing"])

    def test_render_lists_version_license_copyright_and_deduplicated_texts(self):
        text = render(crate_closure(self.meta, ["app"]), "the test archive")
        self.assertEqual(text, render(crate_closure(self.meta, ["app"]), "the test archive"))
        self.assertIn("alpha 1.0.0\n  License: MIT OR Apache-2.0", text)
        self.assertIn("  Copyright: Copyright (c) 2020 Alice Example", text)
        self.assertIn("beta 1.0.0", text)
        self.assertIn("No copyright line in the package; authors: Bob <b@example.test>", text)
        self.assertNotIn("Copyright: copyright license", text)
        self.assertNotIn("[yyyy]] [", text.split("License and notice texts")[0])
        self.assertEqual(text.count("Permission is hereby granted"), 1)
        self.assertNotIn(str(self.root), text)

    def test_package_without_license_fails_closed(self):
        self.packages[2]["license"] = None
        with self.assertRaisesRegex(ManifestError, "beta 1.0.0 declares no license"):
            render(crate_closure(self.meta, ["app"]), "x")

    def test_npm_packages_require_an_installed_tree(self):
        ui = self.root / "ui"
        (ui / "node_modules/svelte").mkdir(parents=True)
        (ui / "node_modules/svelte/LICENSE.md").write_text("Copyright (c) 2016 Svelte contributors\n", encoding="utf-8")
        (ui / "node_modules/@tauri-apps/api").mkdir(parents=True)
        (ui / "package-lock.json").write_text(json.dumps({"packages": {
            "": {"name": "ui"},
            "node_modules/svelte": {"version": "5.0.0", "license": "MIT", "dev": True},
            "node_modules/@tauri-apps/api": {"version": "2.0.0", "license": "Apache-2.0 OR MIT"},
            "node_modules/@esbuild/win32-x64": {"version": "0.1.0", "license": "MIT", "optional": True},
        }}), encoding="utf-8")
        found = npm_packages(ui)
        self.assertEqual([item["name"] for item in found], ["@tauri-apps/api", "svelte"])
        self.assertIn("Copyright: Copyright (c) 2016 Svelte contributors", render(found, "ui"))
        lock = json.loads((ui / "package-lock.json").read_text(encoding="utf-8"))
        lock["packages"]["node_modules/missing"] = {"version": "1.0.0", "license": "MIT"}
        (ui / "package-lock.json").write_text(json.dumps(lock), encoding="utf-8")
        with self.assertRaisesRegex(ManifestError, "missing is not installed"):
            npm_packages(ui)


class LicensingDocumentTests(unittest.TestCase):
    def test_every_allowed_license_family_has_a_recorded_obligation(self):
        import tomllib

        root = Path(__file__).resolve().parents[2]
        allowed = tomllib.loads((root / "deny.toml").read_text(encoding="utf-8"))["licenses"]["allow"]
        document = (root / "docs/LICENSING.md").read_text(encoding="utf-8")
        rows = {line.split("|")[1].strip() for line in document.splitlines() if line.startswith("| ")}
        self.assertEqual(sorted(set(allowed) - rows), [])


if __name__ == "__main__":
    unittest.main()
