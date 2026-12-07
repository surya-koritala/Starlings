#!/usr/bin/env python3
"""Fail when the support policy, security policy, upgrade fixtures and SLO evaluator disagree."""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path

from release_slo_qualification import TARGET_CONTRACT


POLICY = "docs/SUPPORT_POLICY.md"
PHRASES = {
    POLICY: ("support window", "supported versions", "deprecation notice"),
    "SECURITY.md": ("support window", "supported versions"),
    "RELEASING.md": ("support window", "supported versions", "deprecation notice"),
}


def table(text: str, heading: str) -> list[list[str]]:
    """Rows (header and separator excluded) of the first table under a `##` heading."""
    section = re.search(rf"(?ms)^## {re.escape(heading)}\n(.*?)(?=^## |\Z)", text)
    if section is None:
        raise ValueError(f"missing section '## {heading}'")
    rows = [line for line in section.group(1).splitlines() if line.startswith("|")]
    if len(rows) < 3:
        raise ValueError(f"section '## {heading}' has no table")
    return [[cell.strip() for cell in row.strip("|").split("|")] for row in rows[2:]]


def validate(root: Path) -> list[str]:
    failures: list[str] = []
    try:
        texts = {path: (root / path).read_text(encoding="utf-8") for path in PHRASES}
        policy = texts[POLICY]
        for path, phrases in PHRASES.items():
            normalized = " ".join(texts[path].lower().split())
            for phrase in phrases:
                if phrase not in normalized:
                    failures.append(f"{path} must state the {phrase}")
        if table(policy, "Supported versions") != table(texts["SECURITY.md"], "Supported versions"):
            failures.append("SECURITY.md and docs/SUPPORT_POLICY.md supported versions tables differ")
        manifest = tomllib.loads((root / "tests/fixtures/storage/releases.toml").read_text(encoding="utf-8"))
        fixtures = {item["tag"]: item["sql_file"] for item in manifest.get("release", [])}
        sources = table(policy, "Database upgrade sources")
        if not sources:
            failures.append("docs/SUPPORT_POLICY.md lists no database upgrade source")
        for release, fixture in sources:
            tag = release.strip("`")
            path = fixture.strip("`")
            if tag not in fixtures:
                failures.append(f"supported upgrade source {tag} has no entry in tests/fixtures/storage/releases.toml")
            elif path != f"tests/fixtures/storage/{fixtures[tag]}" or not (root / path).is_file():
                failures.append(f"supported upgrade source {tag} has no upgrade fixture at {path}")
        declared = {row[0].strip("`"): (row[1], row[2], row[3]) for row in table(policy, "Service level objectives")}
        evaluated = {
            key: (value["target"], value["window"], value["minimum_volume"])
            for key, value in TARGET_CONTRACT.items()
        }
        for key in sorted(declared.keys() | evaluated.keys()):
            if declared.get(key) != evaluated.get(key):
                failures.append(
                    f"SLO {key}: declared {declared.get(key)} but the evaluator enforces {evaluated.get(key)}"
                )
        if "SUPPORT_POLICY.md" not in (root / "docs/RELEASE_SLO_QUALIFICATION.md").read_text(encoding="utf-8"):
            failures.append("docs/RELEASE_SLO_QUALIFICATION.md must link the declared targets in SUPPORT_POLICY.md")
        if "## After 1.0" not in texts["RELEASING.md"]:
            failures.append("RELEASING.md must carry the post-1.0 section")
    except (OSError, ValueError, KeyError, tomllib.TOMLDecodeError) as error:
        failures.append(str(error))
    return failures


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    failures = validate(args.root)
    for failure in failures:
        print(f"support policy validation failed: {failure}", file=sys.stderr)
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
