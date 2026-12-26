# MLA-REFINE-MEDIA-INTEGRATION-001 技術報告書

## 1. 概要

- WORK_ID: `MLA-REFINE-MEDIA-INTEGRATION-001`
- リポジトリ: `MemLib2AI`
- 実装基点（P0）: ブランチ `work/mla-contract-003-port`（ベースコミット `e56db9e7eff939757b89ad863ca6eb0be0aefe62`）
  - `origin/main` には `large_ingest.rs` が未反映のため、`work/mla-contract-003-port` を実装基点として採用。
- 本番サービス停止・再起動: なし
- 本番データ一括移行: 未実施（ADMIN承認待ち）
- MLAコアへのLLM依存追加: なし
- 新規基盤設計: なし（既存 `media.rs` / `register.rs` / `large_ingest.rs` / `retrieval.rs` / `source.rs` / `chunk_pool.rs` を再利用）

## 2. 実装内容（P1〜P6）

### 2.1 `src/media.rs`

- `MediaKind::Pdf` および `MediaCodec::PdfOptimize` を追加。
- `classify_media` で `.pdf` / `%PDF-` magic を判定。
- `ExternalCliEncoder` で `gs -sDEVICE=pdfwrite -dCompatibilityLevel=1.5 -dPDFSETTINGS=/prepress`（フォールバック `qpdf --object-streams=generate`）を追加。
- 残存していたファイル全量 `fs::read` を `stream_sha256_file`（64 KiB固定バッファ）+ `fs::copy` へ置換。

### 2.2 `src/media_integration.rs`（新規、`src/lib.rs` から公開）

- `extract_data_uris`: コードブロック（```` ``` ```` / `~~~`）・インラインコード・外部URL（`http://`/`https://`）を除外し、Markdown画像/添付・HTML埋込メディア・Data URI（Base64）をバイト安全（マルチバイトUTF-8対応）に抽出。
- 論理ポインタ形式: `mla://media/<scope_id>/<memory_id>?sha256=<input_sha256>&kind=<kind>&bytes=<size>`（圧縮形式・物理配置非依存、圧縮完了前後で不変）。
- 抽出バイナリは既存ストリーミング `SourceStore::register_streamed_file_in_chunk_pool_with_id` 経由で独立登録し、SHA-256重複排除を活用。
- 重い圧縮処理は既存 `MediaJobQueue`（`catalog/media-jobs.jsonl`）へ非同期投入（登録を待たせない）。
- 原本MDは不変のまま保持し、ポインタ化MDは派生表現 `representations/<md_sha256>/pointerized.md` + `pointerized.json` に保存。
- `resolve_media_pointer`: 既存 `AuthContext`（Read権限・scope）および忘却契約を強制し、個別取得可能。
- `scan_existing_markdown_binaries`: 既存登録MDを変更せず埋め込みバイナリを検出。

### 2.3 `src/mla/register.rs`

- `.md` 登録時に `process_markdown_media` を自動実行し、レスポンスに `media_integration` 要約を付与。

### 2.4 `src/mla/large_ingest.rs`

- `.md` の `mla_register_commit` 時に `process_markdown_media` を自動実行し、レスポンスに `media_integration` 要約を付与。

### 2.5 `src/mla/retrieval.rs`

- `mla_read` に `view: "pointerized"` を追加。既存 `resolution: "RAW"` 契約は無変更。

## 3. 実機環境・ツール

- `avifenc`: 1.2.1 (`aom` v3.12.1, `svt` v2.3.0, `rav1e` 0.7.1)
- `ffmpeg` / `ffprobe`: 7.1.5-0+deb13u1
- `gs`: 10.05.1 (`qpdf`: 未インストール)
- `magick`: 7.1.1-43

## 4. 受入試験・実測ベンチマーク（Releaseモード）

### 4.1 テスト結果

`tests/media_integration_001_tests.rs`: **3 passed; 0 failed**

- `markdown_extraction_skips_code_and_external_urls`: PASS
- `full_real_media_pipeline_register_compress_resolve_and_metrics`: PASS
- `large_ingest_chunk_commit_triggers_media_integration_and_failure_keeps_original`: PASS

### 4.2 実測値（`full_real_media_pipeline_register_compress_resolve_and_metrics`、releaseビルド）

- 入力MD容量: `145,849 B`
- ポインタ化MD容量（通常取得転送量）: `3,240 B`（97.8%削減）
- 形式別圧縮結果:
  - `GeneralImage` (PNG → `Avif`): `1,627 B` → `469 B` (`ratio=0.288`)
  - `Pdf` (`gs` → サイズ増加ガードにより `Passthrough`): `3,077 B` → `3,077 B` (`ratio=1.000`、`%PDF-` 有効性確認済)
  - `Video` (MP4 → `Av1`): `12,788 B` → `4,289 B` (`ratio=0.335`)
  - `Audio` (WAV → `Opus`): `88,278 B` → `15,182 B` (`ratio=0.172`)
- 原本保持分・Manifest・Catalog を含む総物理格納容量: `165,272 B`
- 登録時間（非ブロッキング）: `4.10 ms`
- 非同期圧縮時間（4形式合計）: `801.78 ms`
- 最大RSS（`ru_maxrss`、子エンコーダプロセス含む）: `176,520 KiB`

### 4.3 その他の確認事項

- 重複排除: 同一PNG 2件が同一ポインタへ統合され、非同期ジョブは1件のみ投入。
- 圧縮前後ポインタ同一性: 一致確認済。
- 圧縮失敗時: `HostUnavailableEncoder` で `MediaJobState::Failed` となり原本・ポインタとも維持。
- 権限・忘却整合: 別スコープ拒否、忘却後ポインタ取得拒否を確認済。

## 5. 回帰試験・Releaseビルド

- `cargo build --release`: PASS（8.20s）
- `cargo test --no-fail-fast`: `src/media.rs` / `src/media_integration.rs` 警告ゼロ。既存ハードコード値 `11` 対 `16`（`large_ingest` 5ツール追加に伴う既知差分）により `cr2_05_real_http_mcp_server_e2e_with_scoped_auth` および `cr4_07_real_http_tools_list_exposes_memory_id_and_scope_id` の2件のみ失敗（他全件PASS）。

## 6. 境界・未実施事項

- 本番MLA（`127.0.0.1:18130`）への証跡登録は ADMIN 側で実施予定（Bearer トークン未指定のため `401`）。
- 本番既存MDデータの一括変換は ADMIN 承認後に実施。
