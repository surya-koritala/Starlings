#!/usr/bin/env python3
"""Sign Linux desktop packages with the release GPG key, and verify them with only its public key."""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from verify_release_assets import LINUX_SIGNING_KEY


PACKAGE_SUFFIXES = (".deb", ".AppImage")
FINGERPRINT_LINE = re.compile(r"Release signing key fingerprint: `([0-9A-F ]{40,})`")


class SignatureError(RuntimeError):
    """A signature, key or fingerprint does not match the release contract."""


class Keyring:
    """A throwaway GNUPGHOME, so a run sees only the keys it imports itself."""

    def __enter__(self) -> "Keyring":
        # gpg-agent sockets live in GNUPGHOME and their path length is limited.
        self.home = tempfile.mkdtemp(prefix="gpg-", dir="/tmp" if os.path.isdir("/tmp") else None)
        return self

    def __exit__(self, *_exc) -> None:
        socket = subprocess.run(
            ["gpgconf", "--homedir", self.home, "--list-dirs", "agent-socket"],
            capture_output=True, text=True, check=False,
        ).stdout.strip()
        if socket and Path(socket).exists():
            subprocess.run(["gpgconf", "--homedir", self.home, "--kill", "gpg-agent"], capture_output=True, check=False)
        shutil.rmtree(self.home, ignore_errors=True)

    def gpg(self, *args: str, stdin: str | None = None, check: bool = True) -> subprocess.CompletedProcess:
        result = subprocess.run(
            ["gpg", "--homedir", self.home, "--batch", "--no-tty", *args],
            input=stdin, capture_output=True, text=True, check=False,
        )
        if check and result.returncode != 0:
            raise SignatureError(f"gpg {args[0]} failed: {result.stderr.strip()}")
        return result

    def fingerprints(self, *args: str) -> list[str]:
        output = self.gpg("--with-colons", "--fingerprint", *args).stdout
        lines = output.splitlines()
        return [line.split(":")[9] for index, line in enumerate(lines)
                if line.startswith("fpr:") and index and lines[index - 1].startswith(("pub:", "sec:"))]


def key_fingerprint(public_key: Path) -> str:
    with Keyring() as keyring:
        prints = [line.split(":")[9] for line in keyring.gpg(
            "--with-colons", "--import-options", "show-only", "--import", str(public_key)
        ).stdout.splitlines() if line.startswith("fpr:")]
    if not prints:
        raise SignatureError(f"{public_key} holds no public key")
    return prints[0]


def documented_fingerprint(document: Path) -> str:
    match = FINGERPRINT_LINE.search(document.read_text(encoding="utf-8"))
    if match is None:
        raise SignatureError(f"{document} does not state the release signing key fingerprint")
    return match.group(1).replace(" ", "")


def packages(directory: Path) -> list[Path]:
    return sorted(path for path in directory.iterdir() if path.is_file() and path.name.endswith(PACKAGE_SUFFIXES))


def sign(package_dir: Path, public_key: Path, output: Path, private_key: str, passphrase: str) -> list[Path]:
    expected = key_fingerprint(public_key)
    found = packages(package_dir)
    if not found:
        raise SignatureError(f"no .deb or .AppImage in {package_dir}")
    output.mkdir(parents=True, exist_ok=True)
    with Keyring() as keyring:
        keyring.gpg("--import", stdin=private_key)
        secret = keyring.fingerprints("--list-secret-keys")
        if secret != [expected]:
            raise SignatureError(f"the signing key {secret} is not the published key {expected}")
        for package in found:
            keyring.gpg(
                "--pinentry-mode", "loopback", "--passphrase-fd", "0", "--local-user", expected,
                "--armor", "--detach-sign", "--output", str(output / f"{package.name}.asc"), str(package),
                stdin=passphrase,
            )
    shutil.copyfile(public_key, output / LINUX_SIGNING_KEY)
    return found


def _verified_by(keyring: Keyring, signature: Path, package: Path) -> str | None:
    result = keyring.gpg("--status-fd", "1", "--verify", str(signature), str(package), check=False)
    for line in result.stdout.splitlines():
        if result.returncode == 0 and line.startswith("[GNUPG:] VALIDSIG "):
            return line.split()[11] if len(line.split()) > 11 else line.split()[2]
    return None


def verify(dist: Path, public_key: Path, document: Path) -> int:
    signatures = sorted(dist.glob("*.asc"))
    signatures = [path for path in signatures if path.name != LINUX_SIGNING_KEY]
    found = packages(dist)
    if not signatures:
        print(f"no Linux package signatures to verify ({len(found)} packages)")
        return 0
    expected = documented_fingerprint(document)
    if key_fingerprint(public_key) != expected:
        raise SignatureError(f"{public_key} is not the documented key {expected}")
    published = dist / LINUX_SIGNING_KEY
    if not published.is_file() or published.read_bytes() != public_key.read_bytes():
        raise SignatureError(f"{LINUX_SIGNING_KEY} in the release must equal {public_key}")
    unsigned = [path.name for path in found if not (dist / f"{path.name}.asc").is_file()]
    if unsigned:
        raise SignatureError(f"unsigned Linux packages: {unsigned}")
    with Keyring() as keyring, tempfile.TemporaryDirectory() as scratch:
        keyring.gpg("--import", str(public_key))
        for package in found:
            signature = dist / f"{package.name}.asc"
            if _verified_by(keyring, signature, package) != expected:
                raise SignatureError(f"{signature.name} does not verify against {expected}")
            tampered = Path(scratch) / package.name
            shutil.copyfile(package, tampered)
            with tampered.open("ab") as handle:
                handle.write(b"\0")
            if _verified_by(keyring, signature, tampered) is not None:
                raise SignatureError(f"a tampered copy of {package.name} still verifies")
            print(f"verified {signature.name}; tampered copy rejected")
    return len(found)


def main() -> int:
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    signing = commands.add_parser("sign")
    signing.add_argument("--packages", type=Path, required=True)
    signing.add_argument("--public-key", type=Path, required=True)
    signing.add_argument("--output", type=Path, required=True)
    checking = commands.add_parser("verify")
    checking.add_argument("--dist", type=Path, required=True)
    checking.add_argument("--public-key", type=Path, required=True)
    checking.add_argument("--document", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "sign":
            signed = sign(
                args.packages, args.public_key, args.output,
                os.environ["STARLINGS_RELEASE_GPG_PRIVATE_KEY"],
                os.environ.get("STARLINGS_RELEASE_GPG_PASSPHRASE", ""),
            )
            print(f"signed {len(signed)} Linux packages")
        else:
            verify(args.dist, args.public_key, args.document)
    except (OSError, KeyError, SignatureError) as error:
        print(f"Linux package signature check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
