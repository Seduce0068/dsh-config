#!/usr/bin/env bash
# 個人AGENTS.md/Skillsをこのリポジトリのinstructions/へ同期（既定は乾燥実行）
# --apply: コピー実行 / --commit: コミット / --push: pushまで
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
home_dir="${HOME:?HOME is not set}"
apply=0
commit=0
push=0
for a in "$@"; do
  case "$a" in
    --apply) apply=1 ;;
    --commit)
      apply=1
      commit=1
      ;;
    --push)
      apply=1
      commit=1
      push=1
      ;;
    -h|--help)
      echo "Usage: $0 [--apply] [--commit] [--push]"
      exit 0
      ;;
    *)
      echo "unknown option: $a" >&2
      echo "Usage: $0 [--apply] [--commit] [--push]" >&2
      exit 2
      ;;
  esac
done

echo "== AGENTS.md =="
sanitize_rules_default="$repo/tools/export-instructions.sanitize.local.json"
python3 - "$repo" "$home_dir" "$apply" "$sanitize_rules_default" <<'PY'
import datetime
import hashlib
import json
import os
import pathlib
import stat
import sys
import tempfile

repo = pathlib.Path(sys.argv[1])
home = pathlib.Path(sys.argv[2])
apply = sys.argv[3] == "1"
default_rules_path = pathlib.Path(sys.argv[4])


def fail(message):
    print(message, file=sys.stderr)
    sys.exit(1)


