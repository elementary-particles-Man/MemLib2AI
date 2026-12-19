# MLA Compatibility

This document describes the compatibility between the legacy `MLA` API and the new `MLA` API, as well as the preservation of existing persistent ABI artifacts.

## Legacy to New API Mapping

The following table maps the old `MLA` functions to their corresponding `MLA` equivalents:

| Old MLA Function | New MLA Function |
|------------------|------------------|
| `mla_children`   | `mla_children`  |
| `mla_read`       | `mla_read`      |

All other functionality from the legacy `MLA` API is preserved under the new `MLA` namespace with identical semantics. The migration path is straightforward: replace `mla_` prefixed function calls with their `mla_` prefixed counterparts. No behavioral changes are introduced beyond the naming convention update.

## Persistent ABI Preservation

The following persistent ABI artifacts remain fully compatible and independent of the `mla-mcp-api-v1` module:

- **FM-index v2**: The FM-index version 2 format is unchanged. All existing FM-index files produced by prior versions can be read without modification by any MLA-compatible tooling.
- **JSON artifacts**: All JSON-based artifact formats (including but not limited to configuration manifests, query result caches, and metadata schemas) are preserved in their original structure. No schema changes have been introduced.

These persistent ABI artifacts are maintained independently of the `mla-mcp-api-v1` module, ensuring backward compatibility for all existing data stores and interchange formats.
