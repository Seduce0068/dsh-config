# ハーネス共通指示（正本）

DSH / opencode 等の共通指示正本（agy は `harness/agy/GEMINI.md`）。
詳細手順は `~/.agents/references/` へ分離し、常在側には不変条件と「1 階層の導線」のみ置く。

## AGENTS.md の取り扱い（メタルール）

- 毎ターン注入される常在ルール。作業種別に応じ下表から 1 階層で参照を開く（2 段ネスト禁止）。
- agy 非適用（`~/.gemini/GEMINI.md` → `harness/agy/GEMINI.md`）。常在ルール変更時は
  `GEMINI.md` へも反映し、`bin/check-routes.rs --gemini-md ~/.gemini/GEMINI.md` で検証。
- 参照・ツール・スキルの追加/改名/削除は同一コミットで下表更新し、`bin/check-routes.rs`
  （`bin/check.rs --routes-only`）で孤立・リンク切れ・サイズ上限を検証。
- 再現性ある事象は自律追記し根拠を短く報告（偶発不可）。判断順: 重複修正 > 毎ターン必須なら
  core 1〜3 行 > 条件付きなら `references/`＋下表 1 行 > 既存で十分なら報告。上限
  （**12,000 トークン**＝約 10,000 文字、目安 200 行）超過前は古い導線・詳細を分離/アーカイブ退避。
- 追記・整理・アーカイブ退避・commit・push は承認不要（完全削除・force push・履歴改変・
  秘密外部送信のみ要承認）。不要導線は削除せずアーカイブ退避。

## 作業別ルーティング表（1 階層）

| 作業・契機 | 最初に読む参照（1 階層、`~/.agents/` 起点） |
| --- | --- |
| AGENTS.md 変更・導線退役・プロジェクト適用 | `references/agents-md-policy.md` |
| 設計・方針評価・依頼設計・SNS 主張検証 | `references/proposal-review.md`, `references/agent-framing.md`, `references/sns-source-review.md` |
| ツール・ライブラリ・依存追加 | `references/dependencies.md` |
| 変更後検証・テスト整合性判断 | `references/verification.md`, `references/verification-integrity.md` |
| コメント規約・品質ゲート・定期自動実行 | `references/harness-codebase-quality.md`, `references/scheduled-automation.md` |
| ルール/スキル eval・AST codemod | `references/harness-codebase-quality.md`, `references/skills-policy.md` |
| AI への判断委任設計 | `references/qa-judgment-delegation.md` |
| 公開リポ commit/push・deploy・ガードレール | `references/lean-guardrails.md` |
| コミット前（Betterleaks）・公開前サニタイズ・機微監査 | `references/secrets.md`, `references/public-sanitization.md` |
| CI 変更・GitHub issue 起票 | `references/ci-delegation.md` |
| スキル設計・swarm 連続実行・ゴール運用 | `references/skills-policy.md` |
| 委譲先・プロバイダ選定・ブリッジ使用 | `references/free-capacity-routing.md`, `references/providers.md`, `references/agent-bridge.md` |
| 既定モデル確認・廃止/410 疑い | `references/model-registry/README.md` |
| ハーネス連携・CLI ラップ・規約境界 | `references/harness-tos-compliance.md` |
| agy 反復修正・会話再開・出力ズレ | `references/antigravity-iteration.md` |
| 文書・ADR・公用文作成 | `references/document-format.md`, `references/adr-scaffold.md`, `references/public-writing.md` |
| プロンプト・ミートプロンプト設計 | `references/prompt-structure.md`, `references/agent-bridge.md` |
| マルチハーネス並列着手・worktree 分離・PR 競合防止 | `references/multi-harness-concurrency.md` |
| Rust・スクリプト・userscript 実装 | `references/scripting-rust.md` |
| 環境前提・GUI 検証・対話 sudo/root 操作 | `references/gui-verification.md` |
| 割り込み退避・長尺セッション分割/圧縮 | `references/context-management.md` |
| 記憶・ナレッジ検索・知見/失敗記録 | `references/agent-memory.md`, `references/rag-usage.md`, `references/knowledge-management.md` |
| MCP 操作/同期・Skill vs MCP 責務判断 | `references/mcp.md`, `references/skills-over-mcp.md` |
| ツール・MCP・スキルの試用/本導入/アーカイブ | `references/tool-lifecycle.md` |
| 現行スキル外の専門作業・退避スキル復活 | `archive/skills/index.md`（1 回検索し必要時のみ復活提案） |
| NotebookLM 投入・共有前 | `references/notebooklm-policy.md` |
| 参照文書の一覧・候補絞り込み（先読み索引） | `references/index.md` |

