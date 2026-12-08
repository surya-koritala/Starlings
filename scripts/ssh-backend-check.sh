#!/usr/bin/env bash
# Start a throwaway sshd in a container on this machine, run the SSH run
# backend tests against it, then remove it. Needs docker, ssh-keygen and
# ssh-keyscan; the container listens on 127.0.0.1 only.
set -euo pipefail
name=starlings-sshd-$$
dir=$(mktemp -d)
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$dir"' EXIT
ssh-keygen -q -t ed25519 -N '' -f "$dir/id"
docker run -d --name "$name" -p 127.0.0.1::22 -v "$dir/id.pub:/authorized_keys:ro" alpine:3.20 sh -c '
  apk add --no-cache openssh >/dev/null && ssh-keygen -A >/dev/null &&
  adduser -D agent && sed -i "s/^agent:!/agent:*/" /etc/shadow &&
  install -d -o agent -m 700 /home/agent/.ssh /home/agent/work &&
  install -o agent -m 600 /authorized_keys /home/agent/.ssh/authorized_keys &&
  echo remote-host > /etc/starlings-remote-marker &&
  exec /usr/sbin/sshd -D -e' >/dev/null
port=$(docker port "$name" 22/tcp | head -1 | sed 's/.*://')
for _ in $(seq 60); do
  ssh-keyscan -p "$port" 127.0.0.1 >"$dir/known_hosts" 2>/dev/null && [ -s "$dir/known_hosts" ] && break
  sleep 1
done
STARLINGS_TEST_SSH_PORT=$port STARLINGS_TEST_SSH_USER=agent STARLINGS_TEST_SSH_KEY=$dir/id \
STARLINGS_TEST_SSH_KNOWN_HOSTS=$dir/known_hosts STARLINGS_TEST_SSH_DIR=/home/agent/work \
  cargo test -p integration-tests --lib ssh_backend -- --nocapture "$@"
