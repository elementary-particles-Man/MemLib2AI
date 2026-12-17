# PIA Compatibility

This document describes the compatibility between the legacy `PIG` API and the new `PIA` API, as well as the preservation of existing persistent ABI artifacts.

## Legacy to New API Mapping

The following table maps the old `PIG` functions to their corresponding `PIA` equivalents:

| Old PIG Function | New PIA Function |
|------------------|------------------|
| `pig_children`   | `pia_children`  |
| `pig_read`       | `pia_read`      |

All other functionality from the legacy `PIG` API is preserved under the new `PIA` namespace with identical semantics. The migration path is straightforward: replace `pig_` prefixed function calls with their `pia_` prefixed counterparts. No behavioral changes are introduced beyond the naming convention update.

## Persistent ABI Preservation

The following persistent ABI artifacts remain fully compatible and independent of the `cosm-pia-mcp-api-v1` module:

- **FM-index v2**: The FM-index version 2 format is unchanged. All existing FM-index files produced by prior versions can be read without modification by any PIA-compatible tooling.
- **JSON artifacts**: All JSON-based artifact formats (including but not limited to configuration manifests, query result caches, and metadata schemas) are preserved in their original structure. No schema changes have been introduced.

These persistent ABI artifacts are maintained independently of the `cosm-pia-mcp-api-v1` module, ensuring backward compatibility for all existing data stores and interchange formats.
