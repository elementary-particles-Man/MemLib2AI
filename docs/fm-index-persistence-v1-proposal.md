# FM-index sidecar persistence ABI (MLA CPU RC1 — APPROVED)

Status: **APPROVED** by COSM統括03 ADMIN (`COSM-MLA-RC1-ACCEPTANCE-001 Rev.1` / `COSM-MLA-RC1-RELEASE-001`, baseline `e311be9f7ca5063ae9b640f01b846d91c2e593f9`). The file name is retained for compatibility with the previous handoff; the formal public sidecar format is version `2`. The existing compression JSON artifact ABI is unchanged. `THP-DICT-PACK Profile 0` is preserved as an additional implementation and is excluded from the formal common ABI approval.

## 1. Authority and binding

The original source and the existing MLA JSON compression artifact remain authoritative. `PATH.fmidx` is a derived exact-search index and is never an alternative source of truth. The sidecar is accepted only when all of these bindings hold:

| Binding | Publication validation | Reload validation |
|---|---|---|
| Source SHA-256, byte length, valid bit length, BitOrder | compared with the live `SourceIdentity`; reconstructed BWT content is hashed | compared with the JSON artifact; reconstructed BWT content is hashed without reading or expanding the original |
| Source Generation | copied from the catalog-backed `SourceIdentity` | compared with the live `SourceStore` generation when `--root` is supplied; artifact-only reload retains the sidecar generation for later binding |
| Representation Generation | computed from the artifact representation | compared with the JSON artifact representation |
| Body checksum and length | checked before publication | checked before rehydration |

The runtime `SourceIdentity.source_generation` field is catalog metadata with `serde(skip)` and therefore does not change the existing JSON artifact fields. Legacy identities without that field retain `original:<sha256>:<valid_bit_len>` as their deterministic fallback generation. A different registration generation with the same source SHA is rejected by the sidecar binding; a different representation generation is independently rejected.

## 2. Version-2 envelope

All integer fields are unsigned little-endian. The fixed envelope is:

| Offset | Field | Width | Encoding / constraint |
|---:|---|---:|---|
| `0` | magic | 8 | ASCII bytes `PIGFMIDX` |
| `8` | version | 4 | `u32`, value `2` |
| `12` | raw body length | 8 | `u64`, bounded by the source-derived host-memory limit before zstd decode |
| `20` | body SHA-256 | 64 | lowercase ASCII hexadecimal of the uncompressed body |
| `84` | body | variable | zstd payload, level `3` in the current producer |

The envelope has no implicit padding. A truncated envelope, unknown version, non-hex checksum, integer conversion overflow, or source-bound raw length is rejected before body allocation/decompression.

## 3. Version-2 body ABI

The body fields occur exactly in the following order. `bytes` fields use `u64 length` followed by exactly that many bytes. There is no alignment padding between fields.

| # | Field | Type / width | Constraint |
|---:|---|---|---|
| 1 | source SHA-256 | `bytes` | 64 lowercase hexadecimal bytes; equal to `SourceIdentity.sha256` |
| 2 | source generation | `bytes` | UTF-8 generation identifier; equal to the bound registration generation |
| 3 | source byte length | `u64` | equal to `SourceIdentity.byte_len` |
| 4 | source valid bit length | `u64` | equal to `SourceIdentity.valid_bit_len` |
| 5 | source BitOrder | `u8` | `0 = Msb0`, `1 = Lsb0`; other values rejected |
| 6 | representation generation | `bytes` | UTF-8; equal to the JSON artifact representation generation |
| 7 | build conditions | `bytes` | exact UTF-8 string `fm-index-binary-doubling-v1;rank-checkpoint-stride=512;sample-stride=512` |
| 8 | source bit length in index | `u64` | equal to source valid bit length |
| 9 | sentinel row | `u64` | less than BWT bit length |
| 10 | zero count | `u64` | number of non-sentinel zero symbols in BWT; not greater than BWT bit length |
| 11 | BWT bit length | `u64` | exactly source bit length + 1; checked for overflow |
| 12 | BWT bytes | `bytes` | exactly `ceil(BWT bit length / 8)` bytes; unused `Msb0` low padding bits are zero |
| 13 | zero-rank checkpoints | `u64 count` + `u32[count]` | count `floor(BWT bit length / 512) + 1`; values are checked against the BWT |
| 14 | sampled suffix rows | `u64 count` + `u32[count]` | count `floor(source bit length / 512) + 1`; strictly increasing and in BWT range |
| 15 | sampled suffix offsets | `u64 count` + `u32[count]` | same count; each offset is `<= source bit length` and divisible by `512` |

`u64` length values are converted with checked `usize` conversion. Vector counts are bounded by the remaining body bytes before allocation. All cursor additions are checked. Extra trailing body bytes are rejected.

## 4. Algorithmic invariants

