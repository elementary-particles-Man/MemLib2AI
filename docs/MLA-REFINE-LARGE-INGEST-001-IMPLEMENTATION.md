# MLA-REFINE-LARGE-INGEST-001 — 実装報告書

- 日付: 2026-12-25 / 状態: 実装・単体試験・統合試験 完了（本番反映は ADMIN 承認待ち）
- 対象: MemLib2AI / MLA（P0）

## 1. HTTP 413 の発生箇所（実測）

- `src/mla/config.rs:23`: `MlaConfig::default().max_request_bytes = 4MiB`
- `src/mla/http.rs:38-39, 300-305`: `Content-Length > 4MiB` で 413
- 実測: ローカル `mcp-http` サーバ（`127.0.0.1:18199`）へ 4,194,304+100 バイトの POST → `HTTP 413 {"error":"payload too large"}`。4MiB 未満は 400（正常処理）。
- 既存 `mla_register` は全バイトを `Vec<u8>` 化し Base64・SHA-256 を一括処理。Chunk Pool / legacy は `md|txt|json|html` のみ受理し、バイナリは `UnsupportedSourceType` で拒否。`register_file_in_chunk_pool_with_id` も `fs::read` で全量読み込み（ストリーミングではない）。

## 2. 実装

- 新規 `src/mla/large_ingest.rs`: `mla_register_begin` / `mla_register_chunk` / `mla_register_status` / `mla_register_commit` / `mla_register_abort`（11 → 16 ツール）。
  - 通信単位（64KiB〜4MiB の転送片、交渉可能）と物理格納（Chunk Pool）・論理原本を分離。
  - 再開時に scope / memory_id を照合。chunk は SHA-256 記録 + 冪等重送（同一 hash のみ）。commit は全 chunk 検証 → 全体 SHA-256 検証 → 単一 `memory_id` で確定（冪等）。
  - 未確定領域は `root/.mla-ingest/` に保持（上限 2GiB、個別上限 1GiB、起動時孤児回収 `cleanup_stale_ingests`）。
  - 忘却済み `memory_id` は begin で拒否。
- `src/chunk_pool.rs`: `put_streaming_unlocked`（16KiB スライス・Passthrough・全量 RAM 展開なし、冪等）。
- `src/source.rs`: `register_streamed_file_in_chunk_pool_with_id`（拡張子制限をバイパス、ストリーミング SHA 検証、Chunk Pool 登録）。
- 読戻し: 既存 `mla_read` RAW の範囲指定（`restore_range`）で成立。新規読出し API は作らなかった。
- 派生インデックス構築は commit と分離（バイナリは source-map を生成しない）。

## 3. 実測試験

- 単体: `tests/large_ingest_001_tests.rs`（5MiB+ バイナリ・逆順・重複・破損・commit 冪等・全量読戻し SHA 一致）: PASS
- 100MiB: `tests/large_ingest_100mib_tests.rs`: PASS。VmHWM 増加 37,560kB（クライアント側の 100MiB バッファ込みの上限ガードで検証）。
- 回帰: `cargo test --all-targets` 全 PASS（tool_definitions 11→16 を更新）。
- 413: 上記実測。
- 1GiB: 未実施（環境制約。API 上限 1GiB は実装済みだが実測は BLOCKED）。
- 既存 11.9MB PDF 復旧: BLOCKED（退避索引の所在を未確認。`ad2173e3...` は catalog に存在することを確認したのみ）。
- ChatGPT 実経路: BLOCKED（MCP Host 側のファイル取得経路未接続。MLA 単体は成立）。
- Glimmer 独立レビュー: 未実施（次工程）。

## 4. 残存課題

- 1GiB 実測、既存 PDF の 8 分割片からの復元・単一登録、ChatGPT/Chrome アドオン経路、Glimmer レビュー。
- `cargo clippy` の警告（既存 46 件 + 本件追加分）は未解消。

## 5. 2026-12-25 追加検証（ADMIN GO 第2指示）

- PDF復元: MCP（prod 18130）から8分割片をRAW読戻し → Base64 SHA-256 → 復号 → raw SHA-256 → 全体SHA `f032d4b6...` / 11,900,350 bytes 一致。既存退避データは削除しない。
- 単一登録: 新規ローカルサーバ（18199）で begin→12 chunks→commit → `memory_id=pdf-systemic-deadlock`、`source_sha256=f032d4b6...`。全量読戻し SHA 一致。
- 1GiB: `tests/large_ingest_1gib_tests.rs` PASS。VmHWM 増加 13,920kB。
- 接続経路: MCP HTTP（本実装）成立。Chrome アドオンは `content_utf8` のみ、Native Host は設定取得のみで大容量バイナリ転送は未成立（BLOCKED）。
- Glimmer 独立レビュー: 実施中（subagent ses_d55e3b690ffeNouiMk46Zq0hE3）。結果は受領後に是正・再試験する。
