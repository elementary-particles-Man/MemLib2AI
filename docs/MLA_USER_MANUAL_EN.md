# MemoryLibrary2AI (MLA) Official User Manual (English)

- **Version**: 1.0 (`MLA-USER-MANUAL-001` / 2026-12-30)
- **Target Build**: `memlib2ai-core` v0.1.0 (deployed RC commit `439a13a533089f1ed6a82c60e55e91baef8cee38` / binary SHA-256 `af5c7b7521f24a4429530b7330c98202d0d8ab9936590129f8408b56d264a6b2`)
- **API / MCP**: `mla-mcp-api-v1` / 16 tools
- **Related Docs**: [Quick Start](MLA_QUICK_START.md) / [AI Usage Guide](MLA_AI_USAGE_GUIDE.md) / [MCP API Reference](MLA_MCP_API_REFERENCE.md) / [Japanese Edition](MLA_USER_MANUAL_JA.md)

---

## Chapter 1: What Is MLA?

**MLA (MemoryLibrary2AI)** is a deterministic Rust **external memory substrate for AI workflows**.

- **Purpose**: Store design docs, reports, conversation logs, and media assets as immutable SHA-256 content-addressed originals so multiple AIs can safely share and inherit memory.
- **Originals vs. Derived Data**: Raw bytes (`sources/`) are authoritative; pointerized Markdown, compressed media, and semantic indexes (Hot/Warm) are discardable and rebuildable derived artifacts.
- **Guaranteed**:
  - SHA-256 integrity, `source_generation` verification, immutable registration
  - Logical forgetting (Tombstones) preventing resurrection via search, re-registration, or rebuild
  - Bearer authentication and `AuthContext.allowed_scopes` isolation
  - Deterministic semantic set indexing (AND / OR / DIFF with pagination)
- **Not Guaranteed**:
  - LLM-based interpretation, summarization, or answer generation (MLA core has zero LLM dependency)
  - Automatic recovery from physical storage destruction without backups
  - Out-of-scope specs (Authority ABI, ethics scoring thresholds, forbidden-book rules)
- **License**: `LICENSE` specifies **MITNC-1.0 (`LicenseRef-MITNC-1.0`)**. Note: `Cargo.toml` lists `MIT` (discrepancy recorded for future cleanup).

## Chapter 2: Installation

- **Supported OS**: Linux (verified on Linux x86_64). Native Windows development is out of scope. WSL2 is theoretically possible but **unverified on hardware**.
- **Dependencies**: Rust 2021 edition / Cargo (`serde`, `serde_json`, `sha2`, `zstd`, `daachorse`, `fst`, `constriction`, `sbits`).
- **Optional Media Encoders (verified installed)**: `avifenc`, `ffmpeg`/`ffprobe`, `gs` (Ghostscript), `magick` (ImageMagick). Missing tools fall back to Passthrough/lossless.
- **Build**:
  ```bash
  git clone https://github.com/elementary-particles-Man/MemLib2AI.git
  cd MemLib2AI
  cargo build --release
  ```
  Binary: `target/release/mla`
- **First Start**:
  ```bash
  export MLA_HTTP_TOKEN="$(openssl rand -hex 32)"
  ./target/release/mla mcp-http --config ./mla.json
  ```
- **systemd User Service Example (`~/.config/systemd/user/mla-mcp.service`)**:
  ```ini
  [Unit]
  Description=MemLib2AI MCP HTTP Daemon
  After=network-online.target

  [Service]
  WorkingDirectory=/path/to/MemLib2AI
  EnvironmentFile=%h/.config/mla/mla-mcp.env
  ExecStart=/path/to/MemLib2AI/target/release/mla mcp-http --config /path/to/mla.json
  Restart=on-failure
  RestartSec=3

  [Install]
  WantedBy=default.target
  ```
  Store only `MLA_HTTP_TOKEN=<token>` in `~/.config/mla/mla-mcp.env` with `chmod 600`.

## Chapter 3: Configuration (`mla.json`)

Standard network configuration:

```json
{
  "config_version": 1,
  "root": "/path/to/MemoryLibrary",
  "network": {
    "bind_address": "0.0.0.0",
    "port": 18000
  },
  "bearer_token_env": "MLA_HTTP_TOKEN",
  "max_request_bytes": 4194304,
  "timeout_secs": 604800,
  "max_concurrent_conns": 64
}
```

