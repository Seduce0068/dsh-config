# ツール別 指示ファイル対応表

| ツール | 読むファイル | 本リポジトリの扱い |
| --- | --- | --- |
| DSH | プロジェクト `AGENTS.md` / `CLAUDE.md` ＋ 共通正本 `~/.agents/AGENTS.md` | プロジェクトには固有差分のみ配置 |
| opencode | プロジェクト `AGENTS.md` ＋ `~/.agents/AGENTS.md`（`opencode.jsonc` の `instructions`） | 共通規約は `~/.agents/AGENTS.md` へ集約 |
| agy (Antigravity CLI) | `~/.gemini/GEMINI.md`（実体 `~/.agents/harness/agy/GEMINI.md`） | `AGENTS.md` 非自動読込のため `GEMINI.md` と同期 |
| Zed (Zed Agent) | `~/.config/zed/AGENTS.md` ＋ プロジェクト候補（`.rules` → … → `AGENTS.md`） | 個人ファイルは環境側、プロジェクトは `AGENTS.md` |
| Zed (External Agent) | エージェント自身の native 設定 | Zed 側の指示は届かない点に注意 |
| VSCode (Copilot) | `.github/copilot-instructions.md` または `AGENTS.md` | 薄い参照ファイル ＋ `AGENTS.md` |
| VSCode (Claude/Codex) | `CLAUDE.md` / `AGENTS.md` | 必要時のみ互換ファイル |
| Muse | ファイル方式なし（Skill / Custom Connector） | 指示は Skill に保存 |

## 原則

- **グローバル共通ルールの正本（SSOT）は `~/.agents/AGENTS.md`**（正本リポジトリ: `<private-repo>`、公開サニタイズ版テンプレート: `Seduce0068/agents-template`）。各リポジトリ root の `AGENTS.md` には固有差分のみを書く。
- `instructions/AGENTS/agents-AGENTS.md` は正本から個人固有情報・非公開リポジトリ名をマスクした**同期ミラー（非正本）**である。直接編集せず、正本更新後に同期し、同期メタデータ（`instructions/AGENTS/agents-AGENTS.sync.json`）を併せて更新する。
- 秘密情報は指示ファイルに書かない（環境変数 / secret store）。
- 指示は短く、非自明な規約と検証コマンドに絞る。

## バックアップ（2026-11-09 追加）

- `AGENTS/`: 個人・ツール別 `AGENTS.md` のコピー（sanitized）
  - `agents-AGENTS.md`: 正本 `~/.agents/AGENTS.md` のサニタイズ済みミラー
  - `agents-AGENTS.sync.json`: コピー元ハッシュ（`source_sha256`）・ミラーハッシュ（`mirror_sha256`）・同期日時（`synced_at`）の記録
- `skills/`: 個人 Skills のコピー（canonical: `~/.agents/skills`）
- これらは復元用の控え。正本は各ホームのファイル。

## 自動同期・鮮度チェック

- `tools/export-instructions.sh` で `AGENTS.md` / Skills を `instructions/` へ同期（既定は dry-run）。
  - `--apply`: コピー / `--commit`: コミット / `--push`: push まで。
  - `agents-AGENTS.md` は未追跡の `tools/export-instructions.sanitize.local.json`（または env
    `EXPORT_SANITIZE_RULES`）のルールで非公開リポジトリ識別子をプレースホルダへ置換し、
    `agents-AGENTS.sync.json` の `source_sha256` / `mirror_sha256` / `synced_at` を自動更新する。
    ルール未設定で差分がある場合は fail-closed で中止する。
  - apply 後と `--commit` / `--push` 前に `tools/check-agents-sync.sh` を必須ゲートとして実行する。
  - `workspace-AGENTS.md` の同期元は `~/work/repos/AGENTS.md`（`WORKSPACE_AGENTS_MD` /
    `DSH_WORKSPACE_AGENTS_MD` で上書き可能）。
  - 実行前に秘密スキャン（0 件でなければ中止）。
- `tools/check-agents-sync.sh` で `agents-AGENTS.md` と `agents-AGENTS.sync.json` の整合性および鮮度を検証する（CI 組み込み）。
  - 通常実行（CI）: マニフェスト構文・必須キー・`mirror_sha256` 一致を検証し、同期から 30 日超過時は警告を出力する。
  - `--check-local`: ローカルの `~/.agents/AGENTS.md` が存在する場合、`source_sha256` との一致も検証する。
  - 未来の `synced_at`、不正な `max_age_days_warn`（`bool` / `NaN` / `inf` 等）、非 object の JSON、`mirror_path` の symlink によるリポジトリ外脱出、ハッシュ不一致はエラー終了する。負例は `tools/test-agents-sync.sh`、export 側は `tools/test-export-instructions.sh` / `tools/test-export-instructions.rs` で CI 実行する。
