use serde_json::json;
use super::{AuthContext, MlaError};
use crate::resolution::{MemoryStore, Resolution};
use crate::source::{ByteRange, SourceStore};

fn check_access(
    store: &SourceStore,
    auth: &AuthContext,
    sha: &str,
    args: &serde_json::Value,
) -> Result<Option<crate::source::SourceRecord>, MlaError> {
    let memory_id = args.get("memory_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let scope_id = args.get("scope_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    super::resolve_authorized_record(store, auth, sha, memory_id, scope_id)
}

fn open_resolved_doc(
    store: &SourceStore,
    sha: &str,
    rec: Option<&crate::source::SourceRecord>,
) -> Result<crate::source::SourceDocument, MlaError> {
    // CR5-02: Always open directly from the authorized resolved SourceRecord when present
    // (never fall back to bare SHA lookup for scope=None / memory_id=Some or any record).
    if let Some(r) = rec {
        return Ok(store.source_for_record(r)?);
    }
    Ok(store.source(sha)?)
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, MlaError> {
    let clean = hex.trim();
    if clean.len() % 2 != 0 {
        return Err(MlaError::invalid("needle_hex must have even length"));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for i in (0..clean.len()).step_by(2) {
        let byte = u8::from_str_radix(&clean[i..i + 2], 16)
            .map_err(|_| MlaError::invalid("invalid hex in needle_hex"))?;
        out.push(byte);
    }
    Ok(out)
}

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        json!({"name":"mla_search","description":"Search for needle in source doc, or query semantic tag sets with mode='semantic_tags'","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"mode":{"type":"string","enum":["fulltext","semantic_tags"]},"needle_utf8":{"type":"string"},"needle_hex":{"type":"string"},"include_all":{"type":"array"},"include_any":{"type":"array"},"exclude":{"type":"array"},"bit_len":{"type":"integer"},"cursor":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1},"budget_bytes":{"type":"integer"}}}}),
        json!({"name":"mla_children","description":"List children of node","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"limit":{"type":"integer"}},"required":["sha"]}}),
        json!({"name":"mla_read","description":"Read byte or bit range from source doc. Returns pointerized Markdown by default when available; explicit view='raw' or resolution='RAW' returns exact original bytes.","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"},"bit_start":{"type":"integer"},"bit_end":{"type":"integer"},"resolution":{"type":"string","enum":["R0","R1","R2","R3","RAW"]},"view":{"type":"string","enum":["pointerized","raw"],"description":"Defaults to pointerized view for Markdown with separated media when resolution is not RAW; explicit 'raw' returns original bytes."}},"required":["sha"],"allOf":[{"if":{"properties":{"resolution":{"enum":["RAW"]}},"required":["resolution"]},"then":{"anyOf":[{"required":["start","end"]},{"required":["bit_start","bit_end"]}]}},{"if":{"not":{"required":["resolution"]}},"then":{"anyOf":[{"required":["start","end"]},{"required":["bit_start","bit_end"]}]}}]}}),
        json!({"name":"mla_read_many","description":"Read multiple byte ranges with budget","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"ranges":{"type":"array"},"total_budget_bytes":{"type":"integer"}},"required":["sha","ranges","total_budget_bytes"]}}),
        json!({"name":"mla_verify","description":"Verify source integrity and generation","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"expected_generation":{"type":["string","integer"]},"source_generation":{"type":["string","integer"]}},"required":["sha"],"anyOf":[{"required":["expected_generation"]},{"required":["source_generation"]}]}}),
    ]
}

pub fn dispatch(store: &SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    match name {
        "mla_search" => mla_search(store, auth, args),
        "mla_children" => mla_children(store, auth, args),
        "mla_read" => mla_read(store, auth, args),
        "mla_read_many" => mla_read_many(store, auth, args),
        "mla_verify" => mla_verify(store, auth, args),
        _ => Err(MlaError::invalid("unknown tool")),
    }
}

fn mla_search(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    if args.get("mode").and_then(|v| v.as_str()) == Some("semantic_tags") {
        let scope_id = args
            .get("scope_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MlaError::invalid("scope_id required for semantic_tags search"))?;
        if !auth.can_read() || !auth.allows_scope(scope_id) {
            return Err(MlaError::forbidden("scope not permitted"));
        }
        let parse_pairs = |key: &str| -> Result<Vec<crate::semantic_tagger::TagPair>, MlaError> {
            let Some(val) = args.get(key) else {
                return Ok(Vec::new());
            };
            let arr = val
                .as_array()
                .ok_or_else(|| MlaError::invalid(format!("{key} must be an array of TagPair")))?;
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let g_raw = item
                    .get("group_id")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| MlaError::invalid(format!("{key}: group_id must be unsigned integer")))?;
                let t_raw = item
                    .get("tag_id")
                    .and_then(|v| v.as_u64())
                    .ok_or_else(|| MlaError::invalid(format!("{key}: tag_id must be unsigned integer")))?;
                let group_id = u32::try_from(g_raw)
                    .map_err(|_| MlaError::invalid(format!("{key}: group_id exceeds u32::MAX")))?;
                let tag_id = u32::try_from(t_raw)
                    .map_err(|_| MlaError::invalid(format!("{key}: tag_id exceeds u32::MAX")))?;
                out.push(crate::semantic_tagger::TagPair { group_id, tag_id });
            }
            Ok(out)
        };
        let include_all = parse_pairs("include_all")?;
        let include_any = parse_pairs("include_any")?;
        let exclude = parse_pairs("exclude")?;
        if include_all.is_empty() && include_any.is_empty() {
            return Err(MlaError::invalid(
                "semantic_tags search requires non-empty include_all or include_any",
            ));
        }
        let limit = match args.get("limit") {
            Some(v) => {
                let l = v
                    .as_u64()
                    .ok_or_else(|| MlaError::invalid("limit must be positive integer"))?;
                if l == 0 {
                    return Err(MlaError::invalid("limit must be >= 1"));
                }
                l as usize
            }
            None => 64usize,
        };
        let cursor = match args.get("cursor") {
            Some(v) => v
                .as_u64()
                .ok_or_else(|| MlaError::invalid("cursor must be non-negative integer"))?
                as usize,
            None => 0usize,
        };
        let (idx, cache_tier) =
            crate::semantic_tagger::load_hot_or_warm(store.root(), scope_id)
                .map_err(|e| MlaError::not_found(format!("semantic index unavailable: {e}")))?;
        let query = crate::semantic_tagger::TagSetQuery {
            include_all,
            include_any,
            exclude,
        };
        let all_anchors: Vec<serde_json::Value> = idx
            .query_compound(&query)
            .into_iter()
            .filter(|a| {
                !store.is_forgotten(&a.source_sha256).unwrap_or(true)
                    && a.memory_id
                        .as_deref()
                        .map(|m| !store.is_memory_forgotten(&a.scope_id, m))
                        .unwrap_or(true)
            })
            .map(|a| json!(a))
            .collect();
        let total_matched = all_anchors.len();
        let start = cursor.min(total_matched);
        let end = start.saturating_add(limit).min(total_matched);
        let next_cursor = if end < total_matched { Some(end) } else { None };
        let anchors = all_anchors[start..end].to_vec();
        return Ok(json!({
            "mode": "semantic_tags",
            "scope_id": scope_id,
            "cache_tier": cache_tier,
            "generation": idx.generation(),
            "dictionary_version": idx.dictionary_version(),
            "total_matched": total_matched,
            "count": anchors.len(),
            "next_cursor": next_cursor,
            "anchors": anchors,
        }));
    }
    let sha = super::extract_sha_arg(&args)?;
    let resolved = check_access(store, auth, sha, &args)?;

    let needle: Vec<u8> = if let Some(utf8) = args.get("needle_utf8").and_then(|v| v.as_str()) {
        utf8.as_bytes().to_vec()
    } else if let Some(hex) = args.get("needle_hex").and_then(|v| v.as_str()) {
        decode_hex(hex)?
    } else {
        return Err(MlaError::invalid("missing needle_utf8 or needle_hex"));
    };
    if needle.is_empty() {
        return Err(MlaError::invalid("needle must not be empty"));
    }

    let cursor = args.get("cursor").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(64) as usize;
    let budget_bytes = args.get("budget_bytes").and_then(|v| v.as_u64()).unwrap_or(65536) as usize;
    let _bit_len = args.get("bit_len").and_then(|v| v.as_u64());

    let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
    let source_generation = doc.record().and_then(|r| r.source_generation.clone());
    let rec_scope = doc.record().and_then(|r| r.scope_id.as_deref()).unwrap_or(sha);
    let rec_mem = doc.record().and_then(|r| r.memory_id.as_deref());
    let search_bytes = if args.get("view").and_then(|v| v.as_str()) == Some("raw") {
        doc.read_byte_range(ByteRange::new(0, doc.byte_len())?)?
    } else if let Some(ptr_md) = crate::media_integration::load_pointerized_markdown_for(store.root(), rec_scope, rec_mem, sha) {
        ptr_md.into_bytes()
    } else {
        doc.read_byte_range(ByteRange::new(0, doc.byte_len())?)?
    };
    let bytes = search_bytes;
    let mut matches = Vec::new();
    let mut start = cursor.min(bytes.len());
    let mut used_bytes = 0usize;
    let mut next_cursor: Option<usize> = None;

    while start + needle.len() <= bytes.len() {
        if let Some(pos) = bytes[start..].windows(needle.len()).position(|w| w == needle.as_slice()) {
            let abs = start + pos;
            if matches.len() >= limit || used_bytes + needle.len() > budget_bytes {
                next_cursor = Some(abs);
                break;
            }
            matches.push(json!({"start": abs, "end": abs + needle.len()}));
            used_bytes += needle.len();
            start = abs + 1;
        } else {
            break;
        }
    }

    Ok(json!({
        "matches": matches,
        "next_cursor": next_cursor,
        "source_generation": source_generation,
        "receipt": {
            "sha": sha,
            "source_generation": source_generation,
            "matched_count": matches.len(),
            "used_bytes": used_bytes
        }
    }))
}

fn mla_children(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    let sha = super::extract_sha_arg(&args)?;
    let resolved = check_access(store, auth, sha, &args)?;
    let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
    let limit = args.get("limit").and_then(|v| v.as_u64()).map(|v| v as usize);
    let mem = MemoryStore::open(store.root());
    let mut nodes = mem.children_for_document(&doc, None)?;
    if let Some(lim) = limit {
        nodes.truncate(lim);
    }
    Ok(json!({ "children": nodes }))
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(hex.len() / 2);
    let b = hex.as_bytes();
    let mut i = 0;
    while i + 1 < b.len() {
        if let Ok(byte) = u8::from_str_radix(&hex[i..i + 2], 16) {
            out.push(byte);
        }
        i += 2;
    }
    out
}

fn mla_read(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    if let Some(pointer_uri) = args.get("pointer").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        let view = args.get("view").and_then(|v| v.as_str());
        let (ptr, manifest, bytes) = if view == Some("raw") {
            crate::media_integration::resolve_media_pointer_raw(store, auth, pointer_uri)?
        } else {
            crate::media_integration::resolve_media_pointer(store, auth, pointer_uri)?
        };
        return Ok(json!({
            "view": if view == Some("raw") { "raw" } else { "compressed_or_available" },
            "pointer": ptr.format_uri(),
            "scope_id": ptr.scope_id,
            "memory_id": ptr.memory_id,
            "sha256": ptr.sha256,
            "media_kind": ptr.media_kind,
            "byte_len": bytes.len(),
            "manifest": manifest,
            "bytes": bytes,
        }));
    }
    let sha = super::extract_sha_arg(&args)?;
    let resolved = check_access(store, auth, sha, &args)?;

    let resolution_arg = args.get("resolution").and_then(|v| v.as_str());
    let resolution_str = resolution_arg.unwrap_or("RAW");
    let view_arg = args.get("view").and_then(|v| v.as_str());
    let rec_scope = resolved
        .as_ref()
        .and_then(|r| r.scope_id.as_deref())
        .or_else(|| args.get("scope_id").and_then(|v| v.as_str()))
        .unwrap_or(sha);
    let rec_mem = resolved
        .as_ref()
        .and_then(|r| r.memory_id.as_deref())
        .or_else(|| args.get("memory_id").and_then(|v| v.as_str()));

    if view_arg == Some("pointerized") {
        let ptr_md = crate::media_integration::load_pointerized_markdown_for(
            store.root(),
            rec_scope,
            rec_mem,
            sha,
        )
        .ok_or_else(|| MlaError::not_found("pointerized markdown not available"))?;
        let report = crate::media_integration::load_pointerized_report_for(
            store.root(),
            rec_scope,
            rec_mem,
            sha,
        );
        return Ok(json!({
            "view": "pointerized",
            "sha": sha,
            "scope_id": rec_scope,
            "memory_id": rec_mem,
            "byte_len": ptr_md.len(),
            "payload_utf8": ptr_md,
            "media_integration": report,
        }));
    }

    // Default Markdown read returns pointerized body when no explicit raw view/resolution is requested.
    if view_arg.is_none() && resolution_arg.is_none() {
        if let Some(ptr_md) = crate::media_integration::load_pointerized_markdown_for(
            store.root(),
            rec_scope,
            rec_mem,
            sha,
        ) {
            let report = crate::media_integration::load_pointerized_report_for(
                store.root(),
                rec_scope,
                rec_mem,
                sha,
            );
            return Ok(json!({
                "view": "pointerized",
                "sha": sha,
                "scope_id": rec_scope,
                "memory_id": rec_mem,
                "byte_len": ptr_md.len(),
                "payload_utf8": ptr_md,
                "media_integration": report,
            }));
        }
    }
    let resolution = match resolution_str {
        "R0" => Resolution::R0,
        "R1" => Resolution::R1,
        "R2" => Resolution::R2,
        "R3" => Resolution::R3,
        "RAW" => Resolution::Raw,
        _ => return Err(MlaError::invalid("invalid resolution")),
    };

    if resolution == Resolution::Raw {
        let (byte_start, byte_end) = if let (Some(bs), Some(be)) = (
            args.get("bit_start").and_then(|v| v.as_u64()),
            args.get("bit_end").and_then(|v| v.as_u64()),
        ) {
            if be < bs {
                return Err(MlaError::invalid("bit_end < bit_start"));
            }
            (bs / 8, (be + 7) / 8)
        } else {
            let s = args.get("start").and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("missing start"))?;
            let e = args.get("end").and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("missing end"))?;
            (s, e)
        };
        let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
        let bytes = doc.read_byte_range(ByteRange::new(byte_start, byte_end)?)?;
        return Ok(json!({
            "resolution": "RAW",
            "start": byte_start,
            "end": byte_end,
            "bytes": bytes,
            "receipt": {
                "sha": sha,
                "source_generation": doc.record().and_then(|r| r.source_generation.clone()),
                "byte_len": bytes.len()
            }
        }));
    }

    // R0..=R3: route through MemoryStore::read() (no generated summaries; exact source metadata/slices).
    let mem = MemoryStore::open(store.root());
    let mut req = crate::resolution::ReadRequest::new(resolution);
    req.node_id = args.get("node_id").and_then(|v| v.as_str()).map(String::from);
    req.ordinal = args.get("ordinal").and_then(|v| v.as_u64()).map(|n| n as u32);
    req.budget_bytes = args.get("budget_bytes").and_then(|v| v.as_u64());
    req.cursor = args.get("cursor").and_then(|v| v.as_u64());
    if let (Some(bs), Some(be)) = (
        args.get("bit_start").and_then(|v| v.as_u64()),
        args.get("bit_end").and_then(|v| v.as_u64()),
    ) {
        if be < bs {
            return Err(MlaError::invalid("bit_end < bit_start"));
        }
        req.bit_range = Some(crate::bits::BitRange::new(bs, be).map_err(|e| MlaError::invalid(e.to_string()))?);
    } else if let (Some(s), Some(e)) = (
        args.get("start").and_then(|v| v.as_u64()),
        args.get("end").and_then(|v| v.as_u64()),
    ) {
        req.byte_range = Some(ByteRange::new(s, e)?);
    }
    let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
    let resp = mem.read_document(&doc, req)?;
    let bytes = resp
        .payload_hex
        .as_deref()
        .map(hex_to_bytes)
        .unwrap_or_default();
    let start = resp.byte_range.map(|r| r.start).unwrap_or(0);
    let end = resp.byte_range.map(|r| r.end).unwrap_or(0);
    Ok(json!({
        "resolution": resolution_str,
        "status": resp.status,
        "start": start,
        "end": end,
        "byte_range": resp.byte_range,
        "bit_range": resp.bit_range,
        "valid_bit_len": resp.valid_bit_len,
        "selected_node": resp.selected_node,
        "payload_utf8": resp.payload_utf8,
        "next_cursor": resp.next_cursor,
        "missing": resp.missing,
        "integrity": resp.integrity,
        "message": resp.message,
        "bytes": bytes,
        "receipt": {
            "sha": sha,
            "source_generation": resp.source_generation,
            "payload_sha256": resp.integrity.payload_sha256,
            "source_map_verified": resp.integrity.source_map_verified,
            "byte_len": bytes.len()
        }
    }))
}

fn mla_read_many(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    let sha = super::extract_sha_arg(&args)?;
    let resolved = check_access(store, auth, sha, &args)?;
    let ranges = args.get("ranges").and_then(|v| v.as_array()).ok_or_else(|| MlaError::invalid("missing ranges"))?;
    let total_budget_bytes = args.get("total_budget_bytes").and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("missing total_budget_bytes"))? as usize;
    let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
    let mut used = 0usize;
    let mut results = Vec::new();
    let mut all_complete = true;

    for r in ranges {
        let start = r.get(0).and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("bad range"))?;
        let end = r.get(1).and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("bad range"))?;
        let len = end.saturating_sub(start) as usize;
        if used + len > total_budget_bytes {
            all_complete = false;
            results.push(json!({"start": start, "end": end, "status": "skipped_budget", "bytes": null}));
            continue;
        }
        match doc.read_byte_range(ByteRange::new(start, end)?) {
            Ok(bytes) => {
                used += bytes.len();
                results.push(json!({"start": start, "end": end, "status": "ok", "bytes": bytes}));
            }
            Err(e) => {
                all_complete = false;
                results.push(json!({"start": start, "end": end, "status": "error", "error": e.to_string()}));
            }
        }
    }
    Ok(json!({
        "status": if all_complete { "complete" } else { "partial" },
        "used_bytes": used,
        "results": results
    }))
}

fn mla_verify(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    let sha = super::extract_sha_arg(&args)?;
    let resolved = check_access(store, auth, sha, &args)?;
    let expected = args.get("expected_generation")
        .or_else(|| args.get("source_generation"))
        .and_then(|v| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string())))
        .ok_or_else(|| MlaError::invalid("missing expected_generation"))?;
    let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
    if doc.stream_sha256()? != sha {
        return Err(MlaError::forbidden("sha mismatch"));
    }
    let actual = doc.record().and_then(|r| r.source_generation.clone()).unwrap_or_default();
    let verified = actual == expected;
    Ok(json!({
        "verified": verified,
        "expected_generation": expected,
        "actual_generation": actual
    }))
}

