#!/usr/bin/env bash
# Dated key-rotation exercise on the exact RC image (#367).
#
#   key-rotation-drill.sh RC_COMMIT
#
# Boots a scratch server from starlings-slo:RC_COMMIT (built by deploy.sh)
# with a first generation of every key, takes and anchors a signed backup,
# rotates the TLS material live, then rotates the storage key, backup signing
# key, recovery anchor and server credential offline and boots again. After
# rotation it requires the boot, an armed gate (slo-load-driver
# enforcement-check), the new backup chain and the retained old one. Never
# touches the SLO deployment's own volumes. Optional:
#   PROVIDER_KEY_OLD_FILE / PROVIDER_KEY_NEW_FILE  provider API keys rotated at
#   the provider by the operator; only their digests are recorded.
# Writes $SLO_ROOT/evidence/key-rotation-exercise-<UTC date>.json.
set -euo pipefail

[ $# -eq 1 ] || { echo "usage: key-rotation-drill.sh RC_COMMIT" >&2; exit 2; }
readonly RC_COMMIT="$1"
readonly IMAGE="starlings-slo:$RC_COMMIT"
readonly SLO_ROOT="${SLO_ROOT:-/srv/starlings-slo}"
readonly DRILL="$(mktemp -d "${TMPDIR:-/tmp}/starlings-key-drill.XXXXXX")"
readonly SERVER=starlings-key-drill
trap 'docker rm -f "$SERVER" >/dev/null 2>&1 || true' EXIT
[ "$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$IMAGE")" = "$RC_COMMIT" ] \
  || { echo "key-rotation-drill.sh: $IMAGE is not labelled with $RC_COMMIT" >&2; exit 1; }

sha() { sha256sum "$1" | cut -d' ' -f1; }
offline() { docker run --rm -i -v "$DRILL:/drill" --entrypoint sh "$IMAGE" -euc "$1"; }
client() {  # client GENERATION TOKEN COMMAND...
  local generation="$1" token="$2"
  shift 2
  docker exec -e STARLINGS_ADDR=127.0.0.1:7777 -e STARLINGS_TLS_CA="/drill/tls/ca-$generation.pem" \
    -e STARLINGS_TLS_SERVER_NAME=localhost -e STARLINGS_SERVER_TOKEN="$token" "$SERVER" "$@"
}
tls_generation() {  # a CA and a server certificate for localhost
  local dir="$DRILL/tls" n="$1"
  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 30 \
    -subj "/CN=starlings-drill-ca-$n" -keyout "$dir/ca-$n.key" -out "$dir/ca-$n.pem" 2>/dev/null
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -subj /CN=localhost \
    -keyout "$dir/server-$n.key" -out "$dir/server-$n.csr" 2>/dev/null
  printf 'subjectAltName=DNS:localhost\n' > "$dir/san.ext"
  openssl x509 -req -in "$dir/server-$n.csr" -CA "$dir/ca-$n.pem" -CAkey "$dir/ca-$n.key" \
    -CAcreateserial -days 30 -extfile "$dir/san.ext" -out "$dir/server-$n.pem" 2>/dev/null
}
install_tls() {  # atomic replacement of the served certificate and key
  offline "cd /drill/tls && cp server-$1.pem .cert && mv .cert server.pem \
    && cp server-$1.key .key && mv .key server.key && date +%s%N > reload"
}
config_toml() {  # config_toml GENERATION [RETIRED_STORAGE_KEY]
  cat <<TOML
llm_provider = "local"
data_dir = "/drill/data"
setup_complete = true

[backup]
enabled = true
root = "/drill/backups"
interval_seconds = 86400
run_on_start = false
keep_latest = 10
max_age_seconds = 604800
signing_key_path = "/drill/keys/backup-$1.pk8"
signing_key_id = "drill-backup-$1"

[storage_encryption]
required = true
key_path = "/drill/keys/storage-$1.json"
TOML
  if [ -n "${2:-}" ]; then
    printf 'retired_key_paths = ["/drill/keys/storage-%s.json"]\n' "$2"
  fi
}
write_config() { config_toml "$@" | offline 'cat > /drill/config.toml'; }
start_server() {  # start_server TOKEN
  docker run -d --name "$SERVER" -v "$DRILL:/drill" \
    -e STARLINGS_SERVER_CONFIG=/drill/config.toml -e STARLINGS_SERVER_TOKEN="$1" \
    -e STARLINGS_SERVER_TLS_CERT=/drill/tls/server.pem -e STARLINGS_SERVER_TLS_KEY=/drill/tls/server.key \
    -e STARLINGS_SERVER_TLS_RELOAD_TRIGGER=/drill/tls/reload \
    "$IMAGE" starlings-server 127.0.0.1:7777 >/dev/null
  for _ in $(seq 1 60); do
    docker exec "$SERVER" nc -z 127.0.0.1 7777 2>/dev/null && return 0
    sleep 1
  done
  echo "key-rotation-drill.sh: the server did not boot" >&2
  docker logs "$SERVER" >&2
  return 1
}
check() { if "$@" >/dev/null 2>&1; then echo true; else echo false; fi; }
refused() { if "$@" >/dev/null 2>&1; then echo false; else echo true; fi; }

mkdir -p "$DRILL/tls" "$DRILL/data" "$DRILL/backups" "$DRILL/keys" "$DRILL/trust" "$DRILL/anchors"
touch "$DRILL/tls/reload"
tls_generation 1
tls_generation 2
cert_digest() { openssl x509 -in "$DRILL/tls/server-$1.pem" -outform der | sha256sum | cut -d' ' -f1; }
TLS_1="$(cert_digest 1)"
TLS_2="$(cert_digest 2)"
docker run --rm --user 0 -v "$DRILL:/drill" --entrypoint sh "$IMAGE" -c \
  'chown -R 10001:10001 /drill && chmod -R go-rwx /drill'
TOKEN_1="$(openssl rand -hex 32)"
TOKEN_2="$(openssl rand -hex 32)"
install_tls 1

# Generation 1.
offline 'starlingsctl storage-key-generate drill-storage-1 /drill/keys/storage-1.json >/dev/null
  starlingsctl backup-key-generate drill-backup-1 /drill/keys/backup-1.pk8 /drill/trust/backup-1.json >/dev/null'
write_config 1
start_server "$TOKEN_1"
boot_before="$(check client 1 "$TOKEN_1" slo-load-driver enforcement-check)"
client 1 "$TOKEN_1" starlingsctl backup-create /drill/backups gen-1 >/dev/null
offline 'starlingsctl backup-anchor-create /drill/backups/gen-1 /drill/trust/backup-1.json /drill/anchors/anchor-1.json --storage-key /drill/keys/storage-1.json >/dev/null'

# Live TLS rotation: the server reloads without a restart.
install_tls 2
tls_reloaded=false
for _ in $(seq 1 30); do
  if client 2 "$TOKEN_1" slo-load-driver enforcement-check >/dev/null 2>&1; then tls_reloaded=true; break; fi
  sleep 1
done
old_tls_refused="$(refused client 1 "$TOKEN_1" slo-load-driver enforcement-check)"
docker rm -f "$SERVER" >/dev/null

# Offline rotation of the storage key, backup signing key and credential.
offline 'starlingsctl storage-key-generate drill-storage-2 /drill/keys/storage-2.json >/dev/null
  starlingsctl storage-key-rotate /drill/data/starlings.db /drill/keys/storage-1.json /drill/keys/storage-2.json --confirm-offline >/dev/null
  starlingsctl backup-key-generate drill-backup-2 /drill/keys/backup-2.pk8 /drill/trust/backup-2.json >/dev/null'
write_config 2 1
start_server "$TOKEN_2"
boot_after="$(check client 2 "$TOKEN_2" slo-load-driver enforcement-check)"
enforcement="$(client 2 "$TOKEN_2" slo-load-driver enforcement-check 2>/dev/null || echo '{"passed": false}')"
old_token_refused="$(refused client 2 "$TOKEN_1" slo-load-driver enforcement-check)"
client 2 "$TOKEN_2" starlingsctl backup-create /drill/backups gen-2 >/dev/null
offline 'starlingsctl backup-anchor-create /drill/backups/gen-2 /drill/trust/backup-2.json /drill/anchors/anchor-2.json --storage-key /drill/keys/storage-2.json >/dev/null'
docker rm -f "$SERVER" >/dev/null
verify() { check offline "starlingsctl backup-verify /drill/backups/$1 --storage-key /drill/keys/storage-$2.json --require-signature /drill/trust/backup-$3.json --require-anchor /drill/anchors/anchor-$4.json"; }
new_chain="$(verify gen-2 2 2 2)"
old_chain="$(verify gen-1 1 1 1)"
new_backup_rejects_old_trust="$(refused offline 'starlingsctl backup-verify /drill/backups/gen-2 --storage-key /drill/keys/storage-2.json --require-signature /drill/trust/backup-1.json')"

# Digests only, read inside the image because the files belong to its user.
digests="$(offline 'cd /drill && sha256sum keys/storage-1.json keys/storage-2.json keys/backup-1.pk8 keys/backup-2.pk8 anchors/anchor-1.json anchors/anchor-2.json')"
digest() { printf '%s\n' "$digests" | awk -v file="$1" '$2 == file { print $1 }'; }
provider='{"status": "operator_step_required"}'
if [ -n "${PROVIDER_KEY_OLD_FILE:-}" ] && [ -n "${PROVIDER_KEY_NEW_FILE:-}" ]; then
  provider="$(jq -n --arg before "$(sha "$PROVIDER_KEY_OLD_FILE")" --arg after "$(sha "$PROVIDER_KEY_NEW_FILE")" \
    '{status: "operator_verified", before_sha256: $before, after_sha256: $after}')"
fi

date_utc="$(date -u +%Y-%m-%d)"
install -d -m 0750 "$SLO_ROOT/evidence"
jq -n \
  --arg commit "$RC_COMMIT" --arg at "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg s1 "$(digest keys/storage-1.json)" --arg s2 "$(digest keys/storage-2.json)" \
  --arg b1 "$(digest keys/backup-1.pk8)" --arg b2 "$(digest keys/backup-2.pk8)" \
  --arg a1 "$(digest anchors/anchor-1.json)" --arg a2 "$(digest anchors/anchor-2.json)" \
  --arg t1 "$TLS_1" --arg t2 "$TLS_2" \
  --arg k1 "$(printf %s "$TOKEN_1" | sha256sum | cut -d' ' -f1)" \
  --arg k2 "$(printf %s "$TOKEN_2" | sha256sum | cut -d' ' -f1)" \
  --argjson boot_before "$boot_before" --argjson boot_after "$boot_after" \
  --argjson enforcement "$enforcement" --argjson tls_reloaded "$tls_reloaded" \
  --argjson old_tls_refused "$old_tls_refused" --argjson old_token_refused "$old_token_refused" \
  --argjson new_chain "$new_chain" --argjson old_chain "$old_chain" \
  --argjson rejects_old_trust "$new_backup_rejects_old_trust" --argjson provider "$provider" \
  '{schema_version: 1, exercise: "key-rotation", completed_at: $at,
    source: {commit: $commit, dirty: false},
    key_classes: {
      "storage-encryption-key": {before_sha256: $s1, after_sha256: $s2},
      "backup-signing-key": {before_sha256: $b1, after_sha256: $b2},
      "backup-recovery-anchor": {before_sha256: $a1, after_sha256: $a2},
      "server-tls": {before_sha256: $t1, after_sha256: $t2},
      "server-credential": {before_sha256: $k1, after_sha256: $k2},
      "provider-credential": $provider},
    checks: {boot_before_rotation: $boot_before, tls_live_reload: $tls_reloaded,
      old_tls_refused: $old_tls_refused, boot_after_rotation: $boot_after,
      enforcement_after_rotation: $enforcement.passed, old_credential_refused: $old_token_refused,
      new_backup_chain_verifies: $new_chain, old_backup_chain_verifies: $old_chain,
      new_backup_rejects_old_trust: $rejects_old_trust},
    enforcement: $enforcement}
   | .passed = (.checks | all(.[]; . == true))' \
  > "$SLO_ROOT/evidence/key-rotation-exercise-$date_utc.json"
jq -e .passed "$SLO_ROOT/evidence/key-rotation-exercise-$date_utc.json" >/dev/null \
  || { echo "key-rotation exercise failed; see $SLO_ROOT/evidence/key-rotation-exercise-$date_utc.json" >&2; exit 1; }
echo "key-rotation exercise passed: $SLO_ROOT/evidence/key-rotation-exercise-$date_utc.json"
offline 'rm -rf /drill/*' && rmdir "$DRILL"
