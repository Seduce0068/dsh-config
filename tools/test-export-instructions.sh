#!/usr/bin/env bash
# Tests for export-instructions.sh（--apply 時の秘密スキャン）。
# Run: bash test-export-instructions.sh
# Overrides: EXPORT_SH=/path/to/export-instructions.sh (default: alongside this script)
set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
EXPORT_SH="${EXPORT_SH:-$SCRIPT_DIR/export-instructions.sh}"
WORK="$(mktemp -d)"
PASS=0
FAIL=0
OUT=""
RC=0

cleanup_work() { rm -rf "$WORK"; }
trap cleanup_work EXIT

check() { # name command...
  local name=$1
  shift
  if "$@" >/dev/null 2>&1; then
    PASS=$((PASS + 1))
    printf 'ok   - %s\n' "$name"
  else
    FAIL=$((FAIL + 1))
    printf 'FAIL - %s\n' "$name"
  fi
}

# 一時リポジトリを用意する。repo はスクリプト自身の位置から決まるため、
# export-instructions.sh を tools/ へコピーし、instructions/AGENTS を作る。
setup_repo() { # dir
  local dir=$1
  mkdir -p "$dir/repo/tools" "$dir/repo/instructions/AGENTS" "$dir/home/.config/opencode"
  cp "$EXPORT_SH" "$dir/repo/tools/export-instructions.sh"
  cp "$SCRIPT_DIR/check-agents-sync.sh" "$dir/repo/tools/check-agents-sync.sh"
}

# ダミー秘密。ソースに完全な形を残さないよう実行時に連結する。
dummy_secret() { printf 'ghp_%s' 'A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8'; }

# 512 KiB を超えるファイルを作る。第 2 引数があれば末尾に 1 行追記する。
write_large_file() { # path [needle]
  local path=$1
  local needle=${2:-}
  head -c 600000 /dev/zero | tr '\0' 'a' > "$path"
  if [ -n "$needle" ]; then
    printf '%s\n' "$needle" >> "$path"
  fi
}

run_export() { # dir
  local dir=$1
  OUT="$(HOME="$dir/home" bash "$dir/repo/tools/export-instructions.sh" --apply 2>&1)"
  RC=$?
}

echo "== 1. 512 KiB 未満の秘密は従来どおり検出する =="
D="$WORK/small-secret"
setup_repo "$D"
printf '%s\n' "$(dummy_secret)" > "$D/home/.config/opencode/AGENTS.md"
run_export "$D"
check "exit code is 2 (got $RC)" test "$RC" -eq 2
check "hit count is 1" grep -q 'secret/private hits: 1' <<<"$OUT"
check "hit names the file" grep -q 'config-opencode-AGENTS.md:github-token' <<<"$OUT"

echo "== 2. 512 KiB 超のファイル内の秘密も検出する =="
D="$WORK/large-secret"
setup_repo "$D"
write_large_file "$D/home/.config/opencode/AGENTS.md" "$(dummy_secret)"
check "file is larger than 512 KiB" test "$(wc -c < "$D/home/.config/opencode/AGENTS.md")" -gt 524288
run_export "$D"
check "exit code is 2 (got $RC)" test "$RC" -eq 2
check "hit count is 1" grep -q 'secret/private hits: 1' <<<"$OUT"
check "hit names the large file" grep -q 'config-opencode-AGENTS.md:github-token' <<<"$OUT"

echo "== 3. 512 KiB 超の無害なテキストは誤検出しない =="
D="$WORK/large-clean"
setup_repo "$D"
write_large_file "$D/home/.config/opencode/AGENTS.md"
run_export "$D"
check "exit code is 0 (got $RC)" test "$RC" -eq 0
check "hit count is 0" grep -q 'secret/private hits: 0' <<<"$OUT"

echo "== 4. 512 KiB 超のバイナリは誤検出しない =="
D="$WORK/large-binary"
setup_repo "$D"
head -c 600000 /dev/zero | tr '\0' '\377' > "$D/home/.config/opencode/AGENTS.md"
run_export "$D"
check "exit code is 0 (got $RC)" test "$RC" -eq 0
check "hit count is 0" grep -q 'secret/private hits: 0' <<<"$OUT"