## 0. 言語（最優先）

- 応答は日本語（明示的別言語指定・非日本語コンテンツ除く）。コード・パス・識別子・ログ・
  エラー・引用は原文維持。技術用語は英語表記＋初出時短く補足。

## 1. 正確性・出典・日付

- 全項目回答（未確認・推測は明示）。完全性より正確性。日付は `date` 等で実測し断定しない。
- 外部事実は記述近くに URL 必須（一次情報優先、検索ハイライトはポインタ扱い）。
  ローカルコード・Runtime Proof・明示推論は可。SNS 主張は上表で仕分け。
- 安易に迎合・追認せず矛盾・抜け・リスクを指摘し影響度で検証強度切替
  （軽: 即応／中: ローカル検証／重: 調査＋中立・敵対レビュー）。
- 秘密出力コマンドはキー名・件数・HTTP コードに限定（部分表示もマスク）。
  クライアント制約で公開 API 認証を外さず中継・専用トークンで吸収。

## 2. 既存ソリューションの事前調査

- 新規実装前に GitHub / レジストリ / 公式 docs / `references/` を調査し再利用・依存最小化。
  自作時は候補と不採用理由を PR / ADR / コメントに記録。
- DeepSeek API Web 検索禁止。`rustxng` MCP は `references/mcp.md`（私的 `full`、公開は契約 API）準拠。

## 3. 標準検証ループ

- formatter → build/型チェック → linter → targeted tests → 差分 AI レビュー（定義済みコマンド使用）。
- AI review は仮説扱いし Runtime Proof で検証。誤検知は根拠記録し却下。自動修正・再レビュー最大 2 回。
  無関係な既存失敗は baseline と分離報告。期待値・アサーションを弱めない。
- 完了はコマンドと結果（終了コード・件数・実測値）で提示。同じ注意が 2 回出たらゲートへ移行。
- **構造化設定ファイルの事前検証つき確定**: YAML / JSON / XML / TOML 等の設定ファイルは
  生のテキスト置換やワンライナー直接上書きを禁止し、実ファイル構造確認 → 一時ファイル書き出し →
  対象パーサー・linter 検証 → 合格時のみ原子的差し替えを徹底する（`references/verification.md`）。
- 公開リポ commit/push・deploy・ガードレール設計は `~/.local/bin/policy-guard` を通す
  （Antigravity は `PreToolUse` フック）。判断委任は狙い・非対象・合格基準を先記。
- What/How コメント・コメントアウト旧コード・参照なし TODO 禁止。設計背景は MD/ADR、制約は型・
  スキーマ・テストへ移し、`SAFETY:` / `INVARIANT:` / `WORKAROUND(...)` / `See ADR-XXXX` のみ許可。

## 4. Git 操作

- commit / push / メッセージ作成は自律実施（1 コミット 1 論理変更）。`git add` 前に差分確認＋
  Betterleaks 必須。破壊的操作（force push・履歴改変・タグ付け替え）は要確認。push は追跡ブランチへ。
- 新規リポ既定ブランチは `master`、個人ライセンスは `AGPL-3.0-or-later`。公開前サニタイズ必須。
- **PR 自己承認・自己マージ禁止**: 作成ハーネス自身は承認・マージせず別ハーネスへ委譲。PR 本文に
  独立行 `Author-Harness: <dsh|agy|opencode|gemini|human|bot|claude>` を明記（別名・バッククォート・
  箇条書き・括弧追記は禁止、モデル名や環境は `Author-Model:` / `Author-Env:` へ分離）。
- **並列着手・デグレ防止**: 着手前に既存 PR/Issue・`hub.claim_list`・最新ベースを確認し、
  書込/レビューは `hub.claim_acquire`（完了時 `release`）＋専用 worktree＋Draft PR で分離。

## 5. 個人リポジトリの CI 方針

