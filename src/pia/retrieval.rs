use serde_json::json;
use super::{AuthContext, PiaError};
use crate::resolution::{MemoryStore, Resolution};
use crate::source::{ByteRange, SourceStore};

fn check_access(auth: &AuthContext, sha: &str) -> Result<(), PiaError> {
    if !auth.can_read() {
        return Err(PiaError::forbidden("read permission required"));
    }
    if !auth.allows_scope(sha) {
        return Err(PiaError::forbidden("scope not permitted"));
    }
    Ok(())
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, PiaError> {
    let clean = hex.trim();
    if clean.len() % 2 != 0 {
        return Err(PiaError::invalid("needle_hex must have even length"));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for i in (0..clean.len()).step_by(2) {
        let byte = u8::from_str_radix(&clean[i..i + 2], 16)
            .map_err(|_| PiaError::invalid("invalid hex in needle_hex"))?;
        out.push(byte);
    }
    Ok(out)
}

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        json!({"name":"pia_search","description":"Search for needle in source doc","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"needle_utf8":{"type":"string"},"needle_hex":{"type":"string"},"bit_len":{"type":"integer"},"cursor":{"type":"integer"},"limit":{"type":"integer"},"budget_bytes":{"type":"integer"}},"required":["sha"]}}),
        json!({"name":"pia_children","description":"List children of node","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"limit":{"type":"integer"}},"required":["sha"]}}),
        json!({"name":"pia_read","description":"Read byte or bit range from source doc","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"},"bit_start":{"type":"integer"},"bit_end":{"type":"integer"},"resolution":{"type":"string","enum":["R0","R1","R2","R3","RAW"]}},"required":["sha"]}}),
        json!({"name":"pia_read_many","description":"Read multiple byte ranges with budget","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"ranges":{"type":"array"},"total_budget_bytes":{"type":"integer"}},"required":["sha","ranges","total_budget_bytes"]}}),
        json!({"name":"pia_verify","description":"Verify source integrity and generation","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"expected_generation":{"type":"integer"},"source_generation":{"type":"integer"}},"required":["sha"]}}),
        json!({"name":"pig_children","description":"List children of node (PIG)","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"limit":{"type":"integer"}},"required":["sha"]}}),
        json!({"name":"pig_read","description":"Read byte range from source doc (PIG)","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"},"resolution":{"type":"string"}},"required":["sha"]}}),
    ]
}

pub fn dispatch(store: &SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    match name {
        "pia_search" => pia_search(store, auth, args),
        "pia_children" => pia_children(store, auth, args),
        "pia_read" => pia_read(store, auth, args),
        "pia_read_many" => pia_read_many(store, auth, args),
        "pia_verify" => pia_verify(store, auth, args),
        "pig_children" => pig_children(store, auth, args),
        "pig_read" => pig_read(store, auth, args),
        _ => Err(PiaError::invalid("unknown tool")),
    }
}

fn pia_search(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    check_access(auth, sha)?;

    let needle: Vec<u8> = if let Some(utf8) = args.get("needle_utf8").and_then(|v| v.as_str()) {
        utf8.as_bytes().to_vec()
    } else if let Some(hex) = args.get("needle_hex").and_then(|v| v.as_str()) {
        decode_hex(hex)?
    } else {
        return Err(PiaError::invalid("missing needle_utf8 or needle_hex"));
    };
    if needle.is_empty() {
        return Err(PiaError::invalid("needle must not be empty"));
    }

    let cursor = args.get("cursor").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(64) as usize;
    let budget_bytes = args.get("budget_bytes").and_then(|v| v.as_u64()).unwrap_or(65536) as usize;
    let _bit_len = args.get("bit_len").and_then(|v| v.as_u64());

    let doc = store.source(sha)?;
    let source_generation = doc.record().and_then(|r| r.source_generation.clone());
    let bytes = doc.read_byte_range(ByteRange::new(0, doc.byte_len())?)?;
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

fn pia_children(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    check_access(auth, sha)?;
    let limit = args.get("limit").and_then(|v| v.as_u64()).map(|v| v as usize);
    let mem = MemoryStore::open(store.root());
    let mut nodes = mem.children(sha, None)?;
    if let Some(lim) = limit {
        nodes.truncate(lim);
    }
    serde_json::to_value(nodes).map_err(|_| PiaError::invalid("serialize error"))
}

fn pia_read(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    check_access(auth, sha)?;

    let resolution = args.get("resolution").and_then(|v| v.as_str()).unwrap_or("RAW");
    let (byte_start, byte_end) = if let (Some(bs), Some(be)) = (
        args.get("bit_start").and_then(|v| v.as_u64()),
        args.get("bit_end").and_then(|v| v.as_u64()),
    ) {
        if be < bs {
            return Err(PiaError::invalid("bit_end < bit_start"));
        }
        (bs / 8, (be + 7) / 8)
    } else {
        let s = args.get("start").and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("missing start"))?;
        let e = args.get("end").and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("missing end"))?;
        (s, e)
    };

    let doc = store.source(sha)?;
    let bytes = doc.read_byte_range(ByteRange::new(byte_start, byte_end)?)?;
    let _tier = match resolution {
        "R0" => Some(Resolution::R0),
        "R1" => Some(Resolution::R1),
        "R2" => Some(Resolution::R2),
        "R3" => Some(Resolution::R3),
        "RAW" => None,
        _ => return Err(PiaError::invalid("invalid resolution")),
    };

    Ok(json!({
        "resolution": resolution,
        "start": byte_start,
        "end": byte_end,
        "bytes": bytes,
        "receipt": {
            "sha": sha,
            "source_generation": doc.record().and_then(|r| r.source_generation.clone()),
            "byte_len": bytes.len()
        }
    }))
}

fn pia_read_many(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    check_access(auth, sha)?;
    let ranges = args.get("ranges").and_then(|v| v.as_array()).ok_or_else(|| PiaError::invalid("missing ranges"))?;
    let total_budget_bytes = args.get("total_budget_bytes").and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("missing total_budget_bytes"))? as usize;
    let doc = store.source(sha)?;
    let mut used = 0usize;
    let mut results = Vec::new();
    let mut all_complete = true;

    for r in ranges {
        let start = r.get(0).and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("bad range"))?;
        let end = r.get(1).and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("bad range"))?;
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

fn pia_verify(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    check_access(auth, sha)?;
    let expected = args.get("expected_generation")
        .or_else(|| args.get("source_generation"))
        .and_then(|v| v.as_str().map(String::from).or_else(|| v.as_u64().map(|n| n.to_string())))
        .ok_or_else(|| PiaError::invalid("missing expected_generation"))?;
    let doc = store.source(sha)?;
    if doc.stream_sha256()? != sha {
        return Err(PiaError::forbidden("sha mismatch"));
    }
    let actual = doc.record().and_then(|r| r.source_generation.clone()).unwrap_or_default();
    let verified = actual == expected;
    Ok(json!({
        "verified": verified,
        "expected_generation": expected,
        "actual_generation": actual
    }))
}

fn pig_children(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    pia_children(store, auth, args)
}

fn pig_read(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    pia_read(store, auth, args)
}
