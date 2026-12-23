#!/usr/bin/env bash
# dsh-config の設定例・リンクの静的検証（JSONC/テンプレート対応）
# --restored <dir> を付けると展開済みツリーのプレースホルダ残存を検査する
set -uo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
mode="check"
target="$repo"
if [[ $# -gt 0 ]]; then
  case "$1" in
    --restored)
      [[ $# -eq 2 ]] || { echo "usage: $0 [--restored <dir>]" >&2; exit 2; }
      [[ -d "$2" ]] || { echo "not a directory: $2" >&2; exit 2; }
      mode="restored"
      target="$2"
      ;;
    *) echo "unknown option: $1" >&2
       echo "usage: $0 [--restored <dir>]" >&2
       exit 2 ;;
  esac
fi
fail=0
python3 - "$repo" "$mode" "$target" <<'PY' || fail=1
import json, pathlib, re, sys
mode = sys.argv[2]
target = pathlib.Path(sys.argv[3])
root = target if mode == 'restored' else pathlib.Path(sys.argv[1])
bad = []

def strip_jsonc(t: str) -> str:
    out = []
    i, n = 0, len(t)
    in_str = False
    while i < n:
        c = t[i]
        if in_str:
            out.append(c)
            if c == '\\' and i + 1 < n:
                out.append(t[i+1]); i += 2; continue
            if c == '"':
                in_str = False
            i += 1; continue
        if c == '"':
            in_str = True; out.append(c); i += 1; continue
        if c == '/' and i + 1 < n and t[i+1] == '/':
            while i < n and t[i] != '\n': i += 1
            continue
        if c == '/' and i + 1 < n and t[i+1] == '*':
            i += 2
            while i + 1 < n and not (t[i] == '*' and t[i+1] == '/'): i += 1
            i += 2; continue
        out.append(c); i += 1
    return ''.join(out)

skip_dirs = {'node_modules', '.git'}
json_files = [p for p in list(root.rglob('*.json')) + list(root.rglob('*.jsonc'))
              if not (skip_dirs & set(p.parts))]
for p in json_files:
    try:
        json.loads(strip_jsonc(p.read_text(errors='ignore')))
    except Exception as e:
        bad.append(f'JSON {p.relative_to(root)}: {str(e)[:60]}')

try:
    import yaml
    class L(yaml.SafeLoader):
        pass
    L.add_multi_constructor('tag:yaml.org,2002:js', lambda l, s, n: None)
    yaml_files = [p for p in list(root.rglob('*.yml')) + list(root.rglob('*.yaml'))
                  if not (skip_dirs & set(p.parts))]
    for p in yaml_files:
        t = p.read_text(errors='ignore')
        # {{...}} はテンプレート変数なのでダミーに置換して構文検査する
        t = re.sub(r'\{\{.*?\}\}', 'PLACEHOLDER', t)
        try:
            yaml.load(t, Loader=L)
        except Exception as e:
            bad.append(f'YAML {p.relative_to(root)}: {str(e)[:60]}')
except ImportError:
    print('PyYAML is required for YAML validation', file=sys.stderr)
    sys.exit(1)

md_files = [p for p in root.rglob('*.md')
            if not (skip_dirs & set(p.parts))]
for md in md_files:
    text = re.sub(r'```.*?```', '', md.read_text(encoding='utf-8'), flags=re.S)
    for m in re.finditer(r'\[[^\]]+\]\(([^)]+)\)', text):
        t = m.group(1).split('#')[0]
        if not t or t.startswith(('http', 'mailto:')):
            continue
        if '{{' in t or '<' in t:  # テンプレート・プレースホルダは対象外
            continue
        if not (md.parent / t).resolve().exists():
            bad.append(f'LINK {md.relative_to(root)}: {t}')

print(f'  checked: json={len(json_files)} / yaml={len(yaml_files)} / links={len(md_files)} files')
if mode == 'restored':
    placeholders = ('<home>', '<host>', '<tailnet>', '<TAILNET_IP>',
                    '<private-ip>', '<PUBLIC_IP>', '<account>', '<email>',
                    '<bridge-id>', '<pid>', '<gpu>', '<disk>', '<cpu>',
                    '<memory>', '<router>', '<phone>', '<carrier>', '<label>',
                    '<disk-uuid>', '<ipv6>', '<private-repo>', '<count>',
                    '<commit>', '<driver>', '<vram>', '<size>', '<mount>',
                    '<motherboard>', '<chassis>', '<REDACTED>',
                    '<avail>', '<available>', '<cache>', '<diskpart>',
                    '<free>', '<fstype>', '<iface>', '<pct>', '<shared>',
                    '<swap>', '<used>')
    exts = {'.json', '.jsonc', '.yml', '.yaml', '.sh', '.service',
            '.py', '.js', '.mjs', '.ts', '.tsx', '.toml', '.example',
            '.timer', '.login', '.staging'}
    found = 0
    for p in target.rglob('*'):
        if not p.is_file():
            continue
        if p.suffix and p.suffix not in exts:
            continue
        if skip_dirs & set(p.parts):
            continue
        # チェッカー自身はプレースホルダ一覧をリテラルで持つため除外する
        if p.name == 'check-config.sh':
            continue
        try:
            text = p.read_text(errors='ignore')
        except OSError:
            continue
        hits = [ph for ph in placeholders if ph in text]
        if hits:
            found += 1
            bad.append(f'PLACEHOLDER {p.relative_to(target)}: {", ".join(hits)}')
    print(f'  restored-check: placeholders={found}')
if bad:
    print(f'  NG: {len(bad)}')
    for b in bad:
        print('   ', b)
    sys.exit(1)
if mode == 'restored':
    print('  OK: 展開済みツリーにプレースホルダ残存なし')
else:
    print('  OK: 設定例・リンクすべて有効')
PY
exit "$fail"
