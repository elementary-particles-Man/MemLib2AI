# A. 現行実装照合報告書（MLA-REFINE-005 / P0）

- **基準 HEAD**: `6ce432bd061ef1c8ca86254bb414add2e3020782`（`origin/main` と一致確認済み）
- **照合基準に関する注記**: 指示に記載の「記憶最適化基本設計書 Rev.0」は本環境の `docs/` および MLA ストア内検索（`"記憶最適化"`, `"Rev.0"`, `"REFINE-005"`, `"最適化"`, `"CDC"`）で未発見（0 件）であった。したがって本報告書は、未確認文書を既読扱いせず、**指示の調査対象 1〜9・設計条件・既存リポジトリ文書・現行 `src/` 実装**を直接照合根拠とする。
- **変更境界**: P0 では製品コード（`src/`）および本番データを一切変更していない。

## 1. 調査対象 1〜9 の逐条照合結果

| # | 調査対象 | 分類 | コード上の根拠 | 所見・不足点 |
|---|---|---|---|---|
| 1 | 論理記憶 ID・原本 SHA・物理格納 ID の分離 | **部分実装済み** | `src/source.rs:295-312` (`SourceRecord`), `src/source.rs:441-456` (`catalog/aliases.jsonl`), `src/media.rs:167-182` (`MediaManifest`) | 複数論理名 (`aliases.jsonl`) と `input_sha256` / `stored_sha256` の分離は実装済み。しかし `SourceRecord` では `source_id == source_sha256` のままで、独立した論理記憶 ID (`memory_id`) と物理格納 ID (`blob_id`) の 3 層分離は未実装。 |
| 2 | 論理出典・プロジェクト・認可境界 | **部分実装済み** | `src/mla/mod.rs:12-20` (`AuthContext`), `src/mla/discovery.rs:65-100` (`allows_scope`) | `AuthContext::allows_scope(&sha)` による原本 SHA 単位の認可強制は是正済み。しかし `SourceRecord` / `aliases.jsonl` に `project_id` / `tenant_id` / 認可ドメイン属性がなく、カタログ駆動の PJ 分離・認可ドメイン境界は未実装。 |
| 3 | 論理忘却と物理回収の分離 | **未実装（設計変更必要）** | `src/source.rs:537-615` (`forget_source`) | 現行の `forget_source()` は Tombstone 公開 → 原本ファイル削除 → 明示供給派生物削除を一体で実行する。エイリアス／論理記憶単位の「論理忘却」と、参照ゼロ確認後の「物理回収（GC）」は未分離。 |
| 4 | `CompressionStore` 及び既存フレーム共有機構 | **部分実装済み** | `src/compression.rs:133` (`CompressionStore`), `src/compression.rs:108` (`FrameIndexEntry`), `src/compression.rs:1924` (`frame_merkle_root`) | 単一原本内のフレーム構造・Merkle root・Bloom 検索・サイドカー再水和は実装済み。複数原本を跨ぐフレーム共有プール／参照カウンタは未実装。 |
| 5 | CDC 導入の必要性と既存方式との実測比較 | **未実装** | リポジトリ内に CDC 実装なし（`D-dedup-cdc-benchmark.md` 参照） | 隔離環境での実測では、編集挿入版 10 件コーパスで現行原本単位 dedup `1.0004x` に対し CDC (avg 4KiB) は `0.2160x`、無関係データでは `+1.46%` オーバーヘッド。導入は認可領域内・テキスト/ログ系の派生層から段階適用すべき。 |
| 6 | `BitOrder` / `valid_bit_len` の完全維持 | **是正済み（維持）** | `src/compression.rs:99,1390,1503,1653,1658`, `src/bits.rs` | `original_bit_order` / `valid_bit_len` の往復保持と範囲検証が単体テスト含め維持されている。新規チャンクプール導入時もチャンク層の下位に置かずバイト列層と分離して維持する。 |
| 7 | MCP 取得経路と `R0`〜`RAW` の実装整合性 | **是正済み** | `src/mla/retrieval.rs:120-160`, `src/resolution.rs:282` (`MemoryStore::read`) | `mla_read` は `MemoryStore::read()` に接続され、`R0`〜`R3` と `RAW` が実効差を持って動作（生成要約なし、範囲・世代・`receipt` 保全）。 |
| 8 | マルチプロセス排他・世代管理・GC 安全性 | **部分実装済み** | `src/source.rs:832` (`CatalogLock` POSIX `flock`), `src/media.rs:604` (`MediaQueueLock` `flock`), `src/media.rs:367` (`lease_epoch`) | `catalog/.sources.lock`・`catalog/.media-jobs.lock`・`.mla-oauth-state.lock` のプロセス間 `flock` および Worker fencing token (`lease_epoch`) は実装済み。**物理 GC 自体は未実装**（参照カウンタ・Mark-Sweep・猶予期間・忘却 Tombstone との協調が必要）。 |
| 9 | REFINE-003/004 の媒体保存契約との整合性 | **部分実装済み** | `src/media.rs:167-209` (`MediaManifest`), `src/media.rs:861-990` (`run_one_and_update_manifest_with_lease`) | 契約分離・サイズ回帰ガード・fencing token・heartbeat は実装済み。ただし **MCP サーバー経路 (`src/mla/`) からは未接続**（下記 §2 参照）。 |

## 2. REFINE-004 最終報告で省略された 2 点の監査結果

### 2.1 MCP から変換 Queue・Manifest までの接続経路
- **実測結果**: `grep -rn "MediaJobQueue\|media::\|ExternalCliEncoder\|save_media_manifest" src/mla/ src/bin/` → **0 件（`NOT WIRED`）**。
- **分類**: **未実装（未接続）**。
- **意味**: 現行 `mla_register` は `SourceStore::register_file_with_logical_path()` のみを呼び、テキスト系原本の登録・`source-map.json` 生成・`catalog/sources.jsonl` + `sources.idx` 更新で完了する。`src/media.rs` の `MediaJobQueue` / `ExternalCliEncoder` / `save_media_manifest` はライブラリ単体・テスト単体で検証済みであり、HTTP/stdio MCP および CLI からの自動 enqueue・Worker 起動・Manifest 参照 API は次フェーズ（P1以降）で接続する必要がある。**現時点で未確認のため PASS 扱いしない。**

### 2.2 媒体別の全格納オーバーヘッド
- REFINE-004 最終報告では媒体 3 種合計（入力 `991,188 B` / 派生物 `186,089 B` / 非保持 `0.188x` / 保持 `1.188x`）とテキスト 1 件分の索引・Catalog オーバーヘッド（`1,061 B`）を測定した。
- **未測定として明示する項目**: 媒体ごとに `representations/<sha>/manifest.json`（約 400〜600 B/件）、`catalog/media-jobs.jsonl`（約 350〜500 B/件）、および動画構造索引（`timestamps.json` / `scene-changes.json` / `keyframes.avif.json` / `transcript.json`）を含めた**実運用の媒体別フルオーバーヘッド**は未計測。P1 で実ストア構成のまま再計測する。
