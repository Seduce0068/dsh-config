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

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
