#!/bin/bash
# remote_check.sh WORKTREE [COMMAND]: copy a worktree to the AWS build box and run the checks there.
# Default command: cargo fmt --check, clippy -D warnings, workspace tests (the CI set).
set -euo pipefail
W=$(cd "$1" && pwd); NAME=$(basename "$W"); shift || true
CMD=${*:-"cargo fmt --all -- --check && RUSTDOCFLAGS=\"-D warnings\" cargo doc --workspace --exclude tauri-app --no-deps --locked && cargo clippy --workspace --exclude tauri-app --all-targets -- -D warnings && cargo test --workspace --exclude tauri-app --locked --no-fail-fast"}
export AWS_PROFILE=${STARLINGS_AWS_PROFILE:-glyd} AWS_DEFAULT_REGION=${STARLINGS_AWS_REGION:-us-east-1}
IP=$(aws ec2 describe-instances --filters Name=tag:Project,Values=starlings-ci Name=tag:Role,Values=build \
  Name=instance-state-name,Values=running --query 'Reservations[0].Instances[0].PublicIpAddress' --output text)
KEY=${STARLINGS_CI_SSH_KEY:-$HOME/.ssh/glyd-lambda}
SSH="ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new -o ConnectTimeout=10 -i $KEY"
# The box stops itself after 30 idle minutes; start it again on demand.
if [ -z "$IP" ] || [ "$IP" = None ]; then
  python3 "$(dirname "$0")/ci_hosts.py" start build >&2
  until IP=$(aws ec2 describe-instances --filters Name=tag:Project,Values=starlings-ci Name=tag:Role,Values=build \
      Name=instance-state-name,Values=running --query 'Reservations[0].Instances[0].PublicIpAddress' --output text) \
      && [ -n "$IP" ] && [ "$IP" != None ] && $SSH "ubuntu@$IP" true 2>/dev/null; do sleep 10; done
  python3 "$(dirname "$0")/ci_hosts.py" guard build >&2
fi
# One run per worktree name at a time: a second run would replace the tree and test binaries mid-run.
LOCK="w/.$NAME.lock"
until $SSH "ubuntu@$IP" "mkdir -p w && mkdir $LOCK" 2>/dev/null; do sleep 10; done
trap '$SSH "ubuntu@$IP" "rmdir $LOCK" 2>/dev/null' EXIT
rsync -rlpDz --checksum --delete --exclude target/ --exclude node_modules/ --rsync-path="mkdir -p w/$NAME && rsync" -e "$SSH" "$W/" "ubuntu@$IP:w/$NAME/"
$SSH "ubuntu@$IP" "cd w/$NAME && export CARGO_TARGET_DIR=\$HOME/target-$NAME CARGO_TERM_COLOR=never && source \$HOME/.cargo/env && $CMD"
