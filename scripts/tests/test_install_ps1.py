"""Offline tests for scripts/install.ps1, run by PowerShell 7 against a temp-dir release.

The installer is exercised with STARLINGS_INSTALL_TEST_OS=Windows so its logic runs
on any host with `pwsh`; the binaries in the fixture archive are shell scripts named
`*.exe`. Registry PATH changes are Windows-only and covered by the native CI job.
"""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_cli_archive import BINARIES, build_archive

INSTALLER = Path(__file__).resolve().parents[1] / "install.ps1"
TAG = "v9.9.9"
TARGET = "x86_64-pc-windows-msvc"
ARCHIVE = f"starlings-{TAG}-{TARGET}.zip"
REPO = "surya-koritala/Starlings"


@unittest.skipUnless(shutil.which("pwsh") and os.name == "posix", "needs PowerShell 7 (pwsh) on a POSIX host")
class InstallPowerShellTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.releases = self.root / "releases"
        self.api = self.root / "api"
        self.prefix = self.root / "prefix"
        self.publish(TAG)
        self.list_releases(TAG)

    def tearDown(self):
        self.temporary.cleanup()

    def publish(self, tag: str, reports: str | None = None):
        stage = self.root / f"stage-{tag}"
        stage.mkdir(exist_ok=True)
        for name in BINARIES:
            binary = stage / f"{name}.exe"
            binary.write_text(f'#!/bin/sh\necho "{reports or f"{name} {tag[1:]}"}"\n', encoding="utf-8")
            binary.chmod(0o755)
        release = self.releases / tag
        release.mkdir(parents=True, exist_ok=True)
        archive = release / f"starlings-{tag}-{TARGET}.zip"
        archive.unlink(missing_ok=True)
        build_archive(stage, archive, extension=".exe")
        self.write_sums(tag)

    def write_sums(self, tag: str = TAG, digest: str | None = None):
        archive = self.releases / tag / f"starlings-{tag}-{TARGET}.zip"
        digest = digest or hashlib.sha256(archive.read_bytes()).hexdigest()
        (self.releases / tag / "SHA256SUMS").write_text(f"{digest}  ./{archive.name}\n", encoding="utf-8")

    def list_releases(self, *tags: str):
        listing = self.api / "repos" / REPO / "releases"
        listing.parent.mkdir(parents=True, exist_ok=True)
        listing.write_text(json.dumps([{"tag_name": tag} for tag in tags]), encoding="utf-8")

    def run_installer(self, *args: str, env: dict[str, str] | None = None, version: bool = True):
        command = ["pwsh", "-NoLogo", "-NoProfile", "-File", str(INSTALLER), "-Prefix", str(self.prefix),
                   "-BaseUrl", self.releases.as_uri()]  # fmt: skip
        if version:
            command += ["-Version", TAG]
        command += args
        environment = {
            "PATH": f"{self.tools}{os.pathsep}{os.environ['PATH']}",
            "HOME": str(self.root),
            "TMPDIR": str(self.root),
            "STARLINGS_INSTALL_TEST_OS": "Windows",
            "STARLINGS_INSTALL_TEST_ARCH": "AMD64",
            "STARLINGS_INSTALL_API_URL": self.api.as_uri(),
            **(env or {}),
        }
        for tool in ("cosign", "gh"):
            if shutil.which(tool) and not (self.tools / tool).exists():
                (self.tools / tool).write_text("#!/bin/sh\nexit 127\n", encoding="utf-8")
                (self.tools / tool).chmod(0o755)
        return subprocess.run(command, env=environment, capture_output=True, text=True, timeout=120, check=False)

    def installed(self) -> list[str]:
        directory = self.prefix / "bin"
        return sorted(path.name for path in directory.iterdir()) if directory.is_dir() else []

    def manifest(self) -> str:
        return (self.prefix / "share/starlings/install-manifest").read_text(encoding="utf-8")

    def test_installs_records_and_uninstalls(self):
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.installed(), sorted(f"{name}.exe" for name in BINARIES))
        self.assertIn("SHA-256 verified", result.stdout)
        self.assertIn("Installed: starlings 9.9.9", result.stdout)
        manifest = self.manifest()
        for line in (f"version={TAG}", "channel=stable", f"repository={REPO}", f"target={TARGET}"):
            self.assertIn(line, manifest)
        self.assertEqual(manifest.count("file="), len(BINARIES))
        self.assertEqual([p.name for p in self.root.iterdir() if p.name.startswith("starlings-install-")], [])

        again = self.run_installer()
        self.assertEqual(again.returncode, 0, again.stdout + again.stderr)
        self.assertEqual(self.installed(), sorted(f"{name}.exe" for name in BINARIES))

        removed = self.run_installer("-Uninstall", version=False)
        self.assertEqual(removed.returncode, 0, removed.stdout + removed.stderr)
        self.assertFalse((self.prefix / "bin").exists())
        self.assertFalse((self.prefix / "share/starlings").exists())
        self.assertIn("Configuration and data were left in place", removed.stdout)

    def test_dry_run_writes_nothing(self):
        result = self.run_installer("-DryRun")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(f"would download {self.releases.as_uri()}/{TAG}/{ARCHIVE}", result.stdout)
        self.assertFalse(self.prefix.exists())

    def test_checksum_mismatch_and_unexpected_entries_refuse(self):
        self.write_sums(digest="f" * 64)
        mismatch = self.run_installer()
        self.assertNotEqual(mismatch.returncode, 0)
        self.assertIn("SHA-256 mismatch", mismatch.stdout + mismatch.stderr)
        self.assertFalse(self.prefix.exists())

        archive = self.releases / TAG / ARCHIVE
        with zipfile.ZipFile(archive, "a") as handle:
            handle.writestr("extra.exe", "x")
        self.write_sums()
        extra = self.run_installer()
        self.assertNotEqual(extra.returncode, 0)
        self.assertIn("does not contain exactly the expected files", extra.stdout + extra.stderr)
        self.assertFalse(self.prefix.exists())

    def test_version_mismatch_and_platforms_refuse(self):
        self.publish(TAG, reports="starlings 1.0.0")
        wrong = self.run_installer()
        self.assertNotEqual(wrong.returncode, 0)
        self.assertIn("reports 'starlings 1.0.0'", wrong.stdout + wrong.stderr)
        self.assertFalse((self.prefix / "bin").exists())
        for env, message in (
            ({"STARLINGS_INSTALL_TEST_OS": "Linux"}, "on Linux and macOS use install.sh"),
            ({"STARLINGS_INSTALL_TEST_ARCH": "x86"}, "CPU architecture 'x86'"),
        ):
            result = self.run_installer(env=env)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(message, result.stdout + result.stderr)

    def test_signature_is_enforced_when_cosign_is_present(self):
        required = self.run_installer("-Signature", "require")
        self.assertNotEqual(required.returncode, 0)
        self.assertIn("cosign is not installed", required.stdout + required.stderr)
        (self.tools / "cosign").write_text(f'#!/bin/sh\necho "$@" > "{self.root}/cosign-args"\nexit 1\n')
        (self.tools / "cosign").chmod(0o755)
        (self.releases / TAG / "SHA256SUMS.sigstore.json").write_text("{}")
        rejected = self.run_installer()
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn("Sigstore verification of SHA256SUMS failed", rejected.stdout + rejected.stderr)
        self.assertIn(f"https://github.com/{REPO}/.github/workflows/release.yml@refs/tags/{TAG}",
                      (self.root / "cosign-args").read_text())  # fmt: skip
        self.assertFalse(self.prefix.exists())

    def test_channels_and_update(self):
        self.publish("v9.10.0-preview.1")
        self.list_releases("v9.10.0-preview.1", TAG)
        stable = self.run_installer(version=False)
        self.assertEqual(stable.returncode, 0, stable.stdout + stable.stderr)
        self.assertIn(f"version={TAG}", self.manifest())
        same = self.run_installer("-Update", version=False)
        self.assertIn("is the newest stable release; nothing to do", same.stdout)
        check = self.run_installer("-Update", "-Check", "-Channel", "preview", version=False)
        self.assertIn(f"Update available: {TAG} -> v9.10.0-preview.1 (preview channel)", check.stdout)
        moved = self.run_installer("-Update", "-Channel", "preview", version=False)
        self.assertEqual(moved.returncode, 0, moved.stdout + moved.stderr)
        self.assertIn("version=v9.10.0-preview.1", self.manifest())
        self.assertIn("channel=preview", self.manifest())
        back = self.run_installer("-Update", "-Channel", "stable", version=False)
        self.assertIn(f"is newer than {TAG}", back.stdout)
        self.list_releases("v0.1.0-preview.1")
        none = self.run_installer("-Channel", "stable", version=False)
        self.assertNotEqual(none.returncode, 0)
        self.assertIn("Try the preview channel", none.stdout + none.stderr)


if __name__ == "__main__":
    unittest.main()
