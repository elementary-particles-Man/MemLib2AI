# H. MLA-REFINE-005 / P1-B 実装・検証レポート

- **ブランチ**: `work/mla-refine-005`（起点: `b021220`、`main` 未変更）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **本番データ移行・削除**: ゼロ（隔離 `/tmp` のみで検証）
- **分離維持**: REFINE-004 残存未接続問題（MCP → `MediaJobQueue`）および REFINE-006 / 007 は未混入。

## 1. 実装ファイル
- [src/chunk_pool.rs](file:///mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/src/chunk_pool.rs)（新規）
- [src/lib.rs](file:///mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/src/lib.rs)（`pub mod chunk_pool;` の 1 行追加のみ）
- [tests/mla_refine_005_p1b_tests.rs](file:///mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/tests/mla_refine_005_p1b_tests.rs)（新規 4 試験）

## 2. 実装要件チェック

| 要件 | 実装内容 |
|---|---|
| 3 層 ID 分離 | `memory_id`（論理記憶）/ `input_sha256`（原本）/ `chunk_sha256`（物理チャンク） |
| 認可領域内共有 | `scopes/<scope_id>/chunks/<sha[..2]>/<sha>`。横断共有なし |
| コンパクト Manifest (`MLAC`) | 53B ヘッダ + 41B/chunk（9 チャンク時 **422 B**） |
| ハイブリッド決定論的選択・利得ゲート | `Passthrough` / `WholeZstd` / `Fixed16kZstd` / `Cdc4kZstd` を条件分岐で最小試行。`delta + manifest` の総追加容量で判定 |
| 非バイト整合原本経路維持 | `valid_bit_len % 8 != 0` は `NonByteAligned` で拒否し既存 `CompressionStore` を維持 |
| チャンク完全性検証 | 読取チャンクごとに非圧縮 SHA-256 検証＋全文復元 SHA-256 検証（破損時 `ChunkCorrupt`） |
| RAW 全文・範囲取得 | `restore_full` / `restore_range`（必要チャンクのみ展開） |
| 論理忘却・物理回収分離 | `forget_logical`（Tombstone のみ）/ `gc_unreferenced`（manifest 再計算＋`active_pins` 保護＋`dry_run`） |
| プロセス間排他 | POSIX `flock` 単方向順序（`.memories.lock` → `.gc.lock`）＋原子的 `tmp -> sync_all -> rename` |
| 再開可能移行 | `migrate_batch`（`dry_run`、バッチ上限、チェックポイント保存・再開） |

## 3. 実測・テスト結果
- `cargo build --release`: **警告 0 件**
- `cargo test --release`: **60 passed / 0 failed / 2 ignored**（既存 56 件全 PASS + 新規 P1-B 4 件 PASS）
- 候補選択オーバーヘッド実測（128 KiB テキスト、`--release`）:
  - 初回（`WholeZstd`）: **`2,398 us`**
  - 改版（`Cdc4kZstd` 採用）: **`2,227 us`**（`manifest=422 B`, `delta=22,042 B`, `chunks=77,343 B`, `manifests=704 B`, `memories=1,404 B`）

## 4. Rev.0 `MOPT-01〜14` 対応範囲
- **本フェーズ検証済み**: `MOPT-01`, `MOPT-02`, `MOPT-03`, `MOPT-04`, `MOPT-05`, `MOPT-06`, `MOPT-07`, `MOPT-08`, `MOPT-11`（既存契約維持）, `MOPT-12`（既存 56 試験回帰なし）, `MOPT-13`（忘却 `memory_id` 非復活）, `MOPT-14`（容量・選択時間実測）
- **対象外（後続フェーズ分離）**: `MOPT-09`（REFINE-006）, `MOPT-10`（REFINE-007）
