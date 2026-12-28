#!/usr/bin/env bash
# instructions/AGENTS/agents-AGENTS.md の同期整合性・鮮度チェック
# 通常実行（CI）: マニフェスト構文・mirror_sha256 一致・同期日時の鮮度警告を検証
# --check-local [path]: ローカル正本（既定: ~/.agents/AGENTS.md）の source_sha256 一致も検証
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
check_local=0
local_canonical=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check-local)
      check_local=1
      if [[ $# -ge 2 && "$2" != --* ]]; then
        local_canonical="$2"
        shift
      fi
      ;;
    -h|--help)
      echo "Usage: $0 [--check-local [canonical-agents-md]]"
      exit 0
      ;;
    *)
      echo "unknown option: $1" >&2
      echo "Usage: $0 [--check-local [canonical-agents-md]]" >&2
      exit 2
      ;;
  esac
  shift
done

if [[ "$check_local" -eq 1 && -z "$local_canonical" ]]; then
  local_canonical="${HOME:?HOME is not set}/.agents/AGENTS.md"
fi

python3 - "$repo" "$check_local" "$local_canonical" <<'PY'
import datetime
import hashlib
import json
import math
import os
import pathlib
import re
import sys

repo = pathlib.Path(sys.argv[1])
check_local = sys.argv[2] == "1"
local_canonical = pathlib.Path(sys.argv[3]) if sys.argv[3] else None

manifest_path = repo / "instructions/AGENTS/agents-AGENTS.sync.json"
if not manifest_path.is_file():
    print(f"ERROR: missing sync manifest: {manifest_path.relative_to(repo)}", file=sys.stderr)
    sys.exit(1)

try:
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
except Exception as exc:
    print(f"ERROR: invalid JSON in {manifest_path.relative_to(repo)}: {exc}", file=sys.stderr)
    sys.exit(1)
if not isinstance(manifest, dict):
    print(
        f"ERROR: manifest root must be a JSON object, got {type(manifest).__name__}",
        file=sys.stderr,
    )
    sys.exit(1)

required = (
    "canonical_repo",
    "canonical_path",
    "mirror_path",
    "source_sha256",
    "mirror_sha256",
    "synced_at",
)
for key in required:
    val = manifest.get(key)
    if not isinstance(val, str) or not val.strip():
        print(f"ERROR: manifest missing or empty string key: {key}", file=sys.stderr)
        sys.exit(1)

hex64 = re.compile(r"^[0-9a-f]{64}$")
for key in ("source_sha256", "mirror_sha256"):
    if not hex64.match(manifest[key]):
        print(f"ERROR: manifest {key} is not a 64-char lowercase sha256 hex digest", file=sys.stderr)
        sys.exit(1)

mirror_rel = pathlib.PurePosixPath(manifest["mirror_path"])
if mirror_rel.is_absolute() or ".." in mirror_rel.parts:
    print(f"ERROR: unsafe mirror_path: {manifest['mirror_path']}", file=sys.stderr)
    sys.exit(1)

repo_root = repo.resolve()
mirror_path = repo / mirror_rel
resolved_mirror = mirror_path.resolve()
if not resolved_mirror.is_relative_to(repo_root):
    print(
        f"ERROR: mirror_path escapes repository after symlink resolution: "
        f"{manifest['mirror_path']} -> {resolved_mirror}",
        file=sys.stderr,
    )
    sys.exit(1)
if not mirror_path.is_file():
    print(f"ERROR: missing mirror file: {manifest['mirror_path']}", file=sys.stderr)
    sys.exit(1)

actual_mirror_sha = hashlib.sha256(mirror_path.read_bytes()).hexdigest()
if actual_mirror_sha != manifest["mirror_sha256"]:
    print(
        f"ERROR: {manifest['mirror_path']} sha256 mismatch!\n"
        f"  expected (manifest): {manifest['mirror_sha256']}\n"
        f"  actual   (file):     {actual_mirror_sha}\n"
        f"  Update mirror from {manifest['canonical_repo']}/{manifest['canonical_path']} "
        f"and refresh instructions/AGENTS/agents-AGENTS.sync.json.",
        file=sys.stderr,
    )
    sys.exit(1)

synced_raw = manifest["synced_at"]
try:
    synced_dt = datetime.datetime.fromisoformat(synced_raw)
except ValueError as exc:
    print(f"ERROR: invalid RFC 3339 synced_at ({synced_raw}): {exc}", file=sys.stderr)
    sys.exit(1)
if synced_dt.tzinfo is None:
    print(f"ERROR: synced_at must include timezone offset: {synced_raw}", file=sys.stderr)
    sys.exit(1)

now_dt = datetime.datetime.now(datetime.timezone.utc)
synced_utc = synced_dt.astimezone(datetime.timezone.utc)
if synced_utc > now_dt:
    print(f"ERROR: synced_at is in the future: {synced_raw}", file=sys.stderr)
    sys.exit(1)
age_days = (now_dt - synced_utc).total_seconds() / 86400.0
max_age = manifest.get("max_age_days_warn", 30)
if (
    isinstance(max_age, bool)
    or not isinstance(max_age, (int, float))
    or (isinstance(max_age, float) and not math.isfinite(max_age))
    or max_age <= 0
):
    print(f"ERROR: invalid max_age_days_warn: {max_age!r}", file=sys.stderr)
    sys.exit(1)

def strip_control(text):
    return "".join(
        ch
        if ord(ch) >= 0x20 and ord(ch) != 0x7F and not 0x80 <= ord(ch) <= 0x9F
        else " "
        for ch in text
    )

def sanitize_github_warning(text):
    escaped = text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    return strip_control(escaped)

if age_days > max_age:
    msg = (
        f"{manifest['mirror_path']} was last synced {age_days:.1f} days ago "
        f"(synced_at={synced_raw}, threshold={max_age}d); "
        f"re-sync from {manifest['canonical_repo']}/{manifest['canonical_path']}."
    )
    if os.environ.get("GITHUB_ACTIONS") == "true":
        print(f"::warning::{sanitize_github_warning(msg)}")
    else:
        print(f"WARN: {strip_control(msg)}", file=sys.stderr)

if check_local:
    if local_canonical is None or not local_canonical.is_file():
        print(f"ERROR: local canonical file not found: {local_canonical}", file=sys.stderr)
        sys.exit(1)
    actual_source_sha = hashlib.sha256(local_canonical.read_bytes()).hexdigest()
    if actual_source_sha != manifest["source_sha256"]:
        print(
            f"ERROR: local canonical {local_canonical} drifted from manifest source_sha256!\n"
            f"  manifest: {manifest['source_sha256']}\n"
            f"  local:    {actual_source_sha}",
            file=sys.stderr,
        )
        sys.exit(1)
    print(f"OK: agents-sync local check passed (source_sha256={actual_source_sha[:12]}...)")

print(
    f"OK: agents-sync manifest valid "
    f"(mirror_sha256={actual_mirror_sha[:12]}..., synced_at={synced_raw}, age={age_days:.1f}d)"
)
PY
