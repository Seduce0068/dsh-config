#!/usr/bin/env bash
# 日常点検レポート。読み取りのみ。結果を docs/health.log に追記する。
set -uo pipefail
root="<home>/document/deepseek-harness/default-workspace/passkey-gateway"
log="$root/docs/health.log"
H="<host>.<tailnet>"

warn=0; fail=0
line()  { printf '  %-42s %s\n' "$1" "$2"; }
ok()    { line "$1" "OK ($2)"; }
wrn()   { line "$1" "WARN ($2)"; warn=$((warn+1)); }
ng()    { line "$1" "FAIL ($2)"; fail=$((fail+1)); }
code()  { curl -q --noproxy '*' -s -o /dev/null -w '%{http_code}' --max-time 4 "$1" 2>/dev/null || echo 000; }
codeh() { curl -q --noproxy '*' -s -o /dev/null -w '%{http_code}' --max-time 4 -H "Host: $2" "$1" 2>/dev/null || echo 000; }

report="$(mktemp)"
trap 'rm -f "$report"' EXIT
{
	printf '\n===== %s =====\n' "$(date -Is)"
	# ゲート
	for p in 14180 14181 14182; do
		c=$(code "http://127.0.0.1:$p/ping")
		if [ "$c" = 200 ]; then ok "gate ping :$p" "$c"; else ng "gate ping :$p" "$c"; fi
	done
	# 入口
	for pair in "https://$H/|302" "https://$H:8445/|302" "https://$H:8443/.well-known/openid-configuration|200"; do
		u="${pair%|*}"; want="${pair#*|}"; c=$(code "$u")
		if [ "$c" = "$want" ]; then ok "entry $(printf '%s' "$u" | sed "s|https://$H||")" "$c"; else ng "entry $u" "$c"; fi
	done
	c=$(codeh "http://127.0.0.1:14443/setup" "$H")
	if [ "$c" = 404 ]; then ok "setup blocked" "$c"; else wrn "setup status" "$c"; fi
	# 旧 /agent は :8445 へ 308 リダイレクト（ブックマーク互換）
	lc=$(codeh "http://127.0.0.1:18890/agent/" "$H")
	if [ "$lc" = 308 ]; then ok "legacy /agent redirect" "$lc"; else wrn "legacy /agent redirect" "$lc"; fi
	# ホスト検証
	for p in 18888 18889 18890; do
		c=$(codeh "http://127.0.0.1:$p/" "attacker.invalid")
		if [ "$c" = 400 ]; then ok "host check :$p" "$c"; else ng "host check :$p" "$c"; fi
	done
	# opencode 遮断
	if sudo -n /usr/local/sbin/dsh-root-helper check-block 2>/dev/null; then ok "opencode tailnet block" "rule"; else wrn "opencode tailnet block" "missing"; fi
	if ss -lntH '( sport = :49374 )' 2>/dev/null | grep -q '127.0.0.1:49374'; then
		ok "opencode bind" "loopback"
	elif ! ss -lntH '( sport = :49374 )' 2>/dev/null | grep -q ':49374'; then
		ok "opencode bind" "stopped"
	else
		wrn "opencode bind" "not loopback"
	fi
	# Serve
	n=$(tailscale serve status --json 2>/dev/null | python3 -c 'import json,sys;print(len(json.load(sys.stdin).get("Web",{})))' 2>/dev/null || echo 0)
	if [ "$n" = 3 ]; then ok "serve mappings" "$n"; else wrn "serve mappings" "$n"; fi
	# 証明書
	cert="<home>/.dsh/certs/cert.pem"
	if [ -f "$cert" ]; then
		end=$(openssl x509 -in "$cert" -noout -enddate 2>/dev/null | cut -d= -f2)
		days=$(( ( $(date -d "$end" +%s 2>/dev/null || echo 0) - $(date +%s) ) / 86400 ))
		if [ "$days" -gt 30 ]; then ok "tls cert expiry" "${days}d"; else wrn "tls cert expiry" "${days}d"; fi
	else wrn "tls cert expiry" "missing"; fi
	# ディスク/メモリ
	use=$(df --output=pcent / | tail -n1 | tr -dc '0-9')
	if [ "$use" -lt 90 ]; then ok "root disk used" "${use}%"; else wrn "root disk used" "${use}%"; fi
	mem=$(free | awk '/^Mem:/{printf "%d", $3/$2*100}')
	if [ "$mem" -lt 90 ]; then ok "memory used" "${mem}%"; else wrn "memory used" "${mem}%"; fi
	# バックアップ
	last=$(grep -h 'OK:' "$root/docs/backup-offsite.log" 2>/dev/null | tail -n1 | cut -d' ' -f1)
	if [ -n "$last" ]; then
		age=$(( ( $(date +%s) - $(date -d "$last" +%s) ) / 86400 ))
		if [ "$age" -le 8 ]; then ok "last offsite backup" "${age}d ago"; else wrn "last offsite backup" "${age}d ago"; fi
	else wrn "last offsite backup" "none"; fi
	# Timeshift
	if mountpoint -q /mnt/timeshift 2>/dev/null; then
		tu=$(df --output=pcent /mnt/timeshift | tail -n1 | tr -dc '0-9')
		if [ "$tu" -lt 90 ]; then ok "timeshift disk used" "${tu}%"; else wrn "timeshift disk used" "${tu}%"; fi
		latest=$(find /mnt/timeshift/timeshift/snapshots -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort | tail -n1)
		if [ -n "$latest" ]; then
			hd=$(date -d "@$(stat -c %Y "$latest")" +%Y-%m-%d 2>/dev/null)
			age=$(( ( $(date +%s) - $(stat -c %Y "$latest") ) / 86400 ))
			if [ "$age" -le 15 ]; then ok "timeshift snapshot" "${hd} (${age}d)"; else wrn "timeshift snapshot" "${hd} (${age}d)"; fi
		else wrn "timeshift snapshot" "none"; fi
	else wrn "timeshift mount" "not mounted"; fi

	# 再起動待ち
	if [ -f /var/run/reboot-required ]; then wrn "reboot required" "pending"; else ok "reboot required" "no"; fi
	# 失敗unit
	fu=$(systemctl --failed --no-legend 2>/dev/null | wc -l)
	if [ "$fu" -eq 0 ]; then ok "failed system units" "$fu"; else wrn "failed system units" "$fu"; fi
} >"$report" 2>&1

cat "$report"
{
	printf 'SUMMARY: warn=%d fail=%d\n' "$warn" "$fail"
} >>"$report"
mkdir -p "$(dirname "$log")"
# ローテーション（最大512KB）
if [ -f "$log" ] && [ "$(stat -c %s "$log")" -gt 524288 ]; then
	if log_tmp="$(mktemp "${log}.tmp.XXXXXX")"; then
		if tail -n 300 "$log" >"$log_tmp"; then mv -f "$log_tmp" "$log"; else rm -f "$log_tmp"; fi
	fi
fi
cat "$report" >>"$log"
rm -f "$report"

[ "$fail" -eq 0 ] && exit 0 || exit 1