The index is built over a binary source with one conceptual suffix sentinel. The BWT stores source zero/one symbols in `Msb0` order; the sentinel row is identified separately and is not counted as a source zero. Rank checkpoints are sampled at rows `0, 512, 1024, ...`. Suffix-array samples are retained for suffix offsets `0, 512, 1024, ...`; locate walks LF links and must not exceed the sample stride.

On publication, MLA reconstructs the source bit sequence from BWT/LF, restores the recorded `BitOrder`, checks valid bit length and byte length, and computes SHA-256. On reload, it performs the same derived-content check without opening or expanding the original source. Thus an index with a valid body checksum but a different BWT is rejected. Non-zero BWT padding, inconsistent checkpoint contents, invalid sample order/bounds, zero-count mismatch, or sentinel inconsistency is rejected.

## 5. Publication, reload, and atomicity

Publication is two separately atomic files because the JSON artifact ABI is preserved:

1. Build and validate the JSON artifact representation and the FM-index against the source.
2. Write each file through a process-specific temporary file.
3. Write all bytes, call `sync_all` on the file, rename to the final path, and `sync_all` the parent directory.
4. A sidecar is never accepted as a replacement for a missing artifact.

The files are not a single filesystem transaction. A crash between the two renames can leave one file missing; a missing sidecar uses the documented legacy frame-search fallback. If an old sidecar is present beside a new artifact, or a new sidecar beside an old artifact, representation-generation or source-generation validation rejects it. A present but invalid sidecar is never silently regenerated during search.

Publication validation proves correspondence to the live source. Reload validation proves envelope, body, source identity, generation, representation, structure, and reconstructed-content integrity. The two contracts are intentionally distinct: reload does not claim a fresh read of the original.

## 6. Forgetting and invalidation

`SourceStore::forget_source` is an explicit owner operation. It atomically publishes `forgotten/<sha256>.json` before removing the exact source directory, matching normalized view, and caller-supplied exact artifact/sidecar paths. A forgotten tombstone makes `source`, `read`, `children`, re-registration, and compression/index regeneration return `SourceForgotten`, including after restart. Direct search also fails when its artifact or sidecar is removed; a retained but unauthorized artifact is rejected when search is invoked with the live `--root` binding.

The forgetting test uses only a disposable synthetic root. Existing real sources are not deleted. Tombstones contain no source bytes or secrets. A malformed or conflicting normalized path is refused rather than recursively deleting an ambiguous directory.

## 7. Compatibility and approval boundary

- Existing JSON compression artifacts remain readable and their field layout is unchanged.
- Old artifacts without a sidecar retain the existing exact frame-search fallback.
- Version-1/unknown `.fmidx` files are rejected by the v2 reader; the safe regeneration path is to rebuild the sidecar from the still-authorized source and artifact.
- The sidecar is never an authoritative replacement for the original.
- Formal field numbering, public registration, cross-language compatibility, and ABI publication are **APPROVED** by COSM統括03 ADMIN (`COSM-MLA-RC1-ACCEPTANCE-001 Rev.1` / `COSM-MLA-RC1-RELEASE-001`). `THP-DICT-PACK Profile 0` is preserved as an additional implementation and is excluded from the formal common ABI approval.

## 8. Related implementation: THP-DICT-PACK v1 profile 0

The current CPU branch also contains `ThpDictPack`, a deterministic derived
carrier for caller-owned semantic-dictionary deltas. It is not an FM-index,
does not assign meaning to IDs, does not replace the authoritative source, and
is not exposed through the `pig_children` or `pig_read` MCP contract.

This section records the implementation boundary for synchronization; it does
not publish a new formal cross-project ABI. The current implementation accepts
only profile `0` (`RAW_ID_DELTA`). Profile `1` (`PIG_STORAGE`) is reserved and
is rejected until a decoder contract is approved.

The byte layout is `deterministic-CBOR header-map || payload`. The CBOR map has
exactly eleven integer-keyed fields in strictly increasing canonical order:

| Key | Field | Encoding / constraint |
|---:|---|---|
| 0 | format | unsigned integer, value `1` |
| 1 | semantic dictionary hash | exactly 32 bytes |
| 2 | protocol specification hash | exactly 32 bytes |
| 3 | dictionary generation | unsigned integer |
| 4 | entry count | unsigned integer |
| 5 | bit order | `0 = Msb0`, `1 = Lsb0` |
| 6 | valid bit length | unsigned integer, no greater than payload bytes × 8 |
| 7 | raw byte length | unsigned integer, exactly the payload length |
| 8 | pack profile | `0 = RAW_ID_DELTA`; other values rejected |
| 9 | payload SHA-256 | exactly 32 bytes |
| 10 | representation generation | exactly 32 bytes |

Integer and byte lengths use canonical CBOR encodings. Truncation, noncanonical
encoding, duplicate/missing/out-of-order keys, invalid bit order, length
mismatch, payload checksum mismatch, unsupported profile, and semantic
dictionary/protocol/generation mismatch are rejected. The implementation is
CPU-scalar reference code only; it does not alter the existing JSON artifact
ABI or the FM-index sidecar ABI.
