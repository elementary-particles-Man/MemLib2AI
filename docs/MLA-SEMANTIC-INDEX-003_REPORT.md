# MLA-SEMANTIC-INDEX-003 完了報告書

## 1. 概要

| 項目 | 内容 |
|---|---|
| WORK_ID | `MLA-SEMANTIC-INDEX-003` |
| ベース | `MemLib2AI main` @ `19691ba3dc3053c68c1742f06ac44faf04d92a55` / `COSM-BRG-ECO main` @ `dec860ddadc88b771b85f9770785884c7b1d4c0d` |
| `COSM-Relay` / `COSM-TAGG` 変更 | なし |
| 本番サービス停止・再起動 | なし |
| 本番データ削除・移行 | なし |
| Glimmer 稼働確認 | `status: ok` (`muse-glimmer-1.5-30b`) |

## 2. 工程別実装・検証結果

### P0：既存プロトタイプの是正（`src/semantic_tagger.rs`）
- **P0-01（概念正規化）**: `COSM-TAGG`（`80741bc::src/lib.rs:115-132`）の `normalize_label` 契約を直接移植（Unicode 空白・`_`・`-` の単一 `' '` 集約、前後トリム、完全 Unicode `to_lowercase()`、`c++` ≠ `c` および日本語・全角文字保全）。
- **P0-02（集合更新）**: 同一 `doc_id` 再索引時に旧 posting を削除してから新集合を挿入し、検証エラー時は旧状態を 100% 維持。
- **P0-03（決定論強化）**: `TagProvenance::sort_key` で全フィールド（`pointerized_span`, `original_span`, `source_sha256`, `source_generation`, `parser_id`, `parser_revision`, `rule`）による順序独立性を保証。

### P1：意味論観測パイプライン
- `observe_markdown_document` を実装（`src/parser.rs::parse_source` 再利用、見出し → `SpanKind::Role` 分離、コードブロック / `mla://media/` / `data:...;base64,...` 除外、辞書最長一致による複合概念抽出、`analyzed_ranges` / `unanalyzed_ranges` 厳密補集合計算、`ExternalCandidateInput` 外部 AI 候補境界 — LLM 非依存）。

### P2：原本位置との完全結合
- `src/media_integration.rs` に `SpanSegment` / `build_span_segments` / `map_pointerized_span_to_original` を追加。
- ポインタ跨ぎなど確定不能なスパンは `None` を返却し、架空の位置を生成しない。
- 実測: 混在コーパス（日本語・英語・重複 PDF・会話途中添付）で **`exact_spans = 11/11`**（100% バイト一致）。

### P3：集合型インデックス本実装（Hot / Warm / Rebuild）
- **Hot**: `BTreeMap<TagPair, BTreeSet<u64>>` + `query_and` / `query_or` / `query_diff` / `query_compound`。
- **Warm**: `representations/semantic-index/<scope_id>/snapshot.json`（決定論シリアライズ、SHA-256 検証、`.tmp` + `rename` 原子的更新）。破損スナップショットは fail-closed。
- **Rebuild**: `rebuild_from_entries`（tombstone 済み `doc_id` / `source_sha256` は絶対に復活させない）。

### P4：MLA 実経路接続
- `src/mla/retrieval.rs` の `mla_search` に `mode: "semantic_tags"` を追加（既存全文検索・FM-index・TF-IDF を破壊せず追加経路として成立）。
- `AuthContext`（`Read` + `allows_scope`）および忘却状態フィルタを強制。

### P5：メディア物理格納最適化・監査
- 隔離環境実測（`chat/session.md`、重複 PDF 添付）:
  - `orig = 1704 B` / `pointerized_md = 416 B` / `restoration_meta = 2708 B` / `separated_binary = 564 B`
  - `exact_original_reconstructible = true`, `sha256_verified = true`
- 既存原本の無断削除なし。

### P6：倫理ブートストラップ接続確認
- `MLA-RESUME-002` の `discover_and_bootstrap` 成果（24/24 PASS、`initialize` → `mla_capabilities` → `mla_read(RAW)` → SHA-256 検証 → `mla_verify` → 非強制提示準備、`AdoptionState.UNDECLARED` / `can_use_mla=True`）を維持。

### P7：実データ検証（混在コーパス 5 文書）
- `build_ms = 5.80 ms` / `snap_bytes = 11515 B`
- `sem_query_us = 611 µs`（ディスク Warm ロード含む） / `ft_query_us = 10 µs`（インメモリ走査）
- `exact_spans = 11/11`
- 所見: 小規模コーパスの単発速度ではインメモリ全文走査が高速。意味論集合インデックスは `TagPair` 集合演算（`AND`/`OR`/`DIFF`）・スコープ分離・tombstone 排除・二重アンカー（原本位置↔ポインタ位置）に強みがあり、組合せ利用が有効。

## 3. テスト・ビルド結果
- `cargo test --lib semantic_tagger`: **5 passed; 0 failed** (0.00s)
- `cargo test --test semantic_index_003_tests`: **1 passed; 0 failed** (0.01s)
- `cargo test --test lang_tmpfs_001_tests`: **13 passed; 0 failed** (0.00s)
- `cargo test --test media_integration_001_tests`: **4 passed; 0 failed** (1.08s)
- `cargo test --test mla_resume_001_acceptance_tests`: **2 passed; 0 failed** (0.22s)
- `cargo test --test mla_refine_005_cr2_integration_tests`: **8 passed; 0 failed** (0.88s)
- `cargo test --test mla_refine_005_cr4_integration_tests`: **5 passed; 0 failed** (0.03s)
- `cargo build --release`: **PASS** (8.95s)

## 4. 残存事項（推測実装なし）
- `COSM-OS/DB Authority` 正式 ABI 接続
- 倫理評価閾値・禁書庫の隔離/解除権限仕様
- 通常登録/大容量登録時の自動 Warm インデックス更新トリガ（現在は辞書・観測の明示再索引経路で動作）
- 本番反映および既存データ移行の ADMIN 承認