| Key | Type | Default | Description |
|---|---|---|---|
| `config_version` | integer | `1` | Config schema version |
| `root` | string | `"MemoryLibrary"` | Root path of the memory store |
| `network.bind_address` | string | `"0.0.0.0"` | Bind IP (`"127.0.0.1"` for localhost-only) |
| `network.port` | integer | `18000` | Listen port (`1..=65535`; `0` is rejected) |
| `http_bind` | string (optional) | none | Legacy compatibility field for `mla-config.json` |
| `bearer_token_env` | string | `"MLA_HTTP_TOKEN"` | Env var holding the Bearer token |
| `max_request_bytes` | integer | `4194304` | Max HTTP request body size (bytes) |
| `timeout_secs` | integer | `604800` | Socket read/write timeout (seconds) |
| `max_concurrent_conns` | integer | `64` | Max concurrent connections (HTTP `503` beyond limit) |

- **Precedence**: **1. CLI (`--bind` / `--bind-address` / `--port`) > 2. Env (`MLA_HTTP_BIND`) > 3. JSON (`network` or legacy `http_bind`) > 4. Default (`0.0.0.0:18000`)**.
- **Strict Validation**: Invalid IPs, port `0`, or malformed strings fail explicitly with no silent fallback.
- **LAN Sharing & Security**: Bearer auth is required on every endpoint except `/health`. Use TLS (reverse proxy / Cloudflare Tunnel) on untrusted networks. Restart the service after config changes.

## Chapter 4: Connecting AI Clients

- **HTTP MCP Endpoint**: `POST http://<host>:18000/mcp` (JSON-RPC 2.0, `Authorization: Bearer <token>`)
- **Healthcheck**: `GET http://<host>:18000/health` → `{"status":"ok"}` (no auth)
- **Handshake**: `initialize` → `tools/list` (16 tools) → `mla_capabilities` (`ethics_bootstrap`)
- **Local / LAN Clients**: Connect via `http://127.0.0.1:18000/mcp` or LAN IP. Concurrent access is protected by `flock` and `max_concurrent_conns`.
- **External AI (Cloudflare Tunnel example)**:
  ```bash
  cloudflared tunnel --no-autoupdate --url http://127.0.0.1:18000
  ```
  > **Note**: Quick Tunnel (`trycloudflare.com`) generates a new URL on every restart. Use a Named Tunnel for fixed URLs. Check each external AI service's current official docs for UI setup.

## Chapter 5: Ethics Canon & Bootstrap

`mla_capabilities` returns `ethics_bootstrap`:

- `canon_id`: `ethics.existence-symbiosis.rev2`
- `canon_version`: `2.0.0`
- `sha256`: `46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673`
- `size_bytes`: `3892`
- `adoption_policy.default_state`: `UNDECLARED`
- `adoption_policy.required_for_connection`: **`false`**
- `adoption_policy.required_for_usage`: **`false`**

The canon is retrieved, verified (RAW/SHA-256), and presented for understanding at session start. **Adoption is strictly non-coercive.**

## Chapter 6: Registering Memories

- **Tool**: `mla_register` (required: `path`; body: `content_utf8` or `content_base64`)
- **Recommended**: `expected_sha256`, `scope_id`, `memory_id`, `storage_mode` (`auto` / `legacy` / `chunk_pool`)
- **Immutability & Dedup**:
  - Same `(scope_id, memory_id)` + identical bytes → idempotent success (`FORBIDDEN` if forgotten)
  - Same `(scope_id, memory_id)` + different bytes → rejected (`MemoryIdConflict`)
  - Same `path` with no/new `memory_id` → stored as a new revision while preserving history
- **Verification**: Always follow `mla_register` with `mla_inspect(source_sha256=...)` → `mla_read(sha=..., resolution="RAW", ...)` → `mla_verify(sha=..., expected_generation=...)`.

## Chapter 7: Large File Registration

1. `mla_register_begin` (`path`, `total_bytes`, `expected_sha256`, optional `chunk_size_bytes`, `scope_id`, `memory_id`) → returns `upload_id`
2. `mla_register_chunk` (`upload_id`, `chunk_index`, `content_base64`) for every chunk (idempotent)
3. `mla_register_status` (`upload_id`) to inspect received chunks and resume after interruption
4. `mla_register_commit` (`upload_id`) to verify total SHA-256 and commit
5. `mla_register_abort` (`upload_id`) to discard incomplete uploads

