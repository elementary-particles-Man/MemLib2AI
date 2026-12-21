# N. MLA-REFINE-005 / CR-005-P1B-002 是正・再検証レポート

- **対象コミット**: `2bdb764a95b809668cdd7ec089d735eb1226969c`
- **作業ブランチ**: `work/mla-refine-005`（`main` 未変更、本番反映・本番移行ゼロ）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **ビルド / テスト**: `cargo build --release` **警告 0 件** / `cargo test --release` **82 passed / 0 failed / 2 ignored**（既存 71 + CR2 再現 3 + CR2 統合・実 HTTP MCP E2E・全体容量・OS 子プロセス実 GC・`SIGKILL` 再開 8）
- **Worker 運用**: Muse Glimmer 1.5 30B (`GlimmerCall`, `127.0.0.1:18131`) を起動確認し、`2bdb764` に対する独立 diff 監査を実行（`task-833` で `check_source_access` fail-open、`register_file_in_chunk_pool` scope 不整合、`auto` 黙認、`mla_inspect` 先頭レコード問題を検出）。

## 1. CR2-01〜CR2-07 対応結果

| ID | 区分 | 是正内容（コード根拠） | 再現 / 検証試験 | 状態 |
|---|---|---|---|---|
| **CR2-01** | P0 | `src/source.rs`: `format!("mem-{source_sha256}")` を廃止し、`SourceStore::derive_memory_id(scope_id, logical_path, sha)`（または明示 `memory_id`）による独立 3 層 ID 分離を実装。`register_file_in_chunk_pool_with_id()` は `(scope_id, memory_id)` ごとに Catalog 記録。`src/mla/mod.rs`: `resolve_authorized_record()` が複数一致時は `INVALID_INPUT`（曖昧エラー）を返し、無条件先頭選択を禁止。 | `cr2_01_same_sha_different_path_and_scope_have_distinct_memory_ids` (是正前 FAIL → PASS), `cr2_01_02_independent_memory_id_ambiguity_rejection_and_logical_forget` | **PASS** |
| **CR2-02** | P0 | `src/source.rs`: 既存 SHA 単位の `forget_source()` 契約を維持しつつ、論理記憶単位の `forget_memory(scope_id, memory_id, reason)` および `source_by_memory_id()` を追加。片方を忘却しても同一 SHA の別論理記憶・共有チャンクは完全維持。`mla_status`/`mla_list_sources`/`mla_find_sources` も忘却済み `memory_id` を除外。 | `cr2_01_02_independent_memory_id_ambiguity_rejection_and_logical_forget` | **PASS** |
| **CR2-03** | P0 | `src/mla/register.rs`: 認可・`storage_mode`・`path`・`content`・SHA 検証を一時ファイル生成前に移動し、RAII `TempFileGuard` で全終了経路削除を保証。`src/mla/mod.rs`: `resolve_authorized_record()` で Catalog 読取エラーを伝播（fail-open 根絶）。`src/mla/discovery.rs`: `mla_status` と `mla_find_sources`/`mla_inspect` の Alias を認可スコープでフィルタ。 | `cr2_03_forbidden_register_leaves_no_temp_file_and_status_filters_scope` (是正前 FAIL → PASS), `cr2_03_all_register_failure_paths_leave_zero_temp_files` | **PASS** |
| **CR2-04** | 格納選択 | `src/mla/register.rs`: 既定値（省略時）は `"legacy"` 互換維持。`storage_mode="auto"` はバイト整合テキスト（`md|txt|json|html`）かつ `>= 1024 B` で実際に `"chunk_pool"` を選択し、未満や非対応は `"legacy"` を選択。応答に `selected_storage_mode` と `storage_backend` を実値で返却。 | `cr2_04_auto_storage_mode_selects_chunk_pool_for_large_text_and_reports_backend` (是正前 FAIL → PASS) | **PASS** |
| **CR2-05** | 実 MCP E2E | `src/mla/http.rs`: 後方互換の `serve_http_with_tokens()` を追加し、隔離 `/tmp` ストア上で実 TCP HTTP サーバを起動。別トークン（`tok-a`→`pj-a`, `tok-b`→`pj-b`）で `initialize` / `tools/list` (11 tools) / `mla_register` (同一 SHA・別パス・別スコープ) / `mla_read (RAW)` / `mla_verify` / 越境 `FORBIDDEN` を実測。 | `cr2_05_real_http_mcp_server_e2e_with_scoped_auth` | **PASS** |
| **CR2-06** | 全体容量計測 | `catalog/`・`normalized/`・`sources/`・`scopes/`・`forgotten/`・`.mla-tmp/` を含む**ストア全体**の論理長 (`len()`) と実ディスク占有量 (`st_blocks * 512`) を同一コーパスで比較（下記 §2）。`memories.jsonl` 実測レコード長 **`301 B`**（固定 256 B 推定と区別）。 | `cr2_06_full_store_logical_and_disk_comparison` | **PASS** |
| **CR2-07** | 未実施検証 | ・4 OS 子プロセス並行 register + logical forget + **実 GC (`dry_run=false, grace_secs=0`)**: **PASS**<br>・実 OS `SIGKILL` (`child.kill()`) 移行中断・チェックポイント再開 (120 件全件 SHA 一致): **PASS**<br>・`sources.idx` 削除・破損・再構築後の忘却非復活: **PASS**<br>・全失敗経路での `.mla-tmp/` 残存ゼロ: **PASS**<br>・**非 Unix 排他経路の実機検証**: **`BLOCKED`**（Linux x86_64 ホスト上のみのため未実行。PASS への読み替えなし） | `cr2_07_real_multiprocess_register_forget_real_gc`, `cr2_07_migration_sigkill_and_resume`, `cr13_*`, `cr2_03_all_*` | **PASS（非Unixのみ BLOCKED）** |

## 2. ストア全体総容量比較実測（CR2-06、`--release`、隔離 `/tmp`）

同一コーパス（`base.md` 64 KiB + `rev1.md` + `rev2.md`、原本合計 **`196,656 B`**）。

| 方式 | 論理バイト合計 (`metadata.len()`) | 実ディスク占有 (`st_blocks * 512`) | `memories.jsonl` 1件実測 |
|---|---:|---:|---:|
| `legacy` (`sources/` 含む全体) | `201,223 B` | `225,280 B` | — |
| `chunk_pool` (`scopes/` 含む全体) | **`40,647 B`** | **`69,632 B`** | **`301 B`** |
| **比（`chunk_pool / legacy`）** | **`0.202×`**（-79.8%） | **`0.309×`**（-69.1%） | — |

## 3. 是正前（`2bdb764`）再現結果

- `cr2_01_same_sha_different_path_and_scope_have_distinct_memory_ids`: **FAIL**（`memory_id` 未返却）
- `cr2_03_forbidden_register_leaves_no_temp_file_and_status_filters_scope`: **FAIL**（`.mla-tmp/` に 1 ファイル残存）
- `cr2_04_auto_storage_mode_selects_chunk_pool_for_large_text_and_reports_backend`: **FAIL**（`storage_backend` が `None`）
