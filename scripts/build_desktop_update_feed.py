#!/usr/bin/env python3
"""Write the per-channel desktop update feed: <output>/<channel>/latest.json.

A stable release is the newest build on both channels, so it writes
stable/latest.json and preview/latest.json; a preview release writes only
preview/latest.json. Each file is the strict Tauri manifest of
build_desktop_update_manifest.py, so a missing or malformed updater signature
refuses the whole feed.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

from build_desktop_update_manifest import ManifestError, _regular_file, build_manifest


CHANNELS = ("stable", "preview")


def channels_for(version: str) -> tuple[str, ...]:
    if "-" not in version:
        return CHANNELS
    if "-preview." in version:
        return ("preview",)
    raise ManifestError(f"{version!r} is neither a stable nor a preview version")


def build_feed(output: Path, dist: Path, version: str, tag: str, repository: str,
               notes: str, pub_date: str) -> list[Path]:
    channels = channels_for(version)
    manifest = build_manifest(dist, version, tag, repository, notes, pub_date)
    text = json.dumps(manifest, indent=2, sort_keys=True) + "\n"
    written = []
    for channel in channels:
        path = output / channel / "latest.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        written.append(path)
    return written


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--dist", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--notes-file", type=Path, required=True)
    parser.add_argument("--pub-date", required=True)
    parser.add_argument("--output", type=Path, required=True, help="feed directory")
    args = parser.parse_args()
    _regular_file(args.notes_file, "release notes")
    notes = args.notes_file.read_text(encoding="utf-8").strip()
    if not notes:
        raise ManifestError("release notes must not be empty")
    for path in build_feed(args.output, args.dist.resolve(), args.version, args.tag,
                           args.repository, notes, args.pub_date):
        print(path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
