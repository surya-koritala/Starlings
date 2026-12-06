import os
import stat
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from build_cli_archive import ArchiveBuildError, BINARIES, LICENSE_FILES, build_archive


class CliArchiveBuildTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.source = self.root / "source"
        self.source.mkdir()
        for index, name in enumerate(BINARIES):
            path = self.source / name
            path.write_bytes(f"binary-{index}\n".encode())
            path.chmod(0o755)

    def tearDown(self):
        self.temporary.cleanup()

    def test_archive_is_byte_stable_canonical_and_exact(self):
        first = self.root / "first.zip"
        second = self.root / "second.zip"
        build_archive(self.source, first)
        build_archive(self.source, second)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with zipfile.ZipFile(first) as archive:
            self.assertEqual(archive.namelist(), sorted(BINARIES))
            for info in archive.infolist():
                self.assertEqual(info.date_time, (1980, 1, 1, 0, 0, 0))
                self.assertEqual(stat.S_IFMT(info.external_attr >> 16), stat.S_IFREG)
                self.assertEqual(stat.S_IMODE(info.external_attr >> 16), 0o755)

    def test_release_archive_carries_license_files_deterministically(self):
        licenses = self.root / "licenses"
        licenses.mkdir()
        for name in LICENSE_FILES:
            (licenses / name).write_text(f"{name} text\n", encoding="utf-8")
        first, second = self.root / "first.zip", self.root / "second.zip"
        build_archive(self.source, first, licenses)
        build_archive(self.source, second, licenses)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with zipfile.ZipFile(first) as archive:
            self.assertEqual(archive.namelist(), sorted(BINARIES + LICENSE_FILES))
            for name in LICENSE_FILES:
                info = archive.getinfo(name)
                self.assertEqual(info.date_time, (1980, 1, 1, 0, 0, 0))
                self.assertEqual(stat.S_IMODE(info.external_attr >> 16), 0o644)
        (licenses / "NOTICE").unlink()
        with self.assertRaisesRegex(ArchiveBuildError, "NOTICE must be a non-empty regular file"):
            build_archive(self.source, self.root / "no-notice.zip", licenses)

    def test_windows_archive_uses_exe_names(self):
        for name in BINARIES:
            (self.source / name).rename(self.source / f"{name}.exe")
        output = self.root / "windows.zip"
        build_archive(self.source, output, extension=".exe")
        with zipfile.ZipFile(output) as archive:
            self.assertEqual(archive.namelist(), sorted(f"{name}.exe" for name in BINARIES))
        with self.assertRaisesRegex(ArchiveBuildError, "extension"):
            build_archive(self.source, self.root / "bad.zip", extension=".bat")

    def test_missing_non_executable_and_existing_output_fail_closed(self):
        (self.source / "starlings").unlink()
        with self.assertRaisesRegex(ArchiveBuildError, "cannot inspect"):
            build_archive(self.source, self.root / "missing.zip")
        agent = self.source / "starlings"
        agent.write_bytes(b"agent")
        agent.chmod(0o644)
        with self.assertRaisesRegex(ArchiveBuildError, "must be executable"):
            build_archive(self.source, self.root / "non-executable.zip")
        agent.chmod(0o755)
        output = self.root / "existing.zip"
        output.write_bytes(b"do not replace")
        with self.assertRaisesRegex(ArchiveBuildError, "already exists"):
            build_archive(self.source, output)
        self.assertEqual(output.read_bytes(), b"do not replace")

    @unittest.skipUnless(hasattr(os, "symlink"), "symlinks unavailable")
    def test_symlinked_source_or_binary_is_rejected(self):
        real_source = self.source
        source_link = self.root / "source-link"
        source_link.symlink_to(real_source, target_is_directory=True)
        with self.assertRaisesRegex(ArchiveBuildError, "real directory"):
            build_archive(source_link, self.root / "source-link.zip")
        agent = self.source / "starlings"
        agent.unlink()
        agent.symlink_to(self.source / "starlingsctl")
        with self.assertRaisesRegex(ArchiveBuildError, "regular non-symlink"):
            build_archive(self.source, self.root / "binary-link.zip")


if __name__ == "__main__":
    unittest.main()
