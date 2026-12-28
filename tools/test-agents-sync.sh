#!/usr/bin/env bash
# tools/check-agents-sync.sh の正常系・負例テスト
set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CHECK_SH="$SCRIPT_DIR/check-agents-sync.sh"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

PASS=0
FAIL=0

ok() { PASS=$((PASS + 1)); printf 'ok %s - %s\n' "$PASS" "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'FAIL - %s\n' "$1"; }
check() {
  local name="$1"
  shift
  if "$@"; then ok "$name"; else bad "$name"; fi
}

output_has() { grep -qF -- "$1" <<<"$OUTPUT"; }
output_lacks() { ! grep -qF -- "$1" <<<"$OUTPUT"; }
output_line_count_is() {
  [ "$(printf '%s\n' "$OUTPUT" | wc -l | tr -d ' ')" -eq "$1" ]
}
output_has_no_cr() { ! grep -q $'\r' <<<"$OUTPUT"; }

run_check() {
  local dir="$1"
  shift
  OUTPUT="$(bash "$dir/tools/check-agents-sync.sh" "$@" 2>&1)"
  RC=$?
}

sha256_of() {
  python3 - "$1" <<'PY'
import hashlib
import pathlib
import sys

print(hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest())
PY
}

make_repo() {
  local dir="$1"
  rm -rf "$dir"
  mkdir -p "$dir/tools" "$dir/instructions/AGENTS"
  cp "$CHECK_SH" "$dir/tools/check-agents-sync.sh"
  printf 'canonical mirror line\n' >"$dir/instructions/AGENTS/agents-AGENTS.md"
  python3 - "$dir" <<'PY'
import datetime
import hashlib
import json
import pathlib
import sys

repo = pathlib.Path(sys.argv[1])
mirror = repo / "instructions/AGENTS/agents-AGENTS.md"
manifest = {
    "canonical_repo": "Seduce0068/agents",
    "canonical_path": "AGENTS.md",
    "public_template": "Seduce0068/agents-template",
    "mirror_path": "instructions/AGENTS/agents-AGENTS.md",
    "source_sha256": hashlib.sha256(b"canonical source\n").hexdigest(),
    "mirror_sha256": hashlib.sha256(mirror.read_bytes()).hexdigest(),
    "synced_at": datetime.datetime.now(
        datetime.timezone.utc
    ).isoformat(timespec="seconds"),
    "sanitized_replacements": ["<private-notes-repo>", "<private-hub-repo>"],
    "max_age_days_warn": 30,
}
path = repo / "instructions/AGENTS/agents-AGENTS.sync.json"
path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
PY
}

set_manifest_raw() {
  local dir="$1"
  local key="$2"
  local raw_json="$3"
  python3 - "$dir/instructions/AGENTS/agents-AGENTS.sync.json" "$key" "$raw_json" <<'PY'
import json
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
key = sys.argv[2]
raw_json = sys.argv[3]
data = json.loads(path.read_text(encoding="utf-8"))
data[key] = json.loads(raw_json)
with path.open("w", encoding="utf-8") as fh:
    json.dump(data, fh, indent=2, allow_nan=True)
    fh.write("\n")
PY
}

write_manifest_text() {
  local dir="$1"
  local text="$2"
  printf '%s\n' "$text" >"$dir/instructions/AGENTS/agents-AGENTS.sync.json"
}

echo "== 1. 正常なマニフェストは成功 =="
make_repo "$WORK/valid"
run_check "$WORK/valid"
check "exit code is 0 (got $RC)" test "$RC" -eq 0
check "reports valid manifest" output_has "OK: agents-sync manifest valid"

echo "== 2. 未来の synced_at を拒否 =="
make_repo "$WORK/future"
FUTURE_SYNCED_AT="$(python3 -c 'import datetime; print((datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(days=2)).isoformat(timespec="seconds"))')"
set_manifest_raw "$WORK/future" synced_at "\"$FUTURE_SYNCED_AT\""
run_check "$WORK/future"
check "exit code is non-zero (got $RC)" test "$RC" -ne 0
check "rejects future synced_at" output_has "synced_at is in the future"

echo "== 3. 不正な max_age_days_warn を拒否 =="
max_age_index=0
for raw in true false NaN Infinity -Infinity 0 -1 '"30"'; do
  max_age_index=$((max_age_index + 1))
  dir="$WORK/max-age-$max_age_index"
  make_repo "$dir"
  set_manifest_raw "$dir" max_age_days_warn "$raw"
  run_check "$dir"
  check "max_age_days_warn=$raw rejected (rc=$RC)" test "$RC" -ne 0
  check "max_age_days_warn=$raw reports invalid value" output_has "invalid max_age_days_warn"
done

echo "== 4. JSON ルートが object でない場合を明示拒否 =="
root_index=0
for raw in '[]' 'null' '"text"' '123'; do
  root_index=$((root_index + 1))
  dir="$WORK/non-object-$root_index"
  make_repo "$dir"
  write_manifest_text "$dir" "$raw"
  run_check "$dir"
  check "JSON root $raw rejected (rc=$RC)" test "$RC" -ne 0
  check "JSON root $raw reports object requirement" output_has "must be a JSON object"
done

echo "== 5. mirror_path のパス脱出・symlink 脱出を拒否 =="
dir="$WORK/symlink-file"
make_repo "$dir"
printf 'outside mirror\n' >"$WORK/outside-mirror.md"
rm "$dir/instructions/AGENTS/agents-AGENTS.md"
ln -s "$WORK/outside-mirror.md" "$dir/instructions/AGENTS/agents-AGENTS.md"
OUTSIDE_SHA="$(sha256_of "$WORK/outside-mirror.md")"
set_manifest_raw "$dir" mirror_sha256 "\"$OUTSIDE_SHA\""
run_check "$dir"
check "symlink to outside file rejected (rc=$RC)" test "$RC" -ne 0
check "symlink to outside file reports escape" output_has "escapes repository after symlink resolution"
check "symlink check happens before hash check" output_lacks "sha256 mismatch"

dir="$WORK/symlink-dir"
make_repo "$dir"
mkdir -p "$WORK/outside-dir"
printf 'outside dir mirror\n' >"$WORK/outside-dir/agents.md"
ln -s "$WORK/outside-dir" "$dir/external"
OUTSIDE_SHA="$(sha256_of "$WORK/outside-dir/agents.md")"
set_manifest_raw "$dir" mirror_path '"external/agents.md"'
set_manifest_raw "$dir" mirror_sha256 "\"$OUTSIDE_SHA\""
run_check "$dir"
check "symlink directory escape rejected (rc=$RC)" test "$RC" -ne 0
check "symlink directory escape reports escape" output_has "escapes repository after symlink resolution"

path_index=0
for raw in '"../outside-mirror.md"' '"/etc/hosts"'; do
  path_index=$((path_index + 1))
  dir="$WORK/path-escape-$path_index"
  make_repo "$dir"
  set_manifest_raw "$dir" mirror_path "$raw"
  run_check "$dir"
  check "mirror_path $raw rejected (rc=$RC)" test "$RC" -ne 0
  check "mirror_path $raw reports unsafe path" output_has "unsafe mirror_path"
done

echo "== 6. ハッシュ不一致・--check-local 差分を拒否 =="
dir="$WORK/mirror-mismatch"
make_repo "$dir"
printf 'tampered mirror\n' >>"$dir/instructions/AGENTS/agents-AGENTS.md"
run_check "$dir"
check "mirror hash mismatch rejected (rc=$RC)" test "$RC" -ne 0
check "mirror hash mismatch reports mismatch" output_has "sha256 mismatch"

dir="$WORK/local-check"
make_repo "$dir"
printf 'canonical source\n' >"$WORK/local-AGENTS.md"
run_check "$dir" --check-local "$WORK/local-AGENTS.md"
check "matching --check-local succeeds (rc=$RC)" test "$RC" -eq 0
check "matching --check-local reports passed" output_has "local check passed"
printf 'different canonical\n' >"$WORK/local-AGENTS.md"
run_check "$dir" --check-local "$WORK/local-AGENTS.md"
check "drifting --check-local rejected (rc=$RC)" test "$RC" -ne 0
check "drifting --check-local reports drift" output_has "drifted from manifest source_sha256"

echo "== 7. CI warning の制御文字・% をエスケープ =="
dir="$WORK/warning"
make_repo "$dir"
set_manifest_raw "$dir" canonical_repo '"Seduce0068/agents\n::error::injected%0A\rX"'
set_manifest_raw "$dir" synced_at '"2000-01-01T00:00:00+00:00"'
set_manifest_raw "$dir" max_age_days_warn '1'
OUTPUT="$(GITHUB_ACTIONS=true bash "$dir/tools/check-agents-sync.sh" 2>&1)"
RC=$?
check "stale manifest still exits 0 (got $RC)" test "$RC" -eq 0
check "CI warning prefix present" output_has "::warning::"
check "CI warning escapes newline" output_has "%0A"
check "CI warning escapes carriage return" output_has "%0D"
check "CI warning escapes percent" output_has "%250A"
check "CI warning adds no extra line" output_line_count_is 2
check "CI warning has no raw carriage return" output_has_no_cr

OUTPUT="$(env -u GITHUB_ACTIONS bash "$dir/tools/check-agents-sync.sh" 2>&1)"
RC=$?
check "non-CI warning still exits 0 (got $RC)" test "$RC" -eq 0
check "non-CI warning prefix present" output_has "WARN:"
check "non-CI warning adds no extra line" output_line_count_is 2
check "non-CI warning has no raw carriage return" output_has_no_cr

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
