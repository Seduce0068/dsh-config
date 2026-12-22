# @local/dsh-spill-result

`tools/post-execute` waterfall で全ツール結果に一律の退避ポリシー（既定 120 行 / 8 KB）を適用する
Host-only Cordis プラグイン。oversized な純テキスト結果だけを Rust 製 `spill` バイナリの
filter モードに通し、抜粋＋退避パスで置換する。

- 閾値未満 / 非テキスト混在（画像等）/ 下流の `block` 決定 / 退避処理の失敗時は結果をそのまま通す（fail-open）。
- 置換は `content` のみ。ツール `value`（終了コード等を含む）は変更しない。
- 全文は退避先ディレクトリ（既定 `$XDG_CACHE_HOME/dsh-spill`、未設定時は
  `$HOME/.cache/dsh-spill`）の `<timestamp>-<tool-name>.log` にのみ残り、既定 24 時間で掃除される
  （セッションログに残るのは置換後の抜粋のみ。README（作業物ルート）のトレードオフ参照）。

## 設定（cordis.patch.yml）

`enabled` / `spillDir`（空または未指定なら `$XDG_CACHE_HOME/dsh-spill`、未設定時は
`$HOME/.cache/dsh-spill`。`~` / `~/` 展開対応）/ `spillCommand`（既定 `rust-script`）/
`spillScript`（空かつ `spillCommand: rust-script` なら `import.meta.url` 基準の相対探索で
`tools/spill.rs` を自動解決。明示時は `~` / `~/` 展開対応。`spillCommand` にバイナリを
指定した場合は空のまま直実行）/ `maxLines`（120）/ `maxBytes`（8192）/
`headLines`（20）/ `tailLines`（40）/ `timeoutMs`（30000）/ `excludeTools`（除外ツール名の配列）。

初回の oversized 結果で rust-script のビルドが走る（以降キャッシュ）。避けたい場合は
`spill.rs` を事前ビルドして `spillCommand` にバイナリを指定する。

## テスト

```bash
node test/pure.test.mjs    # どこでも可
node test/apply.test.mjs   # @deepseek-ai/schemastery が resolve できる環境で（プロファイル導入後）
```

## dsh-config への導入手順

1. `tools/spill.rs` をそのまま使い、`dsh/plugins/dsh-spill-result/` をプロファイルの
   `bundles` に加える。
2. `cordis.patch.yml` の `spillDir` と `spillScript` は空のまま出荷している。
   `spillScript` はプラグインの配置から `tools/spill.rs` を相対探索するため、
   個人パスの設定は不要（web / headless 両プロファイルで動作する）。
   バイナリにしたい場合は `rust-script --package` で生成したパッケージを
   `cargo build --release` し、`spillCommand` をそのバイナリへ向け `spillScript` を空にする。
3. `bash tools/check-config.sh` と CI の `spill` ジョブを通す。

シェルからの暫定利用は次の 2 通り。

```bash
rust-script tools/spill.rs --label build -- cargo test
cargo test 2>&1 | rust-script tools/spill.rs --filter --label build
```
