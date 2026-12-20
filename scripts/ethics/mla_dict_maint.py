#!/usr/bin/env python3
"""Read-only MLA dictionary maintenance & delta auditor (append-only, fail-closed).

Never overwrites or deletes existing dictionary or source originals.
Compares live `mla_list_sources` against the SHA-256 entries referenced in the
current dictionary original, checks `source_generation` presence, runs optional
header previews, and writes a deterministic delta report JSON + Markdown addendum.
"""

from __future__ import annotations

import datetime
import json
import os
import re
import sys
import urllib.request
from typing import Any, Callable

DEFAULT_DICT_SHA = "5931d33c366ed228fd4462ed9f43cd7ba9094a104050c9335a45664ad4c7c38b"
SHA256_RE = re.compile(r"\b[0-9a-f]{64}\b")


def extract_indexed_shas(dictionary_text: str) -> set[str]:
    """Extract all 64-hex SHA-256 identifiers referenced in a dictionary document."""
    return set(SHA256_RE.findall(dictionary_text))


def compute_dictionary_delta(
    live_sources: list[dict[str, Any]],
    indexed_shas: set[str],
    *,
    dict_sha: str = DEFAULT_DICT_SHA,
) -> dict[str, Any]:
    """Compare live MLA source records against SHA-256 references in the dictionary."""
    live_by_sha: dict[str, dict[str, Any]] = {}
    missing_generation: list[str] = []

    for rec in live_sources:
        sha = rec.get("source_sha256")
        if not isinstance(sha, str) or not sha:
            continue
        live_by_sha[sha] = rec
        if not rec.get("source_generation"):
            missing_generation.append(sha)

    live_shas = set(live_by_sha.keys())
    unindexed = sorted(live_shas - indexed_shas)
    stale_refs = sorted(indexed_shas - live_shas)

    unindexed_entries = [
        {
            "source_sha256": sha,
            "size_bytes": live_by_sha[sha].get("size_bytes"),
            "source_type": live_by_sha[sha].get("source_type"),
            "source_generation": live_by_sha[sha].get("source_generation"),
            "health": "OK" if live_by_sha[sha].get("source_generation") else "FAIL_CLOSED_NO_GEN",
        }
        for sha in unindexed
    ]

    return {
        "schema_version": "mla-dictionary-delta-v1",
        "generated_at": datetime.datetime.now(datetime.timezone(datetime.timedelta(hours=9))).isoformat(),
        "dictionary_sha256": dict_sha,
        "live_source_count": len(live_by_sha),
        "indexed_sha_count": len(indexed_shas),
        "unindexed_count": len(unindexed_entries),
        "stale_ref_count": len(stale_refs),
        "missing_generation_count": len(missing_generation),
        "missing_generation_shas": sorted(missing_generation),
        "stale_refs": stale_refs,
        "unindexed_entries": unindexed_entries,
    }


def render_addendum_markdown(delta: dict[str, Any]) -> str:
    """Render a non-destructive Markdown addendum listing newly discovered sources."""
    lines = [
        "# MLA 辞書メンテナンス差分メモ（自動生成・追記専用）",
        "",
        f"- 基準辞書 SHA-256: `{delta['dictionary_sha256']}`",
        f"- 生成日時: `{delta['generated_at']}`",
        f"- 稼働原本数: **{delta['live_source_count']}** / 辞書内登録SHA数: **{delta['indexed_sha_count']}**",
        f"- 未索引新規原本: **{delta['unindexed_count']}** / 参照切れ: **{delta['stale_ref_count']}** / 世代欠落(fail-closed): **{delta['missing_generation_count']}**",
        "",
        "## 未索引原本一覧",
        "",
        "| source_sha256 | size_bytes | type | 状態 |",
        "|---|---:|---|---|",
    ]
    for e in delta["unindexed_entries"]:
        lines.append(
            f"| `{e['source_sha256']}` | {e['size_bytes']} | `{e['source_type']}` | `{e['health']}` |"
        )
    if delta["missing_generation_shas"]:
        lines += ["", "## 世代欠落（検証済みとして供給禁止）", ""]
        for sha in delta["missing_generation_shas"]:
            lines.append(f"- `{sha}`")
    if delta["stale_refs"]:
        lines += ["", "## 辞書内に残存する参照切れ SHA-256（削除済み/未検出）", ""]
        for sha in delta["stale_refs"]:
            lines.append(f"- `{sha}`")
    lines += ["", "> 本メモは既存辞書を上書きせず、差分把握のために生成された追記資料です。"]
    return "\n".join(lines) + "\n"


def _load_token_from_env_file(path: str) -> str | None:
    if not os.path.isfile(path):
        return None
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            k, v = line.split("=", 1)
            if k.strip() == "MLA_HTTP_TOKEN":
                return v.strip().strip('"').strip("'")
    return None


def make_http_caller(endpoint: str, token: str) -> Callable[[str, dict[str, Any]], dict[str, Any]]:
    def call(tool: str, args: dict[str, Any]) -> dict[str, Any]:
        payload = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}
        req = urllib.request.Request(
            endpoint,
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json", "Accept": "application/json", "Authorization": f"Bearer {token}"},
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=30) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        if "error" in data:
            raise RuntimeError(f"MLA RPC error: {data['error']}")
        return data.get("result", {}).get("structuredContent", {})

    return call


def run_audit(
    call: Callable[[str, dict[str, Any]], dict[str, Any]],
    dict_sha: str = DEFAULT_DICT_SHA,
) -> dict[str, Any]:
    insp = call("mla_inspect", {"source_sha256": dict_sha})
    size = insp["size_bytes"]
    rd = call("mla_read", {"sha": dict_sha, "start": 0, "end": size, "resolution": "RAW"})
    raw = bytes(rd["bytes"])
    if len(raw) != size:
        raise RuntimeError(f"dictionary partial read rejected: got {len(raw)} of {size}")
    indexed = extract_indexed_shas(raw.decode("utf-8", "replace"))
    live_sources = call("mla_list_sources", {}).get("sources", [])
    return compute_dictionary_delta(live_sources, indexed, dict_sha=dict_sha)


def main() -> int:
    endpoint = os.environ.get("MLA_ENDPOINT", "http://127.0.0.1:18130/mcp")
    token = os.environ.get("MLA_HTTP_TOKEN") or _load_token_from_env_file(
        os.path.expanduser("~/.config/mla/mla-mcp.env")
    )
    if not token:
        print(json.dumps({"status": "PENDING_AUTH", "reason": "MLA_HTTP_TOKEN not set"}))
        return 2
    dict_sha = os.environ.get("MLA_DICT_SHA", DEFAULT_DICT_SHA)
    delta = run_audit(make_http_caller(endpoint, token), dict_sha=dict_sha)
    if len(sys.argv) > 1 and sys.argv[1] == "--markdown":
        print(render_addendum_markdown(delta), end="")
    else:
        print(json.dumps(delta, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
