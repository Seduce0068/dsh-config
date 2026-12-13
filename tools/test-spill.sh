#!/usr/bin/env bash
# Tests for spill.rs (dsh-spill). Run: bash test-spill.sh
# Overrides: SPILL_RS=/path/to/spill.rs (default: alongside this script)
set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SPILL_RS="${SPILL_RS:-$SCRIPT_DIR/spill.rs}"
WORK="$(mktemp -d)"
export DSH_SPILL_DIR="$WORK/spill"
PASS=0
FAIL=0

cleanup_work() { rm -rf "$WORK"; }
trap cleanup_work EXIT

ok()   { PASS=$((PASS + 1)); printf 'ok %s - %s\n' "$PASS" "$1"; }
bad()  { FAIL=$((FAIL + 1)); printf 'FAIL - %s\n' "$1"; }
check() { # check <description> <condition...>
  local desc="$1"; shift
  if "$@" >/dev/null 2>&1; then ok "$desc"; else bad "$desc"; fi
}

spill() { rust-script "$SPILL_RS" "$@"; }

assert_no_spill_files() { # assert_no_spill_files <description>
  if [ -d "$DSH_SPILL_DIR" ] && [ -n "$(ls -A "$DSH_SPILL_DIR" 2>/dev/null)" ]; then
    bad "$1 (spill dir not empty: $(ls "$DSH_SPILL_DIR"))"
  else
    ok "$1"
  fi
}

spill_path_from() { # spill_path_from <stderr-file> -> path or empty
  grep -o 'full-output=[^ ]*' "$1" | head -1 | cut -d= -f2-
}

# Warm the rust-script cache once (first build is slow).
printf 'warm\n' | spill --filter --label warm >/dev/null 2>&1

echo "== 1. under-threshold filter passthrough =="
printf 'hello\nworld\n' > "$WORK/in.txt"
spill --filter --label small < "$WORK/in.txt" > "$WORK/out.txt" 2> "$WORK/err.txt"
rc=$?
check "filter exit 0" test "$rc" -eq 0
check "filter stdout verbatim" cmp -s "$WORK/in.txt" "$WORK/out.txt"
check "filter stderr empty" test ! -s "$WORK/err.txt"
assert_no_spill_files "no spill file under threshold"

echo "== 2. under-threshold run mode: passthrough + exit code =="
spill --label ok -- bash -c 'echo hi; echo err >&2; exit 3' > "$WORK/out.txt" 2> "$WORK/err.txt"
rc=$?
check "child exit 3 propagated" test "$rc" -eq 3
check "stdout passthrough" grep -qx 'hi' "$WORK/out.txt"
check "stderr passthrough (no footer)" grep -qx 'err' "$WORK/err.txt"
assert_no_spill_files "no spill file in run passthrough"

echo "== 3. over-threshold run mode (500 lines): bounded return + spill file =="
spill --label demo -- bash -c '
  seq 1 500 | sed "s/^250\$/UNIQUE-MIDDLE-LINE-250/"
  echo "NEEDLE-ERROR-MARKER" >&2
  exit 7' > "$WORK/out.txt" 2> "$WORK/err.txt"
rc=$?
check "child exit 7 propagated" test "$rc" -eq 7
total=$(( $(wc -c < "$WORK/out.txt") + $(wc -c < "$WORK/err.txt") ))
check "returned bytes within 8192 (got $total)" test "$total" -le 8192
check "head line retained" grep -qx '1' "$WORK/out.txt"
check "tail line retained" grep -qx '500' "$WORK/out.txt"
check "middle line NOT in returned output" bash -c "! grep -q UNIQUE-MIDDLE-LINE-250 '$WORK/out.txt' '$WORK/err.txt'"
check "stderr line retained" grep -q 'NEEDLE-ERROR-MARKER' "$WORK/err.txt"
check "footer carries exit code" grep -q '\[dsh-spill\] exit=7' "$WORK/err.txt"
SPILL_PATH="$(spill_path_from "$WORK/err.txt")"
check "footer carries spill path" test -n "$SPILL_PATH"
check "spill path under spill dir" test "$(dirname "$SPILL_PATH")" = "$DSH_SPILL_DIR"
check "spill file exists" test -f "$SPILL_PATH"
if command -v rg >/dev/null 2>&1; then
  SEARCH=(rg -F)
