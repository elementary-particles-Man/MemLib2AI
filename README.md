# MemoryLibrary2AI (MLA)

**MLA is a deterministic external memory substrate for AI workflows.**  
It stores immutable originals, derived source maps, verified indexes, and explicit media representations. It gives AI **memory**, not answers.

- **Crate / Language**: `memlib2ai-core` v0.1.0 (Rust 2021 edition, zero required AI/LLM dependencies)
- **API / MCP Protocol**: `mla-mcp-api-v1` / MCP `2026-07-28` (`2025-11-25` backward compatible, `resultType: "complete"`)
- **Active Baseline**:
  - `main`: `6ce432b` (`MLA-REFINE-002`–`004` integrated & live on `mla-mcp.service`, 55 tests PASS)
  - `work/mla-refine-005`: `825c8ed` (`MLA-REFINE-005` P0/P1-A/P1-B complete, **60 tests PASS**, awaiting ADMIN merge approval)
- **License**: [MITNC-1.0 (`LicenseRef-MITNC-1.0`)](LICENSE) — excludes Anthropic, PBC and Affiliated/Excluded Parties.

> Detailed milestone and commit history: see **[CHANGELOG.md](CHANGELOG.md)**.

---

## Architecture

```text
  [AI Clients: ChatGPT / Gemini / Qwen4 / Codex / Local LLM]
        │                          │
   (stdio JSON-RPC)       (HTTPS + OAuth 2.0 / Bearer)
        ▼                          ▼
  mla mcp-server            mla mcp-http (127.0.0.1:18130)
  (RC1: 2 read-only)        (11 MCP tools + /openapi.json + /health)
        │                          │
        └──────────┬───────────────┘
                   ▼
         memlib2ai-core (Rust)
         ├── src/source.rs          SourceStore, catalog/sources.jsonl + sources.idx (O(1)),
         │                          catalog/aliases.jsonl, POSIX flock, Tombstone forget
         ├── src/resolution.rs      MemoryStore::read() (R0 / R1 / R2 / R3 / RAW)
         ├── src/compression.rs     CompressionStore (BitOrder / valid_bit_len exact, Merkle, Bloom)
         ├── src/media.rs           MediaKind/Policy, MediaJobQueue (lease_epoch fencing), ExternalCliEncoder*
         ├── src/chunk_pool.rs      Hybrid scope-isolated chunk pool (MLAC binary manifest, CDC/Fixed16k/Zstd)**
         └── src/mla/               MCP dispatch, AuthContext scope checks, OAuth persistence & rotation

  *  src/media.rs is implemented & verified; MCP -> MediaJobQueue auto-wiring is tracked separately from REFINE-005.
  ** src/chunk_pool.rs is implemented on work/mla-refine-005 (awaiting merge to main).
```

---

## Quick Start

### Build & Test
```bash
cargo build --release
cargo test --release
```
- Verified result on `work/mla-refine-005` (`825c8ed`): **0 warnings, 60 passed / 0 failed / 2 ignored** (benchmark targets).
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
| Discovery | `mla_list_sources` | — | Returns `{"sources": [...]}` (scope-filtered) |
| Discovery | `mla_find_sources` | `query` | Substring match on path / SHA-256 / aliases |
| Discovery | `mla_inspect` | `sha` (`source_sha256` compat) | Returns metadata, `size_bytes`, `source_generation` |
| Retrieval | `mla_search` | `sha` | `needle_utf8` or `needle_hex`, `cursor`, `limit`, `budget_bytes` |
| Retrieval | `mla_children` | `sha` | Returns `{"children": [...]}` |
| Retrieval | `mla_read` | `sha` | `resolution`: `R0` / `R1` / `R2` / `R3` / `RAW`, byte/bit range |
| Retrieval | `mla_read_many` | `sha`, `ranges`, `total_budget_bytes` | Returns `complete` / `partial` |
| Retrieval | `mla_verify` | `sha` | `expected_generation` (`string` or `integer`) |
| Register | `mla_register` | `path` (`source_name` compat) | Returns `source_sha256`, `byte_len`, `size_bytes`, `relative_path` |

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

### 3. Hybrid Lossless Chunk Pool (`MLA-REFINE-005` P1-A / P1-B, `work/mla-refine-005`)
Real on-disk totals (chunks + manifest + index):
- Revised design docs (10 versions, edits/deletions): `whole_zstd` 206,465 B → **`cdc_4k_zstd` 73,133 B (`0.354×`)**
- Cumulative logs (10 appends): `whole_zstd` 222,852 B → **`fixed_16k_zstd` 43,539 B (`0.195×`)** / **`cdc_4k_zstd` 46,831 B (`0.210×`)**
- Unrelated independent docs: **`whole_zstd` stays best** (gain gate prevents chunking regression)
- Cross-boundary 1,500 B RAW range read: `57.8–81.3 us` → **`14.3–16.6 us` (3.5–5.5× faster)**
- Compact binary manifest (`MLAC`): **53 B header + 41 B/chunk** (9 chunks = 422 B)

---

## Security & Durability

