#!/usr/bin/env bash
# Record, hourly, that the running deployment is still the pinned RC build.
# Appends one JSON line to $SLO_ROOT/evidence/pin-log.jsonl and exits non-zero
# (for the scheduler to alert on) when the server image, its revision label or
# a third-party image digest drifted. slo_observation.py --pin-log rejects any
# window this log does not cover with the RC commit.
set -euo pipefail

readonly HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly SLO_ROOT="${SLO_ROOT:-/srv/starlings-slo}"
readonly RECORD="$SLO_ROOT/deployment.json"
[ -r "$RECORD" ] || { echo "pin-check.sh: no deployment record" >&2; exit 1; }

expected_commit="$(jq -r .source.commit "$RECORD")"
container_image() {
  local id
  id="$(docker compose --project-directory "$HERE" -f "$HERE/compose.yml" ps -q "$1")"
  [ -n "$id" ] && docker inspect --format '{{.Image}}' "$id"
}
server_image="$(container_image starlings-server || true)"
commit="$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "${server_image:-missing}" 2>/dev/null || echo unknown)"
ok=true
[ "$server_image" = "$(jq -r .starlings_image_id "$RECORD")" ] || ok=false
[ "$commit" = "$expected_commit" ] || ok=false
for service in prometheus alertmanager ollama; do
  pinned="$(jq -r ".images.$service" "$RECORD")"
  running="$(container_image "$service" || true)"
  [ -n "$running" ] && [ "$(docker image inspect --format '{{index .RepoDigests 0}}' "$running")" = "$pinned" ] || ok=false
done

jq -cn --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg commit "$commit" \
  --arg image "${server_image:-none}" --argjson ok "$ok" \
  '{checked_at: $at, commit: $commit, image: $image, ok: $ok}' >> "$SLO_ROOT/evidence/pin-log.jsonl"
if [ "$ok" != true ]; then
  echo "pin-check.sh: the deployment drifted from $expected_commit; the 30-day window must restart" >&2
  exit 1
fi
