## 変更概要

<!-- 何を・なぜ変えたかを簡潔に記載 -->

## 検証

- [ ] `bash tools/check-config.sh`（設定/リンク変更時）
- [ ] `rustc --edition 2021 -D warnings tools/secret-scan.rs -o /tmp/dsh-secret-scan && /tmp/dsh-secret-scan`（必要に応じて）
- [ ] `betterleaks dir --no-color --no-banner .`（コミット前）

## Author-Harness

<!-- 作成ハーネスを独立行で 1 つだけ記載（dsh|agy|opencode|gemini|human|bot|claude） -->
Author-Harness:
