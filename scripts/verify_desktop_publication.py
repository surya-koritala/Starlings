#!/usr/bin/env python3
"""Fail closed unless a tag that publishes desktop installers has evidence for all four preconditions.

1. Native signing identities for Linux, macOS and Windows, and a verified native
   signature on every tested installer.
2. macOS notarization and stapling.
3. Clean-host install, upgrade, failed-update and rollback on every desktop platform,
   in a lifecycle report signed by the lifecycle workflow for this exact commit.
4. docs/SUPPORTED_PLATFORMS.md matches the release matrices and the report covers them.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

from verify_supported_platforms import _matrix, validate as validate_platforms


IDENTITIES = {
    "linux": "STARLINGS_RELEASE_GPG_FINGERPRINT",
    "macos": "STARLINGS_MACOS_SIGNING_IDENTITY",
    "windows": "STARLINGS_WINDOWS_SIGNING_IDENTITY",
}
LIFECYCLE_CHECKS = ("install", "upgrade", "failed_update", "rollback")
LIFECYCLE_WORKFLOW = "desktop-lifecycle-qualification.yml"
REPORT = "desktop-lifecycle.json"
SCHEMA = "starlings-desktop-lifecycle/v1"
OIDC_ISSUER = "https://token.actions.githubusercontent.com"


def _signature_failures(report: Path, repository: str, cosign: list[str]) -> list[str]:
    bundle = Path(f"{report}.sigstore.json")
    if not bundle.is_file():
        return [f"precondition 3: {bundle.name} is missing; the lifecycle report is unsigned"]
    identity = (
        rf"^https://github\.com/{re.escape(repository)}/\.github/workflows/"
        rf"{re.escape(LIFECYCLE_WORKFLOW)}@refs/"
    )
    command = cosign + [
        "verify-blob", "--bundle", str(bundle),
        "--certificate-identity-regexp", identity,
        "--certificate-oidc-issuer", OIDC_ISSUER, str(report),
    ]
    try:
        result = subprocess.run(command, capture_output=True, text=True, check=False)
    except OSError as error:
        return [f"precondition 3: cannot run cosign: {error}"]
    if result.returncode != 0:
        return [f"precondition 3: lifecycle report signature does not verify: {result.stderr.strip()}"]
    return []


def validate(
    root: Path, tag: str, commit: str, repository: str, evidence: Path,
    environment: dict[str, str], cosign: list[str],
) -> list[str]:
    failures = [f"precondition 4: {item}" for item in validate_platforms(root)]
    workflow = (root / ".github/workflows/release.yml").read_text(encoding="utf-8")
    platforms = {row["platform"] for row in _matrix(workflow, "desktop-artifacts")}
    for family, variable in IDENTITIES.items():
        if not environment.get(variable, "").strip():
            failures.append(f"precondition 1: no {family} native signing identity ({variable} is not set)")
    report_path = evidence / REPORT
    if not report_path.is_file():
        failures.append(
            f"precondition 3: no {REPORT} from {LIFECYCLE_WORKFLOW} for commit {commit}"
        )
        return failures
    failures += _signature_failures(report_path, repository, cosign)
    try:
        report = json.loads(report_path.read_text(encoding="utf-8"))
        if report.get("schema") != SCHEMA:
            failures.append(f"precondition 3: report schema must be {SCHEMA}")
        if report.get("tag") != tag or report.get("commit") != commit:
            failures.append(f"precondition 3: report is for {report.get('tag')}@{report.get('commit')}, not {tag}@{commit}")
        results = report.get("platforms")
        if not isinstance(results, dict):
            raise ValueError("report has no platforms object")
    except (OSError, ValueError) as error:
        return failures + [f"precondition 3: unreadable lifecycle report: {error}"]
    for platform in sorted(platforms - results.keys()):
        failures.append(f"precondition 4: report does not cover documented platform {platform}")
    for platform in sorted(results.keys() - platforms):
        failures.append(f"precondition 4: report covers {platform}, which is not in the release matrix")
    for platform in sorted(platforms & results.keys()):
        checks = results[platform] if isinstance(results[platform], dict) else {}
        if checks.get("native_signature") != "passed":
            failures.append(f"precondition 1: {platform} installer native signature was not verified")
        if platform.startswith("macos-") and checks.get("notarization") != "passed":
            failures.append(f"precondition 2: {platform} notarization and stapling were not verified")
        for check in LIFECYCLE_CHECKS:
            if checks.get(check) != "passed":
                failures.append(f"precondition 3: {platform} {check} did not pass")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--tag", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--cosign", default="cosign")
    args = parser.parse_args()
    try:
        failures = validate(
            args.root, args.tag, args.commit, args.repository, args.evidence,
            dict(os.environ), [args.cosign],
        )
    except (OSError, ValueError) as error:
        failures = [str(error)]
    for failure in failures:
        print(f"::error title=Desktop publication evidence missing::{failure}", file=sys.stderr)
    if not failures:
        print(f"desktop publication evidence verified for {args.tag}@{args.commit}")
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