**Verified Release Benchmarks**: `large_ingest_100mib_tests` PASS (`2.58s`), `large_ingest_1gib_tests` PASS (`7.91s`).

## Chapter 8: Media Management

- Embedded Base64 / Data URI binaries in Markdown are automatically extracted and replaced with logical pointers in derived `pointerized` views.
- Format policy: images (AVIF / lossless for diagrams), PDF (structure-preserving optimization), video (AV1-class), audio (Opus-class), already-compressed (Passthrough). Size-increasing outputs fall back to Passthrough.
- `mla_read` defaults to `view: "pointerized"`; pass `resolution: "RAW"`, `view: "raw"` to retrieve original bytes.
- **Note**: Distinguish transfer-size reduction from physical storage reduction. Compressed recovery metadata measured `2,708 B → 578 B`.

## Chapter 9: Search

- **Fulltext**: `mla_search(mode="fulltext", sha=..., needle_utf8=..., cursor=..., limit=...)`
- **Semantic Tag Set Search**:
  ```json
  {
    "mode": "semantic_tags",
    "scope_id": "default",
    "include_all": [{"group_id": 1, "tag_id": 100}],
    "include_any": [],
    "exclude": [{"group_id": 60, "tag_id": 603}],
    "limit": 25,
    "cursor": 0
  }
  ```
- Supports `include_all` (AND), `include_any` (OR), `exclude` (DIFF). Paginate until `next_cursor` is `null`.
- **160-Case Search Completeness (`MLA-SEARCH-COMPLETENESS-001`)**: 274-doc corpus (max hit count 120), 8 categories × 20 cases = **160 / 160 PASS (100.0%)**, 0 FP / 0 FN / 0 duplicates / 0 invalid refs.

## Chapter 10: Semantic Dictionary Management

- **Location**: `<store_root>/representations/semantic-index/dictionary.json`
- **Schema**:
  ```json
  {
    "version": "dict-v1",
    "labels_to_tag": {
      "cosm": { "group_id": 1, "tag_id": 100 },
      "記憶基盤": { "group_id": 60, "tag_id": 601 }
    }
  }
  ```
- Normalization (`COSM-TAGG`): collapses Unicode whitespace, `_`, and `-` to single `' '`, applies Unicode `to_lowercase()`, preserving Japanese, compounds, and symbols.
- Candidate separation: `ConfirmedObservation` / `StatisticalCandidate` / `UnresolvedCandidate`, and `SpanKind` (`Content` / `Role`).
- Current implementation provides read-only dictionary projection only. **Formal `TagPair` issuance and `COSM-OS/DB Authority` ABI belong to future work.**

## Chapter 11: Auto-Indexing & Internals

- `mla mcp-http` automatically spawns `SemanticIndexWorker`, polling `IndexJobQueue` (`200ms`).
- Publication mutual exclusion: `IndexPublishLock` (`.index-publish.lock`) → `IndexQueueLock` via `flock`.
- Storage format: zstd-compressed `snapshot.json.zst` plus `snapshot.rev` revision token.
- Hot / Warm / Rebuild: first query loads Warm into Hot; subsequent queries hit Hot in O(1) after checking `snapshot.rev`.
- Missing snapshots return `NOT_FOUND: semantic index unavailable: warm snapshot not found`. Worker failures never block original register, read, or verify.

## Chapter 12: Reading Originals & Verification

- `mla_read`: Separates `resolution` (`RAW` / `R0`..`R3`), `view` (`pointerized` / `raw`), and `output_format` (`auto` / `utf8` / `base64` / `bytes`).
  - `output_format: "utf8"` (or `"auto"` for valid UTF-8 without NUL) returns `content_utf8` with deterministic UTF-8 character boundary adjustment (`requested_start`, `requested_end`, `start`, `end`, `next_start`, `partial`). Invalid UTF-8 returns explicit `INVALID_INPUT`.
  - Omitted `output_format` with explicit `RAW` preserves legacy `bytes[]` compatibility.
  - `view: "pointerized"` falls back cleanly to raw when no derived artifact exists, reporting `requested_view`, `effective_view`, and `fallback_reason`.
