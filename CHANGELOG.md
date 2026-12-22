# Changelog / 実装進展履歴

All notable milestones for **MemoryLibrary2AI (MLA)** are recorded here with exact commit SHAs and verified test counts.

---

## Integrated on `main` (Current HEAD: `e8ec7c7`)

### `e8ec7c7` (2026-12-22) — `MLA-P0-LOGICAL-FORGET-CLOSE-001` (Merge to `main`)
- Merged `work/mla-p0-logical-forget` (`4c3386c`) into `main` (`a3e5231`) via `--no-ff` preserving full commit history; deleted merged branch locally and remotely.
- **Post-merge build**: `cargo build --release` **0 warnings** (`6.74s`).
- **Post-merge regression**: **119 passed / 1 known parallel flake / 2 ignored** (120 runnable / 122 total; `cr3_http_mcp_legacy_auto_children_r0_r3_and_cross_scope` passed standalone `--exact` in `0.03s`).
- Closure report registered & verified in MLA: `docs/p0-logical-forget/P0-close-001-report.md` (`d4b94f10500100435c6624e664cf0a40d0def30ed37ea60b0a3c20f226e42723`, `3067 B`, `verified: true`).
- Live `mla-mcp.service` intentionally **not** restarted (baseline skew noted in README).
- Scope: approved as a **P0 technical approximation** of independent logical forgetting; philosophical propositions and dissenting views from Helium, Glimmer, GPT, and DR remain preserved.

### `4c3386c` (2026-12-22) — `MLA-P0-LOGICAL-FORGET-FINAL-CHECK-002`
- Supplemented `FC-02` acceptance tests in [tests/mla_p0_final_check_tests.rs](tests/mla_p0_final_check_tests.rs) (no production code changes):
  - Real OS multi-process concurrent register vs logical forget (`unscoped + explicit memory_id`), asserting pre-forget success (`reg_ok >= 1`) and post-forget tombstone rejection (`forbidden: source is forgotten: u-race`).
  - Pre-commit crash simulation (partial `.tmp` + `SIGKILL`) vs genuine post-commit crash (`forget_memory_unscoped()` + `SIGKILL`) with brand-new OS process recovery verification (`sources.idx` corruption, re-register rejection, real GC sibling survival).
- **Tests**: `mla_p0_final_check_tests` **8 passed / 0 failed**; full suite **119 passed / 1 known parallel flake / 2 ignored**.
- Report: [docs/p0-logical-forget/P0-final-check-002-report.md](docs/p0-logical-forget/P0-final-check-002-report.md) (MLA: `fb80ed1ccc0ab73cfa58f59afbd869ca5a12c6f76b462300c95d3ab9d950344b`).

### `a8dbaf8` (2026-12-22) — `MLA-P0-LOGICAL-FORGET-FINAL-CHECK-001`
- Added `tombstone_exists_fail_closed()` in [src/source.rs](src/source.rs) using `fs::symlink_metadata` (`NotFound` → `false`, any other error such as `EACCES`/`EIO`/`ENOTDIR` → `true`) and applied it to `is_memory_forgotten`, `is_unscoped_memory_forgotten` (also fails closed on unsafe IDs), and `SourceDocument::read_byte_range`.
- Added alias isolation (`alias_not_forgotten`) in [src/mla/discovery.rs](src/mla/discovery.rs) (`mla_find_sources` / `mla_inspect`) so a forgotten logical memory's alias cannot match or leak onto a live sibling sharing the same SHA-256.
- Clarified internal trusted API (`forget_memory_unscoped`) vs external authorization boundary API (`forget_memory_unscoped_authorized`, returns `SourceError::SourceForgotten` → `MlaError::forbidden`) in docstrings.
- Added [tests/mla_p0_final_check_tests.rs](tests/mla_p0_final_check_tests.rs) (`FC-01`, `FC-02`, `FC-03`).
- **Tests**: **116 passed / 0 failed / 2 ignored**, **0 warnings**.
- Report: [docs/p0-logical-forget/P0-final-check-report.md](docs/p0-logical-forget/P0-final-check-report.md) (MLA: `be45d4b2b316effae6c6d8d01e08f0aad41cef3f6993223cc3a5c3d29429e8d4`).

