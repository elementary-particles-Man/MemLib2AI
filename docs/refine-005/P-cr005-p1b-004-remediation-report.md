# P. MLA-REFINE-005 / CR-005-P1B-004 是正・再現・検証レポート

- **対象コミット**: `637680e69f921eb3aff0f7b3261517efe3a9d28d`
- **作業ブランチ**: `work/mla-refine-005`（`main` 未変更、本番反映・本番データ移行ゼロ）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **ビルド / テスト**: `cargo build --release` **警告 0 件** / `cargo test --release` **96 passed / 0 failed / 2 ignored**（既存 88 + CR4 再現 3 + CR4 統合・衝突分離・起動回復・実 HTTP `tools/list`・性能 5）

## 1. CR4-01〜CR4-07 是正内容

| ID | 区分 | 是正内容（コード根拠） | 検証試験 | 状態 |
|---|---|---|---|---|
| **CR4-01** | 起動時回復 | `src/mla/register.rs`: `TmpCleanupReport { removed, skipped_unsafe, errors }` と `cleanup_stale_mla_tmp_with_age(store_root, min_age_secs)` を実装。対象 OS（linux/macos/freebsd）で死亡 PID かつ `min_age_secs`（HTTP 起動時 60s）超過時のみ削除。未対応 OS は fail-safe で削除せず。回収失敗は黙殺せず報告。`src/mla/http.rs` の `serve_http_with_tokens()` 起動経路へ接続。 | `cr4_01_cleanup_report_protects_fresh_and_live_files_and_reports_errors` | **PASS** |
| **CR4-02** | P0 原本完全性 | `src/source.rs`: `source_by_memory_id()` の `legacy` 分岐で `original.*` 候補を実 SHA-256 照合し、不一致時は `SourceHashMismatch` で拒否（範囲読取のみでも破損原本を返却しない）。オープン時 1 回検証のため後続範囲読取は高速。 | `cr4_02_corrupt_legacy_original_rejected_on_range_read`（是正前 FAIL → PASS）, `cr4_02_legacy_verified_open_and_range_read_perf` | **PASS** |
| **CR4-03** | 永続化整合 | `src/source.rs`: `register_bytes_legacy_with_scope()` の排他 `CatalogLock` 取得を `is_forgotten`・原本書込・`source-map.json` 書込より前へ移動。`original.*` / `source-map.json` とも `write_atomic_file()`（`create_new` + `sync_all` + `rename` + 親ディレクトリ `sync_all` エラー伝播）へ統一。 | 全 96 試験（並行・異常終了・`SIGKILL` 含む） | **PASS** |
| **CR4-04** | P0 認可・論理ID | `src/source.rs`: `scope_id=None` かつ `memory_id=None` の既存互換検索は `scope_id.is_none() && memory_id.is_none()` に限定し、他スコープの既存レコード誤選択を防止。`src/source.rs` および `src/chunk_pool.rs`: 同一 `(scope_id, memory_id)` へ異なる SHA-256 の登録時は `MemoryIdConflict` / `INVALID_INPUT` で拒否（暗黙上書き禁止）。 | `cr4_04_same_memory_id_different_sha_must_be_rejected_not_overwritten`（是正前 FAIL → PASS）, `cr4_04_unscoped_legacy_does_not_hijack_scoped_record_and_rejects_conflict` | **PASS** |
| **CR4-05** | P0 認可一貫性 | `resolve_authorized_record()` → `open_resolved_doc()` → `source_by_memory_id()` → `children_for_document()` / `read_document()` により、SHA・scope・`memory_id`・generation を一貫維持。 | `cr3_01_02_all_modes_*`, `cr2_07_real_multiprocess_register_forget_real_gc` | **PASS** |
| **CR4-06** | 派生識別子 | `src/source.rs`: `normalized_dir_for_sha()` と `SourceDocument::source_map_path()` を追加。既存 `normalized/mla-rust-<sha12>` との互換性を維持しつつ、`source-map.json` の `source_sha256` が異なる 12 文字衝突時は `normalized/mla-rust-<full64>` へ分離。 | `cr4_06_normalized_12char_prefix_collision_isolates_to_full_sha` | **PASS** |
| **CR4-07** | MCP 公開契約 | `src/mla/discovery.rs` (`mla_inspect`) および `src/mla/retrieval.rs` (`mla_search`, `mla_children`, `mla_read`, `mla_read_many`, `mla_verify`) の公開 `inputSchema` に任意引数 `memory_id` / `scope_id` を追加。既存 11 ツール・`sha`/`source_sha256` 互換維持。 | `cr4_07_mcp_tool_schemas_expose_memory_id_and_scope_id`（是正前 FAIL → PASS）, `cr4_07_real_http_tools_list_exposes_memory_id_and_scope_id` | **PASS** |

## 2. 性能・再現結果

- **是正前（`637680e`）再現試験**（[mla_refine_005_cr4_repro_tests.rs](file:///mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/tests/mla_refine_005_cr4_repro_tests.rs)）: **3/3 FAIL で不具合再現**。
- **CR4-02 検証済みオープン・範囲読取性能（`--release`）**:
  - 対象ファイルサイズ: `68,020 B`
  - `open_verified_us`（SHA-256 1 回検証）: **`533 us`**
  - `range_read_us`（100 B 範囲読取・再ハッシュなし）: **`5 us`**
- **非 Unix 実機排他検証**: **`BLOCKED`**（Linux x86_64 ホスト上のみのため未実行）。
