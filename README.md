# DSH 設定・環境情報（サニタイズ済み）

DeepSeek Harness（DSH）の設定と、このPCの環境情報をまとめた**バックアップ兼リストア資料**です。
生成日時: 2026-11-09 00:27 / 最終確認: 2026-11-30 02:30

## 重要（安全方針）

- **秘密情報は含めていません**。APIキー、トークン、Cookie、Pocket IDのDB、会話履歴、セッション、
  OAuth2 Proxy/Pocket IDのシークレット、`dsh.env` の実値は除外しています。
- メールアドレスは `<email>`、ntfy トピックは `${env:NTFY_TOPIC}`（実値は環境変数 `NTFY_TOPIC`）に置換しています。
- LAN 内部 IPv4 / PID / Docker bridge ID は `<private-ip>` / `<pid>` / `<bridge-id>` にマスクしています。
- 公開 IPv4 / tailnet IPv4 / tailnet ドメイン・ホスト名 / 旧アカウント名 / 実ハードウェア情報は
  `<PUBLIC_IP>` / `<TAILNET_IP>` / `<tailnet>` / `<host>.<tailnet>` / `<account>` / `<gpu>` / `<disk>` に置換しています。
- 非公開リポジトリ名・件数・コミットハッシュ・ディスクUUIDは
  `<private-repo>` / `<count>` / `<commit>` / `<disk-uuid>` に置換しています（スクリプトの照合対象は現行アカウント名）。
- 環境変数は「名前のみ」を `.env.example` に記載しています（値は空）。

## 指示ファイルの SSOT と同期ミラー

- グローバル共通指示の SSOT は `~/.agents/AGENTS.md`（正本リポジトリ `<private-repo>`、公開サニタイズ版テンプレート `Seduce0068/agents-template`）。
- `instructions/AGENTS/agents-AGENTS.md` は個人固有情報・非公開リポジトリ名をマスクした同期ミラー（非正本）であり、直接編集せず正本から同期する。整合性・鮮度は `agents-AGENTS.sync.json` と `tools/check-agents-sync.sh` で検証する。

## 検証

- `tools/check-config.sh`: 設定例（JSONC対応）・YAML（テンプレート除外）・リンクの静的検証。
- `tools/check-agents-sync.sh`: `instructions/AGENTS/agents-AGENTS.md` と同期マニフェスト
  （`agents-AGENTS.sync.json`）のハッシュ整合性・鮮度検証（`--check-local` でローカル正本との差分検証）。
- `tools/test-agents-sync.sh`: 同期・鮮度チェックの正常系・負例テスト（CI 実行）。
- `tools/export-instructions.sh`: `instructions/` への同期。apply 時は秘密・private 情報（ホームパス、
  RFC1918、tailnet ホスト名、任意の denylist）を走査し、検出時はコミット前に中断する。
  追加の禁止語は未追跡の `tools/export-instructions.denylist.local`（1 行 1 語）に置く。
- `instructions/AGENTS/agents-AGENTS.md` は書き込み前にローカルルールで決定論的にサニタイズする。
  ルールは未追跡の `tools/export-instructions.sanitize.local.json` か環境変数
  `EXPORT_SANITIZE_RULES`（ファイルパスまたはインライン JSON）で指定する。
  形式は `{"<private-notes-repo>": ["<local-private-notes-identifier>"], ...}` で、置換先は
  `agents-AGENTS.sync.json` の `sanitized_replacements` に宣言されたプレースホルダのみ許可する。
  同期時は `source_sha256` / `mirror_sha256` / `synced_at` を更新し、ルール未設定で差分がある場合は fail-closed。
  apply 後と commit / push 前に `tools/check-agents-sync.sh` を必須ゲートとして実行する。
- `workspace-AGENTS.md` の同期元は `~/work/repos/AGENTS.md`（`WORKSPACE_AGENTS_MD` または
  `DSH_WORKSPACE_AGENTS_MD` で上書き可能）。
- `tools/test-export-instructions.sh` と `tools/test-export-instructions.rs` は CI で実行する。
- `tools/install.sh`: ローカルで `bash -n` と shellcheck を通す。実行前は必ず dry-run で
  内容を確認する。shellcheck はローカルのみ。
