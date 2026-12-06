#!/usr/bin/env bash
# Deploy the release-SLO target environment pinned to one RC tag (#326).
#
#   deploy.sh RC_TAG ENVIRONMENT_ID
#
# Run from a clean clone on the target Linux host. Requires docker compose,
# git, jq, sha256sum and openssl. Environment:
#   SLO_ROOT            state root (default /srv/starlings-slo)
#   SLO_ALERT_WEBHOOK   Alertmanager webhook receiver URL (required)
#   SLO_MODEL           Ollama model to pull (default llama3.2; must match
#                       default_model in config.toml)
#   OLLAMA_IMAGE, PROMETHEUS_IMAGE, ALERTMANAGER_IMAGE  image references to
#                       resolve and pin by digest
#
# The window may open only after this succeeds. Any redeploy, image change,
# config or workload change restarts the 30-day window.
set -euo pipefail

usage() { echo "usage: deploy.sh RC_TAG ENVIRONMENT_ID" >&2; exit 2; }
[ $# -eq 2 ] || usage
readonly RC_TAG="$1" ENVIRONMENT_ID="$2"
readonly HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly REPO="$(cd "$HERE/../.." && pwd)"
readonly SLO_ROOT="${SLO_ROOT:-/srv/starlings-slo}"
readonly SLO_MODEL="${SLO_MODEL:-llama3.2}"
: "${SLO_ALERT_WEBHOOK:?set SLO_ALERT_WEBHOOK to the operator alert receiver}"
: "${OLLAMA_IMAGE:=ollama/ollama:latest}"
: "${PROMETHEUS_IMAGE:=prom/prometheus:v3.13.1}"
: "${ALERTMANAGER_IMAGE:=prom/alertmanager:latest}"

fail() { echo "deploy.sh: $*" >&2; exit 1; }

[[ "$RC_TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+-rc\.[1-9][0-9]*$ ]] || fail "RC_TAG must look like v1.2.3-rc.1"
[[ "$ENVIRONMENT_ID" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ ]] || fail "invalid ENVIRONMENT_ID"
case "$(printf '%s' "$ENVIRONMENT_ID" | tr '[:upper:]' '[:lower:]')" in
  local | smoke | fixture | test | development | dev) fail "ENVIRONMENT_ID must be a stable target identifier" ;;
esac
[ "$(uname -s)" = Linux ] || fail "the target deployment must run on Linux"

# Pin: the checkout must be exactly the annotated RC tag with no local change.
cd "$REPO"
[ "$(git cat-file -t "$RC_TAG")" = tag ] || fail "$RC_TAG is not an annotated tag"
RC_COMMIT="$(git rev-parse "$RC_TAG^{commit}")"
[ "$(git rev-parse HEAD)" = "$RC_COMMIT" ] || fail "HEAD is not $RC_TAG; run git checkout $RC_TAG"
[ -z "$(git status --porcelain --untracked-files=all)" ] || fail "the checkout is dirty"
git verify-tag "$RC_TAG" 2>/dev/null || echo "deploy.sh: warning: $RC_TAG signature not verified locally" >&2
[ ! -e "$SLO_ROOT/deployment.json" ] || fail "$SLO_ROOT already holds a deployment; archive it first"

# Freeze the hashed inputs outside the checkout.
install -d -m 0750 "$SLO_ROOT/frozen" "$SLO_ROOT/evidence"
install -m 0444 "$HERE/server.toml" "$SLO_ROOT/frozen/config.toml"
install -m 0444 "$REPO/benchmarks/slo-workload.toml" "$SLO_ROOT/frozen/slo-workload.toml"
sed "s#\${SLO_ALERT_WEBHOOK}#${SLO_ALERT_WEBHOOK}#" "$HERE/alertmanager.yml" > "$SLO_ROOT/frozen/alertmanager.yml"
chmod 0444 "$SLO_ROOT/frozen/alertmanager.yml"
umask 077
openssl rand -hex 32 > "$SLO_ROOT/frozen/server-token"

pin_image() {
  docker pull --quiet "$1" >/dev/null
  docker image inspect --format '{{index .RepoDigests 0}}' "$1"
}
OLLAMA_IMAGE="$(pin_image "$OLLAMA_IMAGE")"
PROMETHEUS_IMAGE="$(pin_image "$PROMETHEUS_IMAGE")"
ALERTMANAGER_IMAGE="$(pin_image "$ALERTMANAGER_IMAGE")"

# Compose reads this file on every later invocation and restart.
cat > "$HERE/.env" <<ENV
RC_TAG=$RC_TAG
RC_COMMIT=$RC_COMMIT
SLO_ROOT=$SLO_ROOT
STARLINGS_SERVER_TOKEN=$(cat "$SLO_ROOT/frozen/server-token")
OLLAMA_IMAGE=$OLLAMA_IMAGE
PROMETHEUS_IMAGE=$PROMETHEUS_IMAGE
ALERTMANAGER_IMAGE=$ALERTMANAGER_IMAGE
ENV
compose() { docker compose --project-directory "$HERE" -f "$HERE/compose.yml" "$@"; }

compose build starlings-server
STARLINGS_IMAGE_ID="$(docker image inspect --format '{{.Id}}' "starlings-slo:$RC_COMMIT")"
[ "$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$STARLINGS_IMAGE_ID")" = "$RC_COMMIT" ] \
  || fail "the built image is not labelled with $RC_COMMIT"
docker run --rm -i --entrypoint slo-load-driver "starlings-slo:$RC_COMMIT" \
  --validate --manifest /dev/stdin < "$SLO_ROOT/frozen/slo-workload.toml"

compose up -d ollama
compose exec -T ollama ollama pull "$SLO_MODEL"
compose up -d starlings-server prometheus alertmanager load-driver

sha() { sha256sum "$1" | cut -d' ' -f1; }
jq -n \
  --arg rc "$RC_TAG" --arg commit "$RC_COMMIT" --arg env "$ENVIRONMENT_ID" \
  --arg image "$STARLINGS_IMAGE_ID" --arg ollama "$OLLAMA_IMAGE" \
  --arg prometheus "$PROMETHEUS_IMAGE" --arg alertmanager "$ALERTMANAGER_IMAGE" \
  --arg config "$(sha "$SLO_ROOT/frozen/config.toml")" \
  --arg dataset "$(sha "$SLO_ROOT/frozen/slo-workload.toml")" \
  --arg arch "$(uname -m)" --arg model "$SLO_MODEL" \
  --arg deployed "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  '{schema_version: 1, release_candidate: $rc, source: {commit: $commit, dirty: false},
    environment_id: $env, deployment_mode: "single-node", os: "linux", arch: $arch,
    provider: "ollama", model: $model, starlings_image_id: $image,
    images: {ollama: $ollama, prometheus: $prometheus, alertmanager: $alertmanager},
    configuration_sha256: $config, dataset_sha256: $dataset,
    prometheus_retention: "40d", deployed_at: $deployed}' > "$SLO_ROOT/deployment.json"
chmod 0444 "$SLO_ROOT/deployment.json"
"$HERE/pin-check.sh"
echo "deployed $RC_TAG ($RC_COMMIT) as $ENVIRONMENT_ID; record: $SLO_ROOT/deployment.json"
