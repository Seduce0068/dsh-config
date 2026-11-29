# DSH 設定・環境情報（サニタイズ済み）

DeepSeek Harness（DSH）の設定と、このPCの環境情報をまとめた**バックアップ兼リストア資料**です。
生成日時: 2026-11-09 00:27 

## 重要（安全方針）
- **秘密情報は含めていません**。APIキー、トークン、Cookie、Pocket IDのDB、会話履歴、セッション、
  OAuth2 Proxy/Pocket IDのシークレット、`dsh.env` の実値は除外しています。
- メールアドレスは `<email>`、ntfy トピックは `${env:NTFY_TOPIC}`（実値は環境変数 `NTFY_TOPIC`）に置換しています。
- LAN 内部 IPv4 / PID / Docker bridge ID は `<private-ip>` / `<pid>` / `<bridge-id>` にマスクしています。
- 公開 IPv4 / tailnet IPv4 / tailnet ドメイン・ホスト名 / 旧アカウント名 / 実ハードウェア情報は
  `<PUBLIC_IP>` / `<TAILNET_IP>` / `<tailnet>` / `<host>.<tailnet>` / `<account>` / `<gpu>` / `<disk>` に置換しています。
- 旧アカウント配下の非公開リポジトリ名・件数・コミットハッシュ・ディスクUUIDは
  `<private-repo>` / `<count>` / `<commit>` / `<disk-uuid>` に置換しています（スクリプトの照合対象は現行アカウント名）。
- 環境変数は「名前のみ」を `.env.example` に記載しています（値は空）。

## 検証
- `tools/check-config.sh`: 設定例（JSONC対応）・YAML（テンプレート除外）・リンクの静的検証。
- `tools/install.sh`: `bash -n` と shellcheck を通す。実行前は必ず dry-run で内容を確認する。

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
- dsh-config 自体のリストア手順は本 README の「再現の考え方」と
  `passkey-gateway/docs/` を参照（本スクリプトは設定を書き換えない）。

## 収録内容
- `docs/approval-matrix.md`: 承認区分（確認不要／1回確認／明示承認）と完了定義
- `docs/notifications.md`: スマホ通知の構成、goal 中の抑制ルールと修正履歴
- `AGENTS.md`: 指示の正本テンプレート（ツール別参照は `instructions/`）
- `environment/`: OS/カーネル/ハードウェア/バージョン/待受ポート/ネットワーク概要
- `dsh/`: DSHのプロファイル構成（web / agentrouter / headless）、バージョン、自作プラグインのソース（`dsh/plugins/`）
- `systemd/`: ユーザーunit・システムunit（DSH/ゲート/監視/バックアップ）
- `passkey-gateway/`: パスキーゲートのcompose/Caddy設定、運用スクリプト、主要ドキュメント
- `.env.example`: 必要な環境変数の**名前のみ**

## 外部依存（未収録のスクリプト）

`passkey-gateway/scripts/gen-staging-env.sh` と `passkey-gateway/scripts/verify-staging.sh` は
ラッパーであり、同じディレクトリの `staging_env.py` / `verify_staging.py` に処理を委譲します。
両 `.py` はローカル状態や秘密情報を扱うため、このサニタイズ済みバックアップには収録していません。
利用する場合は元の passkey-gateway 環境から入手し、各ラッパーと同じディレクトリへ配置してください。

- `staging_env.py`: ローカル検証用の認証情報を生成・検証する（既存キー/DBはリセットしない）。
- `verify_staging.py`: 一時コンテナと使い捨てDBで検証する（既存プロジェクトを再利用・停止しない）。

`.py` が無い状態ではラッパーは失敗します。処理をシェルへ移したり、値を推測して
再実装したりしないでください。

## 再現の考え方
1. このPCの環境（Kubuntu/DSH）を再構築する際の参照資料。
2. 秘密は別管理（パスワードマネージャ等）から投入する。
3. 手順の詳細は `passkey-gateway/docs/` を参照。