- `.github/workflows/check.yml` は `static` と `spill` の 2 ジョブで CI を実行する。
  `static` は `tools/*.sh`・`local-bin/*.sh`・`scripts/bootstrap-repo.sh`・
  `scripts/generate-repo-inventory`・`scripts/repo-hygiene-audit`・
  `gateway/scripts/*.sh`・`zed/local-bin/*` の `bash -n`、プラグイン JS
  （`dsh/plugins/*/*.js`・`dsh/plugins/*/lib/*.js`・`dsh/plugins/*/test/*.mjs` の
  `node --check`）と `zed/restore-layout.py` の `py_compile`、PyYAML 導入後の
  `bash tools/check-config.sh`、`bash tools/check-agents-sync.sh`、
  `bash tools/test-agents-sync.sh`、`bash tools/test-export-instructions.sh`、
  `dsh/versions.md` と `dsh/dsh/profiles/web/package.json` の `@deepseek-ai` バージョン整合、
  `tools/secret-scan.rs` による追跡ファイル秘密スキャン、Betterleaks による全履歴スキャンを実行する。
  `spill` は `rustc` による `tools/export-instructions.rs` のコンパイル確認、
  `rust-script tools/test-export-instructions.rs`、`rust-script tools/test-spill.rs`、
  `dsh/plugins/dsh-spill-result` の単体テストと依存がある場合の統合テストを実行する。

## 新環境インストール（Node LTS + DSH）

`tools/install.sh` は新環境へ Node.js の最新 LTS と DSH を導入する。
既定は dry-run で、書き込む場合は `--apply` を明示する。

```bash
# まず dry-run（何も書き込まない）
bash tools/install.sh --dry-run
# Node のみ実際に導入
bash tools/install.sh --apply --node-only
# DSH を alpha タグで導入する場合
bash tools/install.sh --apply --dsh-version alpha
```

- Node 版は `https://nodejs.org/dist/index.tab` の LTS 列から動的取得する。
  固定したい場合は `--node-version vX.Y.Z` を指定する。
- 配布アーカイブは `SHASUMS256.txt` で検証してから展開する。
- 配置先は `$HOME/.local/node/<version>`、`$HOME/.local/bin` に
  `node` / `npm` / `npx` / `corepack` の symlink を張る。
  **PATH の自動変更はしない**ため、受け手側で `$HOME/.local/bin` を追加する。
- DSH は npm の dist-tag（`latest` / `alpha` 等）で指定する。
  更新後に稼働中のサービスを即時再起動するとセッションが切れるため、
  予約リスタート（`systemd-run --user --on-active=...`）を使う。
- 現在の実効環境は `alpha` タグ（DSH `0.2.3-alpha.3` / Node `v26.13.1`）。
  同じ構成を再現する場合は `--dsh-version alpha` を明示する
  （既定の `latest` は `0.2.2-rc.5` を指す）。
- alpha 系は Node `^24.22.3 || >=26.13.1` を要求する。
  `--node-version` を固定する場合はこの範囲を満たす版を指定する。
- `latest` が指す版は変動するため、再現時は `npm view @deepseek-ai/dsh dist-tags`
  で確認する（2026-11-30 時点: `latest` = `0.2.2-rc.5`、`alpha` = `0.2.3-alpha.3`）。
- dsh-config 自体のリストア手順は本 README の「再現の考え方」と
  `gateway/docs/` を参照（本スクリプトは設定を書き換えない）。

## プレースホルダの展開（復元時）

配布物には実値を入れていない。復元は**リポジトリ外のディレクトリ**で行い、
実値を含む展開結果を git の追跡対象にしない。アカウント名・tailnet ドメイン・
メール等は Betterleaks が検出しないため、目視確認も併用する。

`<home>` の置換先は文脈で異なる。一律 `${HOME}` に置換すると
Python・npm・systemd では展開されず復元が失敗する。

| 文脈 | 置換先 |
| --- | --- |
| シェル | `${HOME}` |
| systemd ユーザーunit（`systemd/user/*`） | `%h`（`${HOME}` は不可） |
| systemd システムunit（`systemd/system/*`） | 絶対パス（`%h` は `/root` を指すため不可） |
| Zed / VSCode の JSON | `${env:HOME}` |
| Python（`restore-layout.py` 等） | `os.path.expanduser("~")` または絶対パス |
| npm `package.json` の `link:` / `file:` | 実環境の絶対パス |

