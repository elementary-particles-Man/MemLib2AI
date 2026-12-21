# Q. MLA-REFINE-005 / CR-005-P1B-005 是正・再現・検証レポート

- **対象コミット**: `f9d29c965377ea84b4ed19d049ea386fa0b4889d`
- **作業ブランチ**: `work/mla-refine-005`（`main` 未変更、本番反映・本番データ移行ゼロ）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **ビルド / テスト**: `cargo build --release` **警告 0 件** / `cargo test --release` **101 passed / 0 failed / 2 ignored**（既存 96 + CR5 再現 2 + CR5 統合・実 HTTP E2E・内部一時ファイル回復 3）

## 1. CR5-01〜CR5-04 是正内容

| ID | 区分 | 是正内容（コード根拠） | 検証試験 | 状態 |
|---|---|---|---|---|
| **CR5-01** | P0 | `src/mla/register.rs`: 全格納方式で永続化前に実効認可スコープを確定・検証（`chunk_pool` は `scope_id.unwrap_or("default")`、`legacy`/`auto→legacy` は `scope_id.unwrap_or(&actual_sha)`、`record_allowed()` と完全一致）。`*` 全権限トークンおよび SHA 認可互換維持。 | `cr5_01_restricted_token_cannot_register_unscoped_legacy_without_sha_scope`（是正前 FAIL → PASS）, `cr5_01_http_restricted_token_denied_unscoped_legacy` | **PASS** |
| **CR5-02** | P0 | `src/source.rs`: `source_for_record(&SourceRecord)` を追加し、`scope_id=None, memory_id=Some(...)` を含む全解決済みレコードを直接オープン（忘却・Tombstone 確認＋`legacy` 実 SHA-256 検証＋`scope`/`memory_id`/`generation` 保持）。`src/mla/retrieval.rs`: `open_resolved_doc()` で解決済みレコードがある場合は常に `source_for_record()` を使用。 | `cr5_02_unscoped_explicit_memory_id_opens_directly_from_record` | **PASS** |
| **CR5-03** | P1 | `src/source.rs`: `register_bytes_legacy_with_scope()` で `memory_id` 導出・忘却確認・論理 ID 競合判定を `sources/`・`original.*`・`normalized/`・`source-map.json` の生成前へ移動。 | `cr5_03_rejected_legacy_conflict_writes_zero_new_physical_files`（是正前 FAIL → PASS：是正前は 2 ファイル生成を実測） | **PASS** |
| **CR5-04** | P1 | `src/source.rs`: `recover_internal_tmp_files()` を実装し、排他 `catalog/.sources.lock` 保持下で `*.tmp-` / `*.tmp.` を走査（死亡 PID のみ回収、稼働中 PID・`.lock` ファイル保護、`removed`/`skipped_unsafe`/`errors` 報告）。`src/mla/http.rs` 起動時へ接続。 | `cr5_04_recover_internal_tmp_files_removes_dead_preserves_live_and_locks` | **PASS** |

## 2. 是正前（`f9d29c9`）再現結果

- `cr5_01_restricted_token_cannot_register_unscoped_legacy_without_sha_scope`: **FAIL**（制限トークン `pj-a` で scope 未指定 `legacy` 登録が許可されていた）
- `cr5_03_rejected_legacy_conflict_writes_zero_new_physical_files`: **FAIL**（競合拒否にもかかわらず `sources/<sha>/original.md` と `normalized/.../source-map.json` の 2 ファイルが新規生成されていた）
- `cr2_06_full_store_logical_and_disk_comparison`: CR5-01 適用後に `auth_for(&["pj-a"])` による scope 未指定 `legacy` 登録が正しく `FORBIDDEN` になることを実測（テスト側を `auth_for(&["*"])` へ更新）。

## 3. 監査方法・正直な境界

- **Glimmer 関数全文監査**: `task-1039` として `src/mla/{mod,register,retrieval}.rs` の関連関数全文を投入して実行。
- **非 Unix 実機排他検証**: **`BLOCKED`**（Linux x86_64 ホスト上のみのため未実行）。