write_sync_manifest() { # dir
  local dir=$1
  python3 - "$dir/repo" <<'PY'
import hashlib
import json
import pathlib
import sys

repo = pathlib.Path(sys.argv[1])
mirror = repo / "instructions/AGENTS/agents-AGENTS.md"
manifest = {
    "canonical_repo": "<private-repo>",
    "canonical_path": "AGENTS.md",
    "public_template": "Seduce0068/agents-template",
    "mirror_path": "instructions/AGENTS/agents-AGENTS.md",
    "source_sha256": hashlib.sha256(b"old canonical source\n").hexdigest(),
    "mirror_sha256": hashlib.sha256(mirror.read_bytes()).hexdigest(),
    "synced_at": "2000-01-01T00:00:00+00:00",
    "sanitized_replacements": ["<private-notes-repo>", "<private-hub-repo>"],
    "max_age_days_warn": 30,
}
path = repo / "instructions/AGENTS/agents-AGENTS.sync.json"
path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
PY
}

check_manifest_updated() { # dir
  python3 - "$1" <<'PY'
import hashlib
import json
import pathlib
import sys

work = pathlib.Path(sys.argv[1])
repo = work / "repo"
manifest = json.loads(
    (repo / "instructions/AGENTS/agents-AGENTS.sync.json").read_text(encoding="utf-8")
)
raw = (work / "home/.agents/AGENTS.md").read_bytes()
mirror = (repo / manifest["mirror_path"]).read_bytes()
ok = (
    manifest["source_sha256"] == hashlib.sha256(raw).hexdigest()
    and manifest["mirror_sha256"] == hashlib.sha256(mirror).hexdigest()
    and manifest["synced_at"] != "2000-01-01T00:00:00+00:00"
)
sys.exit(0 if ok else 1)
PY
}

echo "== 5. 非公開リポジトリ名を決定論的にサニタイズしマニフェストを更新する =="
D="$WORK/sanitize"
setup_repo "$D"
printf 'old mirror\n' > "$D/repo/instructions/AGENTS/agents-AGENTS.md"
write_sync_manifest "$D"
cat > "$D/repo/tools/export-instructions.sanitize.local.json" <<'JSON'
{
  "<private-notes-repo>": ["dummy-private-notes"],
  "<private-hub-repo>": ["dummy-private-hub"]
}
JSON
mkdir -p "$D/home/.agents"
printf 'notes repo: dummy-private-notes\nhub repo: dummy-private-hub/memory\n' \
  > "$D/home/.agents/AGENTS.md"
run_export "$D"
check "exit code is 0 (got $RC)" test "$RC" -eq 0
check "mirror has notes placeholder" grep -qF '<private-notes-repo>' "$D/repo/instructions/AGENTS/agents-AGENTS.md"
check "mirror has hub placeholder" grep -qF '<private-hub-repo>' "$D/repo/instructions/AGENTS/agents-AGENTS.md"
check "mirror has no dummy notes repo" bash -c "! grep -qF dummy-private-notes '$D/repo/instructions/AGENTS/agents-AGENTS.md'"
check "mirror has no dummy hub repo" bash -c "! grep -qF dummy-private-hub '$D/repo/instructions/AGENTS/agents-AGENTS.md'"
check "manifest hashes and synced_at updated" check_manifest_updated "$D"
check "check-agents-sync passed inside export" grep -qF 'OK: agents-sync manifest valid' <<<"$OUT"

echo "== 6. ルールは env で指定でき、未設定時は fail-closed になる =="
D="$WORK/env-rules"
setup_repo "$D"
printf 'old mirror\n' > "$D/repo/instructions/AGENTS/agents-AGENTS.md"
write_sync_manifest "$D"
mkdir -p "$D/home/.agents"
printf 'notes repo: dummynotes\n' > "$D/home/.agents/AGENTS.md"
OUT="$(HOME="$D/home" EXPORT_SANITIZE_RULES='{"<private-notes-repo>":["dummynotes"]}' \
  bash "$D/repo/tools/export-instructions.sh" --apply 2>&1)"
