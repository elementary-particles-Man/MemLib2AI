# MLA-REFINE-LARGE-INGEST-001 — 完了報告（CLOSE-001）

## 分離の原則

通信単位 / 物理格納単位（Chunk Pool） / 論理原本単位を分離。
通信分割を論理原本構造に持ち込まない。既存の登録・世代管理を再利用し、
第二の原本管理システムを作らない。

## 実装済み（本番稼働）

- `src/mla/large_ingest.rs`: `mla_register_begin` / `mla_register_chunk` /
  `mla_register_status` / `mla_register_commit` / `mla_register_abort`（計16 Tool）
- `src/chunk_pool.rs`: `put_streaming_unlocked`（16KiB 単位 Passthrough）
- `src/source.rs`: `register_streamed_file_in_chunk_pool_with_id`
  （全量SHA検証後にのみ確定、忘却済み memory_id 再生成禁止）
- 契約: チャンクサイズ交渉、認証主体/scope/memory_id 照合、commit 冪等性、
  応答消失後の status 復帰、未確定領域容量管理、孤児回収
  （`cleanup_stale_ingests` を HTTP 起動時に実行）、
  原本確定と派生インデックスの分離
- 本番 18130（PID 2594772）で新バイナリ稼働、`mla_capabilities` 16 Tool

## HTTP 413 発生箇所（実測）

- `src/mla/config.rs:23` `max_request_bytes = 4MiB`（既定）
- 4MiB+100 バイトで `413 {"error":"payload too large"}` を再現。
  4MiB 制限自体は撤廃せず、チャンク分割で回避する設計。

## PDF 復元・単一登録（実測）

- 8 分割片を全量読戻し、per-part SHA と全体 SHA
  `f032d4b6888cbabf1ad6490cd53484444696710f13efc98fd6aefaabe9138978`
  （11,900,350 bytes）一致
- `pdf-systemic-deadlock-prod` として単一登録
- 全量読戻し（1MiB 単位 RAW、12 回）で SHA 一致を確認
- 既存退避データは維持

## 追加実測（2026-12-26）

- `cargo test --all-targets`: 全スイート PASS
  （`mla_http_tests` の Tool 数期待値 11→16 を是正）
- 4MiB 境界テスト追加（4MiB-1 / 4MiB / 4MiB+1）: PASS
- 100MiB / 1GiB RSS 境界テスト: PASS
- `source_type: tmp` の是正: logical_path から拡張子を採用
  （本番PDFは再登録が必要）

## 接続経路

| 経路 | 状態 |
|---|---|
| MLA HTTP / MCP（チャンクAPI） | 成立 |
| Chrome アドオン（text-only） | BLOCKED（バイナリ転送非対応） |
| Native Host | BLOCKED（設定のみ） |
| LLM コンテキスト経由 | 採用しない（正式経路外） |
| Relay / CLEAR | 変更なし |

## 未実施 / BLOCKED

- 1GiB 本番実測（隔離試験のみ）
- `source_type` の本番再登録
- Chrome アドオン / Native Host のバイナリ転送

## Glimmer 独立レビュー

- 先行是正（upload_id 検証、IngestLock flock、二段ストリーミング、
  commit 忘却再照合、stale 回収、Base64 パディング検証）を適用済み。
