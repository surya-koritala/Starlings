#!/usr/bin/env python3
"""Decide whether a desktop build signs natively, failing closed when it must.

Reads only environment variables (GitHub Actions secrets). A build that must
be signed (a release tag, or a manual run that asks for it) fails when any
credential for its OS is missing; a partial set always fails, because it is a
misconfiguration rather than a choice. Prints sign=true|false for
$GITHUB_OUTPUT.
"""

from __future__ import annotations

import argparse
import os
import sys


# Each OS needs every name in `base` and every name of at least one `notary` set.
CREDENTIALS = {
    "macOS": {
        "base": ("APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_SIGNING_IDENTITY", "APPLE_TEAM_ID"),
        "notary": (
            ("APPLE_ID", "APPLE_PASSWORD"),
            ("APPLE_API_ISSUER", "APPLE_API_KEY", "APPLE_API_PRIVATE_KEY"),
        ),
    },
    "Windows": {"base": ("WINDOWS_CERTIFICATE", "WINDOWS_CERTIFICATE_PASSWORD"), "notary": ((),)},
    "Linux": {"base": (), "notary": ((),)},
}


def decide(system: str, required: bool, environment: dict[str, str]) -> tuple[bool, list[str]]:
    """Return (sign, failures)."""
    if system not in CREDENTIALS:
        return False, [f"unknown runner OS {system!r}"]
    spec = CREDENTIALS[system]
    names = set(spec["base"]).union(*spec["notary"])
    if not names:
        return False, []
    present = {name for name in names if environment.get(name, "").strip()}
    missing = [name for name in spec["base"] if name not in present]
    if not any(all(name in present for name in group) for group in spec["notary"]):
        missing.append(" or ".join("+".join(group) for group in spec["notary"]))
    if not missing:
        return True, []
    if required or present:
        reason = "this build must be natively signed" if required else "the signing credentials are incomplete"
        return False, [f"{system}: {reason}; missing secrets: {', '.join(missing)}"]
    return False, []


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--os", required=True, help="RUNNER_OS: Linux, macOS or Windows")
    parser.add_argument("--required", choices=("true", "false"), required=True)
    args = parser.parse_args()
    sign, failures = decide(args.os, args.required == "true", dict(os.environ))
    for failure in failures:
        print(f"::error title=Native signing unavailable::{failure}", file=sys.stderr)
    if failures:
        return 1
    if not sign and CREDENTIALS[args.os]["base"]:
        print(f"::notice title=Unsigned qualification build::{args.os} installers are not natively signed in this run.",
              file=sys.stderr)
    print(f"sign={'true' if sign else 'false'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
