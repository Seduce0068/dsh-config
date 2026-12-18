# AGENTS.md（dsh-config プロジェクト指示）

共通ルールのグローバル正本は `~/.agents/AGENTS.md`（`Seduce0068/agents`）であり、本ファイルは
`dsh-config`（個人環境のサニタイズ済み設定・環境情報バックアップ）固有の差分・同期ルールのみを記述する。

## 基本原則（プロジェクト固有の強調）

- 安全第一: 秘密情報・実ドメイン・実 IP・非公開リポ名を出力・コミットしない。破壊的操作は対象確認とバックアップの後に実施。
- 権限: root 操作は提示のみ（自分で実行しない）。sudo / docker の制約を尊重する。
- 検証: 変更後は `bash tools/check-config.sh` や対象テストで結果を確認し、根拠を示す。
- 承認: 「不可逆・外部影響・秘密」のみ確認。能力を**減らす**変更は確認不要（詳細: [承認マトリクス](docs/approval-matrix.md)）。
- 言語: 日本語。簡潔・具体的に。

## 開発・同期規約

- コミットは 1 論理変更ずつ。シェル構文（`bash -n`）・設定検証（`bash tools/check-config.sh`）・秘密スキャンを通す。
- **DSH_HOME の統一前提**: 稼働系の既定ホームは `DSH_HOME=~/.dsh`（`systemd/user/dsh-web*.service`・Zed ACP/TUI ラッパー共通）。旧 `~/.dsh-agentrouter` は互換バックアップのみとし、新規設定で増やさない。
- **設定系の自動コミット**: `~/.dsh*` 配下の DSH 設定（`cordis.patch.yml` / `cordis.yml` / `package.json` 等）を変更したエージェントは、完了前に当リポジトリの対応ファイルへ同期し、`git add` → 差分確認 → `bash tools/check-config.sh` と秘密スキャン → コミット → push まで実施する（都度確認不要）。同期先: `dsh/dsh/*` ↔ `~/.dsh/*`（互換枠 `dsh/dsh-agentrouter/*` ↔ `~/.dsh-agentrouter/*`）。秘密情報・トークンは絶対に含めない。
- 生成物・秘密・ローカル設定は `.gitignore` で除外し、ドキュメントは実装と同じコミットで更新する。

## ツール別の指示エントリポイント

- 共通正本: `~/.agents/AGENTS.md`（DSH は自動読込、opencode は `opencode.jsonc` の `instructions` 経由）
- agy（Antigravity CLI）: `~/.gemini/GEMINI.md`（実体 `~/.agents/harness/agy/GEMINI.md`）
- VSCode: `.github/copilot-instructions.md`（プロジェクト `AGENTS.md` を参照）
- Zed: 個人 `~/.config/zed/AGENTS.md` ＋ プロジェクト `AGENTS.md`
- Muse: ファイル方式なし（Custom Connector / Skill で指示）
- ツール別対応表・バックアップ方針の詳細: [`instructions/README.md`](instructions/README.md)
