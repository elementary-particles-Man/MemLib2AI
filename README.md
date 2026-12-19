# MemoryLibrary2AI (MLA)

MLA is a source library for AI workflows. It stores immutable originals, derived source maps, and optional indexes; it does not build a hand-curated dictionary or generate answers.

The current Rust implementation exposes the `mla` executable and `mla_*` MCP tools. The active retrieval path uses MLA source maps. Official PageIndex remains an optional indexer; historical fixture records include both blocked and successful runs, while the current GPTMem store has no official PageIndex output.

Start with [MLA MCP design](docs/MLA-MCP基本設計書.md), [API](docs/mla-api.md), and [operations](docs/mla-operations.md).