- **Authentication**: Constant-time Bearer token comparison (`constant_time_eq`); OAuth 2.0 dynamic client registration with `redirect_uri` exact matching, `/dev/urandom` entropy, **refresh token rotation**, and `POST /oauth/revoke`.
- **OAuth Persistence**: `<store_root>/.mla-oauth-state.json` (atomic write, `chmod 0600`, dedicated `.mla-oauth-state.lock`) — survives service restarts.
- **Authorization**: `AuthContext::can_read()` and `AuthContext::allows_scope(&sha)` enforced across discovery and retrieval tools.
- **Concurrency & Crash Safety**: POSIX `flock` (`catalog/.sources.lock`, `catalog/.media-jobs.lock`, `.memories.lock` → `.gc.lock`), atomic `tmp -> sync_all -> rename`, and `lease_epoch` fencing tokens against stale workers.
- **Resource Limits**: `max_request_bytes` (`4 MiB` → `413`), `max_concurrent_conns` (`64` → `503`, `ActiveConnGuard` Drop), `timeout_secs` (`60s`).
- **Explicit Forgetting**: Durable Tombstone blocks read, search, re-registration, and rebuild revival; physical GC is separated and recomputes live references from manifests.

---

## Progress Summary (See [CHANGELOG.md](CHANGELOG.md))

| Milestone | Branch / Commit | Status | Tests |
|---|---|---|---|
| MCP hardening, OAuth persistence, `refresh_token`, ChatGPT Plus live verification | `main` (`042ef62`..`3a1b234`) | Integrated | 35 PASS |
| Ethics layer, universal AI onboarding, `MITNC-1.0` license | `main` (`4b47252`..`92774c5`) | Integrated | — |
| Register logical path separation & concurrent catalog guard | `main` (`906fb0a`) | Integrated | 38 PASS |
| `MLA-REFINE-002`: `flock`, SHA arg unification, `aliases.jsonl`, `R0`–`R3`, `sources.idx` | `main` (`44bff0a`, `a079abd`) | Integrated | 44 PASS |
| `MLA-REFINE-003`: media contracts, async queue, video index | `main` (`c8b2a6f`) | Integrated | 49 PASS |
| `MLA-REFINE-004`: `ExternalCliEncoder`, worker lease fencing, size guard, real-media E2E | `main` (`794257c`, `6ce432b`) | Integrated & Live | 55 PASS |
| `MLA-REFINE-005` P0 / P1-A / P1-B: Rev.0 audit, Rust bench, `src/chunk_pool.rs` | `work/mla-refine-005` (`825c8ed`) | Awaiting merge approval | **60 PASS** |

---

## AI Agents — Start Here / 新規 AI 導入ガイド

If you are an AI agent (GPT, Gemini, Qwen, Codex, local LLM, or any MCP client) joining MLA for the first time, read these in order before calling tools:

1. **[Universal AI Onboarding Guide](docs/mla-universal-ai-onboarding.md)** (`source_sha256` prefix: `7b102fc91fe1`)  
   60-second cold-start protocol, exact 11-tool schema (`tools/list` / `mla_capabilities` in sync), parameter traps (`source_sha256` vs `sha`, `needle_utf8` vs `query`, `RAW` requires `start`/`end`), and copy-paste MCP `tools/call` examples.
2. **Primary Verified Anchor SHA-256s**
   - Comprehensive dictionary (`MLA Assistant Memory Dictionary`): `5931d33c366ed228fd4462ed9f43cd7ba9094a104050c9335a45664ad4c7c38b` (16751 bytes)
   - Continuity handoff guide: `1080fbcab455bca21e5be9554436cad1c2332b70974f1b7b0d00317973ffe607` (4747 bytes)
   - E1-01 Self-governance ethics (verbatim): `22cd564ed789e69e3a281d588bc883e336642412a0e58973bac4d9017b18d6a6` (1214 bytes)
   - Japanese conversation dictionary seed: `e681369482a2be5f3a310376c935033c8fae4d43405a0e1e80a714955f0306d7` (1689 bytes)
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
- **Memory Optimization (`MLA-REFINE-005`)**:
  - [A. Current Implementation Audit](docs/refine-005/A-current-implementation-audit.md)
  - [B. Memory Optimization Basic Design Rev.1](docs/refine-005/B-memory-optimization-design-rev1.md)
  - [C. REFINE-005 Detailed Design](docs/refine-005/C-refine-005-detailed-design.md)
  - [D. Dedup / CDC Comparison Benchmark](docs/refine-005/D-dedup-cdc-benchmark.md)
  - [E. Migration / Recovery / Forget / Acceptance Plan](docs/refine-005/E-migration-recovery-forget-acceptance-plan.md)
  - [F. Rev.0 Diff Audit](docs/refine-005/F-rev0-diff-audit.md)
  - [G. P1-A Rust Comparison Report](docs/refine-005/G-p1a-rust-comparison-report.md)
  - [H. P1-B Implementation Report](docs/refine-005/H-p1b-implementation-report.md)
- **Session History**: [docs/session-execution-history-20261220.md](docs/session-execution-history-20261220.md)

## Known Boundaries / Separate Tracks

- **MCP → `MediaJobQueue` / `manifest.json` auto-wiring**: tracked separately from `MLA-REFINE-005`.
- **Named Cloudflare Tunnel**: pending Cloudflare account login / custom domain (current dev sessions use quick tunnel).
- **OCR / AI content recognition scoring**: tracked as external evaluation.
- **`MLA-REFINE-006` (relationship index) & `MLA-REFINE-007` (retrieval deduplication)**: planned after `REFINE-005` integration.

---

## License

[MITNC-1.0 (`LicenseRef-MITNC-1.0`)](LICENSE) — excludes Anthropic, PBC and Affiliated/Excluded Parties. See [LICENSE](LICENSE) for full terms and the note respecting third-party MIT authors.
