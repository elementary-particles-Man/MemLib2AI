# K. 製品経路統合・MCP E2E 報告（CR-06 / CR-15）

## 1. 責務整理（二重格納・契約分裂の防止）

| データ種別 / 経路 | 正本担当 | 備考 |
|---|---|---|
| 非バイト整合入力（`valid_bit_len % 8 != 0`） | 既存 `CompressionStore` | `ChunkPoolStore::put` が `NonByteAligned` で拒否 |
| 既存登録済み原本（`storage_backend: None`） | 既存 `sources/<sha>/original.*` | 100% 後方互換、未移行・未変更 |
| 新規 `storage_mode: "chunk_pool"` 登録 | `ChunkPoolStore` (`scopes/<scope_id>/`) | `sources/<sha>/original.*` を**二重作成しない** |
| 構造解析 (`mla_children`, `R0..R3`) | `normalized/mla-rust-<sha12>/source-map.json` | 従来どおり生成・参照 |
| 論理 Catalog・Alias・Tombstone | `catalog/sources.jsonl`, `aliases.jsonl`, `forgotten/` | 既存 `sources.idx` 契約維持 |

## 2. MCP 11 ツール互換性と `AuthContext` 結合

- 既存 11 ツールの名称・必須引数は**一切変更なし**。
- `mla_register` に任意の `scope_id`（`auth.allows_scope` で検証）と `storage_mode`（`"auto" | "legacy" | "chunk_pool"`、既定 `"legacy"` で既存クライアント完全互換）を追加。
- `mla_list_sources` / `mla_find_sources` / `mla_inspect` / `mla_search` / `mla_children` / `mla_read` / `mla_read_many` / `mla_verify` はすべて `record_allowed()` / `check_source_access()` を経由し、`scope_id` が付与されたレコードに対して別スコープの `AuthContext` からのアクセスを `FORBIDDEN` で拒否する。

## 3. MCP E2E 実測（`cr06_cr15_mcp_e2e_chunk_pool_dedup_auth_and_bit_order`）

- 実行経路: `dispatch_tool(SourceStore, AuthContext, ...)`（`mla_register` → `mla_list_sources` → `mla_find_sources` → `mla_inspect` → `mla_search` → `mla_read(RAW)` → `mla_verify` → `SourceDocument::read_bit_range` → 他スコープ `FORBIDDEN` 確認 → `forget_source` → 忘却後読取・再登録拒否確認）
- 物理重複確認:
  - `sources/<sha>/` は**不存在**（二重格納ゼロ）
  - 論理原本合計: `131,097 B`（64 KiB `v1.md` + 改版 `v2.md`）
  - `scopes/pj-a/` 実物理格納総量（chunks + manifests + memories.jsonl）: **`22,495 B`**（圧縮比 **`0.172×`**、82.8% 削減）
- `BitOrder::Msb0` および `valid_bit_len == 16` の保持を確認。
