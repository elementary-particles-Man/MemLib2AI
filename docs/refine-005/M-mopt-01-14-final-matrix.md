# M. Rev.0 `MOPT-01〜14` 最終対応表（CR-005-P1B-007 是正後）

| ID | 概要 | 状態 | 根拠コード / 検証試験 |
|---|---|---|---|
| **MOPT-01** | 同一原本の別名・独立論理記憶登録 | **PASS** | `src/source.rs` (`derive_memory_id`, 永続化前競合判定 `MemoryIdConflict`) / `cr2_01_*`, `cr4_04_*`, `cr5_03_*` |
| **MOPT-02** | 累積ログ・改版文書の RAW SHA 一致 | **PASS** | `src/chunk_pool.rs` (`restore_full`) / `mopt_01_02_03_*`, `cr02_*` |
| **MOPT-03** | チャンク境界跨ぎ範囲取得 | **PASS** | `src/chunk_pool.rs` (`restore_range`), `src/source.rs` (`read_byte_range` 共有 `CatalogLock` 線形化) / `mopt_01_02_03_*`, `cr4_02_*`, `cr7_01_*` |
| **MOPT-04** | チャンク・Manifest ヘッダ・legacy 原本破損検知 | **PASS** | `src/chunk_pool.rs` + `src/source.rs` (`source_for_record`/`source_by_memory_id` ヘッダのみ検証 & legacy SHA 照合) / `cr01_*`, `cr05_cr10_*`, `cr4_02_*`, `cr7_02_*` |
| **MOPT-05** | 移行途中停止 (`SIGKILL`)・再開・容量不足中止 | **PASS** | `src/chunk_pool.rs` (`migrate_batch_with_space_check`, `available_disk_bytes`) / `cr03_*`, `cr08_*`, `cr2_07_migration_sigkill_and_resume` |
| **MOPT-06** | 複数 OS プロセス並行登録・読取・忘却・実 GC・厳格 tmp 回復 | **PASS（Unix） / BLOCKED（非Unix実機）** | `catalog/.sources.lock` → `.gc.lock`、`recover_internal_tmp_files`（厳格形式・PID 必須） / `cr14_*`, `cr2_07_*`, `cr6_01_*`, `cr7_01_*` |
| **MOPT-07** | 共有原本の一方論理忘却・全参照忘却後 GC | **部分PASS（設計境界明記）**: `chunk_pool` & `legacy scoped` は **PASS**。`legacy unscoped + explicit memory_id` 独立論理忘却は **設計境界保留（CR7-04 採択待ち・SHA 単位契約維持）** | `src/source.rs` (`forget_memory`), `src/chunk_pool.rs` (`forget_logical`, `gc_unreferenced_with_grace`) / `cr2_01_02_*`, `cr6_03_*`, `cr7_01_*` |
| **MOPT-08** | 認可領域の分離・全モード登録認可・越境拒否 | **PASS** | `src/mla/{mod,discovery,retrieval,register,http}.rs`, `src/source.rs` (`source_for_record`) / `cr2_05_*`, `cr3_*`, `cr5_01_*`, `cr5_02_*` |
| **MOPT-09** | 関係候補・矛盾・改訂索引 | **対象外（REFINE-006 分離）** | 本フェーズ未着手（指示通り分離維持） |
| **MOPT-10** | 検索重複抑制 | **対象外（REFINE-007 分離）** | 本フェーズ未着手（指示通り分離維持） |
| **MOPT-11** | 非可逆媒体の契約維持 | **PASS** | `src/media.rs` 既存契約維持（`mla_refine_003_tests`, `mla_refine_004_*` 全 PASS） |
| **MOPT-12** | 実 HTTP MCP E2E・公開 Schema・receipt 一致・旧互換 | **PASS** | `src/mla/http.rs` (`serve_http_with_tokens`), `inputSchema` `memory_id`/`scope_id` 公開 / `cr2_05_*`, `cr3_http_mcp_*`, `cr4_07_*`, `cr7_01_*` |
| **MOPT-13** | 索引再構築時の忘却非復活 | **PASS** | `src/source.rs` (`source_unlocked` Tombstone 最優先) / `cr13_sources_idx_rebuild_never_revives_forgotten_source` |
| **MOPT-14** | ストア全体総容量（論理・実ディスク）・性能比較 | **PASS** | `docs/refine-005/G-*`, `L-*`, `N-*`, `P-*`, `Q-*`, `R-*`, `S-*`（`cr2_06`: 論理 `0.202×` / 実ディスク `0.315×`; `cr4_02`: open `525 us` / range `15 us`） |
