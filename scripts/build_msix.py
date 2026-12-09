#!/usr/bin/env python3
"""Package the built Windows desktop app into an MSIX and sign it with signtool.

Tauri does not produce MSIX. This stages the release executable, its license
resources, the logo assets and a manifest rendered from
packaging/msix/AppxManifest.xml, packs them with MakeAppx from the Windows SDK
and, given a certificate thumbprint, signs the package with signtool. The
manifest Publisher must equal the signing certificate's subject exactly.
"""

from __future__ import annotations

import argparse
import re
import shutil
import subprocess
from pathlib import Path
from xml.sax.saxutils import escape


ROOT = Path(__file__).resolve().parents[1]
TEMPLATE = ROOT / "packaging/msix/AppxManifest.xml"
ASSETS = ROOT / "packaging/msix/Assets"
RESOURCES = ("LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt")
EXECUTABLE = "Starlings.exe"
VERSION = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-[0-9A-Za-z.-]+)?$")
PUBLISHER = re.compile(r"^CN=[^<>\"&]+$")
SDK_BIN = Path(r"C:\Program Files (x86)\Windows Kits\10\bin")


class MsixError(ValueError):
    """The MSIX inputs are incomplete or not representable."""


def msix_version(version: str) -> str:
    """MSIX wants four numeric parts of at most 65535; the revision stays 0.

    A prerelease maps to the same X.Y.Z.0 as its final release, so MSIX
    packages are only distributed from stable tags (preview tags carry no
    desktop installers).
    """
    match = VERSION.fullmatch(version)
    if match is None:
        raise MsixError(f"version is not X.Y.Z[-prerelease]: {version!r}")
    parts = [int(part) for part in match.groups()]
    if any(part > 65535 for part in parts):
        raise MsixError(f"MSIX version parts must be at most 65535: {version!r}")
    return ".".join(str(part) for part in parts + [0])


def render_manifest(version: str, publisher: str, description: str) -> str:
    if PUBLISHER.fullmatch(publisher) is None:
        raise MsixError(f"publisher must be a certificate subject starting CN=: {publisher!r}")
    common_name = publisher.split(",", 1)[0].removeprefix("CN=").strip()
    values = {
        "identity": "Starlings.Desktop",
        "publisher": escape(publisher, {'"': "&quot;"}),
        "version": msix_version(version),
        "architecture": "x64",
        "display_name": "Starlings",
        "publisher_display_name": escape(common_name),
        "executable": EXECUTABLE,
        "description": escape(description),
    }
    return TEMPLATE.read_text(encoding="utf-8").format(**values)


def stage(layout: Path, executable: Path, resources: Path, manifest: str) -> None:
    if layout.exists():
        raise MsixError(f"refusing to reuse an existing layout directory: {layout}")
    if not executable.is_file():
        raise MsixError(f"missing built executable: {executable}")
    (layout / "Assets").mkdir(parents=True)
    shutil.copyfile(executable, layout / EXECUTABLE)
    for name in RESOURCES:
        source = resources / name
        if not source.is_file():
            raise MsixError(f"missing resource {source}")
        shutil.copyfile(source, layout / name)
    for asset in sorted(ASSETS.glob("*.png")):
        shutil.copyfile(asset, layout / "Assets" / asset.name)
    (layout / "AppxManifest.xml").write_text(manifest, encoding="utf-8")


def sdk_tool(name: str, sdk_bin: Path) -> str:
    found = sorted(sdk_bin.glob(f"10.*/x64/{name}"))
    if not found:
        raise MsixError(f"{name} not found under {sdk_bin}")
    return str(found[-1])


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--executable", type=Path, required=True)
    parser.add_argument("--resources", type=Path, required=True, help="directory holding the license files")
    parser.add_argument("--version", required=True)
    parser.add_argument("--publisher", required=True, help="exact subject of the signing certificate")
    parser.add_argument("--description", default="Starlings desktop app")
    parser.add_argument("--layout", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--thumbprint", help="SHA-1 thumbprint of the signing certificate; omit to leave unsigned")
    parser.add_argument("--timestamp-url", default="http://timestamp.digicert.com")
    parser.add_argument("--sdk-bin", type=Path, default=SDK_BIN)
    args = parser.parse_args()

    manifest = render_manifest(args.version, args.publisher, args.description)
    stage(args.layout, args.executable, args.resources, manifest)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    makeappx = sdk_tool("makeappx.exe", args.sdk_bin)
    subprocess.run([makeappx, "pack", "/o", "/d", str(args.layout), "/p", str(args.output)], check=True)
    if args.thumbprint:
        signtool = sdk_tool("signtool.exe", args.sdk_bin)
        subprocess.run(
            [signtool, "sign", "/fd", "SHA256", "/sha1", args.thumbprint,
             "/tr", args.timestamp_url, "/td", "SHA256", str(args.output)],
            check=True,
        )
        subprocess.run([signtool, "verify", "/pa", str(args.output)], check=True)
    print(args.output)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
