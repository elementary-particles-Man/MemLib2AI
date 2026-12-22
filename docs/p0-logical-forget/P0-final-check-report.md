# MLA-P0-LOGICAL-FORGET-FINAL-CHECK-001 Report

- **WORK_ID**: `MLA-P0-LOGICAL-FORGET-FINAL-CHECK-001`
- **Branch**: `work/mla-p0-logical-forget`
- **Base Commit**: `2bbb9e7d7837c1c69d16e385a5714b6a1029787a`
- **Date**: 2026-12-22
- **Constraints honored**:
  - `main` untouched
  - No production data migration (`/home/flux/GPTMem`)
  - No `mla-mcp.service` restart
  - No new compile-time or AI dependencies
  - No P1+ premature implementation (`suppressed`/`dormant`/`detached`, existence hiding, derivative resurrection)
  - Untracked `MLA-FULL-SOURCE-FOR-DR.md` preserved (`sha256: 9bd5e0e71f4855ed8a81e036f8883308ef44ff18e9c6c4161075c2f3631bfcff`)
  - `COSM-LANG-P0-MLA-AUDIT-001` kept independent

## 1. FC-01: Fail-Closed Tombstone Existence Checks

- **Changes** (`src/source.rs`):
  - Added `tombstone_exists_fail_closed(path: &Path) -> bool` using `fs::symlink_metadata(path)`:
    - Returns `false` **only** on `io::ErrorKind::NotFound`.
    - Returns `true` on `Ok(_)` and on any non-`NotFound` error (`EACCES`, `EIO`, `ENOTDIR`, etc.).
  - Updated `SourceStore::is_memory_forgotten()` to use `tombstone_exists_fail_closed`.
  - Updated `SourceStore::is_unscoped_memory_forgotten()` to return `true` when `!is_safe_memory_id(memory_id)` and to use `tombstone_exists_fail_closed`.
  - Updated `SourceDocument::read_byte_range()` (SHA-wide, scoped logical, and unscoped logical branches) to use `tombstone_exists_fail_closed` and reject unsafe unscoped `memory_id`s.
- **Verification**:
  - `fc01_tombstone_checks_fail_closed_on_enotdir_and_unsafe_id`: **PASS** (covers `ENOTDIR` and unsafe IDs for both scoped and unscoped tombstone checks).

## 2. FC-02: Real OS Multi-Process Verification (`unscoped + explicit memory_id`)

- **Test**: `tests/mla_p0_final_check_tests.rs`
  - `fc02_unscoped_sync_race_worker` (child worker invoked by parent)
  - `fc02_unscoped_real_multiprocess_read_register_forget_rebuild_and_gc`
- **Verified scenarios**:
  - Concurrent real-OS READ vs logical forget (`unscoped + explicit memory_id`) using barrier/handshake synchronization
  - Concurrent register vs logical forget
  - Crash/restart non-resurrection
  - `sources.idx` missing/corrupt rebuild non-resurrection
  - Real GC preserving live sibling memory
  - Sibling memory RAW SHA-256 integrity match
- **Measured race stats** (release build):
  - `FC-02 UNSCOPED SYNC RACE STATS: {"denied_reads":4,"ok_reads":222,"race_iters":224}`
- **Result**: **PASS**

## 3. FC-03: Alias & SHA-Sharing Independence

- **Changes** (`src/mla/discovery.rs`):
  - In `mla_find_sources` (`alias_shas` filter) and `mla_inspect` (`aliases` filter), added `alias_not_forgotten` check via `store.is_memory_forgotten` / `store.is_unscoped_memory_forgotten` so a forgotten logical memory's alias cannot match or leak onto a live sibling sharing the same SHA.
  - Preserved existing SHA-unit search contract separately from logical-memory-unit filtering.
  - Did not implement P1 existence hiding.
- **Verification**:
  - `fc03_forgotten_logical_memory_alias_does_not_leak_to_live_sibling`: **PASS**.

## 4. FC-04: Authorization Boundary & Call-Site Audit

- **API separation** (`src/source.rs`):
  - `SourceStore::forget_memory_unscoped()` (`src/source.rs:363`): explicitly documented as **internal/trusted library API** — NOT exposed on the MCP tool surface. Call sites exist only in internal/test code:
    - `tests/mla_p0_final_check_tests.rs:176, 260`
    - `tests/mla_p0_logical_forget_tests.rs:83, 192-194`
  - `SourceStore::forget_memory_unscoped_authorized()` (`src/source.rs:376`): explicitly documented as **external authorization boundary API**.
  - Docstring corrected to match actual implementation (`src/source.rs:402-409`): unauthorized requests return `Err(SourceError::SourceForgotten(...))`, which maps to `MlaError::forbidden(e.to_string())` in `src/mla/mod.rs:43`, without writing any tombstone.

## 5. FC-05: Regression, Release Build, & Glimmer Independent Review

- **Release build**: `cargo build --release` — **0 warnings**.
- **Release test suite**: `cargo test --release --no-fail-fast` — **116 passed / 0 failed / 2 ignored** (all 112 prior tests preserved + 4 tests in `tests/mla_p0_final_check_tests.rs`).
  - Note: During the first parallel full run, `cr2_05_real_http_mcp_server_e2e_with_scoped_auth` failed once (transient parallel timing/port flake); it passed both standalone (`0.03s`) and on the full `--no-fail-fast` rerun.
- **Non-Unix lock execution**: **BLOCKED** (Linux x86_64 host only; no non-Unix runtime available).
- **Glimmer independent review** (`muse-glimmer-1.5-30b`, `glimmer_call_mcp.py --cli`):
  - **No P0/P1 defects found** in the diff (no fail-open tombstone path, auth bypass, or SHA-wide tombstone regression).
  - **P2 note 1** (`src/source.rs:314-325`, `is_memory_forgotten`): does not validate `is_safe_memory_id` / safe `scope_id` prior to joining path (fail-closed false-positive DoS only, no leak). Deferred as optional hardening.
  - **P2 note 2** (`src/mla/discovery.rs:97-104, 136-143`, `_ => true` arm): aliases with `memory_id: None` are treated as not logically forgotten. Confirmed intentional because legacy SHA-level aliases have no logical `memory_id` and remain governed by SHA-wide tombstone checks.
  - **FC-04 note**: Glimmer noted the error mapping was outside the diff snippet; verified directly against `src/source.rs:402-409` and `src/mla/mod.rs:43`.

## 6. MLA Registration & Verification

- Registered via live MCP endpoint (`http://127.0.0.1:18130/mcp`), read back with `mla_read(RAW)`, verified SHA-256 and `mla_verify` (values recorded in the final completion message).