def atomic_write(path, data, mode=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    if mode is None and path.exists():
        mode = stat.S_IMODE(path.stat().st_mode)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.tmp-", dir=str(path.parent))
    tmp = pathlib.Path(tmp_name)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        if mode is not None:
            os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        try:
            tmp.unlink()
        except FileNotFoundError:
            pass
        raise


manifest_path = repo / "instructions/AGENTS/agents-AGENTS.sync.json"
manifest = None
placeholder_set = set()
if manifest_path.is_file():
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except Exception as exc:
        fail(f"ERROR: invalid JSON in {manifest_path}: {exc}")
    if not isinstance(manifest, dict):
        fail("ERROR: sync manifest root must be a JSON object")
    mirror_rel = manifest.get("mirror_path")
    if not isinstance(mirror_rel, str) or not mirror_rel:
        fail("ERROR: manifest missing mirror_path")
    mirror_pure = pathlib.PurePosixPath(mirror_rel)
    if mirror_pure.is_absolute() or ".." in mirror_pure.parts:
        fail(f"ERROR: unsafe mirror_path: {mirror_rel}")
    placeholders = manifest.get("sanitized_replacements", [])
    if not isinstance(placeholders, list) or not all(
        isinstance(x, str) and x for x in placeholders
    ):
        fail("ERROR: manifest sanitized_replacements must be a string array")
    placeholder_set = set(placeholders)
    mirror_path = repo / mirror_rel
else:
    mirror_path = repo / "instructions/AGENTS/agents-AGENTS.md"

rules_raw = os.environ.get("EXPORT_SANITIZE_RULES", "")
rules_data = None
if rules_raw:
    stripped = rules_raw.lstrip()
    if stripped.startswith("{") or stripped.startswith("["):
        try:
            rules_data = json.loads(rules_raw)
        except Exception as exc:
            fail(f"ERROR: invalid JSON in EXPORT_SANITIZE_RULES: {exc}")
    else:
        rules_path = pathlib.Path(rules_raw)
        if not rules_path.is_file():
            fail(f"ERROR: sanitization rules file not found: {rules_path}")
        try:
            rules_data = json.loads(rules_path.read_text(encoding="utf-8"))
        except Exception as exc:
            fail(f"ERROR: invalid JSON in {rules_path}: {exc}")
elif default_rules_path.is_file():
    try:
        rules_data = json.loads(default_rules_path.read_text(encoding="utf-8"))
    except Exception as exc:
        fail(f"ERROR: invalid JSON in {default_rules_path}: {exc}")

rules = []
if rules_data is not None:
    if manifest is None:
        fail(
            "ERROR: sanitization rules require instructions/AGENTS/agents-AGENTS.sync.json"
        )
    raw_pairs = []

    def add_pair(match, replace):
        if not isinstance(match, str) or not isinstance(replace, str):
            fail("ERROR: sanitization rule match/replace must be strings")
        if not match:
            fail("ERROR: sanitization rule match must be non-empty")
        if match == replace:
            fail("ERROR: sanitization rule must change the identifier")
        if replace not in placeholder_set:
            fail(f"ERROR: sanitization rule targets undeclared placeholder: {replace}")
        raw_pairs.append((match, replace))

    if isinstance(rules_data, dict):
        for replace, matches in rules_data.items():
            if not isinstance(replace, str):
                fail("ERROR: sanitization rule placeholder must be a string")
            if isinstance(matches, str):
                matches = [matches]
            if not isinstance(matches, list):
                fail("ERROR: sanitization rule matches must be a string or array")
            for match in matches:
                add_pair(match, replace)
    elif isinstance(rules_data, list):
        for item in rules_data:
            if not isinstance(item, dict):
                fail("ERROR: sanitization rule entry must be an object")
            match = item.get("match", item.get("from"))
            replace = item.get("placeholder", item.get("replace", item.get("to")))
            add_pair(match, replace)
    else:
        fail("ERROR: sanitization rules root must be an object or array")

    unique = {}
    for match, replace in raw_pairs:
        if match in unique and unique[match] != replace:
            fail("ERROR: conflicting sanitization rules for identifier")
        unique[match] = replace
    rules = sorted(unique.items(), key=lambda pair: (-len(pair[0]), pair[0], pair[1]))


def sanitize(text):
    for match, replace in rules:
        text = text.replace(match, replace)
    return text


workspace_env = os.environ.get("WORKSPACE_AGENTS_MD") or os.environ.get(
    "DSH_WORKSPACE_AGENTS_MD"
)
if workspace_env:
    workspace_src = pathlib.Path(workspace_env).expanduser()
else:
    workspace_primary = home / "work/repos/AGENTS.md"
    workspace_fallback = home / "work/AGENTS.md"
    workspace_src = (
        workspace_primary
        if workspace_primary.is_file() or not workspace_fallback.is_file()
        else workspace_fallback
    )

entries = [
    (
        home / ".config/opencode/AGENTS.md",
        repo / "instructions/AGENTS/config-opencode-AGENTS.md",
        False,
    ),
    (home / ".codex/AGENTS.md", repo / "instructions/AGENTS/codex-AGENTS.md", False),
    (home / ".agents/AGENTS.md", mirror_path, True),
    (workspace_src, repo / "instructions/AGENTS/workspace-AGENTS.md", False),
]
agents_meta = None
for src, dst, is_agents in entries:
    if not src.is_file():
        print(f"  [省略] ソースなし: {src}")
        continue
    raw = src.read_bytes()
    if is_agents:
        if manifest is None:
            fail("ERROR: missing instructions/AGENTS/agents-AGENTS.sync.json")
        if not placeholder_set:
            fail("ERROR: manifest sanitized_replacements is empty")
        if rules:
            decoded = raw.decode("utf-8", errors="surrogateescape")
            out = sanitize(decoded).encode("utf-8", errors="surrogateescape")
        else:
            existing = dst.read_bytes() if dst.is_file() else None
            raw_sha = hashlib.sha256(raw).hexdigest()
            existing_sha = hashlib.sha256(existing).hexdigest() if existing is not None else None
            if (
                existing == raw
                and manifest.get("source_sha256") == raw_sha
                and manifest.get("mirror_sha256") == existing_sha
            ):
                out = raw
            else:
                fail(
                    "ERROR: sanitization rules are not configured; "
                    "set EXPORT_SANITIZE_RULES or create "
                    "tools/export-instructions.sanitize.local.json"
                )
        agents_meta = (raw, out)
    elif rules and manifest is not None:
        try:
            text = raw.decode("utf-8")
            out = sanitize(text).encode("utf-8")
        except UnicodeDecodeError:
            out = raw
    else:
        out = raw
    rel = dst.relative_to(repo) if dst.is_relative_to(repo) else dst
    if dst.is_file() and dst.read_bytes() == out:
        print(f"  [同一] {rel}")
    else:
        print(f"  [更新] {rel}")
        if apply:
            atomic_write(dst, out, mode=stat.S_IMODE(src.stat().st_mode))

if apply and agents_meta is not None:
    raw, out = agents_meta
    manifest["source_sha256"] = hashlib.sha256(raw).hexdigest()
    manifest["mirror_sha256"] = hashlib.sha256(out).hexdigest()
    manifest["synced_at"] = (
        datetime.datetime.now(datetime.timezone.utc)
        .replace(microsecond=0)
        .isoformat()
    )
    new_manifest = (
        json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"
    ).encode("utf-8")
    if not manifest_path.is_file() or manifest_path.read_bytes() != new_manifest:
        mode = stat.S_IMODE(manifest_path.stat().st_mode) if manifest_path.exists() else None
        atomic_write(manifest_path, new_manifest, mode=mode)
PY

src="${SKILLS_SRC_DIR:-$home_dir/.agents/skills}"
echo "== Skills (canonical: ~/.agents/skills) =="
if [ -d "$src" ]; then
  for d in "$src"/*/; do
    [ -d "$d" ] || continue
    n=$(basename "$d")
    if diff -rq "$d" "$repo/instructions/skills/$n" >/dev/null 2>&1; then
      echo "  [同一] skills/$n"
    else
      echo "  [更新] skills/$n"
      if [ "$apply" -eq 1 ]; then
        rm -rf "$repo/instructions/skills/$n"
        cp -a "$d" "$repo/instructions/skills/$n"
      fi
    fi
  done
fi

if [ "$apply" -eq 1 ]; then
  echo "== 秘密スキャン =="
  denylist_file="$repo/tools/export-instructions.denylist.local"
  rules_file="$repo/tools/export-instructions.sanitize.local.json"
  python3 - "$repo/instructions" "$denylist_file" "$home_dir" "$rules_file" <<'PY'
import json, os, pathlib, re, sys
root = pathlib.Path(sys.argv[1])
denylist = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 and sys.argv[2] else None
home = pathlib.Path(sys.argv[3]) if len(sys.argv) > 3 else pathlib.Path.home()
rules_path = pathlib.Path(sys.argv[4]) if len(sys.argv) > 4 and sys.argv[4] else None
user = home.name
pats = [
    ("github-token", re.compile(r"github_pat_[A-Za-z0-9_]{30,}")),
    ("github-token", re.compile(r"ghp_[A-Za-z0-9]{30,}")),
    ("api-key", re.compile(r"sk-[A-Za-z0-9]{30,}")),
    ("aws-key", re.compile(r"AKIA[0-9A-Z]{16}")),
    ("private-key", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----")),
]
if user:
    pats.append(("home-path", re.compile(r"/(?:home|Users)/" + re.escape(user) + r"/")))
pats.append(("private-ipv4", re.compile(
    r"(?<![0-9A-Za-z.])10\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}(?![0-9])"
    r"|(?<![0-9A-Za-z.])192\.168\.[0-9]{1,3}\.[0-9]{1,3}(?![0-9])"
    r"|(?<![0-9A-Za-z.])172\.(?:1[6-9]|2[0-9]|3[01])\.[0-9]{1,3}\.[0-9]{1,3}(?![0-9])")))
pats.append(("tailnet-host", re.compile(r"[A-Za-z0-9.-]\.ts\.net")))
if denylist and denylist.is_file():
    for line in denylist.read_text(errors="ignore").splitlines():
        entry = line.split("#", 1)[0].strip()
        if entry:
            pats.append(("denylist", re.compile(re.escape(entry))))
rule_matches = []
rules_raw = os.environ.get("EXPORT_SANITIZE_RULES", "")
rules_data = None
if rules_raw:
    stripped = rules_raw.lstrip()
    if stripped.startswith("{") or stripped.startswith("["):
        rules_data = json.loads(rules_raw)
    else:
        rp = pathlib.Path(rules_raw)
        if rp.is_file():
            rules_data = json.loads(rp.read_text(encoding="utf-8"))
elif rules_path and rules_path.is_file():
    rules_data = json.loads(rules_path.read_text(encoding="utf-8"))
if isinstance(rules_data, dict):
    for matches in rules_data.values():
        if isinstance(matches, str):
            rule_matches.append(matches)
        elif isinstance(matches, list):
            rule_matches.extend(x for x in matches if isinstance(x, str))
elif isinstance(rules_data, list):
    for item in rules_data:
        if isinstance(item, dict):
            match = item.get("match", item.get("from"))
            if isinstance(match, str):
                rule_matches.append(match)
for match in rule_matches:
    if match:
        pats.append(("private-repo", re.compile(re.escape(match))))
hits = []
for path in sorted(root.rglob("*")):
    if not path.is_file():
        continue
    text = path.read_text(errors="ignore")
    for label, rx in pats:
        if rx.search(text):
            hits.append(f"{path}:{label}")
print("  secret/private hits:", len(hits))
for hit in hits[:20]:
    print("   ", hit)
if hits:
    sys.exit(2)
PY
  run_agents_sync_gate() {
    echo "== agents-AGENTS.sync.json ゲート =="
    if ! bash "$repo/tools/check-agents-sync.sh"; then
      echo "ERROR: check-agents-sync gate failed" >&2
      exit 1
    fi
  }
  manifest_file="$repo/instructions/AGENTS/agents-AGENTS.sync.json"
  if [ -f "$manifest_file" ]; then
    run_agents_sync_gate
  fi
  if [ "$commit" -eq 1 ]; then
    if [ ! -f "$manifest_file" ]; then
      run_agents_sync_gate
    fi
    author_name="${GIT_AUTHOR_NAME:-$(git -C "$repo" config user.name 2>/dev/null || true)}"
    author_email="${GIT_AUTHOR_EMAIL:-$(git -C "$repo" config user.email 2>/dev/null || true)}"
    author_name="${author_name:-automation}"
    author_email="${author_email:-noreply@github.com}"
    (cd "$repo" && git add instructions \
      && git -c user.name="$author_name" -c user.email="$author_email" \
        commit -q -m "chore(instructions): 自動同期" || echo "  変更なし")
  fi
  if [ "$push" -eq 1 ]; then
    run_agents_sync_gate
    (cd "$repo" && git push origin master)
  fi
else
  echo "乾燥実行のみ（--apply でコピー、--commit/--push も可）"
fi
