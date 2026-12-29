# MLA-SEMANTIC-INDEX-004 完了報告書

## 1. 概要

| 項目 | 内容 |
|---|---|
| WORK_ID | `MLA-SEMANTIC-INDEX-004` |
| ベース | `MemLib2AI main` @ `c8140ad399a564951191c807f0f14760d41027a8` / `COSM-BRG-ECO main` @ `c0f0192496b5fbe30b53822f12d5c77d923a40c0` |
| `COSM-Relay` / `COSM-TAGG` 変更 | なし |
| 本番サービス停止・再起動 | なし |
| 本番データ削除・移行 | なし |
| 003 報告書再登録 | 不要（ADMIN 側で原本登録・Verify 済） |

## 2. 工程別実装・検証結果

### P0：自動索引更新（`src/semantic_tagger.rs` / `src/mla/register.rs` / `src/mla/large_ingest.rs`）
- `IndexJobState::{Unindexed, Indexing, Indexed, RetryPending}` および永続・原子的 `IndexJobQueue`（`representations/semantic-index/index-jobs.jsonl`）を実装。
- `mla_register` および `mla_register_commit` から `.md` 登録成功後に非同期ジョブを自動投入（重複排除・異常終了後の `recover_interrupted` → `RetryPending`・索引失敗が原本登録を失敗させない分離設計）。

### P1：Hot / Warm / Rebuild 実運用統合
- `load_hot_or_warm`（プロセス内 `OnceLock<Mutex<BTreeMap<(PathBuf, String), HotEntry>>>`）および `evict_hot_scope` / `evict_hot_all` を実装。
- Warm ファイル長変化を検知して自動再ロードし、`mla_search` 応答に `cache_tier`（`"hot"` / `"warm"`）を返却。

### P2：意味論検索 MCP 契約の完成（`src/mla/retrieval.rs`）
- `tools/list` の `mla_search` スキーマに `mode`, `include_all`, `include_any`, `exclude`, `limit`, `cursor` を反映。
- `TagPair` の厳密な `u32` 範囲検証（負値・非整数・`> u32::MAX` を `INVALID_INPUT` で拒否）、空条件拒否、`limit >= 1` / `cursor` ページング（`total_matched`, `count`, `next_cursor`）、現行 `SourceStore` 忘却状態フィルタを実装。

### P3：意味論辞書の成長経路
- `SemanticTagIndex::unresolved_backlog()` を実装し、未解決概念・外部 AI 統計候補を根拠付きで決定論的に蓄積（正式 `TagPair` ID 発行は行わない）。
- **検証で再確認した安全契約**: 外部 AI 由来の `UnresolvedCandidate` は辞書に同名ラベルが追加されても自動昇格せず、確定観測・再観測経路を通じてのみ `ConfirmedObservation` として resolved になる。

### P4：メディア物理格納最適化（`src/media_integration.rs`）
- 復元メタ `pointerized.json` を minified JSON 化し、縮小する場合に `pointerized.meta.zst`（既存 `zstd` クレート利用）を併置。
- 実測比較（重複 PDF 添付 `chat/session.md`、`orig_md = 1,704 B`、SHA-256 完全復元確認済）:
  - 旧 pretty JSON: `2,708 B`
  - compact JSON: `2,132 B`（-21.3%）
  - `pointerized.meta.zst`: **`578 B`（-78.7%）**
  - `ptr_md (412 B) + zstd_meta (578 B) + sep_pdf (564 B)` = **`1,554 B` < `1,704 B` 原本MD**

### P5：コーパス規模拡張・実測（30 回反復、中央値 / p95）
| 規模 | 実文書 / 生成 | 総バイト | タグ数 | 構築時間 | Warm容量 | Warm 中央値 / p95 | Hot 中央値 / p95 | 全文走査 中央値 / p95 |
|---|---|---|---|---|---|---|---|---|
| 50 | 40 / 10 | 191,801 B | 6 | 25.01 ms | 357,386 B | 16,151 / 16,476 µs | **10 / 14 µs** | 1,287 / 1,322 µs |
| 200 | 40 / 160 | 200,951 B | 6 | 28.81 ms | 600,209 B | 27,215 / 27,727 µs | **41 / 48 µs** | 1,355 / 1,361 µs |

- 実測所見: `n=200` で Hot 意味論検索は全文走査比 **33 倍高速**、Warm 毎回ロード比 **664 倍高速**。

### P6：統合回帰・ビルド結果
- `cargo test --test semantic_index_004_tests`: **4 passed; 0 failed** (1.52s)
- `cargo test --lib semantic_tagger`: **5 passed; 0 failed** (0.00s)
- `cargo test --test semantic_index_003_tests`: **1 passed; 0 failed** (0.01s)
- `cargo test --test lang_tmpfs_001_tests`: **13 passed; 0 failed** (0.00s)
- `cargo test --test media_integration_001_tests`: **4 passed; 0 failed** (1.06s)
- `cargo test --test mla_resume_001_acceptance_tests`: **2 passed; 0 failed** (0.23s)
- `cargo test --test mla_refine_005_cr2_integration_tests`: **8 passed; 0 failed** (0.89s)
- `cargo test --test mla_refine_005_cr4_integration_tests`: **5 passed; 0 failed** (0.03s)
- `cargo clippy --lib --tests`: **PASS** (3.74s、エラー 0)
- `cargo build --release`: **PASS** (9.16s)

## 3. 残存課題（推測実装なし）
- `COSM-OS/DB Authority` 正式 ABI・正式 `TagPair` 採番接続
- 倫理評価閾値・禁書庫の隔離/解除権限仕様
- `IndexJobQueue` を常駐バックグラウンドスレッドで自動消費する運用ワーカー起動設定
- 本番反映および既存データ移行の ADMIN 承認