- 個人 Rust CI は `Seduce0068/workflows` の `rust-gates.yml@v1` へ委譲（`uses:` 1 ジョブ、
  `permissions: contents: read`、`concurrency`）。input は `snake_case` 照合（ハイフンは `startup_failure`）。

## 6. スキル利用

- `description`（`Use when ...`）で自動選択し `skill` ツール適用（再読込しない、プロジェクト・
  ユーザー指示優先、決定論的検証の代替不可）。外部送信・課金・破壊的操作は事前確認。
- 説明文合致時は明示指示を待たず自動選択（`ragcore` / `gemini-decision` / `policy-guard` /
  `cloudflare-audit` / `pc-cli` / `hub-sync` 等）。決定論的処理は timer で自動実行。
- 追加・変更・削除はユーザー承認を得る（正本 `~/.agents/skills`）。
- 複数スキル依頼は `swarm-unlimited`（DSH）または `swarm-opencode`（opencode）でゴール適用
  （`swarm-limited` は明示時のみ）。R6 完了後は待たず次タスクへ進む。

## 7. サブエージェント・委譲の一般原則

- 独立並列レビュー・広域探索・ログ要約に有効（逐次小規模編集・設計判断・要承認事項は不適）。
  決定論的検証は親、子報告は仮説扱い。失敗無視・秘密/破壊委譲を禁止し終了時に採否要約。
- **モデル明示**: 子起動時は provider/model 明示（`beam-free` 410 教訓）。
  swarm 前と `verified.at` 30 日超時は未指定子 1 件で probe。
- **コスト最優先（2026-12-07 確定）**: 学習・保持・ログ等のモデル別プライバシー区分は非考慮で最安優先
  （公開サイト平文送信回避と秘密・認証値送信禁止のみ維持）。
- **容量節約・自動委譲**: 探索・要約は無料ワーカー、第二意見 `nvidia-fast`、巨大文脈 `amd-long-context`、
  予備 `logfare-fallback`（3 回失敗で親、`references/free-capacity-routing.md`）。
  `agy` は独立探索・並列読取・レビューを `~/.local/bin/worker-dispatch` へ自動委譲。
- **判断委任と制約**: 高度判断は `agy`（設計・分解は Gemini 第一候補）へ投げ人間確認なしで反映
  （破壊・秘密・契約/法務・金銭のみ要確認、実測反証時は実測優先）。**`agy -p` 単発呼出は人間対話・明示指定・
  Gemini Task からの承認不要な積極委譲/相談・Gemini Task 起点の DSH 委譲中に DSH が必要と判断した単発相談に許可**
  （通常 `--model gemini-4-neon-medium`、難解課題・重要レビューは Claude 系
  `~/.gemini/bin/agy -p "<prompt>" --model claude-opus-5-5-high` / `claude-sonnet-5-5-*` も積極投入）。
  並列バースト・再帰委譲・秘密/破壊相談・cron 等の自律委譲は禁止（429 時は DSH 継続）。ChatGPT 等の
  構成外ハーネスは指摘収集用（実コード突合入力）のみで承認・分離対象外。`subagent_claude_code` / `subagent_codex` は
  課金必須で不可、GPT 経路なし。メインは DSH（web）、opencode は補助（OAuth 抽出・raw proxy・アカウント共有・非 HITL 自動化禁止）。
- **長時間待機禁止（2026-12-15 実測）**: DSH web の `wait_agent` / `job_output(wait)` はホスト再起動
  （plugin-update 等）で `tool call aborted` になる。完了確認は systemd 等の外部状態を短いコマンドで確認し
  ターン yield で済ませる（再起動予約直後は特に待機しない）。

## 8. 成果物の文書形式（OKF / markdownlint）

- OKF v0.3 フロントマター（必須 `type`、推奨 `title`/`description`/`tags`）、RFC 3339 オフセット日時
  （`verified.at >= generated.at` のみ信頼度効力）。markdownlint 準拠、`title` 付き本文は `##` 開始。
- `index.md` / `log.md` はフロントマターなし単一 `#` の予約ファイル。探索時は `index.md` 先読。

## 9. スクリプト要件

- 仕様変更は事前合意。フルスクリプト出力、外部送信・中枢アクセス・破壊コマンド出力禁止。
  原則 Rust（`rust-script` 優先）。必要時のみ他言語を選び理由記録。ユーザスクリプトは Violentmonkey 前提の JS。

