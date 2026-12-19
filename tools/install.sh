#!/usr/bin/env bash
# 新環境構築: Node.js LTS と DeepSeek Harness (DSH) を導入する
#
# 既定は dry-run（何も書き込まない）。実行する場合は --apply を明示する。
# 秘密情報は扱わない。PATH の自動変更とサービス再起動は行わない。
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: bash tools/install.sh [options]

Options:
  --apply             実際にインストールする（既定は dry-run）
  --node-version V    Node バージョン（既定: dsh/versions.md の node。無ければ最新 LTS を動的取得）
  --dsh-version V     DSH バージョン（既定: dsh/versions.md の dsh。alpha 等も指定可）
  --node-only         Node のみ導入
  --dsh-only          DSH のみ導入
  -h, --help          このヘルプ

例:
  bash tools/install.sh --dry-run
  bash tools/install.sh --apply --node-only
  bash tools/install.sh --apply --dsh-version alpha

注意:
  - Node は $HOME/.local/node/<version> へ配置し、
    $HOME/.local/bin に symlink を張る。PATH は自動変更しない。
   - DSH 更新後に稼働中の dsh-web-agentrouter を即時再起動すると
     セッションが切れる。予約リスタートを使うこと。
   - 既定値は dsh/versions.md の記載版（再現の正）を使う。
     浮動する latest / 最新 LTS には倒さない（明示指定で上書き可）。
   - alpha 系は Node ^24.22.3 || >=26.13.1 を要求。
     --node-version 固定時はこの範囲を満たすこと。
   - dsh-config のリストア手順は README.md と passkey-gateway/docs/ を参照。
EOF
}

APPLY=0
NODE_ONLY=0
DSH_ONLY=0
DSH_VERSION=""
NODE_VERSION=""
NODE_INSTALL_DIR="${NODE_INSTALL_DIR:-$HOME/.local/node}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) APPLY=1 ;;
    --dry-run) APPLY=0 ;;
    --node-only) NODE_ONLY=1 ;;
    --dsh-only) DSH_ONLY=1 ;;
    --node-version)
      NODE_VERSION="${2:-}"
      [[ -n "$NODE_VERSION" ]] || { echo "--node-version needs a value" >&2; exit 2; }
      shift
      ;;
    --dsh-version)
      DSH_VERSION="${2:-}"
      [[ -n "$DSH_VERSION" ]] || { echo "--dsh-version needs a value" >&2; exit 2; }
      shift
      ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done

# 既定値は versions.md（再現の正）から導出する。浮動タグ・最新LTSには倒さない。
VERSIONS_FILE="${VERSIONS_FILE:-$(dirname "$0")/../dsh/versions.md}"
if [[ -f "$VERSIONS_FILE" ]]; then
  if [[ -z "$DSH_VERSION" ]]; then
    _v=$(sed -n 's/^dsh:[[:space:]]*//p' "$VERSIONS_FILE" | head -n 1)
    [[ -n "$_v" ]] && DSH_VERSION="$_v"
  fi
  if [[ -z "$NODE_VERSION" ]]; then
    _v=$(sed -n 's/^node:[[:space:]]*//p' "$VERSIONS_FILE" | head -n 1)
    [[ -n "$_v" ]] && NODE_VERSION="$_v"
  fi
  unset _v
fi
DSH_VERSION="${DSH_VERSION:-latest}"

log() { printf '%s\n' "$*"; }
run() {
  if [[ "$APPLY" -eq 1 ]]; then
    "$@"
  else
    log "[dry-run] $*"
  fi
}

fetch_latest_lts() {
  # index.tab: 1列目=version, 10列目=lts（"-" は LTS ではない）
  curl --proto '=https' --tlsv1.2 --connect-timeout 15 --max-time 60 --retry 3 --retry-delay 2 -fsSL https://nodejs.org/dist/index.tab \
    | awk -F '\t' 'NR > 1 && $10 != "-" { print $1; exit }'
}

detect_platform() {
  local os arch
  case "$(uname -s)" in
    Linux) os="linux" ;;
    Darwin) os="darwin" ;;
    *) echo "unsupported OS: $(uname -s)" >&2; return 2 ;;
  esac
  case "$(uname -m)" in
    x86_64|amd64) arch="x64" ;;
    aarch64|arm64) arch="arm64" ;;
    *) echo "unsupported arch: $(uname -m)" >&2; return 2 ;;
  esac
  printf '%s %s\n' "$os" "$arch"
}

