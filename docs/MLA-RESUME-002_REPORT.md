# MLA-RESUME-002 完了報告書

## 1. 概要

| 項目 | 内容 |
|---|---|
| WORK_ID | `MLA-RESUME-002` |
| ベース | `MemLib2AI` `main` @ `f0e4eca4de1f4d9768c187235c650557ef564c07` |
| `COSM-TAGG` 参照正本 | `80741bc49eb49bf65745fe1837913ff057bd712c`（変更なし・直接取得精読） |
| `COSM-Relay` 変更 | なし |
| 本番サービス停止・再起動 | なし |
| 本番データ削除・移行 | なし |

## 2. 実施内容

### 2.1 メディア物理格納・可逆監査
- `src/media_integration.rs`: `StorageAuditReport` および `audit_lossless_bundle` を追加。
  - 可逆保存対象（`LosslessRequired`）は、ポインタ化MD + 復元メタ + 分離バイナリ原本から元MDを SHA-256 完全一致で復元できることを検証。
  - 非可逆保存対象（`LossyAllowed`、かつ `original_retained == false`）では `exact_original_reconstructible: false` / `sha256_verified: false` を正直に返却し、完全復元可能とは主張しない。
  - 既存原本の無断削除・本番データ移行は未実施。

### 2.2 倫理ブートストラップ実利用経路接続
- `COSM-BRG-ECO/ethics-bootstrap/mcp_bootstrap_client.py`: `discover_and_bootstrap` を追加。
  - 実際の起動順序 `initialize` → `mla_capabilities`（`ethics_bootstrap` ディスクリプタ取得）→ `mla_read(RAW)` → 独立 SHA-256 検証 → `mla_verify` → 非強制提示準備を接続。
  - 採用は強要せず、`AdoptionState.UNDECLARED`・`can_use_mla=True`・本人意思継承契約を維持。
- 新規テスト `ethics-bootstrap/tests/test_ethics_discover_bootstrap.py` で全経路を検証。

### 2.3 `COSM-TAGG` 精読・意味論タガー詳細設計・小規模実証
- `https://github.com/elementary-particles-Man/COSM-TAGG` を固定コミット `80741bc49eb49bf65745fe1837913ff057bd712c` で直接取得し、`FINAL_HANDOFF_001.md` / `REPORT_FINAL_001.md` / `CONNECTION_CONTRACT.md` / `parser_contract.rs` / `pipeline.rs` / `tag_quality.rs` を精読。
- `docs/MLA-SEMANTIC-INDEX-002_TAGGER_DESIGN.md` を作成（`semantic-search/semantic_search.py` の再利用監査結果を含む）。
- `src/semantic_tagger.rs`（ゼロ外部依存・`unsafe`なし・LLM非依存プロトタイプ）を実装し、`src/lib.rs` から公開。
  - `TagPair` / `CandidateOrigin` / `SpanKind` / `TagProvenance`（`pointerized_span` + `original_span`）
  - 順序独立な `consolidate_candidates`（グループ化前降格）、`TagDictionary` 更新時の `reclassify`、`AND` / `OR` / `DIFF` 集合演算、`tombstone` 即時除外を単体テストで実証。

## 3. 本番反映手順・事前検証・切戻し手順

### 事前検証
1. `cargo test --test lang_tmpfs_001_tests --test media_integration_001_tests --test mla_resume_001_acceptance_tests --test mla_refine_005_cr2_integration_tests --test mla_refine_005_cr4_integration_tests`
2. `cargo test --lib semantic_tagger`
3. `cargo build --release`
4. `python3 -m unittest discover -s ethics-bootstrap/tests`
5. `python3 semantic-search/tests/test_semantic_ethics.py`
6. 隔離環境コピー上で `audit_lossless_bundle` による SHA-256 復元確認

### 本番反映手順（ADMIN 承認後のみ実施）
1. 現行バイナリ・`catalog/`・`representations/` のバックアップを取得。
2. 新 Release バイナリを別名配置し、切替前に `/health` および `mla_capabilities` 応答を隔離ポートで確認。
3. ADMIN 承認のメンテナンス枠で systemd ユニットのバイナリを切り替えて起動し、`mla_capabilities` / `mla_read(pointer=...)` / 倫理ブートストラップ疎通を確認。

### 切戻し手順
1. 異常検知時は直前のバックアップ済みバイナリへ差し戻して再起動。
2. 派生表現（`representations/by-memory/` および Warm インデックス）は非正本のため、原本 `SourceStore` / `ChunkPool` に影響せず破棄・再生成可能。

## 4. 残存未確定事項
- `COSM-OS/DB Authority` 正式 `(FS_UUID, DataID)` ABI 接続
- 倫理評価閾値・禁書庫の隔離/解除権限仕様（未確定のため推測実装なし）
- 本番反映・既存データ移行の実施承認