RC=$?
check "env rules exit code is 0 (got $RC)" test "$RC" -eq 0
check "env rules sanitize mirror" grep -qF '<private-notes-repo>' "$D/repo/instructions/AGENTS/agents-AGENTS.md"
check "env rules leave no source identifier" bash -c "! grep -qF dummynotes '$D/repo/instructions/AGENTS/agents-AGENTS.md'"

D="$WORK/rules-missing"
setup_repo "$D"
printf 'old mirror\n' > "$D/repo/instructions/AGENTS/agents-AGENTS.md"
write_sync_manifest "$D"
mkdir -p "$D/home/.agents"
printf 'notes repo: dummy-unsanitized\n' > "$D/home/.agents/AGENTS.md"
run_export "$D"
check "missing rules exit code is non-zero (got $RC)" test "$RC" -ne 0
check "missing rules explains failure" grep -qF 'sanitization rules are not configured' <<<"$OUT"
check "missing rules leaves mirror untouched" bash -c "! grep -qF dummy-unsanitized '$D/repo/instructions/AGENTS/agents-AGENTS.md'"

echo "== 7. check-agents-sync ゲート失敗時はコミットしない =="
D="$WORK/gate-fail"
setup_repo "$D"
printf 'safe canonical\n' > "$D/repo/instructions/AGENTS/agents-AGENTS.md"
python3 - "$D/repo" <<'PY'
import hashlib
import json
import pathlib
import sys

repo = pathlib.Path(sys.argv[1])
mirror = repo / "instructions/AGENTS/agents-AGENTS.md"
raw = mirror.read_bytes()
manifest = {
    "canonical_repo": "<private-repo>",
    "canonical_path": "AGENTS.md",
    "public_template": "Seduce0068/agents-template",
    "mirror_path": "instructions/AGENTS/agents-AGENTS.md",
    "source_sha256": hashlib.sha256(raw).hexdigest(),
    "mirror_sha256": hashlib.sha256(raw).hexdigest(),
    "synced_at": "2000-01-01T00:00:00+00:00",
    "sanitized_replacements": ["<private-notes-repo>", "<private-hub-repo>"],
    "max_age_days_warn": 30,
}
(repo / "instructions/AGENTS/agents-AGENTS.sync.json").write_text(
    json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
)
PY
mkdir -p "$D/home/.agents"
printf 'safe canonical\n' > "$D/home/.agents/AGENTS.md"
git -C "$D/repo" init -q
printf '#!/usr/bin/env bash\nexit 1\n' > "$D/repo/tools/check-agents-sync.sh"
chmod +x "$D/repo/tools/check-agents-sync.sh"
OUT="$(HOME="$D/home" bash "$D/repo/tools/export-instructions.sh" --commit 2>&1)"
RC=$?
check "gate failure exit code is non-zero (got $RC)" test "$RC" -ne 0
check "gate failure makes no commit" test "$(git -C "$D/repo" rev-list --count --all)" -eq 0

echo "== 8. workspace AGENTS は統一後パスまたは env override を使う =="
D="$WORK/workspace-default"
setup_repo "$D"
mkdir -p "$D/home/work/repos"
printf 'workspace default\n' > "$D/home/work/repos/AGENTS.md"
run_export "$D"
check "unified workspace path exit code is 0 (got $RC)" test "$RC" -eq 0
check "unified workspace path copied" grep -qF 'workspace default' "$D/repo/instructions/AGENTS/workspace-AGENTS.md"

D="$WORK/workspace-env"
setup_repo "$D"
mkdir -p "$D/custom"
printf 'workspace custom\n' > "$D/custom/AGENTS.md"
OUT="$(HOME="$D/home" WORKSPACE_AGENTS_MD="$D/custom/AGENTS.md" \
  bash "$D/repo/tools/export-instructions.sh" --apply 2>&1)"
RC=$?
check "workspace env override exit code is 0 (got $RC)" test "$RC" -eq 0
check "workspace env override copied" grep -qF 'workspace custom' "$D/repo/instructions/AGENTS/workspace-AGENTS.md"

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
