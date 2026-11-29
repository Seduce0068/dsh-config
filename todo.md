---
type: Todo
title: "dsh-config プロジェクトTODO"
description: "dsh-config 固有のタスク。横断タスクはグローバルTODOへ。"
tags:
  - todo
  - tasks
  - "dsh-config"
generated:
  by: opencode
  at: "2026-11-17T20:11:47+09:00"
status: current
---

## 進行中

（項目なし）

## 未着手

### 優先度: 高

（項目なし）

### 優先度: 中

（なし）

### 優先度: 低

（なし）

## 完了

- [x] `todo.md` をプロジェクト内へ配置（2026-11-17）
- [x] 11/20 のキャッシュパッチが無効な原因を特定（11/21 01:05 に `lib/client.js` 単体が元へ戻る）
- [x] 体感改善が出なかった構造的理由を検証し、ADR を訂正（2026-11-22）
- [x] ローディング UX 設定を GUI・設定ファイルで検証（該当キーなし、適用不可と判定） — 2026-11-30
- [x] 先描画ハックの副作用レビューを読み取り専用で実施（指摘は移行容易化レポートへ記録） — 2026-11-30
- [x] `SessionListRequest.cursor` と follow の `throughSeq` が実装済みであることを確認（上流 PR 不要） — 2026-11-30
- [x] `session.list` / `session.follow` の呼出回数・転送量の計測手順を設計（実行は未実施） — 2026-11-30

## メモ

- グローバルTODO: `~/.config/opencode/todo.md`（複数プロジェクト横断のタスク用）。
- 11/20 のパッチは再適用しない（効果 < 副作用リスク）。記録は `work/dsh-session-cache/` に残す。
- 検証記録: `passkey-gateway/docs/session-cache-verification-2026-11-22.md`
- 現行方針: `passkey-gateway/docs/session-local-cache-adr-2026-11-22.md`
- 上記 2 件の検証記録・ADR と `work/dsh-session-cache/` は本配布物に未収録。
  元環境の資料を参照し、推測で再現しない（2026-11-30 確認）。
- 上流 cursor は 0.2.3-alpha.3 に実装済み（`SessionListRequest.cursor`、
  `listDelta` の差分読み取り、follow は `throughSeq` で再開）。
  before/after 計測は手順を設計済みで、実行は任意。
