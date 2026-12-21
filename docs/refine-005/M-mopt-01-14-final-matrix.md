# M. Rev.0 `MOPT-01〜14` 最終対応表（CR-005-P1B-001 是正後）

| ID | 概要 | 状態 | 根拠コード / 検証試験 |
|---|---|---|---|
| **MOPT-01** | 同一原本の別名登録 | **PASS** | `src/source.rs` (`aliases.jsonl` + `register_file_in_chunk_pool`), `src/chunk_pool.rs` (`memory_id` 分離) / `mopt_01_02_03_*`, `cr03_*` |
| **MOPT-02** | 累積ログ・改版文書の RAW SHA 一致 | **PASS** | `src/chunk_pool.rs` (`restore_full`) / `mopt_01_02_03_*`, `cr02_*` |
| **MOPT-03** | チャンク境界跨ぎ範囲取得 | **PASS** | `src/chunk_pool.rs` (`restore_range`), `src/source.rs` (`read_byte_range`) / `mopt_01_02_03_*`, `cr06_cr15_*` |
| **MOPT-04** | チャンク・Manifest 欠損/破損検知 | **PASS** | `src/chunk_pool.rs` (`CompactManifest::from_bytes`, `validate_manifest_for_record`, `decode_and_verify_chunk`) / `mopt_04_*`, `cr01_*`, `cr05_cr10_*` |
| **MOPT-05** | 移行途中停止・再開・容量不足中止 | **PASS** | `src/chunk_pool.rs` (`migrate_batch_with_space_check`, `available_disk_bytes`) / `mopt_05_06_*`, `cr03_*`, `cr08_*` |
| **MOPT-06** | 並行登録・読取・忘却・回収 | **PASS** | `src/chunk_pool.rs` + `src/source.rs` (`catalog/.sources.lock` → `.gc.lock`) / `mopt_05_06_*`, `cr14_real_multiprocess_concurrent_put_restore_gc` |
| **MOPT-07** | 共有原本の一方忘却・全参照忘却後 GC | **PASS** | `src/chunk_pool.rs` (`forget_logical`, `gc_unreferenced_with_grace`) / `mopt_07_08_13_*`, `cr04_*`, `cr07_*` |
| **MOPT-08** | 認可領域の分離・実認証情報結合 | **PASS** | `src/mla/{mod,discovery,retrieval,register}.rs` (`record_allowed`, `check_source_access`) / `cr06_cr15_*` |
| **MOPT-09** | 関係候補・矛盾・改訂索引 | **対象外（REFINE-006 分離）** | 本フェーズ未着手（指示通り分離維持） |
| **MOPT-10** | 検索重複抑制 | **対象外（REFINE-007 分離）** | 本フェーズ未着手（指示通り分離維持） |
| **MOPT-11** | 非可逆媒体の契約維持 | **PASS** | `src/media.rs` 既存契約維持（`mla_refine_003_tests`, `mla_refine_004_*` 全 PASS） |
| **MOPT-12** | MCP E2E・旧クライアント互換 | **PASS** | `src/mla/` 既存 11 ツール互換維持 / `mla_core_tests`, `mla_http_tests`, `cr06_cr15_*` |
| **MOPT-13** | 索引再構築時の忘却非復活 | **PASS** | `src/source.rs` (`source_unlocked` Tombstone 最優先) / `cr13_sources_idx_rebuild_never_revives_forgotten_source` |
| **MOPT-14** | 総容量・性能比較 | **PASS** | `docs/refine-005/G-*`, `docs/refine-005/L-*`（実ストア MCP E2E `0.172×`） |
