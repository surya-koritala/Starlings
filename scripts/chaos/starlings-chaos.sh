#!/usr/bin/env bash
# Host-side fault injector for the cluster chaos harness (tests/src/cluster_chaos.rs).
# Installed as /usr/local/bin/starlings-chaos and run as root over SSH:
#   starlings-chaos kill | restart | block-from IP | block-to IP | delay MS JITTER_MS
#                   | clock SECONDS | heal | status
# Partitions drop Raft traffic (tcp/RAFT_PORT) with iptables; latency uses tc netem
# on the same port; clock offsets stop NTP and step the system clock; heal undoes all.
set -euo pipefail

RAFT_PORT=${STARLINGS_CHAOS_RAFT_PORT:-8788}
SERVICE=${STARLINGS_CHAOS_SERVICE:-starlings-server}
IFACE=${STARLINGS_CHAOS_IFACE:-$(ip route show default | awk '{print $5; exit}')}
STATE=/run/starlings-chaos
mkdir -p "$STATE"

chains() {
  for chain in STARLINGS_CHAOS_IN STARLINGS_CHAOS_OUT; do
    iptables -N "$chain" 2>/dev/null || true
  done
  iptables -C INPUT -j STARLINGS_CHAOS_IN 2>/dev/null || iptables -I INPUT -j STARLINGS_CHAOS_IN
  iptables -C OUTPUT -j STARLINGS_CHAOS_OUT 2>/dev/null || iptables -I OUTPUT -j STARLINGS_CHAOS_OUT
}

clock_reset() {
  if [ -f "$STATE/clock" ]; then
    date -s "@$(( $(date +%s) - $(cat "$STATE/clock") ))" >/dev/null
    rm -f "$STATE/clock"
  fi
  timedatectl set-ntp true 2>/dev/null || true
}

case "${1:-}" in
  kill) systemctl kill --signal=SIGKILL "$SERVICE" || true ;;
  restart) systemctl kill --signal=SIGKILL "$SERVICE" || true; systemctl restart "$SERVICE" ;;
  block-from)  # drop Raft connections arriving from a peer
    chains; iptables -A STARLINGS_CHAOS_IN -s "$2" -p tcp --dport "$RAFT_PORT" -j DROP ;;
  block-to)    # drop Raft connections this host opens to a peer
    chains; iptables -A STARLINGS_CHAOS_OUT -d "$2" -p tcp --dport "$RAFT_PORT" -j DROP ;;
  delay)
    tc qdisc replace dev "$IFACE" root handle 1: prio
    tc qdisc replace dev "$IFACE" parent 1:3 handle 30: netem delay "${2}ms" "${3}ms"
    tc filter replace dev "$IFACE" protocol ip parent 1:0 prio 3 u32 \
      match ip dport "$RAFT_PORT" 0xffff flowid 1:3
    tc filter replace dev "$IFACE" protocol ip parent 1:0 prio 4 u32 \
      match ip sport "$RAFT_PORT" 0xffff flowid 1:3 ;;
  clock)
    clock_reset
    timedatectl set-ntp false 2>/dev/null || true
    date -s "@$(( $(date +%s) + $2 ))" >/dev/null
    echo "$2" > "$STATE/clock" ;;
  heal)
    iptables -F STARLINGS_CHAOS_IN 2>/dev/null || true
    iptables -F STARLINGS_CHAOS_OUT 2>/dev/null || true
    tc qdisc del dev "$IFACE" root 2>/dev/null || true
    clock_reset ;;
  status)
    iptables -S STARLINGS_CHAOS_IN 2>/dev/null || true
    iptables -S STARLINGS_CHAOS_OUT 2>/dev/null || true
    tc qdisc show dev "$IFACE"
    date -u +%FT%TZ
    systemctl is-active "$SERVICE" || true ;;
  *) echo "usage: starlings-chaos kill|restart|block-from IP|block-to IP|delay MS JITTER|clock SECONDS|heal|status" >&2; exit 2 ;;
esac
