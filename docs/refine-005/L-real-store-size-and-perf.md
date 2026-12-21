# L. 実ストア総容量・性能再測定結果（CR-005-P1B-001）

測定条件: Linux x86_64、`cargo test --release`、隔離 `/tmp` ストア（本番辞書非使用）。

## 1. MCP E2E 実ストア総容量（`cr06_cr15_mcp_e2e_chunk_pool_dedup_auth_and_bit_order`）

| 指標 | 実測値 |
|---|---:|
| 入力原本合計（`v1.md` + 改版 `v2.md`） | `131,097 B` |
| `sources/<sha>/original.*` 重複作成 | `0 B`（不存在） |
| `scopes/pj-a/` 物理総量（`chunks` + `manifests` + `memories.jsonl`） | **`22,495 B`** |
| 実格納比 | **`0.172×`**（82.8% 削減） |

## 2. 候補選択レイテンシ・内訳（`mopt_01_02_03_hybrid_selection_compact_manifest_and_range_read`）

128 KiB 合成テキスト（初回 `WholeZstd` → 改版 `Cdc4kZstd`、CR-02 既存チャンク実体検証・CR-12 メタデータオーバーヘッド算入後）。

| 項目 | 実測値 |
|---|---:|
| 初回（`WholeZstd`）候補選択時間 | **`1,632 us`** |
| 改版（`Cdc4kZstd`）候補選択時間 | **`1,589 us`** |
| 改版 Manifest サイズ（9 チャンク） | `422 B` |
| 改版 差分追加チャンク容量 | `22,042 B` |
| スコープ総 `chunks/` | `77,343 B` |
| スコープ総 `manifests/` | `704 B` |
| スコープ総 `memories.jsonl` | `1,404 B` |
| スコープ総 `tombstones/` | `0 B` |
| **スコープ合計実格納** | **`79,451 B`** |

## 3. 既存 P1-A / REFINE-002 比較成果の保全

- [G-p1a-rust-comparison-report.md](file:///mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/docs/refine-005/G-p1a-rust-comparison-report.md)（P1-A 比較試作）は未変更・保全済み。
