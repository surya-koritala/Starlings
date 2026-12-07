#!/usr/bin/env bash
# Restore drill inside the SLO window: verify the newest scheduled backup with
# the deployment's storage key and restore it into a scratch database, never
# the live one. Writes $SLO_ROOT/evidence/restore-drill.json, which
# slo_observation.py --restore-drill reads.
set -euo pipefail

readonly HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly SLO_ROOT="${SLO_ROOT:-/srv/starlings-slo}"
commit="$(jq -r .source.commit "$SLO_ROOT/deployment.json")"
started="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

set +e
output="$(docker compose --project-directory "$HERE" -f "$HERE/compose.yml" run --rm --no-deps -T \
  --entrypoint sh starlings-server -euc '
    backup="$(find /backups -mindepth 1 -maxdepth 1 -type d -exec test -f {}/manifest.json \; -print | sort | tail -n 1)"
    [ -n "$backup" ] || { echo "no verified backup found" >&2; exit 3; }
    echo "backup=$(basename "$backup")"
    starlingsctl backup-verify "$backup" --storage-key /keys/storage.json >/dev/null
    scratch="$(mktemp -d)"
    starlingsctl backup-restore "$backup" "$scratch/starlings.db" \
      --storage-key /keys/storage.json --confirm-offline >/dev/null
    test -s "$scratch/starlings.db"
  ' 2>&1)"
status=$?
set -e

backup="$(printf '%s\n' "$output" | sed -n 's/^backup=//p' | tail -n 1)"
jq -n --arg started "$started" --arg completed "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg commit "$commit" --arg backup "$backup" --argjson status "$status" \
  '{schema_version: 1, drill: "verified-backup-restore", started_at: $started,
    completed_at: $completed, source: {commit: $commit, dirty: false},
    backup: $backup, exit_code: $status, passed: ($status == 0)}' \
  > "$SLO_ROOT/evidence/restore-drill.json"
[ "$status" -eq 0 ] || { echo "restore drill failed: $output" >&2; exit 1; }
echo "restore drill passed with backup $backup"
