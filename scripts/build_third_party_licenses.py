#!/usr/bin/env python3
"""Write THIRD-PARTY-LICENSES.txt for the packages one release artifact ships."""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path


LICENSE_FILE = re.compile(r"^(?:LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)(?:[-._].*)?$", re.I)
COPYRIGHT = re.compile(
    r"^\s*(?:(?:Copyright|COPYRIGHT)\b\s*(?:\([cC]\)|©)?\s*(?:\d{4}|[A-Z0-9])|(?:\([cC]\)|©)\s*\d{4})"
)
TEMPLATE = re.compile(r"\[yyyy\]|\{yyyy\}|<year>|\[name of copyright owner\]|<name of author>|copyright (?:notice|holders?|and permission)", re.I)
MAX_TEXT_BYTES = 512 * 1024


class ManifestError(ValueError):
    """A shipped dependency has no license or its notices cannot be read."""


def cargo_metadata(root: Path, target: str | None) -> dict:
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    if target:
        command += ["--filter-platform", target]
    result = subprocess.run(command, cwd=root, capture_output=True, encoding="utf-8", check=False)
    if result.returncode != 0:
        raise ManifestError(f"cargo metadata failed: {result.stderr.strip()}")
    return json.loads(result.stdout)


def crate_closure(meta: dict, roots: list[str]) -> list[dict]:
    """Every non-workspace package reachable from `roots` through normal dependencies."""
    members = set(meta["workspace_members"])
    packages = {package["id"]: package for package in meta["packages"]}
    by_name = {packages[member]["name"]: member for member in members}
    missing = sorted(set(roots) - by_name.keys())
    if missing:
        raise ManifestError(f"unknown workspace packages: {', '.join(missing)}")
    nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
    stack, seen = [by_name[name] for name in roots], set()
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    return sorted(
        (packages[item] for item in seen - members),
        key=lambda package: (package["name"], package["version"]),
    )


def npm_packages(ui: Path) -> list[dict]:
    """Every installed npm package of a bundled UI (`npm ci` must have run).

    Build-time packages are included too: a bundler copies parts of some of them
    (the Svelte runtime) into the output, and listing extra notices is harmless.
    """
    lock = json.loads((ui / "package-lock.json").read_text(encoding="utf-8"))
    found = []
    for key, entry in lock.get("packages", {}).items():
        if not key:
            continue
        name = key.rsplit("node_modules/", 1)[-1]
        directory = ui / key
        if not directory.is_dir():
            if entry.get("optional"):
                continue
            raise ManifestError(f"npm package {name} is not installed; run npm ci first")
        found.append({
            "name": name,
            "version": entry.get("version", ""),
            "license": entry.get("license"),
            "license_file": None,
            "authors": [],
            "repository": f"https://www.npmjs.com/package/{name}",
            "manifest_path": str(directory / "package.json"),
        })
    return sorted(found, key=lambda package: (package["name"], package["version"]))


def _notice_files(package: dict) -> list[Path]:
    directory = Path(package["manifest_path"]).parent
    files = {path for path in directory.iterdir() if path.is_file() and LICENSE_FILE.match(path.name)}
    if package.get("license_file"):
        files.add(directory / package["license_file"])
    return sorted(files, key=lambda path: path.name)


def _read(path: Path) -> str:
    if path.is_symlink() or not path.is_file() or path.stat().st_size > MAX_TEXT_BYTES:
        raise ManifestError(f"license file {path} must be a regular file under {MAX_TEXT_BYTES} bytes")
    text = path.read_bytes().decode("utf-8", errors="replace").replace("\r\n", "\n")
    return "\n".join(line.rstrip() for line in text.strip("\n").splitlines())


def render(packages: list[dict], title: str) -> str:
    texts: dict[str, str] = {}
    entries = []
    for package in packages:
        label = f"{package['name']} {package['version']}"
        expression = package.get("license") or (
            f"see {package['license_file']}" if package.get("license_file") else None
        )
        if not expression:
            raise ManifestError(f"{label} declares no license")
        references, notices = [], []
        for path in _notice_files(package):
            text = _read(path)
            key = texts.setdefault(text, f"T{len(texts) + 1}")
            references.append(f"[{key}] {path.name}")
            for line in text.splitlines():
                line = line.strip()
                if COPYRIGHT.match(line) and not TEMPLATE.search(line) and line not in notices:
                    notices.append(line)
        if not notices:
            authors = ", ".join(package.get("authors") or []) or "not stated by the package"
            notices.append(f"No copyright line in the package; authors: {authors}")
        entry = [label, f"  License: {expression}"]
        if package.get("repository"):
            entry.append(f"  Source: {package['repository']}")
        entry += [f"  Copyright: {notice}" for notice in notices]
        entry.append("  License text: " + (", ".join(references) or "none shipped with the package"))
        entries.append("\n".join(entry))
    lines = [
        f"Third-party software in {title}",
        "",
        "Starlings itself is licensed under the Apache License 2.0 (LICENSE, NOTICE).",
        "This file lists every third-party package compiled into this artifact with",
        "its version, declared license, copyright lines and the license and notice",
        "texts it ships. It is generated by scripts/build_third_party_licenses.py.",
        "",
        f"{len(packages)} packages",
        "",
        "\n\n".join(entries),
        "",
        "License and notice texts",
        "========================",
    ]
    for text, key in texts.items():
        lines += ["", f"[{key}]", "-" * 72, text]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--package", action="append", required=True, help="workspace package shipped in the artifact")
    parser.add_argument("--target", help="Rust target triple; dependencies are filtered to it")
    parser.add_argument("--npm-ui", type=Path, help="installed npm project bundled into the artifact")
    parser.add_argument("--title", default="this Starlings release artifact")
    parser.add_argument("--metadata", type=Path, help="cargo metadata JSON (tests)")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        meta = (
            json.loads(args.metadata.read_text(encoding="utf-8"))
            if args.metadata else cargo_metadata(args.root, args.target)
        )
        packages = crate_closure(meta, args.package)
        if args.npm_ui:
            packages += npm_packages(args.npm_ui)
        rendered = render(packages, args.title)
    except (OSError, ManifestError, json.JSONDecodeError, KeyError) as error:
        print(f"third-party license manifest failed: {error}", file=sys.stderr)
        return 1
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(rendered, encoding="utf-8")
    print(f"wrote {args.output} ({len(packages)} packages)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
