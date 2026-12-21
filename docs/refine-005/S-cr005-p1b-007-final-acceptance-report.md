# S. MLA-REFINE-005 / CR-005-P1B-007 最終受入試験報告

- **対象コミット**: `99cdf986a2e2ddc5bc2751ef09940a39777e4cad`
- **作業ブランチ**: `work/mla-refine-005`（`main` 未変更、本番反映・本番データ移行ゼロ）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **ビルド / テスト**: `cargo build --release` **警告 0 件** / `cargo test --release` **110 passed / 0 failed / 2 ignored**（既存 106 + CR7 最終受入 4）

## 1. CR7-01〜CR7-04 対応結果

| ID | 内容 | 状態 | 根拠 |
|---|---|---|---|
| **CR7-01** | バリア同期付き実 OS 子プロセス競合試験（`legacy` / `chunk_pool` 双方）。子が `SourceDocument` open＋忘却前正常読取を確認後に `child.ready` を通知し、親が `forget_memory()`＋実 GC（`chunk_pool`）を実行。兄弟論理記憶生存と実 HTTP MCP `receipt.sha` / `receipt.source_generation` 一致も確認。 | **PASS** | `cr7_01_sync_multiprocess_race_legacy`, `cr7_01_sync_multiprocess_race_chunk_pool` |
| **CR7-02** | `src/source.rs`: `source_for_record()` および `source_by_memory_id()` の `chunk_pool` 分岐で `CompactManifest::from_bytes()` ヘッダのみ検証（**全チャンク展開なし**）。`input_sha256` / `physical_layout_version` / `raw_len` 不一致を open 時に即拒否。 | **PASS** | `cr7_02_chunk_pool_source_for_record_validates_manifest_header_only` |
| **CR7-03** | `src/source.rs`: `SourceDocument::read_byte_range()` の `legacy` 分岐で共有 `CatalogLock::acquire(&self.root, false)` を保持したまま Tombstone 確認と `File::open`/`seek`/`read_exact` を実行（忘却 `LOCK_EX` と厳密線形化、二重ロック・全原本再ハッシュなし）。 | **PASS** | `cr7_01_sync_multiprocess_race_legacy`, `cr4_02_legacy_verified_open_and_range_read_perf` |
| **CR7-04** | `legacy unscoped + explicit memory_id` の独立論理忘却（設計境界保留、永続化規約変更なし）。下記 §4 参照。 | **設計境界保留（採択待ち）** | コード未変更 |

## 2. CR7-01 同期競合試験 実測数値

| 方式 | `ok_reads` | `denied_reads` | `race_iters` | 忘却後新規 open | 兄弟生存 | 実 HTTP receipt SHA / gen |
|---|---:|---:|---:|---|---|---|
| `legacy` | **`234`** | **`2`** | **`234`** | 拒否 | 生存 | 一致 |
| `chunk_pool`（実 GC 込） | **`116`** | **`3`** | **`117`** | 拒否 | 生存 | 一致 |

## 3. 容量・性能回帰測定（`--release`、隔離 `/tmp`）

- **CR2-06 ストア全体容量**（原本合計 `196,656 B`）:
  - `legacy`: 論理 `201,063 B` / 実ディスク `221,184 B`
  - `chunk_pool`: 論理 **`40,647 B`**（**`0.202×`**） / 実ディスク **`69,632 B`**（**`0.315×`**）
  - `memories.jsonl` 実測平均: **`301 B / record`**
- **CR4-02 `legacy` 検証済み open + 共有ロック付き範囲読取**:
  - `size=68,020 B`: `open_verified_us=525 us` / `range_read_us=15 us`（CR7-03 共有ロック追加分は +10 us 程度、再ハッシュなし）

## 4. CR7-04：`legacy unscoped + explicit memory_id` 独立論理忘却の設計案

- **現状**: Tombstone 格納先は `scopes/<scope_id>/tombstones/<memory_id>.json`（`scope_id` 必須）。`scope_id=None` のレコードは SHA 単位の `forgotten/<sha>.json` 契約。
- **案 A（推奨・現行維持）**: 独立論理忘却を要する登録には `scope_id` 指定を必須化（`default` 等）。新規ディレクトリ規約不要、後方互換性完全維持、データ移行不要。
- **案 B（拡張案）**: `forgotten/memories/<memory_id>.json` を追加し、`forget_memory_unscoped(memory_id, reason)` を新設。既存 `forgotten/<sha>.json` とは非干渉で後方互換性維持、既存ストア移行不要だが、回収・監査対象ディレクトリが 1 箇所増える。
- **非 Unix 実機排他検証**: **`BLOCKED`**（Linux x86_64 ホスト上のみのため未実行）。