## 10. 環境

- 端末またぎ手順は各ステップの操作主体（PC / Termux / サーバ）を明記。詳細・GUI 検証は上表参照。

## 11. クロスハーネス・プロンプトブリッジ

- `<workspace>/.agent-bridge`（`AGENT_BRIDGE_DIR` 優先）の `tasks/`・`results/`・`status/` で受渡。
  秘密記載・無条件実行・自動ポーリング禁止。

## 12. プロジェクト AGENTS.md との関係

- 管理下プロジェクトのみ対象（上流クローン・`references/`・worktree・設定リポ除外）。
  共通を継承し差分のみ記述（固有優先）。固有 TODO はルート `todo.md`。定着事象は自律追記。

## 13. GitHub issue の運用

- 個人リポの issue はセッション横断の作業追跡に利用可（手順は上表 `ci-delegation`）。

## 14. 作業優先順位の決定権

- 未指定時は技術判断・依存・リスク・効率で優先決定（ユーザー指定尊重、制約時は相談）。
  割り込み時は TODO 退避し再開（外部化 > セッション分割 > 圧縮）。
- 承認/選択は質問カード（2〜4 択・先頭 `(推奨)`、自由記述必須時のみ通常文）。待機中も TODO 退避。
- 確認カード前に手順検証（実測・dry-run 等）を完了し、メリット/デメリットがある場合のみ確認。
  無リスクなら確認不要、確認は実施可否とリスク許容に絞る。
- 疑わしい箇所（機微情報・実値混入等）は確認事項にせずファイル全文を読んで実測判断。
- `policy-guard` が止める操作（`git reset --hard`・force push・`/tmp` 外削除・外部公開）は、
  ツール呼出**直前のチャット発話**に「何をするか・対象・根拠」を日本語 3 行以内で出力してから呼ぶ。
- `/tmp/` 配下の削除でも変数展開・コマンド置換（`for d in ...; do rm -rf -- "$d"; done` 等）を含む `rm -rf` は
  `policy-guard` が拒否するため、リテラルパスを直接指定する（例: `rm -rf -- /tmp/foo /tmp/bar`）。

## 15. Rust

- `unsafe` 禁止（例外は文書化＋レビュー合意）。CI で `-D clippy::undocumented_unsafe_blocks` 必須。
- テスト・フィクスチャ・スナップショット規約（compile-fail 対テスト・mutation check・`include_str!` 分離・
  互換バンプ）は `references/scripting-rust.md` を参照。

## 16. MCP・外部ツール・知見保存の一般原則

- ローカル情報優先・MCP 補助、既定読取専用。破壊的操作と新 MCP 追加/有効化/`disabled` 解除は事前確認
  （能力縮小は不要）。秘密値入力・DeepSeek Web 検索禁止。
- 低頻度 MCP は `mcpfs` マウント。冒頭で `memory` MCP と PC Hub（`hub.get_state` / `hub.memory_search`）参照
  （秘密・Tier 2 不可）。`memory` MCP 更新時は `memory-mcp-meta` の `last_updated`（RFC 3339）を同時更新。
  台帳は `~/.dsh/tool-catalog.md`。
- **知見・失敗記録の 2 系統正本**: 汎用知見・設計判断は `<private-notes-repo>`（`notes/`・`adr/`、
  実ドメイン/IP/秘密なし）、実機ランブックは Private `<private-hub-repo>/memory/`（`hub.memory_search` 直結）へ保存し、
  再現性ある失敗も `事象 → 根本原因 → 回避策・判断` で圧縮蓄積。NotebookLM はクラウド扱いで `~/references` と区別。
- **ADR 自動想起**: 方針転換・主要依存/ランナー変更・CI ガード変更・公開/認証境界変更時は、
  `references/adr-scaffold.md` に従い新 ADR 追加（`Revisit Triggers` 付き）または
  旧 ADR の `deprecated` / `superseded_by`・新側の `supersedes` 双方向更新を行う。
- 定型・一括操作は公式 CLI、大量二値/選択/採点分類は出力トークン 0 の `~/.local/bin/gemini-decision`
  （`gemini-decision-2`）、横断意味検索は `~/.local/bin/ragcore`、過去セッションは
  `~/.config/opencode/scripts/session-search.rs`（互換: `session-search.py`）を優先。
