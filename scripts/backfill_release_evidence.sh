#!/usr/bin/env bash
# Backfill RELEASE-EVIDENCE.md for the releases cut before the evidence bundle
# existed. Writes target/release-evidence/<tag>/RELEASE-EVIDENCE.md; with
# --upload it also attaches each file to its GitHub release (needs a gh login
# with contents: write). Nothing is built, signed or attested after the fact.
set -euo pipefail
cd "$(dirname "$0")/.."
upload=false
[[ "${1:-}" == --upload ]] && upload=true
repo="${STARLINGS_REPOSITORY:-surya-koritala/Starlings}"
git fetch --quiet --tags origin
for tag in v0.1.0 v0.2.0 v0.3.0; do
  count="$(gh release view "$tag" --repo "$repo" --json assets \
    --jq '[.assets[] | select(.name != "RELEASE-EVIDENCE.md")] | length')"
  out="target/release-evidence/${tag}/RELEASE-EVIDENCE.md"
  mkdir -p "$(dirname "$out")"
  python3 scripts/build_release_evidence.py --tag "$tag" --historical \
    --published-assets "$count" --output "$out"
  echo "wrote ${out} (${count} existing release assets)"
  if [[ "$upload" == true ]]; then
    gh release upload "$tag" "$out" --repo "$repo" --clobber
  fi
done
