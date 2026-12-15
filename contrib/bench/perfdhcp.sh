#!/bin/sh
# Benchmarks gerty with Kea's perfdhcp inside a throwaway network namespace (no root needed).
# usage: contrib/bench/perfdhcp.sh [rate] [clients] [seconds]
set -eu

RATE=${1:-5000}
CLIENTS=${2:-60000}
SECONDS_=${3:-10}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${GERTY:-$ROOT/target/release/gerty}
PERFDHCP=${PERFDHCP:-perfdhcp}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

cat > "$WORK/config.toml" <<CONF
[node]
name = "bench"
role = "primary"
interfaces = ["lo"]
web_listen = "127.0.0.1:18070"
dns_listen = []
ntp_listen = []
state_dir = "$WORK/state"

[admin]
password = "bench"

[dhcp]
lease_secs = 86400
[[dhcp.subnets]]
cidr = "10.0.0.0/16"
pool_start = "10.0.1.0"
pool_end = "10.0.255.254"
CONF

# perfdhcp acts as a relay (giaddr 10.0.0.1) on a non-standard port so it can share
# the host with the server; gerty answers relays on their source port.
unshare -rn sh -c "
  ip link set lo up
  ip addr add 10.0.0.2/16 dev lo
  ip addr add 10.0.0.1/16 dev lo
  RUST_LOG=warn '$BIN' -c '$WORK/config.toml' &
  SERVER=\$!
  sleep 1
  '$PERFDHCP' -4 -l 10.0.0.1 -L 1067 -r $RATE -R $CLIENTS -p $SECONDS_ 10.0.0.2
  kill \$SERVER
"