### `2bbb9e7` (2026-12-22) — `MLA-P0-LOGICAL-FORGET` (Base Implementation)
- Implemented unified tombstone schema (`contract_version: 1`, `state: "forgotten"`) on new writes in [src/source.rs](src/source.rs) and [src/chunk_pool.rs](src/chunk_pool.rs).
- Added independent logical forget for `legacy unscoped + explicit memory_id` under `forgotten/memories/<memory_id>.json` (`forget_memory_unscoped`, `forget_memory_unscoped_authorized`, `is_unscoped_memory_forgotten`, `is_record_forgotten`, `is_safe_memory_id`).
- Enforced `is_record_forgotten` across `resolve_authorized_record`, `mla_status`, `mla_list_sources`, `mla_find_sources`, `source_for_record`, `read_byte_range`, and `register_bytes_legacy_with_scope`.
- Added [tests/mla_p0_logical_forget_tests.rs](tests/mla_p0_logical_forget_tests.rs).
- **Tests**: **112 passed / 0 failed / 2 ignored**, **0 warnings**.
- Report: [docs/p0-logical-forget/P0-logical-forget-report.md](docs/p0-logical-forget/P0-logical-forget-report.md) (MLA: `f7179477d22c192277df5020a2ec5affab683dd5c7ffee3272e325901605ac38`).

### `a3e5231` (2026-12-22) — `MLA-REFINE-005` Merged into `main` (PR #1)
Merged full `MLA-REFINE-005` cycle including independent audit remediations `CR-005-P1B-001` through `007` (`110 passed / 0 failed / 2 ignored`, **0 warnings**):
- **`7bc113d` (`CR-005-P1B-007`)**: Manifest header consistency check on open, locked legacy range reads, barrier-synchronized multi-process race tests.
- **`99cdf98` (`CR-005-P1B-006`)**: Strict internal tmp recovery (no deletion on unknown PID/format), post-open tombstone check, legacy scoped logical forget verification.
- **`25b85ab` (`CR-005-P1B-005`)**: Direct `source_for_record` retrieval path, pre-write logical ID conflict checks, internal temp recovery.
- **`f9d29c9` (`CR-005-P1B-004`)**: Collision-safe `normalized/` directories, startup temp cleanup wiring, exposed `memory_id`/`scope_id` in MCP `tools/list` schemas.
- **`637680e` (`CR-005-P1B-003`)**: Eliminated `mla_register` temp files on failure paths, doc-scoped `R0`–`R3` checks.
- **`cef4c56` (Glimmer audit)**: Fail-closed `dir_has_entries`, chunk verification before manifest reuse.
- **`cbf5238` (`CR-005-P1B-002`)**: Independent logical memory IDs, real HTTP MCP E2E with scoped auth, `SIGKILL` migration resume tests.
- **`2bdb764` (`CR-005-P1B-001`)**: Integrated `ChunkPoolStore` into product `SourceStore` / MCP paths (`CR-01`–`15`).
- **`825c8ed` (`P1-B`)**: Hybrid scope-isolated chunk pool ([src/chunk_pool.rs](src/chunk_pool.rs)), compact binary `MLAC` manifest (53 B header + 41 B/chunk), logical forget / physical GC separation, resumable migration (`migrate_batch`).
- **`b021220` (`P1-A`)**: Rust comparison prototype ([tests/mla_refine_005_p1a_bench.rs](tests/mla_refine_005_p1a_bench.rs)).
- **`f4dbc3a` (`P0`)**: Audit deliverables `A`–`F` under [docs/refine-005/](docs/refine-005/) and final matrix [docs/refine-005/M-mopt-01-14-final-matrix.md](docs/refine-005/M-mopt-01-14-final-matrix.md).

### `6ce432b` (2026-12-22) — `MLA-REFINE-004` Final Acceptance & Integration
- Added `MediaJob.lease_epoch` fencing tokens, background heartbeat during long encodes (`run_one_and_update_manifest_with_lease`), and fenced commit/fail/heartbeat methods (`StaleLease` rejection).
- Added automatic size-regression guard (falls back to `Passthrough` when recompression does not shrink payload).
- Added [tests/mla_refine_004_acceptance_tests.rs](tests/mla_refine_004_acceptance_tests.rs) and updated [tests/mla_refine_004_tests.rs](tests/mla_refine_004_tests.rs) / [tests/mla_refine_003_tests.rs](tests/mla_refine_003_tests.rs).
- Verified real-media storage (640×360 photo PNG → AVIF q85 `0.234×`, 5s video MP4 → AV1 CRF 42 `0.365×`, 5s audio WAV → Opus 24k `0.043×`; total non-retained `0.188×`, retained `1.188×`).
- **Tests**: `55 passed / 0 failed / 1 ignored`.

