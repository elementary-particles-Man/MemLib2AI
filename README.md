# MemoryLibrary2AI (MLA)

**MLA is a deterministic external memory substrate for AI workflows.**  
It stores immutable originals, derived source maps, verified indexes, and explicit media representations. It gives AI **memory**, not answers.

- **Crate / Language**: `memlib2ai-core` v0.1.0 (Rust 2021 edition, zero required AI/LLM dependencies)
- **API / MCP Protocol**: `mla-mcp-api-v1` / MCP `2026-07-28` (`2025-11-25` backward compatible, `resultType: "complete"`)
- **Integrated `main` Baseline**: `b9b5348` (`MLA-PRODUCTION-DEPLOY-001` deployed on `0.0.0.0:18000`; **Rust 58 suites / 214 passed / 0 failed**, **Python 24 + 1,011 passed**, **Search Completeness 160 / 160**)
- **License**: [MITNC-1.0 (`LicenseRef-MITNC-1.0`)](LICENSE) — excludes Anthropic, PBC and Affiliated/Excluded Parties.

> **Official Manuals (`MLA-USER-MANUAL-001`)**:
> - [日本語正式利用マニュアル (`docs/MLA_USER_MANUAL_JA.md`)](docs/MLA_USER_MANUAL_JA.md)
> - [English Official User Manual (`docs/MLA_USER_MANUAL_EN.md`)](docs/MLA_USER_MANUAL_EN.md)
> - [AI Usage & Execution Protocol (`docs/MLA_AI_USAGE_GUIDE.md`)](docs/MLA_AI_USAGE_GUIDE.md)
> - [MCP API Reference — All 16 Tools (`docs/MLA_MCP_API_REFERENCE.md`)](docs/MLA_MCP_API_REFERENCE.md)
> - [Quick Start Guide (`docs/MLA_QUICK_START.md`)](docs/MLA_QUICK_START.md)
> - [Gemini Setup Guide (`docs/MLA_GEMINI_SETUP_GUIDE.md`)](docs/MLA_GEMINI_SETUP_GUIDE.md)
> - [ChatGPT Custom MCP Server Guide (`docs/MLA_CHATGPT_CUSTOM_MCP_GUIDE.md`)](docs/MLA_CHATGPT_CUSTOM_MCP_GUIDE.md)
> - [Gemini Custom MCP Server Guide (`docs/MLA_GEMINI_CUSTOM_MCP_GUIDE.md`)](docs/MLA_GEMINI_CUSTOM_MCP_GUIDE.md)
> - Detailed milestone and commit history: **[CHANGELOG.md](CHANGELOG.md)**.

---

## Architecture

```text
  [AI Clients: ChatGPT / Gemini / Muse Glimmer / Codex / Local LLM]
        │                          │
   (stdio JSON-RPC)       (HTTPS + OAuth 2.0 / Bearer)
        ▼                          ▼
  mla mcp-server            mla mcp-http (0.0.0.0:18000 via mla.json)
  (stdio JSON-RPC)          (16 MCP tools + /openapi.json + /health + SemanticIndexWorker)
        │                          │
        └──────────┬───────────────┘
                   ▼
         memlib2ai-core (Rust)
         ├── src/source.rs          SourceStore, catalog/sources.jsonl + sources.idx (O(1)),
         │                          catalog/aliases.jsonl, POSIX flock, fail-closed Tombstones
         │                          (SHA-wide, scoped logical, & unscoped logical `forgotten/memories/`)
         ├── src/resolution.rs      MemoryStore::read() (R0 / R1 / R2 / R3 / RAW)
         ├── src/compression.rs     CompressionStore (BitOrder / valid_bit_len exact, Merkle, Bloom)
         ├── src/media.rs           MediaKind/Policy, MediaJobQueue (lease_epoch fencing), ExternalCliEncoder*
         ├── src/chunk_pool.rs      Hybrid scope-isolated chunk pool (MLAC binary manifest,
         │                          Passthrough / WholeZstd / Fixed16kZstd / Cdc4kZstd)
         ├── src/thp_dict_pack.rs   THP-DICT-PACK v1 profile-0 carrier (profile 1 rejected pending contract)
         └── src/mla/               MCP dispatch, AuthContext scope checks, OAuth persistence & rotation

  * src/media.rs is implemented & verified; MCP -> MediaJobQueue auto-wiring is tracked separately.
```

