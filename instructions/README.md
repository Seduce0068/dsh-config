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

- **グローバル共通ルールの正本は `~/.agents/AGENTS.md`**（`Seduce0068/agents`）。各リポジトリ root の `AGENTS.md` には固有差分のみを書く。
- 秘密情報は指示ファイルに書かない（環境変数 / secret store）。
- 指示は短く、非自明な規約と検証コマンドに絞る。

## バックアップ（2026-11-09 追加）

- `AGENTS/`: 個人・ツール別 `AGENTS.md` のコピー（sanitized）
- `skills/`: 個人 Skills のコピー（canonical: `~/.agents/skills`）
- これらは復元用の控え。正本は各ホームのファイル。

## 自動同期

- `tools/export-instructions.sh` で `AGENTS.md` / Skills を `instructions/` へ同期（既定は dry-run）。
  - `--apply`: コピー / `--commit`: コミット / `--push`: push まで。
  - 実行前に秘密スキャン（0 件でなければ中止）。
