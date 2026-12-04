#!/usr/bin/env bash
# AgentRouter (:3081) の転送。ファイル名は旧称（LAN forward）だが、
# 現在は tailnet からの到達だけを許可する。
#
# 既定の bind 先は tailscale0 の IPv4 アドレス。tailscale が停止している、
# tailscale0 が無い、IPv4 が無い、のいずれかなら転送を開始せず終了する
# （fail-closed）。やむを得ず別アドレスへ出す場合は
# DSH_LAN_FORWARD_3081_BIND で明示的に上書きする。
set -euo pipefail

port=3081
iface="tailscale0"
bind_ip="${DSH_LAN_FORWARD_3081_BIND:-}"

if [[ -z "${bind_ip}" ]]; then
	if ! command -v tailscale >/dev/null 2>&1; then
		echo "dsh-lan-forward-3081: tailscale command not found; refusing to start" >&2
		exit 1
	fi
	if ! ip link show dev "${iface}" >/dev/null 2>&1; then
		echo "dsh-lan-forward-3081: ${iface} is not available; refusing to start" >&2
		exit 1
	fi
	if ! tailscale status >/dev/null 2>&1; then
		echo "dsh-lan-forward-3081: tailscale is not running; refusing to start" >&2
		exit 1
	fi
	bind_ip="$(ip -4 -o addr show dev "${iface}" scope global 2>/dev/null | awk '{print $4}' | cut -d/ -f1 | head -1)"
	if [[ -z "${bind_ip}" ]]; then
		echo "dsh-lan-forward-3081: no IPv4 address on ${iface}; refusing to start" >&2
		exit 1
	fi
else
	echo "dsh-lan-forward-3081: using explicit bind address from DSH_LAN_FORWARD_3081_BIND" >&2
fi

exec /usr/bin/socat "TCP4-LISTEN:${port},bind=${bind_ip},fork,reuseaddr" "TCP4:127.0.0.1:${port}"