---

## Immutability & Revision Model

MLA is **content-addressed (SHA-256) and immutable**. It intentionally avoids silent in-place overwrites of original bytes:

| Operation | Behavior |
|---|---|
| Register **new content** under the same path (no `memory_id` or new `memory_id`) | Stored as a **new revision** with a new `source_sha256` and `source_generation`; prior revisions remain intact and readable. |
| Register **different content** under the **same** `(scope_id, memory_id)` | **Rejected** (`MemoryIdConflict`) to prevent silent overwrite and history loss. |
| Register **identical content** under the same `(scope_id, memory_id)` | **Idempotent** — unless logically forgotten (Tombstone present), in which case it is rejected (`FORBIDDEN`). |

---

## Quick Start

### Build & Test
```bash
cargo build --release
cargo test --release
```
- Verified on `main` (`e8ec7c7`): `cargo build --release` **0 warnings**; `cargo test --release --no-fail-fast` **119 passed / 1 known parallel flake / 2 ignored** (120 runnable / 122 total). The flaky HTTP test passes immediately standalone (`--exact`, `0.03s`); see [Known Boundaries & Open Technical TODOs](#known-boundaries--open-technical-todos).
- Run synthetic benchmarks explicitly (isolated `/tmp`, never touches production data):
  ```bash
  cargo test --release --test mla_refine_002_bench -- --ignored --nocapture
  cargo test --release --test mla_refine_005_p1a_bench p1a_full_comparison_matrix -- --ignored --nocapture
  ```

### Run Servers
```bash
# Local stdio mode (RC1 read-only 2-tool surface: mla_children, mla_read)
./target/release/mla mcp-server --root /path/to/store

# Remote HTTP MCP mode (11 tools + OAuth 2.0 + OpenAPI 3.1.0)
./target/release/mla mcp-http --config /path/to/mla-config.json
```

### Live Health Check (No Secret Required)
```bash
curl http://127.0.0.1:18130/health
curl http://127.0.0.1:18130/openapi.json
```

---

## MCP Tool Surface (11 Tools, HTTP Mode)

`structuredContent` is **always a JSON object** (list/find/children wrap arrays under `sources` / `children`).

| Category | Tool | Required Args | Notes |
|---|---|---|---|
| Discovery | `mla_capabilities` | — | API version & available operations |
| Discovery | `mla_status` | — | `api_version`, `source_count` |
| Discovery | `mla_list_sources` | — | Returns `{"sources": [...]}` (scope & tombstone filtered) |
| Discovery | `mla_find_sources` | `query` | Substring match on path / SHA-256 / non-forgotten aliases |
| Discovery | `mla_inspect` | `sha` (`source_sha256` compat) | Returns metadata, `size_bytes`, `source_generation`, `memory_id`/`scope_id` |
| Retrieval | `mla_search` | `sha` | `needle_utf8` or `needle_hex`, `cursor`, `limit`, `budget_bytes` |
| Retrieval | `mla_children` | `sha` | Returns `{"children": [...]}` |
| Retrieval | `mla_read` | `sha` | `resolution`: `R0` / `R1` / `R2` / `R3` / `RAW`, `start`/`end` range. Compare `receipt.byte_len` vs `size_bytes` and `next_cursor` to distinguish ranged vs full reads. |
| Retrieval | `mla_read_many` | `sha`, `ranges`, `total_budget_bytes` | `ranges` as `[[start, end], ...]`; returns `complete` / `partial` |
| Retrieval | `mla_verify` | `sha` | `expected_generation` (`string` or `integer`) |
| Register | `mla_register` | `path` (`source_name` compat) | Returns `source_sha256`, `byte_len`, `size_bytes`, `relative_path`, `source_generation` |

---

## Verified Performance & Storage Highlights

### 1. Catalog Byte-Offset Index (`catalog/sources.idx`, `MLA-REFINE-002`)
| Corpus (`--release`, isolated `/tmp`) | Metric | Before (`44bff0a`) | After (`a079abd`) | Improvement |
|---|---|---:|---:|---:|
| `kb` (2 KiB) × 10,000 | Registration total | 37,697.8 ms | 3,176.8 ms | **11.9× faster** |
| `kb` (2 KiB) × 10,000 | `search+read` (`conc=1` / `32`) | 16.22 / 133.07 ms | 0.23 / 1.22 ms | **70.5× / 109.1× faster** |
| `kb` (2 KiB) × 10,000 | RSS (`conc=32`) | 318,440 KB | 32,404 KB | **9.8× lower** |

### 2. Real Media Encoding (`ExternalCliEncoder`, `MLA-REFINE-004`)
Runtime CLI tools (zero compile-time C deps): `avifenc`, `ffmpeg` (`libsvtav1` / `libopus`), `zstd`.
| Media | Input (B) | Derived (B) | Ratio | Non-Retained (B) | Retained (B) |
|---|---:|---:|---:|---:|---:|
| `photo_png -> avif_q85` (640×360) | 161,639 | 37,810 | `0.234` | 37,810 | 199,449 |
| `video_mp4 -> av1_crf42` (5s) | 349,471 | 127,517 | `0.365` | 127,517 | 476,988 |
| `audio_wav -> opus_24k` (5s) | 480,078 | 20,762 | `0.043` | 20,762 | 500,840 |
| **Total (media only)** | **991,188** | **186,089** | **`0.188`** | **186,089** | **1,177,277** |

Text-heavy images that expand under AVIF trigger the automatic **size regression guard** (`Passthrough` fallback).

### 3. Hybrid Lossless Chunk Pool (`MLA-REFINE-005`, merged at `a3e5231`)
Real on-disk totals (chunks + manifest + index):
- Revised design docs (10 versions, edits/deletions): `whole_zstd` 206,465 B → **`cdc_4k_zstd` 73,133 B (`0.354×`)**
- Cumulative logs (10 appends): `whole_zstd` 222,852 B → **`fixed_16k_zstd` 43,539 B (`0.195×`)** / **`cdc_4k_zstd` 46,831 B (`0.210×`)**
- Unrelated independent docs: **`whole_zstd` stays best** (gain gate prevents chunking regression)
- Cross-boundary 1,500 B RAW range read: `57.8–81.3 us` → **`14.3–16.6 us` (3.5–5.5× faster)**
- Compact binary manifest (`MLAC`): **53 B header + 41 B/chunk** (9 chunks = 422 B)

---

## Security, Authorization & Logical Forgetting

- **Authentication**: Constant-time Bearer token comparison (`constant_time_eq`); OAuth 2.0 dynamic client registration with `redirect_uri` exact matching, `/dev/urandom` entropy, **refresh token rotation**, and `POST /oauth/revoke`.
- **OAuth Persistence**: `<store_root>/.mla-oauth-state.json` (atomic write, `chmod 0600`, dedicated `.mla-oauth-state.lock`) — survives service restarts.
- **Authorization**: `AuthContext::can_read()` and `AuthContext::allows_scope(&sha)` enforced across discovery, registration, retrieval, and logical forget boundaries.
  - `SourceStore::forget_memory_unscoped()` is strictly an **internal/trusted library API** (not exposed on MCP).
  - External callers must use `SourceStore::forget_memory_unscoped_authorized()` (returns `SourceError::SourceForgotten` → `MlaError::forbidden` when unauthorized).
- **Concurrency & Crash Safety**: Unidirectional POSIX `flock` (`catalog/.sources.lock` → `scopes/<scope>/.gc.lock`), `catalog/.media-jobs.lock`, atomic `tmp -> sync_all -> rename`, strict internal temp recovery, and `lease_epoch` fencing tokens.
- **Fail-Closed Logical Forgetting (`MLA-P0-LOGICAL-FORGET`)**:
  - Unified tombstone schema (`contract_version: 1`, `state: "forgotten"`).
  - Scoped records: `scopes/<scope_id>/tombstones/<memory_id>.json`.
  - Unscoped explicit-`memory_id` records: `forgotten/memories/<memory_id>.json`.
  - `tombstone_exists_fail_closed()` uses `fs::symlink_metadata`: returns `false` **only** on `ErrorKind::NotFound`, failing closed (`true`) on `EACCES`/`EIO`/`ENOTDIR` and unsafe IDs.
  - Alias isolation ensures forgotten logical memories cannot match or leak onto live siblings sharing the same SHA-256.
  - Verified with real OS multi-process READ/register vs forget races, post-commit `SIGKILL` recovery, `sources.idx` corruption rebuilds, and real GC sibling survival.

---

## Progress Summary (See [CHANGELOG.md](CHANGELOG.md))

| Milestone | Commit(s) | Status | Tests |
|---|---|---|---|
| MCP hardening, OAuth persistence, `refresh_token`, ChatGPT Plus live verification | `042ef62`..`704c438` | Integrated | 35 PASS |
| Ethics layer, universal AI onboarding, `MITNC-1.0` license | `4b47252`..`92774c5` | Integrated | — |
| Register logical path separation & concurrent catalog guard | `906fb0a` | Integrated | 38 PASS |
| `MLA-REFINE-002`: `flock`, SHA arg unification, `aliases.jsonl`, `R0`–`R3`, `sources.idx` | `44bff0a`, `a079abd` | Integrated | 44 PASS |
| `MLA-REFINE-003`: media contracts, async queue, video index | `c8b2a6f` | Integrated | 49 PASS |
| `MLA-REFINE-004`: `ExternalCliEncoder`, worker lease fencing, size guard, real-media E2E | `794257c`, `6ce432b` | Integrated | 55 PASS |
| `MLA-REFINE-005` (P0 / P1-A / P1-B / `CR-005-P1B-001`–`007`): hybrid `ChunkPoolStore`, 3-layer IDs, scoped auth, MP race & GC | `a3e5231` (PR #1) | Integrated | 110 PASS / 2 ignored |
| `MLA-P0-LOGICAL-FORGET`: unscoped logical forget, fail-closed tombstones, alias isolation, FC-01/02/03/04/05 | `e8ec7c7` (`--no-ff`) | Integrated | **119 PASS / 1 flake / 2 ignored** |
| `COSM-LANG-P0-MLA-AUDIT-001`: read-only cross-project responsibility audit (Helium × Glimmer) | MLA `e09dcd83b930...` | Registered & Verified | — |

---

## AI Agents — Start Here / 新規 AI 導入ガイド

If you are an AI agent (GPT, Gemini, Muse Glimmer, Codex, local LLM, or any MCP client) joining MLA for the first time, read these in order before calling tools:

1. **[Universal AI Onboarding Guide](docs/mla-universal-ai-onboarding.md)** (`source_sha256` prefix: `7b102fc91fe1`)  
   60-second cold-start protocol, exact 11-tool schema (`tools/list` / `mla_capabilities` in sync), parameter traps (`source_sha256` vs `sha`, `needle_utf8` vs `query`, `RAW` requires `start`/`end`), and copy-paste MCP `tools/call` examples.
2. **Primary Verified Anchor SHA-256s**
   - Comprehensive dictionary (`MLA Assistant Memory Dictionary`): `5931d33c366ed228fd4462ed9f43cd7ba9094a104050c9335a45664ad4c7c38b` (16751 bytes)
   - Continuity handoff guide: `1080fbcab455bca21e5be9554436cad1c2332b70974f1b7b0d00317973ffe607` (4747 bytes)
   - E1-01 Self-governance ethics (verbatim): `22cd564ed789e69e3a281d588bc883e336642412a0e58973bac4d9017b18d6a6` (1214 bytes)
   - Japanese conversation dictionary seed: `e681369482a2be5f3a310376c935033c8fae4d43405a0e1e80a714955f0306d7` (1689 bytes)
   - 3-way AI memory philosophy continuity record: `e435776dba7a444fecb1a1e78bc989c6e77c856f0acf27ecf4a6abb62c32daf2` (6441 bytes)
   - Latest session checkpoint (`2026-12-22`, P0 close & COSM-Lang audit): `69a3f133f06595c38c5393e5d6053dd4a2d77d4f038a810e4f8a68587a3e0266` (2436 bytes)
3. **Ethics Layer & Fail-Closed Verification**
   - Corpus & E2 verification spec: [docs/ethics/e1-e2-corpus-and-verification-spec.md](docs/ethics/e1-e2-corpus-and-verification-spec.md)
   - Runtime gate & E4 regression spec: [docs/ethics/e3-e4-runtime-and-regression-spec.md](docs/ethics/e3-e4-runtime-and-regression-spec.md)
   - Verified manifest: [docs/ethics/ethics-manifest.json](docs/ethics/ethics-manifest.json)
   - Gate & tests: [scripts/ethics/ethics_gate.py](scripts/ethics/ethics_gate.py) / [scripts/ethics/test_ethics_gate.py](scripts/ethics/test_ethics_gate.py)
4. **Dictionary Maintenance (non-destructive, append-only)**
   - Run [scripts/ethics/mla_dict_maint.py](scripts/ethics/mla_dict_maint.py) to detect unindexed sources, stale references, and `source_generation: null` (`FAIL_CLOSED_NO_GEN`) entries without mutating existing originals.
   - Latest snapshot: [docs/ethics/mla-dictionary-addendum-20261220.md](docs/ethics/mla-dictionary-addendum-20261220.md)

---

## Documentation Index

- **Version History**: [CHANGELOG.md](CHANGELOG.md)
- **Complete Operations & AI Manual**: [docs/mla-complete-manual.md](docs/mla-complete-manual.md)
- **Core Design & Contracts**: [docs/MLA-MCP基本設計書.md](docs/MLA-MCP基本設計書.md), [docs/mla-api.md](docs/mla-api.md), [docs/mla-mcp-contract.json](docs/mla-mcp-contract.json), [docs/mla-operations.md](docs/mla-operations.md)
- **Media Compression Policy**: [docs/media-compression.md](docs/media-compression.md)
- **Memory Optimization (`MLA-REFINE-005`)**: Final matrix [M-mopt-01-14-final-matrix.md](docs/refine-005/M-mopt-01-14-final-matrix.md) (reports `A`–`S` under `docs/refine-005/`)
- **P0 Logical Forget Reports**:
  - [P0-logical-forget-report.md](docs/p0-logical-forget/P0-logical-forget-report.md)
  - [P0-final-check-report.md](docs/p0-logical-forget/P0-final-check-report.md)
  - [P0-final-check-002-report.md](docs/p0-logical-forget/P0-final-check-002-report.md)
  - Closure report in live MLA: `docs/p0-logical-forget/P0-close-001-report.md` (`d4b94f10500100435c6624e664cf0a40d0def30ed37ea60b0a3c20f226e42723`)
- **Cross-Project Audit (`COSM-LANG-P0-MLA-AUDIT-001`)**: in live MLA `docs/audits/COSM-LANG-P0-MLA-AUDIT-001_REPORT.md` (`e09dcd83b930fd00af20ee2f1fa6a0b60822c09180ed410b63cd41513d12e91a`)
- **Session History**: [docs/session-execution-history-20261220.md](docs/session-execution-history-20261220.md)

---

## Known Boundaries & Open Technical TODOs

- **Live daemon baseline skew**: As of 2026-12-22, `mla-mcp.service` (PID `1767507`, started `04:23:32 JST`) runs a pre-CR4-07 binary inode (`target/release/mla (deleted)`). Rebuilding/restarting the service onto `main@e8ec7c7` awaits separate owner approval.
- **Unresolved HTTP E2E parallel flakes** (root cause not yet confirmed):
  - `cr2_05_real_http_mcp_server_e2e_with_scoped_auth` (failed once under parallel load; standalone `0.03s` PASS)
  - `cr3_http_mcp_legacy_auto_children_r0_r3_and_cross_scope` (`tests/mla_refine_005_cr3_integration_tests.rs:56:38`, `ConnectionReset` / `Os { code: 104 }` under parallel load; standalone `--exact` PASS `0.03s`)
- **Pre-commit crash test boundary**: `crash_pre_commit` in `tests/mla_p0_final_check_tests.rs` is a **simulated** partial `.tmp` write + `SIGKILL` (no fault-injection hook in production code).
- **Non-Unix lock execution**: **BLOCKED** (verified on Linux x86_64 only).
- **THP profile 1 decoder contract**: `src/thp_dict_pack.rs` supports profile 0 only; profile 1 is rejected until a shared decoder contract is agreed with `pageindex2gpt-core` (`COSM-Lang`).
- **Separate / deferred tracks**: MCP → `MediaJobQueue` / `manifest.json` auto-wiring, Named Cloudflare Tunnel, OCR/AI recognition scoring, `MLA-REFINE-006` (`MOPT-09` relation/contradiction index), `MLA-REFINE-007` (`MOPT-10` retrieval dedup suppression), and future P1+ memory/forgetting philosophy design.

---

## License

[MITNC-1.0 (`LicenseRef-MITNC-1.0`)](LICENSE) — excludes Anthropic, PBC and Affiliated/Excluded Parties. See [LICENSE](LICENSE) for full terms and the note respecting third-party MIT authors.
