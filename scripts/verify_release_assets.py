#!/usr/bin/env python3
"""Check a release's asset set: required classes complete, optional classes whole or absent."""

from __future__ import annotations

import argparse
import sys
import zipfile
from pathlib import Path

from build_cli_archive import BINARIES, LICENSE_FILES
from collect_desktop_assets import FORMATS, UNSIGNED_FORMATS, asset_name
from verify_supported_platforms import _matrix


EVIDENCE = "RELEASE-EVIDENCE.md"
EXTRA_REASON = (
    "The {target} archive and its SBOM: its build did not finish in this release; "
    "install.sh builds this release from source on such systems."
)
INSTALLERS = ("install.sh", "install.ps1")
LINUX_SIGNING_KEY = "starlings-release-signing-key.asc"
OMISSION_REASONS = {
    "desktop": (
        "Desktop installers (Linux .deb/.AppImage, macOS .dmg/.app.tar.gz, Windows "
        ".msi/-setup.exe/.msix), their SBOMs and updater signatures, and latest.json: "
        "desktop publication is off until native signing, notarization and clean-host "
        "install/upgrade/failed-update/rollback evidence exist (#126, docs/DESKTOP_DISTRIBUTION.md)."
    ),
    "linux-signatures": (
        "Detached GPG signatures (.asc) for Linux .deb/.AppImage packages and the release "
        "signing key: no desktop packages were published, or the release GPG key is not "
        "provisioned (#348)."
    ),
}


def asset_classes(workflow: str, version: str) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    """Required and optional asset classes `release.yml` produces for one artifact version."""
    targets = [row["target"] for row in _matrix(workflow, "release-artifacts")]
    platforms = [row["platform"] for row in _matrix(workflow, "desktop-artifacts")]
    desktop = {"latest.json"}
    signatures = {LINUX_SIGNING_KEY}
    for platform in platforms:
        desktop.add(f"starlings-{version}-desktop-{platform}.cdx.json")
        for suffix in FORMATS[platform]:
            name = asset_name(version, platform, suffix)
            desktop.add(name)
            if suffix not in UNSIGNED_FORMATS:
                desktop.add(f"{name}.sig")
            if platform.startswith("linux-"):
                signatures.add(f"{name}.asc")
    required = {
        "cli": {f"starlings-{version}-{target}{ext}" for target in targets for ext in (".zip", ".cdx.json")},
        "container": {
            f"starlings-{version}-container.spdx.json",
            f"starlings-{version}-container-sandbox.spdx.json",
        },
        "evidence": {EVIDENCE, "SHA256SUMS"},
        "installer": set(INSTALLERS),
    }
    optional = {"desktop": desktop, "linux-signatures": signatures}
    for target in extra_targets(workflow):
        optional[f"cli-{target}"] = {f"starlings-{version}-{target}{ext}" for ext in (".zip", ".cdx.json")}
    return required, optional


def extra_targets(workflow: str) -> list[str]:
    """The optional musl and Android archive targets of `release-extra-artifacts`."""
    return [row["target"] for row in _matrix(workflow, "release-extra-artifacts")]


def _archive_failures(path: Path) -> list[str]:
    extension = ".exe" if "windows" in path.name else ""
    expected = sorted([name + extension for name in BINARIES] + list(LICENSE_FILES))
    try:
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
    except (OSError, zipfile.BadZipFile) as error:
        return [f"{path.name} is not a readable zip: {error}"]
    if sorted(names) != expected:
        missing = sorted(set(expected) - set(names))
        return [f"{path.name} must contain exactly {expected}; missing {missing}"]
    return []


def check(
    names: set[str], workflow: str, version: str, stable: bool, dist: Path | None = None, preview: bool = False
) -> tuple[list[str], list[str]]:
    """Return (failures, omitted optional classes)."""
    if not names:
        return ["the release has no assets"], []
    required, optional = asset_classes(workflow, version)
    failures, omitted = [], []
    subjects = {name for name in names if not name.endswith(".sigstore.json")}
    for name in sorted(subjects):
        if f"{name}.sigstore.json" not in names:
            failures.append(f"{name} has no adjacent .sigstore.json bundle")
    for bundle in sorted(names - subjects):
        if bundle.removesuffix(".sigstore.json") not in subjects:
            failures.append(f"{bundle} signs no asset in the release")
    for label, members in required.items():
        for name in sorted(members - subjects):
            failures.append(f"required {label} asset {name} is missing")
    for label, members in optional.items():
        present = members & subjects
        if not present:
            omitted.append(label)
        elif present != members:
            failures.append(f"{label} assets are incomplete; missing {sorted(members - present)}")
    if "desktop" in omitted and "linux-signatures" not in omitted:
        failures.append("Linux package signatures are present without desktop packages")
    if stable and "desktop" not in omitted and "linux-signatures" in omitted:
        failures.append("a stable release with desktop packages requires Linux GPG signatures")
    if preview and "desktop" not in omitted:
        failures.append("a preview build must not carry desktop installers")
    known = set().union(*required.values(), *optional.values())
    for name in sorted(subjects - known):
        failures.append(f"unexpected release asset {name}")
    if dist is not None:
        archives = set(required["cli"]).union(*(members for label, members in optional.items() if label.startswith("cli-")))
        for target_zip in sorted(name for name in archives if name.endswith(".zip")):
            if (dist / target_zip).is_file():
                failures += _archive_failures(dist / target_zip)
    return failures, omitted


def omission_notes(omitted: list[str]) -> str:
    if not omitted:
        return "### Asset classes\n\nEvery asset class is included in this release.\n"
    lines = ["### Omitted asset classes", "", "This release is partial. Not included:", ""]
    lines += [
        f"- {OMISSION_REASONS.get(label) or EXTRA_REASON.format(target=label.removeprefix('cli-'))}"
        for label in omitted
    ]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--version", required=True, help="artifact version in asset names, e.g. v1.2.3")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--dist", type=Path, help="assembled release directory")
    source.add_argument("--names", type=Path, help="file with one published asset name per line")
    channel = parser.add_mutually_exclusive_group()
    channel.add_argument("--stable", action="store_true", help="apply the stable-tag publication rules")
    channel.add_argument("--preview", action="store_true", help="apply the preview-tag publication rules")
    parser.add_argument("--notes", type=Path, help="write the omitted-asset section here")
    args = parser.parse_args()
    workflow = (args.root / ".github/workflows/release.yml").read_text(encoding="utf-8")
    if args.dist:
        names = {path.name for path in args.dist.iterdir() if path.is_file()}
    else:
        names = {line.strip() for line in args.names.read_text(encoding="utf-8").splitlines() if line.strip()}
    try:
        failures, omitted = check(names, workflow, args.version, args.stable, args.dist, args.preview)
    except (KeyError, ValueError) as error:
        failures, omitted = [str(error)], []
    for failure in failures:
        print(f"release asset check failed: {failure}", file=sys.stderr)
    if args.notes and not failures:
        args.notes.write_text(omission_notes(omitted), encoding="utf-8")
    if not failures:
        print(f"{len(names)} release assets checked; omitted classes: {', '.join(omitted) or 'none'}")
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
