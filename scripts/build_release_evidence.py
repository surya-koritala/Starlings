#!/usr/bin/env python3
"""Render RELEASE-EVIDENCE.md for one tag from sources in that tag's tree.

Every section is derived from a file in the repository at the given ref; none is
hand-written. A missing source fails the run, except with --historical, where the
document states that the evidence was not recorded at the time.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path


TAG = re.compile(r"^v(\d+)\.(\d+)\.(\d+)(?:-(preview|rc)\.(\d+))?$")
# Semantic-version order of pre-release stages: preview < rc < the release itself.
STAGES = {"preview": 0, "rc": 1, None: 2}
REPORT_KINDS = {
    "slo": "Release SLO report",
    "soak": "24-hour resource soak report",
    "incident-drill": "Incident drill report",
    "game-day": "Human game-day report",
    "phase1-campaign": "Phase 1 campaign bundle",
}
SECTIONS = (
    "Changelog", "Compatibility", "Migration notes", "Rollback", "Known limitations",
    "Checksums and signatures", "SBOMs", "Provenance",
)


class EvidenceError(ValueError):
    """A required section has no source in the tree."""


def tag_key(tag: str) -> tuple[int, ...]:
    match = TAG.fullmatch(tag)
    if match is None:
        raise EvidenceError(f"{tag} is not vX.Y.Z, vX.Y.Z-preview.N or vX.Y.Z-rc.N")
    major, minor, patch, stage, number = match.groups()
    return (int(major), int(minor), int(patch), STAGES[stage], int(number or 0))


class Tree:
    """Files as they are at one git ref."""

    def __init__(self, root: Path, ref: str):
        self.root, self.ref = root, ref
        self.commit = self._git("rev-parse", f"{ref}^{{commit}}").strip()

    def _git(self, *args: str) -> str:
        result = subprocess.run(["git", *args], cwd=self.root, capture_output=True, text=True, check=False)
        if result.returncode != 0:
            raise EvidenceError(f"git {' '.join(args)}: {result.stderr.strip()}")
        return result.stdout

    def read(self, path: str) -> str | None:
        result = subprocess.run(
            ["git", "show", f"{self.commit}:{path}"], cwd=self.root, capture_output=True, text=True, check=False
        )
        return result.stdout if result.returncode == 0 else None

    def files(self, directory: str) -> list[str]:
        return self._git("ls-tree", "--name-only", "-r", self.commit, "--", directory).split()

    def previous_tag(self, tag: str) -> str | None:
        older = [
            candidate for candidate in self._git("tag", "--list", "v*").split()
            if TAG.fullmatch(candidate) and tag_key(candidate) < tag_key(tag)
        ]
        return max(older, key=tag_key) if older else None


def _missing(section: str, source: str, historical: bool) -> list[str]:
    if not historical:
        raise EvidenceError(f"section {section!r} has no source: {source} is missing")
    return [f"Not recorded at the time: `{source}` does not exist in this tag's tree."]


def changelog(tree: Tree, tag: str, historical: bool) -> list[str]:
    text = tree.read("CHANGELOG.md")
    version = tag[1:]
    if text is None:
        return _missing("Changelog", "CHANGELOG.md", historical)
    match = re.search(rf"(?ms)^## \[{re.escape(version)}\][^\n]*\n(.*?)(?=^## \[|\Z)", text)
    if match is None or not match.group(1).strip():
        raise EvidenceError(f"CHANGELOG.md has no section for {version}")
    return [match.group(1).strip()]


def _protocol(tree: Tree) -> tuple[int, int] | None:
    source = tree.read("crates/kernel/src/syscall_server.rs") or ""
    current = re.search(r"pub const PROTOCOL_VERSION: u32 = (\d+);", source)
    minimum = re.search(r"pub const MIN_PROTOCOL_VERSION: u32 = (\d+);", source)
    return (int(minimum.group(1)), int(current.group(1))) if current and minimum else None


def _operations(tree: Tree) -> dict[str, set[str]]:
    found = {}
    for path in tree.files("protocol"):
        match = re.fullmatch(r"protocol/(v\d+)/requests\.json", path)
        if match:
            found[match.group(1)] = {item["op"] for item in json.loads(tree.read(path) or "[]")}
    return found


def compatibility(tree: Tree, previous: Tree | None, historical: bool) -> list[str]:
    window = _protocol(tree)
    if window is None:
        return _missing("Compatibility", "PROTOCOL_VERSION in crates/kernel/src/syscall_server.rs", historical)
    lines = [
        f"Wire protocol `PROTOCOL_VERSION` = {window[1]}; the server accepts versions "
        f"{window[0]} through {window[1]} (`MIN_PROTOCOL_VERSION` = {window[0]}). A client "
        "negotiates with `Syscall::Hello`; an out-of-range client is refused before any other request.",
    ]
    operations = _operations(tree)
    if not operations:
        return lines + [""] + _missing("Compatibility", "protocol/v*/requests.json", historical)
    before = _operations(previous) if previous else {}
    old_window = _protocol(previous) if previous else None
    lines.append("")
    if previous:
        lines.append(
            f"Compared with {previous.ref}: protocol window "
            f"{f'{old_window[0]}..={old_window[1]}' if old_window else 'not declared'} -> {window[0]}..={window[1]}."
        )
    for version in sorted(operations, key=lambda item: int(item[1:])):
        current, old = operations[version], before.get(version)
        line = f"- `protocol/{version}/requests.json`: {len(current)} request operations"
        if old is not None:
            added, removed = sorted(current - old), sorted(old - current)
            line += f"; added {', '.join(added) or 'none'}; removed {', '.join(removed) or 'none'}"
        elif previous:
            line += f"; new since {previous.ref}"
        lines.append(line + ".")
    return lines


def migration(tree: Tree, tag: str, historical: bool) -> list[str]:
    text = tree.read("tests/fixtures/storage/releases.toml")
    if text is None:
        return _missing("Migration notes", "tests/fixtures/storage/releases.toml", historical)
    releases = tomllib.loads(text).get("release", [])
    sources = [item for item in releases if item["tag"] != tag]
    if not sources:
        raise EvidenceError("tests/fixtures/storage/releases.toml lists no upgrade source")
    lines = ["A database written by any of these releases is upgraded in place on first start; "
             "the durability suite builds each fixture and upgrades it (docs/DURABILITY.md):", ""]
    lines += [
        f"- {item['tag']} (fixture `{item['sql_file']}`, legacy schema version {item['legacy_schema_version']})"
        for item in sources
    ]
    if any(item["tag"] == tag for item in releases):
        lines += ["", f"This release's own database layout is pinned as the `{tag}` fixture."]
    return lines


def rollback(tree: Tree, historical: bool) -> list[str]:
    text = tree.read("docs/DURABILITY.md")
    match = re.search(r"There is no supported in-place downgrade\..*?(?:\n\n|\Z)", text or "", re.S)
    if match is None:
        return _missing("Rollback", "the downgrade paragraph in docs/DURABILITY.md", historical)
    return [" ".join(match.group(0).split()), "", "The full upgrade and restore procedure is in docs/DURABILITY.md."]


def limitations(tree: Tree, historical: bool) -> list[str]:
    text = tree.read("docs/capabilities.toml")
    if text is None:
        return _missing("Known limitations", "docs/capabilities.toml", historical)
    rows = [row for row in tomllib.loads(text)["capability"] if row["maturity"] != "production-qualified"]
    lines = [f"{len(rows)} capabilities are below production-qualified in docs/capabilities.toml:", ""]
    for row in rows:
        lines.append(f"- `{row['id']}` ({row['maturity']}): {' '.join(row['limitations'])}")
    return lines


def _workflow_section(tree: Tree, section: str, needles: tuple[str, ...], text: str, dist_names: list[str], historical: bool) -> list[str]:
    workflow = tree.read(".github/workflows/release.yml")
    if workflow is None or not all(needle in workflow for needle in needles):
        if historical:
            return [f"Not produced: the release workflow at this tag had no {' / '.join(needles)} step. "
                    "Nothing has been signed, attested or catalogued after the fact."]
        raise EvidenceError(f"section {section!r} has no source: release.yml lacks {needles}")
    lines = [text]
    if dist_names:
        lines += [""] + [f"- `{name}`" for name in dist_names]
    return lines


def readiness(tree: Tree, reports: dict[str, Path]) -> list[str]:
    lines = [f"Qualification reports bound to commit `{tree.commit}`:", "",
             "| Report | SHA-256 |", "| --- | --- |"]
    for kind, title in REPORT_KINDS.items():
        path = reports.get(kind)
        if path is None:
            lines.append(f"| {title} | not provided for this commit |")
            continue
        data = path.read_bytes()
        if tree.commit.encode() not in data:
            raise EvidenceError(f"{kind} report {path} is not bound to commit {tree.commit}")
        lines.append(f"| {title} | `{hashlib.sha256(data).hexdigest()}` |")
    return lines


def render(root: Path, tag: str, ref: str, dist: Path | None, reports: dict[str, Path], historical: bool, published_assets: int | None) -> str:
    tag_key(tag)
    tree = Tree(root, ref)
    previous_tag = tree.previous_tag(tag)
    previous = Tree(root, previous_tag) if previous_tag else None
    names = sorted(path.name for path in dist.iterdir() if path.is_file()) if dist else []
    repo = "surya-koritala/Starlings"
    identity = f"https://github.com/{repo}/.github/workflows/release.yml@refs/tags/{tag}"
    sections = {
        "Changelog": changelog(tree, tag, historical),
        "Compatibility": compatibility(tree, previous, historical),
        "Migration notes": migration(tree, tag, historical),
        "Rollback": rollback(tree, historical),
        "Known limitations": limitations(tree, historical),
        "Checksums and signatures": _workflow_section(
            tree, "Checksums and signatures", ("SHA256SUMS", "cosign sign-blob"),
            "Every asset is listed in `SHA256SUMS` and has an adjacent keyless Sigstore bundle "
            "(`<asset>.sigstore.json`). Verify with `sha256sum --check SHA256SUMS` and "
            f"`cosign verify-blob --bundle <asset>.sigstore.json --certificate-identity {identity} "
            "--certificate-oidc-issuer https://token.actions.githubusercontent.com <asset>`.",
            [name for name in names if not name.endswith(".sigstore.json")], historical),
        "SBOMs": _workflow_section(
            tree, "SBOMs", ("cyclonedx-json", "spdx-json"),
            "Each CLI archive and desktop bundle has a CycloneDX SBOM; each container image has an SPDX SBOM.",
            [name for name in names if name.endswith((".cdx.json", ".spdx.json"))], historical),
        "Provenance": _workflow_section(
            tree, "Provenance", ("attest-build-provenance",),
            "Every asset has a GitHub build-provenance attestation: "
            f"`gh attestation verify <asset> --repo {repo} --source-ref refs/tags/{tag}`.",
            [], historical),
    }
    lines = [f"# Release evidence: {tag}", "", f"Source commit: `{tree.commit}`"]
    if previous_tag:
        lines.append(f"Previous release tag: `{previous_tag}`")
    if historical:
        lines += [
            "",
            "Backfilled after the release by `scripts/build_release_evidence.py --historical`, "
            "from this tag's own tree. It records what those sources show was and was not "
            f"proven when {tag} was cut. The GitHub release had {published_assets} assets when "
            "this was written; no artifact was built, signed or attested after the fact.",
        ]
    for title in SECTIONS:
        lines += ["", f"## {title}", ""] + sections[title]
    lines += ["", "## Release-candidate readiness", ""] + readiness(tree, reports)
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--tag", required=True)
    parser.add_argument("--ref", help="git ref to read sources from (default: the tag)")
    parser.add_argument("--dist", type=Path, help="assembled release directory to list")
    parser.add_argument("--report", action="append", default=[], metavar="KIND=PATH",
                        help=f"qualification report; KIND is one of {', '.join(REPORT_KINDS)}")
    parser.add_argument("--historical", action="store_true", help="backfill a past tag")
    parser.add_argument("--published-assets", type=int, help="asset count of the existing GitHub release")
    parser.add_argument("--output", required=True, help="file path, or - for standard output")
    args = parser.parse_args()
    try:
        reports = {}
        for item in args.report:
            kind, _, path = item.partition("=")
            if kind not in REPORT_KINDS or not path:
                raise EvidenceError(f"--report must be KIND=PATH with KIND in {sorted(REPORT_KINDS)}")
            reports[kind] = Path(path)
        if args.historical and args.published_assets is None:
            raise EvidenceError("--historical requires --published-assets from the GitHub release")
        text = render(args.root, args.tag, args.ref or args.tag, args.dist, reports,
                      args.historical, args.published_assets)
    except (OSError, EvidenceError, KeyError, ValueError) as error:
        print(f"release evidence failed: {error}", file=sys.stderr)
        return 1
    if args.output == "-":
        sys.stdout.write(text)
    else:
        Path(args.output).write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
