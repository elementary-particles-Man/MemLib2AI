# MLA-SEMANTIC-INDEX-006 完了報告書（本番導入候補 RC）

## 1. 概要

| 項目 | 内容 |
|---|---|
| WORK_ID | `MLA-SEMANTIC-INDEX-006` |
| ベース | `MemLib2AI main` @ `76c3a433701aa918b802f51b1f8a3ab0f8ee46fd` / `COSM-BRG-ECO main` @ `8c4e3b982cc4a9a814b15e49004178ae33b8b254` |
| `COSM-Relay` / `COSM-TAGG` 変更 | なし |
| 本番サービス停止・再起動 | なし |
| 本番データ削除・移行 | なし |
| 005 報告書再登録 | 不要（ADMIN 側で原本登録・Verify 済） |

## 2. 工程別実装・検証結果

### P0：Hot 索引の真の常駐化（`snapshot.rev` 方式）
- `save_warm_snapshot` が極小の `snapshot.rev`（`<generation>:<stored_len>:<payload_sha256>`、`73 B`）を原子的保存。
- `load_hot_or_warm` は Hot ヒット時に **`snapshot.rev` のみ**を読み込み、Warm 全体読込・SHA-256 再計算を廃止。
- 同一サイズ・異内容更新も `payload_sha256` 差分により確実に無効化。
- 実測（200 文書）: `rev_bytes = 73 B` / `warm_us = 6,115 µs` / **`hot_us = 11 µs`**（約 **556 倍高速**）。

### P1：Worker 公開処理の整合性
- Warm 公開**前**に `queue.verify_lease(...)` で lease を検証し、古い Worker による新世代 Warm 上書きを防止。
- 初回不在（`warm snapshot not found`）と破損を厳密に区別し、破損時は空索引で置換せず既存ファイルを保持して `RetryPending` に記録。

### P2：Worker ライフサイクル終端状態
- `IndexJobState` に終端状態 `SkippedForgotten` および `FailedPermanent` を追加し、`mark_state_fenced` を実装。
- 忘却済みジョブが `RetryPending` へ戻り続ける構造を是正。存在しない原本も `FailedPermanent` として終端化し、他ジョブの処理継続を阻害しない。

### P3：圧縮格納方式の収束（zstd 単体格納）
- `save_warm_snapshot` は zstd 圧縮が縮小する場合 **`snapshot.json.zst` のみ**を保持し、旧非圧縮 `snapshot.json` を削除して不要な併置を解消。
- `load_warm_snapshot` は `snapshot.json.zst` 優先（後方互換で `snapshot.json` も読込可）。

### P4 / P5：実 COSM 文書 42 件の非破壊再索引・品質評価
- 対象: `MemLib2AI/docs/*.md` **42 文書**（生成データ 0 件、本番データ非接触）
- 総容量: `201,014 B` / `tags = 6` / `obs = 523` / `reindex_ms = 26.74 ms`
- **圧縮 Warm 容量 (`snapshot.json.zst`): `9,181 B`**（原文書比 **4.6%**）
- 検索品質実測:
  - `tmpfs` 検索: `6 件`（`MLA-LANG-TMPFS-001.md` を的確に取得）
  - `semantic AND 報告書`: `3 件`（見出し `SpanKind::Role` を除外し、本文出現のみ一致）
  - `semantic AND 設計書 NOT 報告書`（DIFF 除外）: AND 結果と重複 0 件を確認

### P6：回帰試験・ビルド結果
- `cargo test --test semantic_index_006_tests`: **3 passed; 0 failed** (0.05s)
- `cargo test --lib semantic_tagger`: **5 passed; 0 failed** (0.00s)
- `cargo test --test semantic_index_005_tests`: **5 passed; 0 failed** (1.91s)
- `cargo test --test semantic_index_004_tests`: **4 passed; 0 failed** (1.63s)
- `cargo test --test semantic_index_003_tests`: **1 passed; 0 failed** (0.01s)
- `cargo test --test lang_tmpfs_001_tests`: **13 passed; 0 failed** (0.00s)
- `cargo test --test media_integration_001_tests`: **4 passed; 0 failed** (1.06s)
- `cargo test --test mla_resume_001_acceptance_tests`: **2 passed; 0 failed** (0.22s)
- `cargo test --test mla_refine_005_cr2_integration_tests`: **8 passed; 0 failed** (0.88s)
- `cargo test --test mla_refine_005_cr4_integration_tests`: **5 passed; 0 failed** (0.03s)
- `cargo clippy --lib --tests`: **PASS** (2.42s、エラー 0)
- `cargo build --release`: **PASS** (9.76s)

## 3. 本番導入候補仕様・導入/切戻し手順（ADMIN 承認後のみ実施）
### 維持契約
- 既存 systemd ユーザーサービス、保存先、Bearer 認証設定、16 ツール MCP 契約、`resolution: "RAW"` 契約を完全維持。
- `COSM-OS/DB Authority` ABI・倫理評価閾値・禁書庫仕様は未確定のため推測実装なし。

### 導入手順
1. 現行バイナリ・`catalog/`・`representations/` をバックアップ。
2. 新 Release バイナリを別ポートの隔離環境で起動し、`/health`・`mla_capabilities`・`mla_search(mode="semantic_tags")`・`mla_read(pointer=...)`・倫理ブートストラップ疎通を確認。
3. ADMIN 承認のメンテナンス枠でバイナリを切り替えて再起動。

### 切戻し手順
1. 異常時はバックアップ済み直前バイナリへ差し戻して再起動。
2. `representations/semantic-index/` は非正本の派生データであり、原本 `SourceStore` / `ChunkPool` を損なわず破棄・再構築可能。