- systemd は `${HOME}` を展開しない。ユーザーunitは `%h`（実行ユーザーのホーム）を使う。
  `EnvironmentFile=` などのパスもシェル変数は展開されない（`systemd.exec(5)`）。
- システムunitの `%h` は `User=` に関係なく system manager のホーム（通常 `/root`）を指す
  （`systemd.unit(5)`）。`systemd/system/*` は絶対パスへ置換する。
- 置換対象は systemd unit、プロファイル `package.json`、シェルラッパー、Zed 設定・タスク、
  `restore-layout.py`、ゲートスクリプトのパス定数などである。
- `<host>.<tailnet>` / `<private-ip>` / `<PUBLIC_IP>` / `<account>` / `<email>` 等は
  実環境の値へ置換する。`${env:NTFY_TOPIC}` は実行時の環境変数で展開する。
- 秘密情報（API キー、トークン、`dsh.env` 実値）はリポジトリへ書き戻さず、
  別管理の secrets から投入する。
- 展開後に `bash tools/check-config.sh --restored <展開先ディレクトリ>` を実行し、
  プレースホルダが残っていないことを確認する。出力は展開先からの相対パスのみで、
  実値は表示しない。
- 元のプレースホルダ一覧は [SAFETY.md](SAFETY.md) を参照する。

## systemd ユーザー unit の配置ルール（インストール手順）

`systemd/user/*.service` には個人環境パスや日本語ディレクトリ名をハードコードせず、
カスタムスクリプトの実行エントリポイントを `%h/.local/bin/` へ統一している。
リポジトリ配置先の既定は `%h/work/repos/dsh-config` および `%h/work/repos/<private-repo>` とし、
環境ごとの差分は `EnvironmentFile=-%h/.config/dsh-config/systemd.env`（任意ファイル・未作成でも可）で上書きする。

| ユーザー unit | `~/.local/bin/` 配置名 | 元スクリプト | 配置方法 |
| --- | --- | --- | --- |
| `dsh-config-sync.service` | `dsh-config-sync` | `scripts/dsh-config-sync.rs` | symlink または実行ラッパー（`rust-script` が `%h/.cargo/bin` にあること） |
| `dsh-backup-offsite.service` | `dsh-backup-offsite` | `gateway/scripts/backup-offsite.sh` | symlink または実行ラッパー |
| `dsh-github-inventory.service` | `dsh-github-inventory` | `gateway/scripts/github-inventory.sh` | symlink または実行ラッパー |
| `dsh-health-report.service` | `dsh-health-report` | `gateway/scripts/health-report.sh` | symlink または実行ラッパー |
| `dsh-passkey-stack.service` | `dsh-passkey-stack` | `gateway/scripts/start-gate-stack.sh` | **実行ラッパー必須**（下記注意参照） |
| `dsh-passkey-watchdog.service` | `dsh-passkey-watchdog` | `gateway/scripts/watchdog.sh` | symlink または実行ラッパー |
| `repo-hygiene-audit.service` | `repo-hygiene-audit` | `scripts/repo-hygiene-audit` | symlink または実行ファイル |
| `dsh-web*.service` | `dsh-samesite-lax.sh`, `dsh-lan-forward*.sh` | `local-bin/*` | symlink またはコピー |

- **注意（`dsh-passkey-stack`）**: `gateway/scripts/start-gate-stack.sh` は
  `dirname "${BASH_SOURCE[0]}"` で親ディレクトリを解決するため、`~/.local/bin/dsh-passkey-stack` へ
  直接 symlink を張ると `~/.local` を参照してしまう。以下のように `exec` ラッパーを配置する。

