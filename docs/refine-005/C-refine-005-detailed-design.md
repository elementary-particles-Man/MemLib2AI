# C. REFINE-005 詳細設計書（Draft / P0）

- **状態**: Draft（P0 設計のみ。製品コード未変更、ADMIN 承認後に P1 実装着手）
- **対象ベースライン**: `main` @ `6ce432bd061ef1c8ca86254bb414add2e3020782`

## 1. P1 実装対象コンポーネントと責務

| 優先 | モジュール | 変更内容 | 既存互換 |
|---|---|---|---|
| **独立案件（REFINE-004 残存）** | `src/mla/register.rs`, `src/mla/mod.rs` | MCP → `MediaJobQueue` / `ExternalCliEncoder` / `manifest.json` 未接続問題の解消（REFINE-005 の物理重複排除とは分離管理）。 | 既存テキスト登録経路の応答形式（`source_sha256`, `byte_len`, `size_bytes`, `relative_path`）を維持。 |
| **P1-1（005）** | `src/source.rs` | `catalog/memories.jsonl`（論理記憶レコード: `memory_id`, `scope_id`, `project_id`, `input_sha256`, `logical_path`, `state`, `tombstone_ref`）を**追加サイドカー**として導入。既存 `catalog/sources.jsonl` / `sources.idx` 形式は不変。 | 既存 `SourceRecord`・`aliases.jsonl` を無変更で継続読取。 |
| **P1-2（005）** | `src/source.rs` | `forget_logical(memory_id)`（論理忘却のみ）と `gc_unreferenced_objects(dry_run, grace_secs)`（manifest から再計算可能な参照グラフに基づく物理回収）を分離。既存 `forget_source(sha, ...)` は後方互換ラッパーとして維持。 | 既存 Tombstone 契約・復旧防止契約を維持。 |
| **P1-3（005 比較試作→採否ゲート）** | `src/chunk_pool.rs`（**未承認・試作候補**） | 認可領域内限定 `scopes/<scope_id>/chunks/<chunk_sha256[..2]>/<chunk_sha256>` の比較試作（CDC + 独立 Zstd 圧縮チャンク、物理レイアウト世代・`format_version` 付き manifest、RAW 範囲取得時は必要チャンクのみ展開）。**Rust 実測・採用判定ゲート通過後に本実装**。 | `BitOrder` / `valid_bit_len % 8 != 0` の原本は既存 `CompressionStore` 維持。 |

## 2. ロック順序とデッドロック防止規則

マルチプロセス／マルチスレッド間で必ず以下の単方向ロック順序を厳守する（逆順取得を禁止）：

1. `catalog/.sources.lock`（Catalog / Aliases / Memories / Sources）
2. `catalog/.media-jobs.lock`（変換ジョブ Queue / Lease / Fencing）
3. `scopes/<scope_id>/.gc.lock`（物理 GC 走査・削除）
4. `.mla-oauth-state.lock`（OAuth 状態ファイル。他ロックと独立）

## 3. MCP 接続インターフェース（P1 最小案）

- 既存 11 ツール（特に `mla_children`, `mla_read`, `mla_inspect`, `mla_verify`, `mla_register`）の引数を破壊しない。
- `mla_register` に任意の `media_policy`（`"auto" | "lossless_required" | "lossy_allowed" | "passthrough"`）と `enqueue_conversion: bool`（既定 `false` で既存挙動完全維持）を追加する案を P1 でレビューする。
- 派生物取得は既存 `mla_read` の別表現パラメータ追加、または読み取り専用補助ツール追加のいずれかを ADMIN 決裁で選択する。

## 4. エラー契約（維持・拡張）

- 既存エラーコード（`FORBIDDEN`, `NOT_FOUND`, `INVALID_INPUT`, `INTERNAL_ERROR`, `unknown_tool`）を維持。
- 失効 Worker は `StaleLease`、認可領域外チャンク参照は `FORBIDDEN`、非可逆・原本非保持の完全一致検証は `ExactOriginalStatus::Unavailable`。
