# R. MLA-REFINE-005 / CR-005-P1B-006 是正・最終不変条件検証レポート

- **対象コミット**: `25b85ab914c6a2a8a3614bc64b1b3192f2be72ff`
- **作業ブランチ**: `work/mla-refine-005`（`main` 未変更、本番反映・本番データ移行ゼロ）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **ビルド / テスト**: `cargo build --release` **警告 0 件** / `cargo test --release` **106 passed / 0 failed / 2 ignored**（既存 101 + CR6 再現 2 + CR6 統合・実 OS プロセス競合 3）

## 1. CR6-01〜CR6-03 是正・検証結果

| ID | 区分 | 是正内容・保証根拠（コード根拠） | 検証試験 | 状態 |
|---|---|---|---|---|
| **CR6-01** | P1 | `src/source.rs`: `recover_internal_tmp_files()` で `parse_internal_tmp_pid(&name)` が `None` の場合に削除へ進んでいた不具合を修正（即 `skipped_unsafe += 1; continue;`）。`parse_internal_tmp_pid()` を厳格化し、実生成形式（`.<name>.tmp-<pid>-<seq>` および `.<name>.tmp.<pid>.<seq>`、数値 PID>0・数値 seq）のみ一致。未対応 OS は `is_unix_pid_alive()` が `true` を返して安全側停止。 | `cr6_01_unknown_or_unparseable_tmp_file_must_not_be_deleted`（是正前 FAIL → PASS：是正前は 3 件削除） | **PASS** |
| **CR6-02** | 読取不変条件 | `chunk_pool`: `restore_range()` が毎回 `catalog/.sources.lock` (`LOCK_SH`) を再取得し `lookup_live_memory()`・`validate_manifest_for_record()`・チャンク長/SHA-256 を検証するため、オープン後〜読取間の忘却/GC に対して一貫。<br>`legacy`: `source_for_record()` で SHA-256 を 1 回検証し、`read_byte_range()` で `forgotten/<sha>.json` および `scopes/<scope_id>/tombstones/<memory_id>.json` を再確認するチェックを追加（忘却後の読取を即拒否、別原本返却・誤 receipt ゼロ）。 | `cr6_02_post_open_forget_blocks_read_on_legacy_and_chunk_pool`, `cr6_02_real_multiprocess_forget_gc_vs_reader_race`（実 OS 子プロセス競合） | **PASS** |
| **CR6-03** | 全格納方式の論理忘却 | `src/source.rs`: `forget_memory(scope_id, memory_id, reason)` を拡張し、`chunk_pool` は従来通り `pool.forget_logical_with_catalog_lock()`、`legacy scoped` は `scopes/<scope_id>/tombstones/<memory_id>.json` を原子的書込（`forgotten/<sha>.json` や `sources/<sha>/` は不変、同一 SHA の兄弟論理記憶を巻き込まない）。<br>**ADMIN 報告（設計境界）**: `legacy unscoped + explicit memory_id` は `scope_id` が存在しないため `scopes/<scope_id>/tombstones/` 契約の対象外。無断で別ディレクトリ規約を新設せず、既存 SHA 単位の `forget_source()` 契約を維持している。 | `cr6_03_legacy_scoped_logical_forget_isolates_sibling_memory`（是正前 FAIL → PASS） | **PASS（unscoped+explicit は契約境界として明記）** |

## 2. 是正前（`25b85ab`）再現結果

- `cr6_01_unknown_or_unparseable_tmp_file_must_not_be_deleted`: **FAIL**（不明・解析不能ファイル 3 件を削除）
- `cr6_03_legacy_scoped_logical_forget_isolates_sibling_memory`: **FAIL**（`SourceNotFound("leg-m1")`）

## 3. 監査・正直な境界

- **Glimmer 関数全文監査**: `task-1075` として `src/source.rs` および `src/chunk_pool.rs` の関連関数全文を投入して実行。
- **非 Unix 実機排他検証**: **`BLOCKED`**（Linux x86_64 ホスト上のみのため未実行）。
