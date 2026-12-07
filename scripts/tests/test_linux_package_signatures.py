import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from linux_package_signatures import Keyring, SignatureError, key_fingerprint, sign, verify
from verify_release_assets import LINUX_SIGNING_KEY


@unittest.skipUnless(shutil.which("gpg") and shutil.which("gpgconf"), "GnuPG is not installed")
class LinuxPackageSignatureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.keys = {}
        for label in ("release", "other"):
            with Keyring() as keyring:
                keyring.gpg(
                    "--pinentry-mode", "loopback", "--passphrase", "pw", "--quick-gen-key",
                    f"{label} <{label}@example.test>", "ed25519", "sign", "never",
                )
                cls.keys[label] = (
                    keyring.gpg("--armor", "--export").stdout,
                    keyring.gpg("--pinentry-mode", "loopback", "--passphrase", "pw",
                                "--armor", "--export-secret-keys").stdout,
                )

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.packages = self.root / "packages"
        self.packages.mkdir()
        for name in ("starlings-v1.0.0-desktop-linux-x86_64.deb", "starlings-v1.0.0-desktop-linux-x86_64.AppImage"):
            (self.packages / name).write_bytes(name.encode() * 64)
        self.public = self.root / "key.asc"
        self.public.write_text(self.keys["release"][0], encoding="utf-8")
        fingerprint = key_fingerprint(self.public)
        spaced = " ".join(fingerprint[index:index + 4] for index in range(0, 40, 4))
        self.document = self.root / "SUPPORTED_PLATFORMS.md"
        self.document.write_text(f"Release signing key fingerprint: `{spaced}`\n", encoding="utf-8")

    def tearDown(self):
        self.temporary.cleanup()

    def signed_dist(self):
        dist = self.root / "dist"
        sign(self.packages, self.public, dist, self.keys["release"][1], "pw")
        for package in self.packages.iterdir():
            shutil.copyfile(package, dist / package.name)
        return dist

    def test_sign_then_verify_with_only_the_public_key_rejects_tampering(self):
        dist = self.signed_dist()
        self.assertTrue((dist / LINUX_SIGNING_KEY).is_file())
        self.assertEqual(verify(dist, self.public, self.document), 2)
        (dist / "starlings-v1.0.0-desktop-linux-x86_64.deb").write_bytes(b"tampered")
        with self.assertRaisesRegex(SignatureError, "does not verify"):
            verify(dist, self.public, self.document)

    def test_signing_key_must_be_the_published_key(self):
        with self.assertRaisesRegex(SignatureError, "is not the published key"):
            sign(self.packages, self.public, self.root / "out", self.keys["other"][1], "pw")

    def test_documented_fingerprint_and_unsigned_packages_fail_closed(self):
        dist = self.signed_dist()
        (dist / "starlings-v1.0.0-desktop-linux-aarch64.deb").write_bytes(b"unsigned")
        with self.assertRaisesRegex(SignatureError, "unsigned Linux packages"):
            verify(dist, self.public, self.document)
        (dist / "starlings-v1.0.0-desktop-linux-aarch64.deb").unlink()
        self.document.write_text("Release signing key fingerprint: not yet provisioned\n", encoding="utf-8")
        with self.assertRaisesRegex(SignatureError, "does not state"):
            verify(dist, self.public, self.document)

    def test_nothing_to_verify_without_signatures(self):
        self.assertEqual(verify(self.packages, self.public, self.document), 0)


if __name__ == "__main__":
    unittest.main()
