# MLA-SEMANTIC-INDEX-001 — MLA専用意味論タガー・集合型インデックス 設計書

## 1. 位置づけと継承元

- 根拠指示: `MLA-RESUME-001` P4
- 継承元: `SEMANTIC-SEARCH-001`（決定論的・ホスト側分離・LLM非依存）
- 外部参照注記: **`COSM-TAGG FINAL-001` は本ワークスペース内ではファイル未検出のため、内容を推測・捏造しない。** 本設計は確定要件のみを定義し、外部正本との照合が必要な項目は ADMIN 確定待ちとして分離する。

## 2. 基本原則

1. **インデックス非正本原則**
   - 正本は `SourceStore` / `ChunkPool` 上の原本のみとする。
   - インデックスは常に破棄・再生成可能な派生表現とする。
2. **Base64 / バイナリ非投入**
   - 投入対象は FC01 でポインタ化済みの Markdown / テキスト本文のみとし、Base64 本体や分離済みバイナリ本体は投入しない。
3. **LLM 非依存**
   - MLA コア（`SourceStore` / `ChunkPool` / 確定記憶）へ LLM 依存を持ち込まない。
4. **決定論とスコープ分離**
   - すべての辞書・集合・結果順序は決定論的（`BTreeMap` / ソート済み集合）とし、`scope_id` 境界をまたいだ混入を禁止する。

## 3. 基本データ構造

`概念 → TagID → Set<u64> → 原本位置`

| 構造体 | 責務 | 主なフィールド / 契約 |
|---|---|---|
| `TagDictionary` | 概念文字列と `TagID` の決定論的写像 | `scope_id: String`, `concept_to_id: BTreeMap<String, u64>`, `id_to_concept: BTreeMap<u64, String>` |
| `PostingSet` | `TagID` ごとの文書/アンカー連番集合 | `tag_id: u64`, `doc_ids: Vec<u64>`（昇順ユニーク、`AND` / `OR` / `DIFF` 集合演算を提供。将来 Roaring Bitmap へ置換可能な抽象境界） |
| `SourceAnchor` | `u64` 連番から原本位置への参照 | `doc_id: u64`, `source_sha256: String`, `scope_id: String`, `memory_id: Option<String>`, `byte_start: u64`, `byte_end: u64` |
| `TagSetQuery` | 集合演算クエリ | `scope_id: String`, `include_all: Vec<u64>` (`AND`), `include_any: Vec<u64>` (`OR`), `exclude: Vec<u64>` (`DIFF`), `limit: usize` |
| `SemanticIndex` | Hot/Warm 統合ハンドル | `dictionary`, `postings`, `anchors`, `source_generation`, `snapshot_sha256` |

## 4. 階層キャッシュ（Hot / Warm / Rebuild）

| 階層 | 保存先 | 用途 | 破損・不整合時の挙動 |
|---|---|---|---|
| **Hot** | オンメモリ | 高速な `AND` / `OR` / `DIFF` 集合演算 | Warm または Rebuild から再構築 |
| **Warm** | `representations/semantic-index/<scope_id>/snapshot.json`（派生領域） | 起動時即時ロード（`snapshot_sha256` 検証） | 整合失敗時は破棄し Rebuild へフォールバック |
| **Rebuild** | 正本 `SourceStore` / ポインタ化 MD から生成 | 原本 SHA・世代・tombstone 変更時、欠損・破損時 | 決定論的に全再生成（正本は無変更） |

## 5. 禁書庫・倫理評価・忘却との接続境界

- タグ集合取得前に、必ず以下の抽象境界を通過させる:
  - `AccessGate`: 既存 `AuthContext`（`Read` 権限・`allows_scope`）を検証。
  - `EthicsPolicyBoundary`: 禁書庫・倫理評価によるタグ集合の可視性制御フック。**未確定の倫理評価閾値・禁書庫判定ロジックは推測実装しない。**
- 論理忘却（tombstone）済み文書は、`doc_id` を集合から即座に除外し、再索引を拒否する。

## 6. ADMIN 確定待ち項目（未確定・推測実装禁止）

1. `COSM-TAGG FINAL-001` 外部正本との詳細フィールド・シリアライズ互換性照合
2. 倫理評価の定量閾値・スコア算出基準
3. 禁書庫の隔離レベル・解除権限・監査証跡形式

## 7. 段階的検証計画

1. 決定論テスト: 同一コーパスから 2 回構築した `TagDictionary` / `PostingSet` / `snapshot_sha256` が一致すること
2. 集合演算テスト: `AND` / `OR` / `DIFF` が参照実装と完全一致すること
3. 境界テスト: スコープ漏洩なし、tombstone 除外、Base64 非混入、Warm 破損からの自動 Rebuild
4. 接続境界テスト: `EthicsPolicyBoundary` モックによる拒否・通過の制御確認
