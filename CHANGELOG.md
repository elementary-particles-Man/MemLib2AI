# Changelog / 実装進展履歴

All notable milestones for **MemoryLibrary2AI (MLA)** are recorded here with exact commit SHAs and verified test counts.

---

## Unreleased — `work/mla-refine-005` (Awaiting ADMIN Merge Approval)

### `825c8ed` (2026-12-22) — `MLA-REFINE-005 / P1-B`: Hybrid Chunk Pool
- Added [src/chunk_pool.rs](src/chunk_pool.rs) (`pub mod chunk_pool;` in `src/lib.rs`) with zero new compile-time or AI dependencies.
- Three-layer identity separation: `memory_id` (logical), `input_sha256` (original), `chunk_sha256` (physical).
- Scope-isolated chunk pool under `scopes/<scope_id>/chunks/<sha[..2]>/<sha>`.
- Compact binary manifest (`MLAC`): **53 B header + 41 B/chunk** (9 chunks = 422 B).
- Deterministic hybrid candidate selection + total-storage gain gate across `Passthrough`, `WholeZstd`, `Fixed16kZstd`, and `Cdc4kZstd` (min 2 KiB / avg 4 KiB / max 16 KiB).
- Preserves existing `CompressionStore` for non-byte-aligned inputs (`valid_bit_len % 8 != 0`).
- Per-chunk & full-restore SHA-256 verification; `restore_range` decompresses only intersecting chunks.
- Separated logical forgetting (`forget_logical` with durable tombstone) from physical GC (`gc_unreferenced` with manifest recomputation, `active_pins`, and `dry_run`).
- POSIX `flock` lock ordering (`.memories.lock` → `.gc.lock`) and resumable checkpointed migration (`migrate_batch`).
- Added [tests/mla_refine_005_p1b_tests.rs](tests/mla_refine_005_p1b_tests.rs) (4 tests covering `MOPT-01`–`08`, `11`–`14`).
- **Tests**: `60 passed / 0 failed / 2 ignored`, **0 warnings**.
- Report: [docs/refine-005/H-p1b-implementation-report.md](docs/refine-005/H-p1b-implementation-report.md).

### `b021220` (2026-12-22) — `MLA-REFINE-005 / P1-A`: Rust Comparison Prototype
- Added isolated Rust benchmark harness [tests/mla_refine_005_p1a_bench.rs](tests/mla_refine_005_p1a_bench.rs) comparing `whole_raw`, `whole_zstd`, `fixed_4k_zstd`, `fixed_16k_zstd`, and `cdc_4k_zstd` on real disk (data + manifest + index).
- Verified `CompressionStore` `BitOrder::Msb0` / non-byte-aligned `valid_bit_len` round-trip.
- Key findings: `cdc_4k_zstd` best for revised docs (`0.354×` vs Zstd); `fixed_16k_zstd` / `cdc_4k_zstd` best for cumulative logs (`0.195×` / `0.210×`); `whole_zstd` best for unrelated docs; cross-boundary RAW range read 3.5–5.5× faster.
- **Tests**: `56 passed / 0 failed / 2 ignored`.
- Report: [docs/refine-005/G-p1a-rust-comparison-report.md](docs/refine-005/G-p1a-rust-comparison-report.md).

### `f4dbc3a` (2026-12-22) — `MLA-REFINE-005 / P0`: Design Audit & Rev.1
- Preserved P0 audit deliverables `A`–`F` under [docs/refine-005/](docs/refine-005/), including line-by-line diff against Rev.0 (`82d1dd89c63fed38e15748ed04a7da58d9d63d86ac16f80f8da9455e3637348a`).
- Explicitly separated REFINE-004's un-wired MCP → `MediaJobQueue` issue from REFINE-005.

---

## Integrated on `main` (Live on `mla-mcp.service`)

### `6ce432b` (2026-12-22) — `MLA-REFINE-004` Final Acceptance & Integration
- Added `MediaJob.lease_epoch` fencing tokens, background heartbeat during long encodes (`run_one_and_update_manifest_with_lease`), and fenced commit/fail/heartbeat methods (`StaleLease` rejection).
- Added automatic size-regression guard (falls back to `Passthrough` when recompression does not shrink payload).
- Added [tests/mla_refine_004_acceptance_tests.rs](tests/mla_refine_004_acceptance_tests.rs) and updated [tests/mla_refine_004_tests.rs](tests/mla_refine_004_tests.rs) / [tests/mla_refine_003_tests.rs](tests/mla_refine_003_tests.rs).
- Verified real-media storage (640×360 photo PNG → AVIF q85 `0.234×`, 5s video MP4 → AV1 CRF 42 `0.365×`, 5s audio WAV → Opus 24k `0.043×`; total non-retained `0.188×`, retained `1.188×`).
- **Tests**: `55 passed / 0 failed / 1 ignored`. Fast-forward merged into `main`, pushed to `origin/main`, deployed to `mla-mcp.service`.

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