else
  SEARCH=(grep -F)
fi
check "middle line re-fetchable from spill file" "${SEARCH[@]}" UNIQUE-MIDDLE-LINE-250 "$SPILL_PATH"
check "error line re-fetchable from spill file" "${SEARCH[@]}" NEEDLE-ERROR-MARKER "$SPILL_PATH"
check "spill file has full 500 lines worth" "${SEARCH[@]}" '500' "$SPILL_PATH"

echo "== 4. over-threshold filter mode (pipe) =="
seq 1 600 | sed 's/^599$/PIPE-MIDDLE-MARKER-599/' | spill --filter --label pipe-test > "$WORK/out.txt" 2> "$WORK/err.txt"
rc=$?
check "filter exit 0 on spill" test "$rc" -eq 0
total=$(( $(wc -c < "$WORK/out.txt") + $(wc -c < "$WORK/err.txt") ))
check "filter returned bytes within 8192 (got $total)" test "$total" -le 8192
SPILL_PATH="$(spill_path_from "$WORK/err.txt")"
check "filter spill file exists" test -f "$SPILL_PATH"
check "filter marker re-fetchable" "${SEARCH[@]}" PIPE-MIDDLE-MARKER-599 "$SPILL_PATH"

echo "== 5. byte-threshold spill (1 huge line) =="
head -c 9000 /dev/zero | tr '\0' 'x' | spill --filter --label bigline > "$WORK/out.txt" 2> "$WORK/err.txt"
total=$(( $(wc -c < "$WORK/out.txt") + $(wc -c < "$WORK/err.txt") ))
check "big-line returned bytes within 8192 (got $total)" test "$total" -le 8192
SPILL_PATH="$(spill_path_from "$WORK/err.txt")"
check "big-line spill file exists" test -f "$SPILL_PATH"
check "big-line spill holds >=9000 bytes" test "$(wc -c < "$SPILL_PATH")" -ge 9000

echo "== 6. cleanup: only >24h files removed =="
mkdir -p "$DSH_SPILL_DIR"
printf 'old\n' > "$DSH_SPILL_DIR/old.log"
printf 'new\n' > "$DSH_SPILL_DIR/new.log"
touch -d '25 hours ago' "$DSH_SPILL_DIR/old.log"
spill --cleanup-only
check "25h-old file removed" test ! -e "$DSH_SPILL_DIR/old.log"
check "fresh file kept" test -e "$DSH_SPILL_DIR/new.log"

echo "== 7. cleanup runs best-effort on ordinary startup =="
printf 'old2\n' > "$DSH_SPILL_DIR/old2.log"
touch -d '25 hours ago' "$DSH_SPILL_DIR/old2.log"
printf 'x\n' | spill --filter --label small2 >/dev/null 2>&1
check "startup cleanup removed old2" test ! -e "$DSH_SPILL_DIR/old2.log"
check "startup cleanup kept new.log" test -e "$DSH_SPILL_DIR/new.log"

echo "== 8. label sanitization (no path traversal, no secrets in name) =="
seq 1 200 | spill --filter --label '../../evil-secret' > "$WORK/out.txt" 2> "$WORK/err.txt"
SPILL_PATH="$(spill_path_from "$WORK/err.txt")"
check "traversal label still spilled inside dir" test "$(dirname "$SPILL_PATH")" = "$DSH_SPILL_DIR"
check "no traversal in returned path" bash -c "! grep -q '\.\./' '$WORK/err.txt'"
check "filename has no leading dot" bash -c "! basename '$SPILL_PATH' | grep -q '^\.'"
check "filename is a single path component" bash -c "[ \"\$(basename '$SPILL_PATH')\" = \"\$(echo '$SPILL_PATH' | sed 's:.*/::')\" ]"

echo "== 9. signal exit propagation =="
spill --label sig -- bash -c 'kill -TERM $$' >/dev/null 2>&1
rc=$?
check "SIGTERM child -> exit 143" test "$rc" -eq 143

echo "== 10. missing command -> 127 =="
spill --label nf -- dsh-spill-nonexistent-cmd-xyz >/dev/null 2>&1
rc=$?
check "not-found exit 127" test "$rc" -eq 127

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
