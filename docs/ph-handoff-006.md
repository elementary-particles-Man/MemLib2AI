# MLA PH handoff (COSM-MLA-RC1-RELEASE-001 / 正式供給版)

Status: **APPROVED** for formal supply to PH and other COSM series (`COSM-MLA-RC1-ACCEPTANCE-001 Rev.1`, baseline `e311be9f7ca5063ae9b640f01b846d91c2e593f9`).

Operational requirements:
- Production forget/authorization checks require binding to a live `SourceStore` (`--root`); artifact-only search cannot verify current tombstones and MUST NOT be treated as an authorized production path.
- Distinguish startup BWT inverse-transform verification cost from search-time original Frame expansion volume.
- `THP-DICT-PACK Profile 0` is preserved as an additional implementation and is excluded from the formal common ABI.

This handoff contains only commands, contracts, and synthetic fixture instructions. It does not contain a private source, dictionary fragment, or generated artifact.

AI client usage: see [AI usage contract](ai-usage.md) and [machine-readable tool contract](mla-ai-contract.json). Host setup and recovery: see [operator runbook](operator-runbook.md).

## Build and register

```sh
cargo build --release --bin mla
export GPTMEM_ROOT=/path/to/private/GPTMem
target/release/mla register --root "$GPTMEM_ROOT" --input ./fixture.md
```

`register` accepts `md`, `txt`, `json`, and `html`. It stores the immutable original under its SHA-256, creates the Rust Source Map, and appends `catalog/sources.jsonl` once. Re-registering the same bytes is idempotent (`already_present: true`, `catalog_appended: false`).

Verify the returned `source_sha256` before use:

```sh
target/release/mla inspect --root "$GPTMEM_ROOT" --source-sha SHA256
target/release/mla children --root "$GPTMEM_ROOT" --source-sha SHA256 --limit 50
target/release/mla read --root "$GPTMEM_ROOT" --source-sha SHA256 \
  --resolution R3 --node-id NODE_ID_FROM_CHILDREN --budget-bytes 4096
```

## MCP connection contract

```sh
target/release/mla mcp-server --root "$GPTMEM_ROOT"
```

The server is JSON-RPC stdio and exposes only `pig_children` and `pig_read`. Their public arguments are described by `tools/list`; the required identity is `source_sha256`. Successful results contain a `receipt` with source generation, integrity, and result SHA-256. `pig_read` supports `R0`, `R1`, `R2`, `R3`, and `RAW` with explicit byte or bit ranges.

Example tool calls:

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"pig_children","arguments":{"source_sha256":"SHA256","limit":50}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"pig_read","arguments":{"source_sha256":"SHA256","resolution":"RAW","bit_start":1,"bit_end":17}}}
```

## Compression and search verification

```sh
target/release/mla compress --root "$GPTMEM_ROOT" --source-sha SHA256 \
  --artifact ./mla-artifact.json
target/release/mla search --root "$GPTMEM_ROOT" --artifact ./mla-artifact.json --needle-hex dead
target/release/mla benchmark --root "$GPTMEM_ROOT" --source-sha SHA256
target/release/mla experiment --root "$GPTMEM_ROOT" --source-sha SHA256
```

`benchmark` measures 512B, 1KiB, and 4KiB ranges at the beginning, middle, and end. Use `--timing-repetitions 25` to emit the first in-process timing plus warm p50/p95/p99. These are memory-resident cold/warm timings; they are not a claim about a cold disk or FUSE mount.

New compression builds a hierarchical, acyclic dictionary and a runtime FM-index. With `--artifact PATH`, `mla compress` atomically publishes the unchanged JSON artifact and an identity-bound version-2 `PATH.fmidx` sidecar. The sidecar is zstd-compressed, SHA-256 checked, content-verified by BWT reconstruction, and contains Source Identity, Source Generation, Representation Generation, build conditions, BWT, rank checkpoints, and sampled suffix-array data. After a process restart, run:

> **Note:** This example is for verification only; in production always bind to the live SourceStore with `--root`.

```sh
target/release/mla search --artifact ./mla-artifact.json --needle-hex dead
```

The response must report `restart_direct_search: true` for a valid sidecar. A missing sidecar on an old artifact uses the existing Bloom/Frame fallback; a present but corrupt or stale sidecar is rejected and is never silently regenerated. `--frame-byte-limit 4096`, `16384`, `65536`, or `262144` provides deterministic physical frame-size comparison conditions. All measurements include payload, dictionary, code table, position index, Bloom index, and persisted FM sidecar where applicable.

When the live source store is available, bind the restart check to its registration generation:

```sh
target/release/mla search --root "$GPTMEM_ROOT" --artifact ./mla-artifact.json --needle-hex dead
```

This rejects a forgotten source, an old registration generation, or an artifact/source identity mismatch. Without `--root`, the sidecar still validates its own source content, checksum, structure, and artifact representation; the live catalog-generation check is intentionally unavailable.

For the owner-only forgetting operation, use only an isolated disposable root or an explicitly authorized source:

```sh
target/release/mla forget --root "$GPTMEM_ROOT" --source-sha SHA256 \
  --artifact ./mla-artifact.json
```

The command publishes a tombstone before removing the exact source, normalized view, and supplied artifact/sidecar. Later `children`, `read`, `compress`, and live-root `search` return `NOT_HELD`; no forgotten source is regenerated.

## CPU branch synchronization note

The current development branch additionally contains the library-only
`ThpDictPack` CPU-scalar reference codec. It is a deterministic CBOR carrier
for caller-owned semantic-dictionary deltas, with profile `0` (`RAW_ID_DELTA`)
implemented and profile `1` (`PIG_STORAGE`) reserved and rejected. It binds the
semantic dictionary hash, protocol specification hash, dictionary generation,
bit order, valid bit length, payload length, payload SHA-256, and
representation generation. Noncanonical/truncated headers, invalid lengths,
payload tampering, and wrong semantic bindings are rejected.

This codec is not a new MCP tool, does not change `pig_children` or `pig_read`,
does not replace the JSON artifact or FM-index sidecar, and is not required for
the PH startup/registration/read path. PH must continue to use the commands and
schemas above. Its Rust unit coverage is included in the normal `cargo test
--all-targets` regression.

## Dependency boundary

PH does not need to wait for PHOTON, mcpfs, THP-TCP, or a GPU. The MLA CLI and MCP server are standalone. No Tool-call adapter, relay, or independent search database is part of this handoff.
