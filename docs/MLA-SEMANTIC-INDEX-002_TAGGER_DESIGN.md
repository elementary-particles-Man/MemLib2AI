# MLA-SEMANTIC-INDEX-002 — MLA意味論タガー詳細設計書

## 1. 継承元・参照正本

- 継承元: `docs/MLA-SEMANTIC-INDEX-001_DESIGN.md`
- 外部正本（変更禁止・直接取得・精読済）:
  - リポジトリ: `https://github.com/elementary-particles-Man/COSM-TAGG`
  - 固定コミット: `80741bc49eb49bf65745fe1837913ff057bd712c`
  - 精読対象: `docs/FINAL_HANDOFF_001.md`, `docs/REPORT_FINAL_001.md`, `docs/CONNECTION_CONTRACT.md`, `src/parser_contract.rs`, `src/pipeline.rs`, `src/tag_quality.rs`
- プロトタイプ実装: `src/semantic_tagger.rs`（ゼロ外部依存・`unsafe`なし・LLM非依存）

## 2. `COSM-TAGG` から継承する確定契約

1. **無権限ワーカー原則**: Tagger は `TagPair` ID 発行・DB正本化・Authority書込みを行わない。
2. **固定 8B `TagPair`**: `(group_id: u32, tag_id: u32)`（Never-Reuse）。
3. **構造ロールと意味内容の厳密分離 (`SpanKind`)**:
   - `SpanKind::Role`（見出し・クエリ等の構造ラベル）は `analyzed_ranges` 計算にのみ使用し、意味論タグ候補へ漏洩させない。
   - `SpanKind::Content` のみ候補化する。
4. **確定観測と推定候補の厳密分離 (`CandidateOrigin`)**:
   - `ConfirmedObservation`（辞書完全一致・形式/EXIF/構造確定観測）
   - `StatisticalCandidate`（YAKE等の統計抽出）
   - `UnresolvedCandidate`（曖昧一致・辞書未登録概念）
5. **順序独立な集約 (`consolidate_candidates`)**:
   - グループ化**前**に未解決の `ConfirmedObservation` を `UnresolvedCandidate` へ降格させることで、入力順列に依存しない決定論的結果を得る。
6. **非破壊グルーピング**: 根拠（`provenances`）を削除しない。

## 3. 前段階パイプライン（タガー詳細設計）

| 段 | 責務 | 入力 | 出力 | 備考 |
|---|---|---|---|---|
| 1 | 文書構造・会話構造・意味論的観測抽出 | ポインタ化MD（Base64非投入） | `RawCandidate[]` + `SpanKind` | `http://`/`https://` 外部URLは非バイナリ |
| 2 | 概念とタグ辞書の対応 | `RawCandidate[]` + `TagDictionary` | `ConsolidatedCandidate[]` | 辞書バージョンを記録 |
| 3 | 根拠・原本位置・解析世代の記録 | 観測スパン | `TagProvenance` | `pointerized_span` と `original_span` を併記 |
| 4 | 派生保存・再利用 | `SemanticTagIndex` | Warm スナップショット | 破棄・再生成可能（非正本） |
| 5 | 辞書更新時の再分類 | 保持済み `raw_observations` + 新 `TagDictionary` | 更新済み `postings` | 原本不変のまま再分類 |
| 6 | 集合演算検索 | `TagPair[]` | `AND` / `OR` / `DIFF` → `SourceAnchor[]` | tombstone 即時除外・スコープ分離 |

## 4. 外部AIと決定論的索引構築の責務分離

- **外部AI（任意・MLAコア外）**: 意味論的分類候補・同義語候補・曖昧ラベル提案を生成し、常に `StatisticalCandidate` または `UnresolvedCandidate` として供給する。
- **決定論的索引構築（MLA側）**: 供給済み `TagDictionary` に完全一致する `ConfirmedObservation` のみを正式候補化し、`概念 → TagID → Set<u64> → 原本位置` を構築する。
- MLAコア（`SourceStore` / `ChunkPool`）に LLM 必須依存を持ち込まない。

## 5. 既存 `semantic-search/semantic_search.py` 監査結果

- **再利用可能**:
  - `tokenize`（Unicode 単語抽出・`casefold` 正規化）
  - `Document` / `SearchResult` の出典・`scope_id` 必須契約
  - `SemanticIndex` の TF-IDF コサイン類似度・tombstone 除外・決定論的ソート（`(-score, source_id)`）
- **そのまま流用しない点**:
  - Python 単体 TF-IDF は `TagPair` 集合演算・`SpanKind::Role` 分離・`CandidateOrigin` 分離・`original_span`/`pointerized_span` 二重アンカーを持たないため、ホスト側補助検索として維持し、集合型タグ索引は Rust `semantic_tagger` 系で実装する。

## 6. 未確定事項（推測実装禁止）

- `COSM-OS/DB Authority` 正式 `(FS_UUID, DataID)` との ABI 接続
- 倫理評価閾値・禁書庫の隔離/解除権限仕様
- `SemanticTagSet:u16[]` と `TagPair` の正式射影
