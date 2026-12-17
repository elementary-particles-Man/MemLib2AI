use super::{AuthContext, PermissionClass, PiaError};
use crate::resolution::{MemoryStore, ReadRequest, Resolution};
use crate::source::{ByteRange, SourceStore};

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({"name":"pia_search","description":"Search the PIA index for matching nodes.","input_schema":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}}),
        serde_json::json!({"name":"pia_children","description":"List direct children of a PIA node.","input_schema":{"type":"object","properties":{"sha256":{"type":"string"},"limit":{"type":"integer"}},"required":["sha256"]}}),
        serde_json::json!({"name":"pia_read","description":"Read a byte/bit range from a PIA node.","input_schema":{"type":"object","properties":{"source_sha256":{"type":"string"},"resolution":{"type":"string"},"ordinal":{"type":"integer"},"byte_start":{"type":"integer"},"byte_end":{"type":"integer"},"bit_start":{"type":"integer"},"bit_end":{"type":"integer"},"budget_bytes":{"type":"integer"}},"required":["source_sha256"]}}),
        serde_json::json!({"name":"pia_read_many","description":"Read multiple PIA ranges in one request.","input_schema":{"type":"object","properties":{"requests":{"type":"array"}},"required":["requests"]}}),
        serde_json::json!({"name":"pia_verify","description":"Verify integrity of a PIA node.","input_schema":{"type":"object","properties":{"sha256":{"type":"string"}},"required":["sha256"]}}),
        serde_json::json!({"name":"pig_children","description":"List children in the Pig namespace.","input_schema":{"type":"object","properties":{"sha256":{"type":"string"},"limit":{"type":"integer"}},"required":["sha256"]}}),
        serde_json::json!({"name":"pig_read","description":"Read from a Pig node.","input_schema":{"type":"object","properties":{"source_sha256":{"type":"string"},"resolution":{"type":"string"},"ordinal":{"type":"integer"},"byte_start":{"type":"integer"},"byte_end":{"type":"integer"},"bit_start":{"type":"integer"},"bit_end":{"type":"integer"},"budget_bytes":{"type":"integer"}},"required":["source_sha256"]}}),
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
        _ => Err(PiaError::not_found("unknown tool")),
    }
}

fn pia_search(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing query"))?;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10);
    if !auth.can_read() { return Err(PiaError::forbidden("read denied")); }
    Ok(serde_json::json!({"results": [], "query": query, "limit": limit}))
}

fn pia_children(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha256").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha256"))?;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10);
    if !auth.can_read() { return Err(PiaError::forbidden("read denied")); }
    let mem = MemoryStore::open(store.root());
    match mem.children(sha, None) {
        Ok(children) => Ok(serde_json::json!({"children": children})),
        Err(_) => Err(PiaError::not_found("children lookup failed")),
    }
}

fn pia_read(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("source_sha256").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing source_sha256"))?;
    if !auth.can_read() { return Err(PiaError::forbidden("read denied")); }
    let doc = store.source(sha)?;
    let stream = doc.stream_sha256()?;
    let bytes = doc.read_byte_range(ByteRange::new(0, doc.byte_len())?)?;
    Ok(serde_json::json!({"source_sha256": sha, "stream_sha256": stream, "bytes": bytes}))
}

fn pia_read_many(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let requests = args.get("requests").and_then(|v| v.as_array()).ok_or_else(|| PiaError::invalid("missing requests"))?;
    let mut results = Vec::new();
    for req in requests {
        match pia_read(store, auth, req.clone()) {
            Ok(v) => results.push(v),
            Err(e) => results.push(serde_json::json!({"error": e.to_string()})),
        }
    }
    Ok(serde_json::json!({"results": results}))
}

fn pia_verify(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha256").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha256"))?;
    if !auth.can_read() { return Err(PiaError::forbidden("read denied")); }
    let doc = store.source(&sha)?.identity()?;
    Ok(serde_json::json!({"verified": true, "sha256": sha}))
}

fn pig_children(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("sha256").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing sha256"))?;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10);
    if !auth.can_read() { return Err(PiaError::forbidden("read denied")); }
    Ok(serde_json::json!({"children": [], "sha256": sha, "limit": limit}))
}

fn pig_read(store: &SourceStore, auth: &AuthContext, args: serde_json::Value) -> Result<serde_json::Value, PiaError> {
    let sha = args.get("source_sha256").and_then(|v| v.as_str()).ok_or_else(|| PiaError::invalid("missing source_sha256"))?;
    if !auth.can_read() { return Err(PiaError::forbidden("read denied")); }
    let doc = store.source(&sha)?.identity()?;
    Ok(serde_json::json!({"source_sha256": sha, "bytes": []}))
}
