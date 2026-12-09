"""Offline tests for scripts/install.sh against a temp-dir "release".

Releases are built with the real archive builder and served through file:// URLs,
and the channel lookup reads a file:// copy of the GitHub releases API, so no test
touches the network.
"""

import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_cli_archive import BINARIES, build_archive

INSTALLER = Path(__file__).resolve().parents[1] / "install.sh"
TAG = "v9.9.9"
TARGET = "x86_64-unknown-linux-gnu"
ARCHIVE = f"starlings-{TAG}-{TARGET}.zip"
TOOLS = ("sh", "curl", "unzip", "sha256sum", "getconf")
REPO = "surya-koritala/Starlings"
BEGIN = "# >>> starlings installer >>>"


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


class ShellcheckTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("shellcheck"), "needs shellcheck")
    def test_installer_is_shellcheck_clean_as_posix_sh(self):
        result = subprocess.run(
            ["shellcheck", "--shell=sh", "--severity=style", str(INSTALLER)],
            capture_output=True, text=True, check=False,
        )  # fmt: skip
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_installer_is_posix_sh_and_runs_only_after_a_complete_download(self):
        text = INSTALLER.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("#!/bin/sh\n"))
        self.assertIn("\nset -eu\n", text)
        self.assertTrue(text.rstrip().endswith('\nmain "$@"'))
        self.assertNotRegex(text, r"(?m)^\s*local\s|\[\[ |pipefail|BASH_SOURCE")
        self.assertTrue(os.access(INSTALLER, os.X_OK))
        match = re.search(r'^EXPECTED_BINARIES="([^"]+)"$', text, re.MULTILINE)
        self.assertEqual(sorted(match.group(1).split()), sorted(BINARIES))


