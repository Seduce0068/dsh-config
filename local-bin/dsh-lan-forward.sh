#!/usr/bin/env bash
set -euo pipefail

iface="enp4s0"
ip="$(ip -4 -o addr show dev "${iface}" scope global 2>/dev/null | awk 'NR == 1 { sub(/\/.*/, "", $4); ip = $4 } END { if (ip != "") print ip }')"

if [[ -z "${ip}" ]]; then
	echo "dsh-lan-forward: no global IPv4 address on ${iface}" >&2
	exit 1
fi

exec /usr/bin/socat "TCP4-LISTEN:3080,bind=${ip},fork,reuseaddr" TCP4:127.0.0.1:3080
