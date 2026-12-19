#!/usr/bin/env bash
# オフディスク・バックアップ（外付け ext4 ディスクへ）。
# - ディスクが無い場合は安全にスキップ（exit 0）
# - 既存データには書き込まず、新しいディレクトリへ追加のみ
# - Pocket ID DB は無停止の整合スナップショット
# - 書き込み後にハッシュ検証、古い世代は最大10件まで保持（root-helper の KEEP で管理）
set -uo pipefail

root="<workdir>/passkey-gateway"
log="$root/docs/backup-offsite.log"
mnt="/mnt/timeshift"
uuid="<disk-uuid>"   # <diskpart> ext4 <label>

log_line() { printf '%s %s\n' "$(date -Is)" "$*" >>"$log"; }
cleanup() { sudo -n /usr/local/sbin/dsh-root-helper umount-disk >/dev/null 2>&1 || true; rmdir "$mnt" 2>/dev/null || true; }
trap cleanup EXIT

# 対象ディスクが存在するか（USB未接続なら静かにスキップ）
if [ ! -e "/dev/disk/by-uuid/$uuid" ]; then
	log_line "SKIP: backup disk not present"
	exit 0
fi

mkdir -p "$root/backup"
if ! stage="$(mktemp -d "$root/backup/.stage.XXXXXX")" || [ -z "$stage" ]; then
	log_line "FAIL: mktemp stage"
	exit 1
fi
trap 'rm -rf "$stage"; cleanup' EXIT
chmod 700 "$stage"
ts="$(date +%Y%m%d-%H%M%S)"
name="auto-$ts"

# 1. Pocket ID DB の整合スナップショット（無停止）
if ! python3 - "$root/register/data/pocket-id.db" "$stage/pocket-id.db" <<'PY'
import os, sqlite3, sys, urllib.parse
src_path, dst_path = sys.argv[1], sys.argv[2]
if not os.path.isfile(src_path) or os.path.getsize(src_path) == 0:
    sys.exit(1)
uri = f"file:{urllib.parse.quote(os.path.abspath(src_path), safe='/')}?mode=ro"
src = sqlite3.connect(uri, uri=True)
dst = sqlite3.connect(dst_path)
try:
    with dst:
        src.backup(dst)
finally:
    dst.close()
    src.close()
PY
then
	log_line "FAIL: db backup"
	exit 1
fi
if ! python3 - "$stage/pocket-id.db" <<'PY'
import os, sqlite3, sys, urllib.parse
db_path = sys.argv[1]
if not os.path.isfile(db_path) or os.path.getsize(db_path) == 0:
    sys.exit(1)
uri = f"file:{urllib.parse.quote(os.path.abspath(db_path), safe='/')}?mode=ro"
con = sqlite3.connect(uri, uri=True)
try:
    ok = con.execute("pragma integrity_check").fetchone()[0]
finally:
    con.close()
sys.exit(0 if ok == "ok" else 1)
PY
then
	log_line "FAIL: db integrity"
	exit 1
fi

# 1b. sudoers方針を先に退避（tarに含めるため）

# 1c. 個人リポジトリ（未コミット作業を含む。ビルド生成物は除外）
# 対象は <private-dir> 配下の個人リポジトリとし、個別パスは設定例に列挙しない。
tar -C / -czf "$stage/repos.tar.gz" \
	--warning=no-file-changed \
	--exclude='*/node_modules' --exclude='*/target' --exclude='*/dist' \
	--exclude='*/.cache' --exclude='*/.next' --exclude='*/__pycache__' \
	--exclude='*/venv' --exclude='*/.venv' --exclude='*/.serena/cache' \
	--exclude='home/testuser/.config/opencode/opencode.jsonc*' \
	--exclude='home/testuser/.config/opencode/dsh.env' \
	--exclude='home/testuser/.config/opencode/<secret-file>' \
	--exclude='*/browser-session' --exclude='*/browser-session/*' \
	--exclude='*.env*' \
	--exclude='*.key' --exclude='*.pem' --exclude='*.p12' \
	--exclude='id_rsa*' --exclude='*credentials*' \
	"home/testuser/.config/opencode" \
	"<private-dir>" \
	"home/testuser/knowledge" \
	"home/testuser/.agents/skills" \
	"home/testuser/.openclaw/workspace" \
	"home/testuser/.codex/memories" \
	2>/dev/null || true
if ! sudo -n /usr/local/sbin/dsh-root-helper collect-sudoers "$stage"; then
	echo "collect-sudoers failed; sudoers will NOT be backed up" >&2
	exit 1
fi

