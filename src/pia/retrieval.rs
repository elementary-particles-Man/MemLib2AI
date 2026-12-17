use serde_json::json;
use super::{AuthContext, PiaError};
use crate::resolution::MemoryStore;
use crate::source::{ByteRange, SourceStore};

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        json!({"name":"pia_search","description":"Search for needle in source doc","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"needle_utf8":{"type":"string"}},"required":["sha","needle_utf8"]}}),
        json!({"name":"pia_children","description":"List children of node","inputSchema":{"type":"object","properties":{"sha":{"type":"string"}},"required":["sha"]}}),
        json!({"name":"pia_read","description":"Read byte range from source doc","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"}},"required":["sha","start","end"]}}),
        json!({"name":"pia_read_many","description":"Read multiple byte ranges with budget","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"ranges":{"type":"array"},"total_budget_bytes":{"type":"integer"}},"required":["sha","ranges","total_budget_bytes"]}}),
        json!({"name":"pia_verify","description":"Verify source integrity","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"source_generation":{"type":"integer"}},"required":["sha","source_generation"]}}),
        json!({"name":"pig_children","description":"List children of node (PIG)","inputSchema":{"type":"object","properties":{"sha":{"type":"string"}},"required":["sha"]}}),
        json!({"name":"pig_read","description":"Read byte range from source doc (PIG)","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"}},"required":["sha","start","end"]}}),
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
    let needle_utf8 = args.get("needle_utf8").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing needle_utf8"))?;
    let doc = store.source(&sha)?;
    let bytes = doc.read_byte_range(ByteRange::new(0, doc.byte_len())?)?;
    let mut matches = Vec::new();
    let mut start = 0usize;
    while let Some(pos) = bytes[start..].windows(needle_utf8.len()).position(|w| w == needle_utf8.as_bytes()) {
        let abs = start + pos;
        matches.push(json!([abs, abs + needle_utf8.len()]));
        start = abs + 1;
    }
    Ok(json!({"matches": matches}))
}

fn pia_children(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    let mem = MemoryStore::open(store.root());
    let nodes = mem.children(&sha, None)?;
    serde_json::to_value(nodes).map_err(|_| PiaError::invalid("serialize error"))
}

fn pia_read(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    let start = args.get("start").and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("missing start"))? as usize;
    let end = args.get("end").and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("missing end"))? as usize;
    let doc = store.source(&sha)?;
    let bytes = doc.read_byte_range(ByteRange::new(start as u64, end as u64)?)?;
    Ok(json!({"bytes": bytes}))
}

fn pia_read_many(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    let ranges = args.get("ranges").and_then(|v| v.as_array()).ok_or_else(|| PiaError::invalid("missing ranges"))?;
    let total_budget_bytes = args.get("total_budget_bytes").and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("missing total_budget_bytes"))? as usize;
    let doc = store.source(&sha)?;
    let mut used = 0usize;
    let mut results = Vec::new();
    for r in ranges {
        let start = r.get(0).and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("bad range"))? as usize;
        let end = r.get(1).and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("bad range"))? as usize;
        if used + (end - start) > total_budget_bytes { break; }
        let bytes = doc.read_byte_range(ByteRange::new(start as u64, end as u64)?)?;
        used += bytes.len();
        results.push(json!({"start": start, "end": end, "bytes": bytes}));
    }
    Ok(json!({"results": results}))
}

fn pia_verify(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha"))?;
    let source_generation = args.get("source_generation").and_then(|v| v.as_u64()).ok_or_else(|| PiaError::invalid("missing source_generation"))? as u32;
    let doc = store.source(&sha)?;
    if doc.stream_sha256()? != sha { return Err(PiaError::forbidden("sha mismatch")); }
    Ok(json!({"verified": true, "source_generation": source_generation}))
}

fn pig_children(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    pia_children(store, auth, args)
}

fn pig_read(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    pia_read(store, auth, args)
}
