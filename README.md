# MemoryLibrary2AI (MLA)

MLA is a source library for AI workflows. It stores immutable originals, derived source maps, and optional indexes; it does not build a hand-curated dictionary or generate answers.

The current Rust implementation exposes the `mla` executable and `mla_*` MCP tools. The active retrieval path uses MLA source maps. Official PageIndex remains an optional indexer; historical fixture records include both blocked and successful runs, while the current GPTMem store has no official PageIndex output.

Start with [MLA MCP design](docs/MLA-MCP基本設計書.md), [API](docs/mla-api.md), and [operations](docs/mla-operations.md).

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

## License

[MITNC-1.0 (`LicenseRef-MITNC-1.0`)](LICENSE) — excludes Anthropic, PBC and Affiliated/Excluded Parties. See [LICENSE](LICENSE) for full terms and the note respecting third-party MIT authors.
