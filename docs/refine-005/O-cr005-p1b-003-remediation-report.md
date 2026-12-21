# O. MLA-REFINE-005 / CR-005-P1B-003 是正・検証レポート

- **対象コミット**: `cef4c568da75c04363eb5ccaa7fa55a6ff831e78`
- **作業ブランチ**: `work/mla-refine-005`（`main` 未変更、本番反映・本番データ移行ゼロ）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **ビルド / テスト**: `cargo build --release` **警告 0 件** / `cargo test --release` **88 passed / 0 failed / 2 ignored**（既存 82 + CR3 再現 2 + CR3 統合・実 HTTP MCP・Glimmer task-834 回帰 4）

## 1. CR3-01〜CR3-03 是正結果

| ID | 区分 | 是正内容（コード根拠） | 検証試験 | 状態 |
|---|---|---|---|---|
| **CR3-01** | P0 | `src/source.rs`: `register_bytes_legacy_with_scope()` を追加し、`legacy` および `auto`（小容量→`legacy`）経路でも `scope_id` と独立 `memory_id` を `catalog/sources.jsonl` に永続化。`mla_register`（`src/mla/register.rs`）は要求引数のエコーをやめ、`saved_record` に永続化された実値（`storage_backend`/`scope_id`/`memory_id`）を返却。`aliases.jsonl` の既存互換追記も維持（`mla_refine_002_tests` 回帰なし）。 | `cr3_01_legacy_and_auto_small_persist_scope_id_and_deny_cross_scope`（是正前 FAIL → PASS）, `cr3_01_02_all_modes_*`, `cr3_http_mcp_*` | **PASS** |
| **CR3-02** | P0 | `src/resolution.rs`: `parsed_source_for_document()`・`children_for_document()`・`read_document()` を追加し、既存 R0〜RAW の意味・解像度を変更せず、認可解決済みの `SourceDocument` から直接構造取得。`src/mla/retrieval.rs`: `open_resolved_doc()` が `legacy`/`chunk_pool` 双方の `(scope_id, memory_id)` を `source_by_memory_id()` で解決し、`mla_children` / `mla_read(R0..=R3)` での bare SHA 再解決・取り違えを根絶。 | `cr3_02_children_and_r0_r3_resolve_exact_logical_memory_not_sha_only`（是正前 FAIL → PASS）, `cr3_01_02_all_modes_*`, `cr3_http_mcp_*` | **PASS** |
| **CR3-03** | 異常終了対策 | `src/mla/register.rs`: 既にメモリ上にある `bytes` を `register_bytes_in_chunk_pool_with_id()` / `register_bytes_legacy_with_scope()` へ直接渡し、**`mla_register` 実行時の `.mla-tmp/` ディスク一時原本生成自体を廃止**（`SIGKILL`・電源断でも一時原本残存ゼロ）。加えて既存・外部生成残骸向けに `cleanup_stale_mla_tmp()` を実装（Unix `kill(pid, 0) == -1 && errno == ESRCH` で死亡 PID のみ削除、稼働中 PID 保護）。 | `cr3_01_02_all_modes_*`（`.mla-tmp/` 不存在確認）, `cr3_03_stale_tmp_cleanup_protects_live_pid_and_removes_dead_pid` | **PASS** |

## 2. 回帰・追加検証結果

- **是正前（`cef4c56`）再現試験**: [mla_refine_005_cr3_repro_tests.rs](file:///mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/tests/mla_refine_005_cr3_repro_tests.rs) **2/2 FAIL で不具合再現**（CR3-02 では実際に `mid2` 読取時に `mid1` の忘却エラーを拾う取り違えを再現）。
- **Glimmer task-834 回帰試験**: `glimmer_task834_regression_missing_catalog_and_corrupt_chunk_manifest_reuse` — **PASS**（`memories.jsonl` 欠損＋`chunks/` 存在時の GC fail-closed、破損チャンク存在時の `put()` 拒否）。
- **実 HTTP MCP E2E（CR3）**: `cr3_http_mcp_legacy_auto_children_r0_r3_and_cross_scope` — **PASS**（隔離 `/tmp` 実 TCP HTTP サーバ、`tok-a`/`tok-b` 分離、`auto`→`legacy` での `scope_id` 永続化・`mla_children`・`R0` 越境 `FORBIDDEN`）。
- **非 Unix 実機排他検証**: **`BLOCKED`**（Linux x86_64 ホスト上のみのため未実行。PASS への読み替えなし）。
