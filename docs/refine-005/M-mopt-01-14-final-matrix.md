# M. Rev.0 `MOPT-01〜14` 最終対応表（CR-005-P1B-002 是正後）

| ID | 概要 | 状態 | 根拠コード / 検証試験 |
|---|---|---|---|
| **MOPT-01** | 同一原本の別名・独立論理記憶登録 | **PASS** | `src/source.rs` (`derive_memory_id`, `register_file_in_chunk_pool_with_id`, `aliases.jsonl`) / `cr2_01_*`, `cr2_01_02_*` |
| **MOPT-02** | 累積ログ・改版文書の RAW SHA 一致 | **PASS** | `src/chunk_pool.rs` (`restore_full`) / `mopt_01_02_03_*`, `cr02_*` |
| **MOPT-03** | チャンク境界跨ぎ範囲取得 | **PASS** | `src/chunk_pool.rs` (`restore_range`), `src/source.rs` (`read_byte_range`) / `mopt_01_02_03_*`, `cr06_cr15_*` |
| **MOPT-04** | チャンク・Manifest 欠損/破損検知 | **PASS** | `src/chunk_pool.rs` (`CompactManifest::from_bytes`, `validate_manifest_for_record`, `decode_and_verify_chunk`) / `mopt_04_*`, `cr01_*`, `cr05_cr10_*` |
| **MOPT-05** | 移行途中停止 (`SIGKILL`)・再開・容量不足中止 | **PASS** | `src/chunk_pool.rs` (`migrate_batch_with_space_check`, `available_disk_bytes`) / `cr03_*`, `cr08_*`, `cr2_07_migration_sigkill_and_resume` |
| **MOPT-06** | 複数 OS プロセス並行登録・読取・忘却・実 GC | **PASS（Unix） / BLOCKED（非Unix実機）** | `src/chunk_pool.rs` + `src/source.rs` (`catalog/.sources.lock` → `.gc.lock`) / `cr14_*`, `cr2_07_real_multiprocess_register_forget_real_gc` |
| **MOPT-07** | 共有原本の一方論理忘却・全参照忘却後 GC | **PASS** | `src/source.rs` (`forget_memory`), `src/chunk_pool.rs` (`forget_logical`, `gc_unreferenced_with_grace`) / `cr2_01_02_*`, `cr04_*`, `cr07_*` |
| **MOPT-08** | 認可領域の分離・実認証情報結合（越境拒否） | **PASS** | `src/mla/{mod,discovery,retrieval,register,http}.rs` / `cr2_03_*`, `cr2_05_real_http_mcp_server_e2e_with_scoped_auth` |
| **MOPT-09** | 関係候補・矛盾・改訂索引 | **対象外（REFINE-006 分離）** | 本フェーズ未着手（指示通り分離維持） |
| **MOPT-10** | 検索重複抑制 | **対象外（REFINE-007 分離）** | 本フェーズ未着手（指示通り分離維持） |
| **MOPT-11** | 非可逆媒体の契約維持 | **PASS** | `src/media.rs` 既存契約維持（`mla_refine_003_tests`, `mla_refine_004_*` 全 PASS） |
| **MOPT-12** | 実 HTTP MCP E2E・旧クライアント互換 | **PASS** | `src/mla/http.rs` (`serve_http_with_tokens`) / `mla_core_tests`, `mla_http_tests`, `cr2_05_real_http_mcp_server_e2e_with_scoped_auth` |
| **MOPT-13** | 索引再構築時の忘却非復活 | **PASS** | `src/source.rs` (`source_unlocked` Tombstone 最優先) / `cr13_sources_idx_rebuild_never_revives_forgotten_source` |
| **MOPT-14** | ストア全体総容量（論理・実ディスク）・性能比較 | **PASS** | `docs/refine-005/G-*`, `L-*`, `N-*`（`cr2_06`: 論理 `0.202×` / 実ディスク `0.309×`） |
