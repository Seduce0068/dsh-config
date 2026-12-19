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

copy() { # src dst
  if [ ! -f "$1" ]; then
    echo "  [省略] ソースなし: $1"
    return 0
  fi
  if diff -q "$1" "$2" >/dev/null 2>&1; then
    echo "  [同一] ${2#"$repo"/}"
  else
    echo "  [更新] ${2#"$repo"/}"
    if [ "$apply" -eq 1 ]; then cp -a "$1" "$2"; fi
  fi
}

echo "== AGENTS.md =="
copy "$home_dir/.config/opencode/AGENTS.md" "$repo/instructions/AGENTS/config-opencode-AGENTS.md"
copy "$home_dir/.codex/AGENTS.md" "$repo/instructions/AGENTS/codex-AGENTS.md"
copy "$home_dir/.agents/AGENTS.md" "$repo/instructions/AGENTS/agents-AGENTS.md"
copy "$home_dir/document/deepseek-harness/default-workspace/AGENTS.md" "$repo/instructions/AGENTS/workspace-AGENTS.md"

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
  python3 - "$repo/instructions" "$denylist_file" "$home_dir" <<'PY'
import pathlib, re, sys
root = pathlib.Path(sys.argv[1])
denylist = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 and sys.argv[2] else None
home = pathlib.Path(sys.argv[3]) if len(sys.argv) > 3 else pathlib.Path.home()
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
pats.append(("tailnet-host", re.compile(r"[A-Za-z0-9.-]+\.ts\.net")))
if denylist and denylist.is_file():
    for line in denylist.read_text(errors="ignore").splitlines():
        entry = line.split("#", 1)[0].strip()
        if entry:
            pats.append(("denylist", re.compile(re.escape(entry))))
hits = []
for path in sorted(root.rglob("*")):
    if not path.is_file() or path.stat().st_size >= 512 * 1024:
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
  if [ "$commit" -eq 1 ]; then
    author_name="${GIT_AUTHOR_NAME:-$(git -C "$repo" config user.name 2>/dev/null || true)}"
    author_email="${GIT_AUTHOR_EMAIL:-$(git -C "$repo" config user.email 2>/dev/null || true)}"
    author_name="${author_name:-automation}"
    author_email="${author_email:-noreply@github.com}"
    (cd "$repo" && git add instructions \
      && git -c user.name="$author_name" -c user.email="$author_email" \
        commit -q -m "chore(instructions): 自動同期" || echo "  変更なし")
  fi
  if [ "$push" -eq 1 ]; then
    (cd "$repo" && git push origin master)
  fi
else
  echo "乾燥実行のみ（--apply でコピー、--commit/--push も可）"
fi
