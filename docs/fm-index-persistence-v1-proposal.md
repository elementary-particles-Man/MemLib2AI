# FM-index sidecar persistence proposal (PIG CPU initial completion)

Status: implementation proposal for統括承認. This is not the formal persistent ABI and does not change the existing compression JSON artifact.

## Scope

The sidecar is a derived, restartable exact-search index for one immutable PIG artifact. The original source and the JSON compression artifact remain the authorities. The sidecar may be discarded and regenerated only while the source and artifact are still authorized and present; a missing or invalid sidecar is not evidence that the original may be forgotten or reconstructed from the index.

## Version 1 binary envelope

All integer fields are little-endian. The envelope is:

| Field | Size | Meaning |
|---|---:|---|
| magic | 8 | ASCII `PIGFMIDX` |
| version | 4 | `1` |
| raw length | 8 | uncompressed body length |
| body SHA-256 | 64 | lowercase ASCII SHA-256 of the uncompressed body |
| body | variable | zstd level 3 payload |

The body contains length-prefixed Source Identity, followed by the source bit length, sentinel row, zero count, BWT bit length and bytes, zero-rank checkpoints, sampled suffix-array rows, and sampled suffix offsets. Source Identity contains the original SHA-256, byte length, valid bit length, and `BitOrder`.

## Publication and validation

The producer writes a process-specific temporary file, flushes and `sync_all`s it, then renames it to `PATH.fmidx`. The JSON artifact and sidecar are independently readable; the sidecar is never published before its complete checksum-bearing bytes exist.

On read, PIG validates magic/version, zstd decoding, raw length, body SHA-256, Source Identity equality, BWT length, sentinel bounds, rank-vector shape, sorted sample rows, and sample offset bounds. A failure invalidates the derived index and returns an error when a sidecar was explicitly supplied. It does not silently downgrade a present-but-invalid sidecar.

## Compatibility and invalidation

- Existing JSON artifacts remain readable and unchanged.
- A sidecar from another source, valid-bit length, BitOrder, or generation is rejected.
- Source forgetting, artifact replacement, or generation change invalidates the sidecar by identity mismatch; no index-only recovery path exists.
- Formal field numbering, public ABI registration, and cross-language compatibility require統括 approval after this proposal.
