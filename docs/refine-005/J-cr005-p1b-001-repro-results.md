# J. 是正前後の再現試験結果（CR-005-P1B-001）

## 1. 是正前（対象コミット `825c8ed` / `4555a22`）再現結果

新規追加した [tests/mla_refine_005_cr_repro_tests.rs](file:///mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/tests/mla_refine_005_cr_repro_tests.rs) をコード変更前に実行し、**5/5 件すべてで指摘通りの不具合を再現（FAIL）**した。

| 試験名 | 是正前結果 | 確認された実エラー |
|---|---|---|
| `cr01_gc_must_fail_closed_on_missing_or_corrupt_manifest` | **FAIL** | `CR-01: GC must fail closed when live manifest is missing` |
| `cr02_repeated_compressed_chunk_in_same_doc_roundtrips` | **FAIL** | `left: 3810`（圧縮済み） vs `right: 16384`（未圧縮として誤記録） |
| `cr03_migration_preserves_multiple_logical_memories_with_same_sha` | **FAIL** | `left: 0` vs `right: 1`（同一 SHA の 2 件目の論理記憶をスキップ） |
| `cr04_gc_removes_unreferenced_manifest_and_allows_new_logical_id_reregister` | **FAIL** | `CR-04: unreferenced manifest must be deleted by GC` |
| `cr05_cr10_manifest_validation_and_layout_version` | **FAIL** | `CR-10: unsupported physical_layout_version must be rejected` |

## 2. 是正後 検証結果（`cargo build --release` + `cargo test --release`）

- **`cargo build --release`**: 警告 **0 件**、エラー **0 件**
- **`cargo test --release`**: **71 passed / 0 failed / 2 ignored**（`ignored` は手動ベンチマーク 2 件）

| テストバイナリ | 結果 | 主な検証対象 |
|---|---|---|
| unit tests (`memlib2ai-core`) | **26 passed** | 既存コア・Bits・Parser・Resolution・Source・ThpDictPack |
| `mla_core_tests` | **3 passed** | 既存 MCP 契約・R0〜R3・RAW |
| `mla_http_tests` | **8 passed** | 既存 HTTP / OAuth / OpenAPI |
| `mla_concurrency_tests` | **1 passed** | 既存並行登録・論理パス正規化 |
| `mla_refine_002_tests` | **6 passed** | REFINE-002 API・Aliases・R0〜R3 |
| `mla_refine_003_tests` | **5 passed** | REFINE-003 媒体契約・索引再構築 |
| `mla_refine_004_tests` | **4 passed** | REFINE-004 実エンコーダ変換 |
| `mla_refine_004_acceptance_tests` | **2 passed** | REFINE-004 Lease Fencing・Heartbeat |
| `mla_refine_005_cr_integration_tests` | **6 passed** | CR-06/07/08/13/14(4 OS 子プロセス)/15・BitOrder |
| `mla_refine_005_cr_repro_tests` | **5 passed** | CR-01/02/03/04/05/10 再現試験の全件 PASS |
| `mla_refine_005_p1a_bench` | **1 passed** (1 ignored) | P1-A 比較試作保全 |
| `mla_refine_005_p1b_tests` | **4 passed** | P1-B ハイブリッド選択・Manifest・忘却・GC・移行 |

## 3. 未実施 / 正直な境界

- **非 Unix 実機実行**: `#[cfg(not(unix))]` の排他ロックファイル分岐は Linux ホスト上では未実行。
- **移行途中 `SIGKILL` の実 OS シグナル試験**: `migrate_batch` のバッチ分割・チェックポイント再開は検証済み（`SIGKILL` 直接送信は未実施）。
- **既存本番ストア `/home/flux/GPTMem` の移行**: 指示通り禁止のため未実施。
