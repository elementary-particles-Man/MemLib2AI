# MLA-P0-LOGICAL-FORGET-FINAL-CHECK-002 Report

- **WORK_ID**: `MLA-P0-LOGICAL-FORGET-FINAL-CHECK-002`
- **Branch**: `work/mla-p0-logical-forget`
- **Base Commit**: `a8dbaf881ef113d6b424310587784769cb98334f`
- **Date**: 2026-12-22
- **Production code changes**: **None** (test supplementation and report only).
- **Constraints honored**:
  - `main` untouched
  - No production data migration (`/home/flux/GPTMem`)
  - No `mla-mcp.service` restart
  - No new compile-time or AI dependencies
  - Untracked `MLA-FULL-SOURCE-FOR-DR.md` preserved (`sha256: 9bd5e0e71f4855ed8a81e036f8883308ef44ff18e9c6c4161075c2f3631bfcff`)
  - Non-Unix lock execution remains **BLOCKED** (Linux x86_64 host only).

## 1. Supplemental FC-02 Tests Added (`tests/mla_p0_final_check_tests.rs`)

### 1-1. Real OS Multi-Process Concurrent Register vs Logical Forget (`unscoped + explicit memory_id`)
- Tests: `fc02_002_reg_race_worker` + `fc02_002_real_multiprocess_register_vs_forget`
- Parent pre-registers `u-sib` and `u-race` (same SHA-256), spawns a separate OS child process that loops calling `dispatch_tool("mla_register", ...)` for `u-race`, and concurrently invokes `store.forget_memory_unscoped("u-race", ...)` after child readiness handshake.
- Verified assertions:
  - `reg_ok >= 1` (pre-forget idempotent registrations succeeded before forget commit)
  - `reg_err >= 1` (concurrent forget transition rejected registration)
  - `post_forget_rejected == true` with exact error matching tombstone rejection (`forbidden: source is forgotten: u-race`)
  - `u-sib` (sharing exact SHA-256) remains readable with intact SHA-256
- Measured stats (release build, tightened assertions):
  - `FC-02-002 REG VS FORGET STATS: {"post_err":"mlaerror { code: 'forbidden', message: 'source is forgotten: u-race' }","post_forget_rejected":true,"race_iters":198,"reg_err":1,"reg_ok":197}`
- Prior READ-vs-forget test (`fc02_unscoped_real_multiprocess_read_register_forget_rebuild_and_gc`) also passed:
  - `FC-02 UNSCOPED SYNC RACE STATS: {"denied_reads":4,"ok_reads":209,"race_iters":211}`

### 1-2. Crash (`SIGKILL`) Before vs After Commit & Fresh-Process Recovery
- Tests: `fc02_002_crash_and_recovery_worker` + `fc02_002_crash_before_and_after_commit_recovery`
- **Pre-commit crash (`crash_pre_commit` -> `verify_pre_commit`)**:
  - *Boundary note*: Because production code has no fault-injection hook (and none was added), this test simulates a partial internal temp write (`.u-precrash.json.tmp.<pid>`) in `forgotten/memories/` before atomic tombstone rename commits, followed by genuine `SIGKILL` (`child.kill()`).
  - A **brand-new OS process** verifies `is_unscoped_memory_forgotten("u-precrash") == false`, and both `u-precrash` and `u-sib` remain readable with exact SHA-256.
- **Post-commit crash (`crash_post_commit` -> `verify_post_commit`)**:
  - Child executes the real `store.forget_memory_unscoped("u-postcrash", ...)` commit path, confirms tombstone exists on disk, then receives genuine `SIGKILL` (`child.kill()`).
  - A **brand-new OS process** verifies:
    - `is_unscoped_memory_forgotten("u-postcrash") == true`
    - After removing/corrupting `catalog/sources.idx`, `source_for_record` is rejected and `mla_register` is rejected with tombstone error (`forbidden` / `forgotten`)
    - After real GC (`gc_unreferenced_with_grace("pj-cp", &HashSet::new(), 0, false)` — empty set means no extra pins; live refs are recomputed internally), both `u-sib` (legacy unscoped) and `cp-sib` (`chunk_pool`) remain readable with exact SHA-256.

## 2. Build & Regression Results

- `cargo build --release`: **0 warnings**.
- `cargo test --release --test mla_p0_final_check_tests -- --nocapture`: **8 passed / 0 failed** (4 prior + 4 supplemental FC-02-002 tests).
- Full suite (`cargo test --release --no-fail-fast`, run prior to assertion tightening): **119 passed / 1 flake / 2 ignored** (total 120 tests: 116 prior + 4 new). The 1 flake was `cr3_http_mcp_legacy_auto_children_r0_r3_and_cross_scope`, which passed twice on immediate standalone rerun (`0.03s` each).

## 3. Open Technical TODO: HTTP E2E Test Flakes (Unresolved)

Root cause is **not yet confirmed**; recorded as open technical TODO (NOT marked resolved):
1. **`cr2_05_real_http_mcp_server_e2e_with_scoped_auth`** (`FINAL-CHECK-001`): failed once during parallel full-suite run; passed standalone (`0.03s`) and on subsequent full rerun.
2. **`cr3_http_mcp_legacy_auto_children_r0_r3_and_cross_scope`** (`FINAL-CHECK-002`): failed during parallel `--release` test run with:
   - `tests/mla_refine_005_cr3_integration_tests.rs:56:38`: `Os { code: 104, kind: ConnectionReset, message: "Connection reset by peer" }`
   - Standalone (`--exact`) reruns: **2/2 PASS** (`0.03s` each).

## 4. Glimmer Independent Review (`muse-glimmer-1.5-30b`)

- **P0 (scope note)** — `crash_pre_commit`: Glimmer flagged that writing a partial `.tmp` file manually is a simulated pre-commit crash rather than mid-syscall `SIGKILL` inside `forget_memory_unscoped()`. Acknowledged and explicitly documented in Section 1-2 (no production fault-injection hooks added).
- **P1 (addressed)** — `fc02_002_real_multiprocess_register_vs_forget`: Glimmer flagged that `reg_err >= 1` alone did not distinguish tombstone rejection from duplicate errors. **Tightened**: added `reg_ok >= 1` and explicit check that post-forget `mla_register` error contains `forgotten`/`forbidden`.
- **P1 (verified)** — `verify_post_commit` GC call: Glimmer questioned `HashSet::new()`. Confirmed in `ChunkPoolStore::gc_unreferenced_with_grace` that the set represents *additional pins* (live references are recomputed internally). Also tightened `verify_post_commit` to assert the exact tombstone rejection error string.
- **P2 (accepted)** — `fc02_002_reg_race_worker` returns early when env var is unset: standard multi-process worker pattern used consistently across CR7 and FC-02 tests.