### `794257c` (2026-12-22) — `MLA-REFINE-004`: Real CLI Encoders & 9-Media Benchmark
- Added `ExternalCliEncoder` (`avifenc`, `ffmpeg` libsvtav1/libopus, `zstd`), worker heartbeat/lease, and `run_one_and_update_manifest()`.
- Added [scripts/bench_media_codecs.py](scripts/bench_media_codecs.py) and updated [docs/media-compression.md](docs/media-compression.md).
- **Tests**: `51 passed / 0 failed`.

### `c8b2a6f` (2026-12-22) — `MLA-REFINE-003`: Media Contracts & Async Queue
- Added [src/media.rs](src/media.rs): `MediaKind`, `PreservationPolicy`, `MediaManifest` (`input_sha256` vs `stored_sha256`), `ExactOriginalStatus::Unavailable`, `MediaJobQueue` (`catalog/.media-jobs.lock`), and `VideoDerivedKind` structural index descriptors.
- Added `sources.idx` corruption/rebuild and concurrent regression tests ([tests/mla_refine_003_tests.rs](tests/mla_refine_003_tests.rs)).
- **Tests**: `49 passed / 0 failed`.

### `a079abd` (2026-12-22) — `MLA-REFINE-002`: `catalog/sources.idx` Byte-Offset Index
- Added 48 B/entry `catalog/sources.idx` sidecar + in-process cache in [src/source.rs](src/source.rs).
- 10,000-source (`kb` 2 KiB) benchmark: registration **11.9× faster**, `search+read` (`conc=32`) **109.1× faster**, RSS **9.8× lower**.
- **Tests**: `44 passed / 0 failed`.

### `44bff0a` (2026-12-22) — `MLA-REFINE-002`: Cross-Process Locking, API Unification, `R0`–`R3`
- Added POSIX `flock` (`catalog/.sources.lock`), separated `.mla-oauth-state.lock`, fixed `.original.tmp-*` lookup bug in `SourceStore::source()`.
- Unified SHA parameter (`sha` canonical, `source_sha256` compat, mismatch → `INVALID_INPUT`); added `size_bytes` and `relative_path` to `mla_register` response.
- Added `catalog/aliases.jsonl` for multi-alias support and explicit `InvalidLogicalPath` rejection.
- Connected `mla_read` `R0`–`R3` to `MemoryStore::read()`.
- Added OAuth `refresh_token` rotation and `POST /oauth/revoke`.
- **Tests**: `44 passed / 0 failed`.

### `906fb0a` (2026-12-22) — Register Logical Path & Concurrency Guard
- Separated physical storage path (`sources/<sha>/original.<ext>`) from logical `relative_path` (`register_file_with_logical_path`).
- Added sequence-numbered temp filenames and in-process catalog mutex; added [tests/mla_concurrency_tests.rs](tests/mla_concurrency_tests.rs).
- **Tests**: `38 passed / 0 failed`.

### `4b47252`–`92774c5` (2026-12-20 to 2026-12-21) — Ethics Layer, Onboarding & `MITNC-1.0`
- Switched license to `MITNC-1.0` (excludes Anthropic, PBC).
- Added universal AI onboarding guide ([docs/mla-universal-ai-onboarding.md](docs/mla-universal-ai-onboarding.md)), dictionary maintenance auditor ([scripts/ethics/mla_dict_maint.py](scripts/ethics/mla_dict_maint.py)), ethics gate/specs/manifest, and verified session records.

### `042ef62`–`704c438` (2026-12-20) — MLA-MCP Hardening, OAuth Persistence & Live ChatGPT Verification
- Fixed duplicate tool entries in docs/contracts (unified at 11 tools), scope authorization checks in `discovery.rs`, dynamic `/openapi.json` with real `inputSchema`, `mla_register` `path`/`source_name` validation, `mla_verify` union type, and `structuredContent` object wrapping (`sources`/`children`) for ChatGPT compatibility.
- Added constant-time Bearer comparison, `/dev/urandom` OAuth entropy, `redirect_uri` exact matching, `ActiveConnGuard`, and 60s default HTTP timeout.
- Added disk-persisted OAuth state (`.mla-oauth-state.json`, `chmod 0600`) and persisted `refresh_token` support.
- Verified live calls from ChatGPT Plus (`chatgpt.com/plugins`, OAuth): `mla_status`, `mla_list_sources`, `mla_find_sources`, `mla_inspect`, `mla_verify`.
- Added [docs/mla-complete-manual.md](docs/mla-complete-manual.md), [docs/session-execution-history-20261220.md](docs/session-execution-history-20261220.md), [mla-dr-summary.json](mla-dr-summary.json), and fixed Chrome extension script [scripts/mla-addon/mla-addon.js](scripts/mla-addon/mla-addon.js).
- **Tests**: `35 passed / 0 failed`, **0 warnings**.