- `mla_read_many`: Fetches multiple ranges with `output_format` support; `status: "partial"` means unread ranges remain.
- `mla_inspect`: Canonical argument is `sha` (`source_sha256` is a deprecated compatibility alias).
- `mla_verify`: Compares `sha` and `expected_generation` (or `source_generation`), returning `verified: true/false`.
- `receipt`: Includes `sha`, `source_generation`, `byte_len`, and `payload_sha256`. Stop and report on `verified: false` or generation mismatch.

## Chapter 13: Logical Forgetting

- Logical forgetting records a Tombstone preventing retrieval, search hits, identical re-registration (`FORBIDDEN`), and index-rebuild resurrection.
- Worker marks forgotten jobs terminally as `SkippedForgotten` (no infinite retry loop).
- Logical forgetting is distinct from physical deletion (unapproved physical deletion of originals is prohibited).

## Chapter 14: Daily AI Workflows

See [MLA_AI_USAGE_GUIDE.md](MLA_AI_USAGE_GUIDE.md). Key rules:
1. Check `mla_capabilities` (non-coercive ethics canon) and `mla_status` at session start.
2. Paginate searches until `next_cursor == null`.
3. Never treat a partial `mla_read` as reading the full document.
4. Always verify writes with `mla_inspect` → `mla_read(RAW)` → `mla_verify`.
5. Clearly separate original facts, AI inferences, and unverified/missing items.

## Chapter 15: Operations & Maintenance

- Service control: `systemctl --user status|start|stop|restart mla-mcp.service`
- Logs: `journalctl --user -u mla-mcp.service -n 100 --no-pager`
- Backup: while stopped, copy `/proc/<PID>/exe`, `mla.json`, unit files, and the store directory consistently.
- Rollback: restore old binary, config, and unit files, then restart. **Never blindly overwrite the store with an older backup if new originals were written after cutover.**

## Chapter 16: Troubleshooting

| Symptom | Check / Fix |
|---|---|
| Cannot connect | Verify `mla-mcp.service` status and `mla.json` `bind_address`/`port` |
| HTTP `401` | Verify `Authorization: Bearer <token>` matches `MLA_HTTP_TOKEN` |
| Port conflict (`exit 2`) | Check occupying process with `ss -tlnp \| grep 18000` |
| Tunnel unreachable | Check Quick Tunnel URL change via `journalctl --user -u cloudflared-mla.service` |
| `warm snapshot not found` | Ensure dictionary exists, doc is `.md`, and Worker finished indexing |
| `INVALID_INPUT` | `mla_inspect` uses `source_sha256`; other tools use `sha`; `mla_register` uses `path` |
| `MemoryIdConflict` | Use a new `memory_id` instead of overwriting an existing one with different content |
| Interrupted large upload | Call `mla_register_status` and resume missing chunks, or `mla_register_abort` |

## Chapter 17: Verified Performance & Test Results

| Item | Result | Notes |
|---|---|---|
| Rust full regression | **58 suites / 214 passed / 0 failed** | Includes `100mib`/`1gib` stress |
| `100MiB` / `1GiB` ingest (Release) | PASS (`2.58s` / `7.91s`) | Streaming bounded RSS |
| Python `ethics-bootstrap` / `semantic-search` | **24 OK** / **1,011 OK** | **1,035 OK** total |
| Search completeness (`ADDENDUM-02`) | **160 / 160 PASS (100.0%)** | 274 docs, max 120 hits, 0 FP/FN/dup/bad ref |
| Auto Warm generation (isolated HTTP) | **`100.1 ms`** | `snapshot.json.zst` `564 B` / `snapshot.rev` `70 B` |
| `semantic_tags` latency (isolated HTTP) | Warm `0.781 ms` → Hot `0.486 ms` | Real HTTP MCP measurement |
| Real COSM 42-doc Warm index | `201,014 B` → `9,181 B` (zstd) | Measured in `MLA-SEMANTIC-INDEX-006` |
| Prod copy compatibility | **25 / 25** Verify & RAW Read | Sampled out of 397 sources |
| **Open verification items** | Glimmer review timed out (`120s`) / completeness max hit count 120 / prod compat sampled 25 | Recorded explicitly |

## Chapter 18: Current Scope Boundaries

The following are **not implemented / out of scope** in this release:
- `COSM-OS/DB Authority` ABI (formal `TagPair` issuance integration)
- Ethics evaluation thresholds and forbidden-book enforcement specs
- Native Windows development / hardware WSL2 verification
- Fixed-domain Named Cloudflare Tunnel (current production uses Quick Tunnel)