```bash
mkdir -p "$HOME/.local/bin" "$HOME/.config/systemd/user" "$HOME/.config/dsh-config"

# 1) ~/.local/bin/ へエントリポイントを配置（例: 標準配置 ~/work/repos/ の場合）
ln -sfn "$HOME/work/repos/dsh-config/scripts/dsh-config-sync.rs" "$HOME/.local/bin/dsh-config-sync"
ln -sfn "$HOME/work/repos/<private-repo>/scripts/backup-offsite.sh" "$HOME/.local/bin/dsh-backup-offsite"
ln -sfn "$HOME/work/repos/<private-repo>/scripts/github-inventory.sh" "$HOME/.local/bin/dsh-github-inventory"
ln -sfn "$HOME/work/repos/<private-repo>/scripts/health-report.sh" "$HOME/.local/bin/dsh-health-report"
ln -sfn "$HOME/work/repos/<private-repo>/scripts/watchdog.sh" "$HOME/.local/bin/dsh-passkey-watchdog"

cat <<'EOF' > "$HOME/.local/bin/dsh-passkey-stack"
#!/usr/bin/env bash
exec "${DSH_PASSKEY_GATEWAY_DIR:-$HOME/work/repos/<private-repo>}/scripts/start-gate-stack.sh" "$@"
EOF
chmod 700 "$HOME/.local/bin/dsh-passkey-stack"

# 2) 別パスに clone している場合は systemd.env で上書き（任意）
cat <<'EOF' > "$HOME/.config/dsh-config/systemd.env"
DSH_CONFIG_REPO=/path/to/dsh-config
DSH_PASSKEY_GATEWAY_DIR=/path/to/<private-repo>
EOF
chmod 600 "$HOME/.config/dsh-config/systemd.env"

# 3) unit を配置してリロード（プレースホルダ展開後のファイルを使用）
# cp <展開先>/systemd/user/*.{service,timer} "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
```

## ローカル依存の扱い

web / headless / agentrouter プロファイルには `link:` / `file:` のローカル依存が含まれる。
公開リポジトリ単体では解決できないため、利用者は各自の環境で次を再導入する。

- ブラウザ自動化 MCP（Chrome DevTools / Firefox / Playwright）
- 通知（`dsh-ntfy-notify`）、リトライ（`dsh-resilient-retry`）、
  長大出力の退避（`@local/dsh-spill-result`、ソースは `dsh/plugins/dsh-spill-result/`）
- 自動 preset、ゴール一括再開、MCP 再読み込みバリアント
- fork tgz（`dsh-mobile-maxxing`）

これらを削除すると機能が失われるため、配布用プロファイルには意図的に残している。
手順は「プレースホルダの展開 → ローカル依存の再導入 → `dsh --profile web --dump-config`
でランタイム行を確認」の順とする。再導入せずに `npm install` すると解決エラーになる。

## 収録内容

- `docs/approval-matrix.md`: 承認区分（確認不要／1回確認／明示承認）と完了定義
- `docs/notifications.md`: スマホ通知の構成、goal 中の抑制ルールと修正履歴
- `AGENTS.md`: 指示の正本テンプレート（ツール別参照は `instructions/`）
- `environment/`: OS/カーネル/ハードウェア/バージョン/待受ポート/ネットワーク概要
- `dsh/`: DSHのプロファイル構成（web / agentrouter / headless）、バージョン、自作プラグインのソース（`dsh/plugins/`）
- `systemd/`: ユーザーunit・システムunit（DSH/ゲート/監視/バックアップ）
- `gateway/`: パスキーゲートのcompose/Caddy設定、運用スクリプト、主要ドキュメント
- `tools/`: 静的検証・エクスポート・新環境インストールのスクリプト
- `instructions/`: ハーネス共通指示とスキルのバックアップ
- `git/`: Git 設定例、`local-bin/`: ローカルラッパー
- `muse/`, `opencode/`, `vscode/`, `zed/`: 各ハーネスの設定例
- `.env.example`: 必要な環境変数の**名前のみ**

## 外部依存（未収録のスクリプト）

`gateway/scripts/gen-staging-env.sh`（および `.rs`）はラッパーであり、
同じディレクトリの `staging_env.py` に処理を委譲します。
`staging_env.py` はローカル状態や秘密情報を扱うため、このサニタイズ済みバックアップには収録していません。
利用する場合は元のゲート環境から入手し、ラッパーと同じディレクトリへ配置してください。

- `staging_env.py`: ローカル検証用の認証情報を生成・検証する（既存キー/DBはリセットしない）。
- 旧 `verify-staging.{sh,rs}` / `verify_staging.py` は 2026-12-02 に退役済みのため削除済み（現行検証は `passkey-gateway` の `verify-all` / `health-report` を使用）。

`.py` が無い状態ではラッパーは失敗します。処理をシェルへ移したり、値を推測して
再実装したりしないでください。

## 再現の考え方

1. このPCの環境（Kubuntu/DSH）を再構築する際の参照資料。
2. 秘密は別管理（パスワードマネージャ等）から投入する。
3. 手順の詳細は `gateway/docs/` を参照。
