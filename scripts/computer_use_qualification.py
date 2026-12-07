#!/usr/bin/env python3
"""Record the live Linux computer-use qualification (#334) from its test log.

The record never allows a production claim: computer use stays experimental
until the independent security review in #127 signs off.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import sys

TEST = "computer_use_live::isolated_display_capture_click_type_then_kill_leaves_nothing"
COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")


def build_report(log: bytes, commit: str, generated_at: str) -> dict[str, object]:
    if COMMIT_RE.fullmatch(commit) is None:
        raise ValueError("source commit must be a lowercase 40-character SHA-1")
    text = log.decode("utf-8", "replace")
    checks = {
        "test_passed": re.search(rf"(?m)^test {re.escape(TEST)} \.\.\. ok\r?$", text)
        is not None,
        "cycle_ran": "computer_use_live: cycle ok" in text,
        "nothing_left_after_kill": "computer_use_live: PASS" in text,
        "not_skipped": "SKIPPED" not in text,
    }
    return {
        "schema_version": 1,
        "suite": "starlings-computer-use",
        "qualification_class": "live_linux_isolated_display",
        "generated_at": generated_at,
        "production_claim_allowed": False,
        "source": {"commit": commit},
        "environment": {"operating_system": "linux", "display": "xvfb", "backend": "atspi"},
        "test": TEST,
        "checks": checks,
        "passed": all(checks.values()),
        "log": {"bytes": len(log), "sha256": hashlib.sha256(log).hexdigest()},
        "open": ["independent security review (#127)", "macOS and Windows isolated backends"],
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args(argv)
    generated_at = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    report = build_report(args.log.read_bytes(), args.commit, generated_at)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