# 2. 設定とDSHデータのアーカイブ
config_candidates=(
	"home/testuser/.config/systemd/user/dsh-passkey-stack.service"
	"home/testuser/.config/systemd/user/dsh-web.service"
	"home/testuser/.config/systemd/user/dsh-web-agentrouter.service"
	"home/testuser/.config/systemd/user/dsh-backup-offsite.service"
	"home/testuser/.config/systemd/user/dsh-backup-offsite.timer"
	"home/testuser/.config/systemd/user/dsh-passkey-watchdog.service"
	"home/testuser/.config/systemd/user/dsh-passkey-watchdog.timer"
	"home/testuser/.config/systemd/user/dsh-health-report.service"
	"home/testuser/.config/systemd/user/dsh-health-report.timer"
	"home/testuser/.config/systemd/user/dsh-github-inventory.service"
	"home/testuser/.config/systemd/user/dsh-github-inventory.timer"
	"home/testuser/.config/systemd/user/dsh-backup-verify.service"
	"home/testuser/.config/systemd/user/dsh-backup-verify.timer"
	"home/testuser/.config/systemd/user/dsh-security-scan.service"
	"home/testuser/.config/systemd/user/dsh-security-scan.timer"
	"home/testuser/.config/systemd/user/dsh-advisory-check.service"
	"home/testuser/.config/systemd/user/dsh-advisory-check.timer"
	"etc/systemd/system/block-tailnet-opencode.service"
	"usr/local/sbin/block-tailnet-opencode.sh"
	"etc/systemd/system/dsh-passkey-stack.service"
	"etc/systemd/system/system-all-update-boot.service.d/override.conf"
	"usr/local/sbin/system-all-update-wait.sh"
	"usr/local/sbin/dsh-root-helper"
	"<workdir>/passkey-gateway/trial"
	"<workdir>/passkey-gateway/register"
	"<workdir>/passkey-gateway/login-entry"
	"<workdir>/passkey-gateway/scripts"
	"<workdir>/AGENTS.md"
	"<workdir>/passkey-gateway/docs"
	"home/testuser/.dsh"
	"home/testuser/.dsh-agentrouter/sessions"
	"home/testuser/.dsh-agentrouter/storages"
	"home/testuser/.dsh-agentrouter/profiles"
	"home/testuser/.dsh-agentrouter/<profile>"
)
config_paths=()
for p in "${config_candidates[@]}"; do
	[ -e "/$p" ] && config_paths+=("$p")
done
tar -C / -czf "$stage/config.tar.gz" \
	--warning=no-file-changed \
	--exclude='home/testuser/.dsh/.credentials.yaml' \
	--exclude='home/testuser/.dsh/certs' \
	--exclude='*/.dsh/certs/*' \
	--exclude='*.env*' --exclude='*.key' --exclude='*.pem' --exclude='*.p12' \
	--exclude='*credentials*' \
	--exclude='*pocket-id.db-*' --exclude='*pocket-id.db.bak-*' \
	--exclude='*/node_modules' \
	"${config_paths[@]}" \
	-C "$stage" sudoers.d \
	2>/dev/null || true

# 3. 状態記録
{
	tailscale serve status 2>&1 || true
	echo '--- ufw ---'
	sudo -n /usr/local/sbin/dsh-root-helper ufw-status 2>&1 || true
	echo '--- listeners ---'
	ss -lntp 2>&1 || true
	echo '--- containers ---'
	docker ps --format '{{.Names}}\t{{.Image}}\t{{.Status}}' 2>&1 || true
} >"$stage/state.txt" 2>&1

cat >"$stage/README-RESTORE.txt" <<'EOF'
DSH 自動バックアップ（秘密・会話履歴を含む）
- config.tar.gz : ゲート設定（env含む）、systemd unit、DSHホーム（~/.dsh, agentrouterのsessions/storages/profiles）
- pocket-id.db  : Pocket ID の整合スナップショット（ENCRYPTION_KEY 必須）
- repos.tar.gz  : 個人リポジトリ＋指示/秘密設定（dsh.env, .env等を含む。要物理保護）
- state.txt     : Serve / UFW / 待受 / コンテナの記録
復元: 展開 → DB配置（同キー） → systemctl --user daemon-reload → restart dsh-passkey-stack
注意: 共有・アップロード禁止。ディスクを物理的に保護すること。
EOF

if ! ( cd "$stage" && sha256sum config.tar.gz repos.tar.gz pocket-id.db state.txt README-RESTORE.txt >SHA256SUMS ); then
	log_line "FAIL: sha256sum"
	exit 1
fi
chmod -R go-rwx "$stage"

# 4-5. 書き込みと検証（root-helper に固定操作を委譲）
if ! sudo -n /usr/local/sbin/dsh-root-helper publish-backup "$stage" "$name"; then
	log_line "FAIL: publish-backup $name"
	exit 1
fi
log_line "OK: $name ($(du -sh "$stage" | cut -f1)) verified"

# 6. 世代管理は root-helper の publish-backup 内で実施
