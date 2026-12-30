# MLA-SEMANTIC-INDEX-005 完了報告書

## 1. 概要

| 項目 | 内容 |
|---|---|
| WORK_ID | `MLA-SEMANTIC-INDEX-005` |
| ベース | `MemLib2AI main` @ `4febe0638e70b72395f2436f9995e6f1158cb106` / `COSM-BRG-ECO main` @ `44c3d7cac3a0c24e05bfaceb7d86743d9b0ac4f9` |
| `COSM-Relay` / `COSM-TAGG` 変更 | なし |
| 本番サービス停止・再起動・Worker導入 | なし |
| 本番データ削除・移行 | なし |
| 004 報告書再登録 | 不要（ADMIN 側で原本登録・Verify 済） |

## 2. 工程別実装・検証結果

### P0：常駐インデックス Worker（`src/semantic_tagger.rs`）
- `SemanticIndexWorker::start(...)` / `stop()` / `Drop` を実装。
- 起動時に `recover_interrupted()` を実行し、`IndexJobQueue` をバックグラウンド消費。
- 忘却済み記憶の処理拒否、ポインタ化 MD 優先読込（Base64 非投入）、原子的 Warm スナップショット更新を実装。
- Worker が停止しても原本登録・取得・Verify は継続可能。

### P1：`IndexJobQueue` の並行整合性（`flock` + `lease_epoch` / `fencing`）
- `IndexQueueLock`（Unix `flock(LOCK_EX)`）により全 `list -> modify -> save` を排他保護。
- `claim_next_for_worker`, `mark_indexed_fenced`, `mark_retry_fenced` を実装し、古い Worker の上書きを拒否。
- 4 スレッド × 10 件並行 enqueue テストでジョブ消失 0 件、recovery + reclaim 後の旧 lease 拒否を実証。

### P2：Hot 索引の共有不変化（`Arc<SemanticTagIndex>`）と SHA-256 無効化
- `load_hot_or_warm` を `Arc<SemanticTagIndex>` 共有返却へ変更し、検索ごとの索引全体 clone を解消（`Arc::ptr_eq` 一致確認済）。
- ファイル容量のみの検知を廃止し、スナップショット SHA-256 で同一サイズ・別内容の更新を確実に検知。

### P3：Warm 索引の物理容量最適化（`snapshot.json.zst`）& 構成要素別分析
- `save_warm_snapshot` で `snapshot.json` に加え `snapshot.json.zst`（zstd level 3）を原子的保存し、`load_warm_snapshot` が zstd 単体読込にも対応。
- `component_byte_breakdown()` による 10,000 文書時の内訳:
  - `postings`: `97,969 B`（0.8%）
  - `anchors`: `2,036,679 B`（16.6%）
  - `raw_observations`: `10,142,225 B`（82.6%）
  - `tombstones`: `7 B`

### P4：メディア物理格納（圧縮メタ単体読込契約）
- `load_pointerized_report_for` が `pointerized.meta.zst` を優先読込（`pointerized.json` 削除済みの隔離環境で単体復元確認済）。既存本番ファイルの削除・移行なし。

### P5：隔離環境 E2E 統合受入（`tests/semantic_index_005_tests.rs`）
- `mla_register` → 自動 enqueue → `SemanticIndexWorker` 消費 → MCP `mla_search(mode="semantic_tags")`（初回 `"warm"` → 2回目 `"hot"` `Arc` 共有）→ 論理忘却 → キャッシュ退避・再ロード後の非復活を一気通貫で確認。

### P6：規模拡張実測（1,000 / 10,000 文書・生成試験データ）

| 規模 | 構築時間 | Warm JSON | Warm zstd | 圧縮率 | Hot `Arc` 検索 | 正解ヒット数 |
|---|---|---|---|---|---|---|
| 1,000 | 25.80 ms | 1,366,153 B | **27,886 B** | **98.0% 削減 (49×)** | **169 µs** | 167 / 167 |
| 10,000 | 258.71 ms | 13,717,159 B | **232,920 B** | **98.3% 削減 (59×)** | **1,514 µs** | 1,667 / 1,667 |

※ 上記 1K/10K コーパスは生成試験データ（6 タグ均等分布）。

## 3. テスト・ビルド結果
- `cargo test --test semantic_index_005_tests`: **5 passed; 0 failed** (1.91s)
- `cargo test --test semantic_index_004_tests`: **4 passed; 0 failed** (1.55s)
- `cargo test --test semantic_index_003_tests`: **1 passed; 0 failed** (0.01s)
- `cargo test --lib semantic_tagger`: **5 passed; 0 failed** (0.00s)
- `cargo test --test lang_tmpfs_001_tests`: **13 passed; 0 failed** (0.00s)
- `cargo test --test media_integration_001_tests`: **4 passed; 0 failed** (1.06s)
- `cargo test --test mla_resume_001_acceptance_tests`: **2 passed; 0 failed** (0.22s)
- `cargo test --test mla_refine_005_cr2_integration_tests`: **8 passed; 0 failed** (0.88s)
- `cargo test --test mla_refine_005_cr4_integration_tests`: **5 passed; 0 failed** (0.03s)
- `cargo clippy --lib --tests`: **PASS** (3.13s、エラー 0)
- `cargo build --release`: **PASS** (9.48s)

## 4. 本番導入・切戻し手順（ADMIN 承認後のみ実施）
### 導入手順
1. 現行バイナリ・`catalog/`・`representations/` をバックアップ。
2. 新 Release バイナリを隔離ポートで起動し、`/health`・`mla_capabilities`・`SemanticIndexWorker` 起動/停止を確認。
3. メンテナンス枠でバイナリ切替後、`mla_search(mode="semantic_tags")` の `cache_tier` 遷移（`warm` → `hot`）および原本取得を確認。

### 切戻し手順
1. 直前のバックアップバイナリへ差し戻して再起動。
2. `representations/semantic-index/` は完全な派生データであり、原本 `SourceStore` / `ChunkPool` に影響せず破棄・再構築可能。