@unittest.skipUnless(
    sys.platform.startswith("linux") and all(shutil.which(tool) for tool in TOOLS),
    "needs Linux with sh, curl, unzip and coreutils",
)
class InstallScriptTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Every ambient command except cosign and gh, so a developer's or runner's
        # tools cannot change a result; tests add fakes of those two to self.tools.
        cls.ambient = tempfile.TemporaryDirectory()
        for entry in os.environ["PATH"].split(os.pathsep):
            for tool in Path(entry).glob("*") if Path(entry).is_dir() else ():
                link = Path(cls.ambient.name) / tool.name
                if tool.name not in ("cosign", "gh") and not link.exists() and os.access(tool, os.X_OK):
                    link.symlink_to(tool)

    @classmethod
    def tearDownClass(cls):
        cls.ambient.cleanup()

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.home = self.root / "home"
        self.home.mkdir()
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.path = os.pathsep.join([str(self.tools), self.ambient.name])
        self.releases = self.root / "releases"
        self.publish(TAG)
        self.prefix = self.root / "prefix"
        self.api = self.root / "api"
        self.list_releases(TAG)

    def tearDown(self):
        self.temporary.cleanup()

    def publish(self, tag: str, *, licenses: bool = False, reports: str | None = None, target: str = TARGET):
        stage = self.root / f"stage-{tag}-{target}"
        stage.mkdir(exist_ok=True)
        for name in BINARIES:
            binary = stage / name
            binary.write_text(f'#!/bin/sh\necho "{reports or f"{name} {tag[1:]}"}"\n', encoding="utf-8")
            binary.chmod(0o755)
        license_dir = None
        if licenses:
            license_dir = self.root / "licenses"
            license_dir.mkdir(exist_ok=True)
            for name in ("LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt"):
                (license_dir / name).write_text(f"{name} text\n", encoding="utf-8")
        release = self.releases / tag
        release.mkdir(parents=True, exist_ok=True)
        archive = release / f"starlings-{tag}-{target}.zip"
        archive.unlink(missing_ok=True)
        build_archive(stage, archive, license_dir)
        self.write_sums(tag)

    def write_sums(self, tag: str = TAG, digest: str | None = None):
        release = self.releases / tag
        rows = [f"{'0' * 64}  ./starlings-{tag}-{TARGET}.cdx.json"]
        for archive in sorted(release.glob("*.zip")):
            rows.append(f"{digest or _sha256(archive)}  ./{archive.name}")
        # The exact row format of `sha256sum` run inside dist/ by release.yml.
        (release / "SHA256SUMS").write_text("\n".join(rows) + "\n", encoding="utf-8")

    def list_releases(self, *tags: str):
        listing = self.api / "repos" / REPO / "releases"
        listing.parent.mkdir(parents=True, exist_ok=True)
        listing.write_text(json.dumps([{"tag_name": tag, "draft": False} for tag in tags]), encoding="utf-8")

    def run_installer(self, *args: str, env: dict[str, str] | None = None, base: bool = True, version: bool = True):
        command = ["sh", str(INSTALLER), "--prefix", str(self.prefix)]
        if base:
            command += ["--base-url", self.releases.as_uri()]
        if base and version:
            command += ["--version", TAG]
        command += args  # a later --version replaces the default one
        environment = {
            "PATH": self.path,
            "HOME": str(self.home),
            "TMPDIR": str(self.root),
            "STARLINGS_INSTALL_API_URL": self.api.as_uri(),
            **(env or {}),
        }
        return subprocess.run(
            command, env=environment, capture_output=True, text=True, timeout=60, check=False,
            start_new_session=True,  # no controlling terminal: --purge cannot ask
        )

    def installed(self) -> list[str]:
        directory = self.prefix / "bin"
        return sorted(path.name for path in directory.iterdir()) if directory.is_dir() else []

    def manifest(self) -> str:
        return (self.prefix / "share/starlings/install-manifest").read_text(encoding="utf-8")

    def fake_tool(self, name: str, exit_code: int):
        tool = self.tools / name
        tool.write_text(
            f'#!/bin/sh\necho "$@" >> "{self.root}/{name}-args"\nexit {exit_code}\n', encoding="utf-8"
        )
        tool.chmod(0o755)
        if name == "cosign":
            (self.releases / TAG / "SHA256SUMS.sigstore.json").write_text("{}", encoding="utf-8")

    def test_installs_verified_archive_puts_it_on_path_then_uninstalls(self):
        profile = self.home / ".profile"
        profile.write_text("# mine\nexport EDITOR=vi\n", encoding="utf-8")
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.installed(), sorted(BINARIES))
        for name in BINARIES:
            self.assertEqual(stat.S_IMODE((self.prefix / "bin" / name).stat().st_mode), 0o755)
        self.assertIn("SHA-256 verified", result.stdout)
        self.assertIn("Installed: starlings 9.9.9", result.stdout)
        self.assertIn("Sigstore signature was NOT checked", result.stdout)
        self.assertIn("GitHub build provenance was NOT checked", result.stdout)
        manifest = self.manifest()
        self.assertIn(f"version={TAG}", manifest)
        self.assertIn("channel=stable", manifest)
        self.assertIn(f"path_rc={profile}", manifest)
        self.assertEqual(manifest.count("file="), len(BINARIES))
        self.assertIn(f'export PATH="$HOME/prefix/bin:$PATH"'.replace("$HOME/prefix", str(self.prefix)), profile.read_text())
        self.assertEqual([p.name for p in self.root.iterdir() if "starlings-install" in p.name], [])
        # The PATH line works in a fresh POSIX shell.
        check = subprocess.run(
            ["sh", "-c", f". {profile}; command -v starlings"], env={"PATH": "/usr/bin:/bin", "HOME": str(self.home)},
            capture_output=True, text=True, check=False,
        )  # fmt: skip
        self.assertEqual(check.stdout.strip(), str(self.prefix / "bin/starlings"))

        again = self.run_installer()
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertEqual(profile.read_text().count(BEGIN), 1)

        other = self.prefix / "bin" / "unrelated-tool"
        other.write_text("keep me", encoding="utf-8")
        result = self.run_installer("--uninstall", base=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.installed(), ["unrelated-tool"])
        self.assertFalse((self.prefix / "share/starlings").exists())
        self.assertEqual(profile.read_text(), "# mine\nexport EDITOR=vi\n")
        self.assertIn("Configuration and data were left in place", result.stdout)

    def test_startup_file_per_shell_and_no_modify_path(self):
        cases = {
            "/bin/zsh": [".zshrc"],
            "/usr/bin/bash": [".bashrc", ".profile"],
            "/usr/bin/fish": [".config/fish/conf.d/starlings.fish"],
        }
        for shell, files in cases.items():
            with self.subTest(shell):
                result = self.run_installer(env={"SHELL": shell})
                self.assertEqual(result.returncode, 0, result.stderr)
                for name in files:
                    self.assertIn(BEGIN, (self.home / name).read_text())
                if shell.endswith("fish"):
                    self.assertIn(f'fish_add_path --path "$HOME/prefix/bin"'.replace("$HOME/prefix", str(self.prefix)),
                                  (self.home / files[0]).read_text())  # fmt: skip
                self.assertEqual(self.run_installer("--uninstall", base=False).returncode, 0)
                for name in files:
                    path = self.home / name
                    self.assertFalse(path.exists() and BEGIN in path.read_text())
                self.assertFalse((self.home / ".config/fish/conf.d/starlings.fish").exists())
        zshrc = self.home / ".zshrc"
        untouched = self.run_installer("--no-modify-path", env={"SHELL": "/bin/zsh"})
        self.assertEqual(untouched.returncode, 0, untouched.stderr)
        self.assertNotIn(BEGIN, zshrc.read_text())
        self.assertIn("is not on your PATH", untouched.stdout)
        on_path = self.run_installer(env={"PATH": f"{self.prefix}/bin:{self.path}", "SHELL": "/bin/zsh"})
        self.assertEqual(on_path.returncode, 0, on_path.stderr)
        self.assertNotIn(BEGIN, zshrc.read_text())

    def test_license_files_are_accepted_and_installed_beside_the_binaries(self):
        self.publish(TAG, licenses=True)
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.installed(), sorted(BINARIES))
        docs = sorted(p.name for p in (self.prefix / "share/doc/starlings").iterdir())
        self.assertEqual(docs, ["LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt"])
        self.assertEqual(self.manifest().count("file="), len(BINARIES) + 3)
        self.assertEqual(self.run_installer("--uninstall", base=False).returncode, 0)
        self.assertFalse((self.prefix / "share/doc").exists())

    def test_dry_run_prints_the_plan_and_writes_nothing(self):
        result = self.run_installer("--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"would download {self.releases.as_uri()}/{TAG}/{ARCHIVE}", result.stdout)
        self.assertIn("/SHA256SUMS", result.stdout)
        self.assertIn("would verify the archive's SHA-256", result.stdout)
        self.assertIn(f"would install into {self.prefix}/bin", result.stdout)
        self.assertFalse(self.prefix.exists())
        self.assertEqual(list(self.home.iterdir()), [])

        default = self.run_installer("--dry-run", "--version", "v1.2.3", base=False)
        self.assertEqual(default.returncode, 0, default.stderr)
        self.assertIn(f"https://github.com/{REPO}/releases/download/v1.2.3/starlings-v1.2.3-{TARGET}.zip", default.stdout)
        renamed = self.run_installer(
            "--dry-run", "--version", "v1.2.3", base=False, env={"STARLINGS_REPO": "owner/starlings"}
        )
        self.assertIn("https://github.com/owner/starlings/releases/download/v1.2.3/", renamed.stdout)

        self.assertEqual(self.run_installer().returncode, 0)
        before = sorted(p.name for p in self.prefix.rglob("*"))
        dry = self.run_installer("--uninstall", "--dry-run", base=False)
        self.assertEqual(dry.returncode, 0, dry.stderr)
        self.assertIn(f"would remove {self.prefix}/bin/starlings", dry.stdout)
        self.assertEqual(sorted(p.name for p in self.prefix.rglob("*")), before)

    def test_checksum_mismatch_refuses_and_installs_nothing(self):
        self.write_sums(digest="f" * 64)
        result = self.run_installer()
        self.assertEqual(result.returncode, 1)
        self.assertIn("SHA-256 mismatch", result.stderr)
        self.assertIn("Nothing was installed", result.stderr)
        self.assertEqual(self.installed(), [])
        self.assertFalse(self.prefix.exists())

    def test_missing_duplicate_or_malformed_checksum_rows_refuse(self):
        sums = self.releases / TAG / "SHA256SUMS"
        digest = _sha256(self.releases / TAG / ARCHIVE)
        cases = {
            "does not list": f"{digest}  ./some-other-file.zip\n",
            "more than once": f"{digest}  ./{ARCHIVE}\n{digest}  {ARCHIVE}\n",
            "malformed digest": f"{digest[:40]}  ./{ARCHIVE}\n",
        }
        for message, content in cases.items():
            with self.subTest(message):
                sums.write_text(content, encoding="utf-8")
                result = self.run_installer()
                self.assertEqual(result.returncode, 1)
                self.assertIn(message, result.stderr)
                self.assertEqual(self.installed(), [])
        sums.write_text(f"{digest} *{ARCHIVE}\n", encoding="utf-8")
        self.assertEqual(self.run_installer().returncode, 0)

    def test_an_archive_reporting_another_version_is_refused(self):
        self.publish(TAG, reports="starlings 1.0.0")
        result = self.run_installer()
        self.assertEqual(result.returncode, 1)
        self.assertIn("reports 'starlings 1.0.0'; refusing to install", result.stderr)
        self.assertEqual(self.installed(), [])

    def test_missing_release_explains_the_source_fallback(self):
        result = self.run_installer("--version", "v0.0.1")
        self.assertEqual(result.returncode, 1)
        self.assertIn("could not download", result.stderr)
        self.assertIn("releases before v0.4.0 have none", result.stderr)
        self.assertIn("cargo install --locked --git", result.stderr)

    def test_archive_with_unexpected_entries_is_refused_even_with_a_valid_checksum(self):
        archive = self.releases / TAG / ARCHIVE
        with zipfile.ZipFile(archive, "a") as handle:
            handle.writestr("extra-tool", "#!/bin/sh\n")
        self.write_sums()
        result = self.run_installer()
        self.assertEqual(result.returncode, 1)
        self.assertIn("does not contain exactly the expected files", result.stderr)
        self.assertEqual(self.installed(), [])

        archive.unlink()
        with zipfile.ZipFile(archive, "w") as handle:
            for name in BINARIES[:-1]:
                handle.writestr(name, "#!/bin/sh\n")
            handle.writestr(f"../{BINARIES[-1]}", "#!/bin/sh\n")
        self.write_sums()
        result = self.run_installer()
        self.assertEqual(result.returncode, 1)
        self.assertIn("does not contain exactly the expected files", result.stderr)
        self.assertFalse((self.root / BINARIES[-1]).exists())

    def test_platform_detection_selects_the_archive_or_explains(self):
        selected = {
            "aarch64-unknown-linux-gnu": {"STARLINGS_INSTALL_TEST_ARCH": "aarch64"},
            "aarch64-apple-darwin": {"STARLINGS_INSTALL_TEST_OS": "Darwin", "STARLINGS_INSTALL_TEST_ARCH": "arm64",
                                     "STARLINGS_INSTALL_TEST_MACOS": "15.1"},
            "x86_64-apple-darwin": {"STARLINGS_INSTALL_TEST_OS": "Darwin", "STARLINGS_INSTALL_TEST_ROSETTA": "0",
                                    "STARLINGS_INSTALL_TEST_MACOS": "13.0"},
        }  # fmt: skip
        for target, env in selected.items():
            with self.subTest(target):
                result = self.run_installer("--dry-run", env=env)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"starlings-{TAG}-{target}.zip", result.stdout)
        rosetta = {"STARLINGS_INSTALL_TEST_OS": "Darwin", "STARLINGS_INSTALL_TEST_ARCH": "x86_64",
                   "STARLINGS_INSTALL_TEST_ROSETTA": "1", "STARLINGS_INSTALL_TEST_MACOS": "14.2"}  # fmt: skip
        self.assertIn("aarch64-apple-darwin", self.run_installer("--dry-run", env=rosetta).stdout)
        refused = [
            ({"STARLINGS_INSTALL_TEST_ARCH": "riscv64"}, "CPU architecture 'riscv64'"),
            ({"STARLINGS_INSTALL_TEST_OS": "FreeBSD"}, "no prebuilt archive for FreeBSD"),
            ({"STARLINGS_INSTALL_TEST_OS": "MINGW64_NT-10.0"}, "install.ps1 | iex"),
            ({"STARLINGS_INSTALL_TEST_OS": "Darwin", "STARLINGS_INSTALL_TEST_MACOS": "12.7"}, "need macOS 13"),
        ]
        for env, message in refused:
            with self.subTest(message):
                result = self.run_installer(env=env)
                self.assertEqual(result.returncode, 1)
                self.assertIn(message, result.stderr)
                self.assertEqual(self.installed(), [])

    def test_platforms_without_an_archive_build_the_release_from_source(self):
        built = [
            ({"STARLINGS_INSTALL_TEST_OS": "Android", "STARLINGS_INSTALL_TEST_ARCH": "aarch64"}, "Android (Termux)", "aarch64-linux-android"),
            ({"TERMUX_VERSION": "0.118"}, "Android (Termux)", "x86_64-linux-android"),
            ({"STARLINGS_INSTALL_TEST_LIBC": "musl"}, "musl C library", "x86_64-unknown-linux-musl"),
            ({"STARLINGS_INSTALL_TEST_LIBC": "glibc-2.31"}, "need glibc 2.35 or newer", "x86_64-unknown-linux-musl"),
        ]  # fmt: skip
        for env, reason, target in built:
            with self.subTest(reason):
                result = self.run_installer("--dry-run", env=env)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(reason, result.stdout)
                self.assertIn(f"starlings-{TAG}-{target}.zip when the release lists it", result.stdout)
                self.assertIn(f"cargo install --locked --git https://github.com/surya-koritala/Starlings --tag {TAG}", result.stdout)
                self.assertEqual(self.installed(), [])
        # This release has no musl archive: without the build tools nothing is built
        # or recorded, and the tools are named.
        result = self.run_installer(env={"STARLINGS_INSTALL_TEST_LIBC": "musl", "PATH": str(self.root / "empty-bin") + ":/usr/bin:/bin"})
        if "cargo" in result.stderr:
            self.assertEqual(result.returncode, 1)
            self.assertIn("publishes no archive for x86_64-unknown-linux-musl", result.stdout)
            self.assertIn("build tools are missing", result.stderr)
            self.assertEqual(self.installed(), [])

    def test_a_published_musl_or_android_archive_is_installed_without_building(self):
        for env, target in [
            ({"STARLINGS_INSTALL_TEST_LIBC": "musl"}, "x86_64-unknown-linux-musl"),
            ({"STARLINGS_INSTALL_TEST_LIBC": "glibc-2.28"}, "x86_64-unknown-linux-musl"),
            ({"TERMUX_VERSION": "0.118"}, "x86_64-linux-android"),
        ]:
            with self.subTest(target):
                self.publish(TAG, target=target)
                result = self.run_installer(env=env)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"Downloading Starlings {TAG} for {target}", result.stdout)
                self.assertNotIn("cargo install", result.stdout)
                self.assertEqual(sorted(self.installed()), sorted(BINARIES))

    def test_unsafe_sources_and_arguments_are_rejected_before_any_download(self):
        cases = [
            (["--base-url", "http://example.com/releases", "--version", TAG], 1, "non-loopback"),
            (["--base-url", "ftp://example.com/x", "--version", TAG], 1, "must start with https://"),
            (["--version", "latest; rm -rf /"], 2, "release tag"),
            (["--version", "v1/../../x"], 2, "unsupported characters"),
            (["--signature", "maybe"], 2, "auto, require or skip"),
            (["--provenance", "maybe"], 2, "auto, require or skip"),
            (["--channel", "nightly"], 2, "stable or preview"),
            (["--check"], 2, "--check needs --update"),
            (["--purge"], 2, "--purge needs --uninstall"),
            (["--prefix", "/tmp/a:b"], 1, "must not contain"),
            (["--prefix", "/tmp/$(id)"], 1, "must not contain"),
            (["--frobnicate"], 2, "unrecognized argument"),
        ]
        for arguments, code, message in cases:
            with self.subTest(message):
                result = self.run_installer(*arguments, base=False)
                self.assertEqual(result.returncode, code, result.stderr)
                self.assertIn(message, result.stderr)
                self.assertFalse(self.prefix.exists())
        relative = subprocess.run(
            ["sh", str(INSTALLER), "--prefix", "relative/dir", "--dry-run", "--version", TAG],
            env={"PATH": self.path, "HOME": str(self.home)},
            capture_output=True, text=True, timeout=60, check=False,
        )  # fmt: skip
        self.assertEqual(relative.returncode, 1)
        self.assertIn("absolute path", relative.stderr)

    def test_signature_and_provenance_are_enforced_whenever_their_tools_are_present(self):
        required = self.run_installer("--signature", "require")
        self.assertEqual(required.returncode, 1)
        self.assertIn("cosign is not installed", required.stderr)
        required = self.run_installer("--provenance", "require")
        self.assertEqual(required.returncode, 1)
        self.assertIn("gh is not installed or not signed in", required.stderr)
        self.assertEqual(self.installed(), [])

        self.fake_tool("cosign", 1)
        rejected = self.run_installer()
        self.assertEqual(rejected.returncode, 1)
        self.assertIn("Sigstore verification of SHA256SUMS failed", rejected.stderr)
        self.assertEqual(self.installed(), [])

        (self.releases / TAG / "SHA256SUMS.sigstore.json").unlink()
        unsigned = self.run_installer()
        self.assertEqual(unsigned.returncode, 1)
        self.assertIn("has no SHA256SUMS.sigstore.json", unsigned.stderr)
        self.assertEqual(self.installed(), [])

        skipped = self.run_installer("--signature", "skip")
        self.assertEqual(skipped.returncode, 0, skipped.stderr)
        self.assertIn("Signature check skipped", skipped.stdout)

        self.fake_tool("cosign", 0)
        self.fake_tool("gh", 1)  # `gh auth status` fails: not signed in
        accepted = self.run_installer("--signature", "require")
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertIn("Sigstore signature of SHA256SUMS verified", accepted.stdout)
        arguments = (self.root / "cosign-args").read_text()
        self.assertIn(
            f"--certificate-identity https://github.com/{REPO}/.github/workflows/release.yml@refs/tags/{TAG}",
            arguments,
        )
        self.assertIn("--certificate-oidc-issuer https://token.actions.githubusercontent.com", arguments)
        self.assertIn("GitHub build provenance was NOT checked", accepted.stdout)

        self.fake_tool("gh", 0)
        attested = self.run_installer("--provenance", "require")
        self.assertEqual(attested.returncode, 0, attested.stderr)
        self.assertIn("GitHub build provenance verified (release.yml@v9.9.9)", attested.stdout)
        self.assertIn(
            f"attestation verify {self.root}/starlings-install.", (self.root / "gh-args").read_text()
        )
        self.assertIn(f"--signer-workflow {REPO}/.github/workflows/release.yml --source-ref refs/tags/{TAG}",
                      (self.root / "gh-args").read_text())  # fmt: skip

        failing_gh = self.tools / "gh"
        failing_gh.write_text('#!/bin/sh\n[ "$1" = auth ] && exit 0\nexit 1\n', encoding="utf-8")
        forged = self.run_installer("--version", "v9.9.9", "--prefix", str(self.root / "other"))
        self.assertEqual(forged.returncode, 1)
        self.assertIn("GitHub build provenance of", forged.stderr)
        self.assertFalse((self.root / "other").exists())

    def test_channels_pick_the_newest_matching_release(self):
        self.publish("v9.10.0-preview.2")
        self.list_releases("v9.10.0-preview.2", "v9.10.0-rc.1", TAG, "v9.9.9-preview.1")
        stable = self.run_installer(version=False)
        self.assertEqual(stable.returncode, 0, stable.stderr)
        self.assertIn(f"Installed: starlings {TAG[1:]}", stable.stdout)
        preview = self.run_installer("--channel", "preview", version=False)
        self.assertEqual(preview.returncode, 0, preview.stderr)
        self.assertIn("Installed: starlings 9.10.0-preview.2", preview.stdout)
        self.assertIn("channel=preview", self.manifest())

        self.list_releases("v0.3.0-preview.1")
        none = self.run_installer("--channel", "stable", version=False)
        self.assertEqual(none.returncode, 1)
        self.assertIn("found no published stable release", none.stderr)
        self.assertIn("Try the preview channel", none.stderr)

    def test_update_moves_forward_only_and_keeps_the_channel(self):
        self.assertEqual(self.run_installer().returncode, 0)
        update = ["--update"]
        current = self.run_installer(*update, version=False)
        self.assertEqual(current.returncode, 0, current.stderr)
        self.assertIn(f"Starlings {TAG} is the newest stable release; nothing to do", current.stdout)

        self.publish("v9.10.0")
        self.list_releases("v9.10.0", TAG)
        check = self.run_installer(*update, "--check", version=False)
        self.assertEqual(check.returncode, 0, check.stderr)
        self.assertIn(f"Update available: {TAG} -> v9.10.0 (stable channel)", check.stdout)
        self.assertIn(f"version={TAG}", self.manifest())
        moved = self.run_installer(*update, version=False)
        self.assertEqual(moved.returncode, 0, moved.stderr)
        self.assertIn("Installed: starlings 9.10.0", moved.stdout)
        self.assertIn("version=v9.10.0", self.manifest())

        self.list_releases(TAG)
        older = self.run_installer(*update, version=False)
        self.assertIn(f"newer than {TAG}", older.stdout)
        self.assertIn("version=v9.10.0", self.manifest())
        downgrade = self.run_installer(*update, "--version", TAG, base=False)
        self.assertEqual(downgrade.returncode, 0, downgrade.stderr)
        self.assertIn(f"version={TAG}", self.manifest())
        self.assertIn(f"base_url={self.releases.as_uri()}", self.manifest())

        nothing = subprocess.run(
            ["sh", str(INSTALLER), "--update", "--prefix", str(self.root / "elsewhere")],
            env={"PATH": self.path, "HOME": str(self.home)}, capture_output=True, text=True, check=False,
        )  # fmt: skip
        self.assertEqual(nothing.returncode, 1)
        self.assertIn("no installation is recorded", nothing.stderr)

    def test_tag_order_follows_semantic_versioning(self):
        newer = [
            ("v1.0.0", "v0.9.9"), ("v0.10.0", "v0.9.0"), ("v1.0.0", "v1.0.0-preview.3"),
            ("v1.0.0-rc.1", "v1.0.0-preview.9"), ("v1.0.0-preview.10", "v1.0.0-preview.9"),
        ]  # fmt: skip
        for a, b in newer:
            with self.subTest(f"{a} > {b}"):
                script = f"{self.tag_newer_function()} tag_newer {a} {b}"
                self.assertEqual(subprocess.run(["sh", "-c", script], check=False).returncode, 0)
                script = f'{self.tag_newer_function()} tag_newer {b} {a}'
                self.assertEqual(subprocess.run(["sh", "-c", script], check=False).returncode, 1)
        same = f"{self.tag_newer_function()} tag_newer v1.0.0 v1.0.0"
        self.assertEqual(subprocess.run(["sh", "-c", same], check=False).returncode, 1)

    def tag_newer_function(self) -> str:
        text = INSTALLER.read_text(encoding="utf-8")
        return re.search(r"(?ms)^tag_newer\(\) \{.*?^\}\n", text).group(0) + "\n"

    def test_purge_deletes_only_the_default_directories_after_confirmation(self):
        self.assertEqual(self.run_installer().returncode, 0)
        config = self.home / ".config/starlings"
        data = self.home / ".local/share/starlings"
        keep = self.home / ".local/share/other"
        for directory in (config, data, keep):
            directory.mkdir(parents=True)
            (directory / "file").write_text("x", encoding="utf-8")
        unconfirmed = self.run_installer("--uninstall", "--purge", base=False)
        self.assertEqual(unconfirmed.returncode, 1)
        self.assertIn("needs confirmation", unconfirmed.stderr)
        self.assertTrue(config.exists() and data.exists())
        purged = self.run_installer("--uninstall", "--purge", "--yes", base=False)
        self.assertEqual(purged.returncode, 0, purged.stderr)
        self.assertFalse(config.exists() or data.exists())
        self.assertTrue(keep.exists())
        self.assertIn("data_dir set to another directory", purged.stdout)


if __name__ == "__main__":
    unittest.main()