verify_sha256() {
  local dir="$1" file="$2" expected actual
  expected="$(awk -v f="$file" '$2 == f { print $1; exit }' "${dir}/SHASUMS256.txt")"
  if [[ -z "$expected" ]]; then
    echo "sha256 entry not found for ${file}" >&2
    return 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "${dir}/${file}" | awk '{ print $1 }')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "${dir}/${file}" | awk '{ print $1 }')"
  else
    echo "sha256sum or shasum not found" >&2
    return 2
  fi
  if [[ "$actual" != "$expected" ]]; then
    echo "sha256 mismatch for ${file}" >&2
    return 1
  fi
}

install_node() {
  local raw_version="$1" version os arch file base target tmp
  # nodejs.org/dist URLs always require a leading 'v' (e.g. v26.13.1).
  version="v${raw_version#v}"
  read -r os arch < <(detect_platform)
  file="node-${version}-${os}-${arch}.tar.xz"
  base="https://nodejs.org/dist/${version}"
  target="${NODE_INSTALL_DIR}/${version}"

  log "Node: ${version} (${os}-${arch})"
  if [[ "$APPLY" -eq 0 ]]; then
    log "[dry-run] download ${base}/${file} and SHASUMS256.txt"
    log "[dry-run] verify sha256, extract to ${target}"
    log "[dry-run] symlink node/npm/npx/corepack into $HOME/.local/bin"
    return 0
  fi

  command -v curl >/dev/null || { echo "curl not found" >&2; exit 2; }
  if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then
    echo "sha256sum or shasum not found" >&2
    exit 2
  fi
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/dsh-install.XXXXXX")"
  trap 'rm -rf "$tmp"' RETURN
  log "downloading ${base}/${file}"
  curl --proto '=https' --tlsv1.2 --connect-timeout 15 --max-time 300 --retry 3 --retry-delay 2 -fsSL -o "${tmp}/${file}" "${base}/${file}"
  curl --proto '=https' --tlsv1.2 --connect-timeout 15 --max-time 60 --retry 3 --retry-delay 2 -fsSL -o "${tmp}/SHASUMS256.txt" "${base}/SHASUMS256.txt"
  verify_sha256 "$tmp" "$file"
  tar -xJf "${tmp}/${file}" -C "$tmp"
  mkdir -p "$target" "$HOME/.local/bin"
  cp -a "${tmp}/node-${version}-${os}-${arch}/." "${target}/"
  for bin in node npm npx corepack; do
    [[ -e "${target}/bin/${bin}" ]] && ln -sfn "${target}/bin/${bin}" "$HOME/.local/bin/${bin}"
  done
  log "installed: $("${target}"/bin/node --version)"
  rm -rf "$tmp"
  trap - RETURN
}

install_dsh() {
  log "DSH: npm install -g @deepseek-ai/dsh@${DSH_VERSION}"
  run npm install -g "@deepseek-ai/dsh@${DSH_VERSION}"
}

main() {
  if [[ "$DSH_ONLY" -eq 0 ]]; then
    if [[ -z "$NODE_VERSION" ]]; then
      NODE_VERSION="$(fetch_latest_lts)"
      [[ -n "$NODE_VERSION" ]] || { echo "could not resolve latest LTS" >&2; exit 1; }
      log "resolved latest LTS: ${NODE_VERSION}"
    fi
    install_node "$NODE_VERSION"
  fi
  if [[ "$NODE_ONLY" -eq 0 ]]; then
    install_dsh
  fi

  log ""
  log "PATH に $HOME/.local/bin を追加してください（このスクリプトは変更しません）"
  log "DSH を更新した場合、稼働中サービスの再起動は予約リスタートで実施してください"
  log "例: systemd-run --user --on-active=120s --unit=dsh-restart \\"
  log "    /usr/bin/systemctl --user restart dsh-web-agentrouter"
  if [[ "$APPLY" -eq 0 ]]; then
    log ""
    log "dry-run 完了。書き込みは行っていません。実行するなら --apply を付けてください"
  fi
}

main "$@"
