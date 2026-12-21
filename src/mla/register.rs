use super::{AuthContext, PermissionClass, MlaError};
use crate::source::{sha256_hex, SourceStore};

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![serde_json::json!({
        "name": "mla_register",
        "description": "Register a new source file into the MLA store.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Canonical source filename/path (used to determine extension)." },
                "source_name": { "type": "string", "description": "Deprecated compatibility alias for path. If both path and source_name are provided, they must match; differing values return INVALID_INPUT." },
                "content_utf8": { "type": "string" },
                "content_base64": { "type": "string" },
                "expected_sha256": { "type": "string" },
                "scope_id": { "type": "string", "description": "Optional authorization scope for chunk_pool storage." },
                "storage_mode": { "type": "string", "enum": ["auto", "legacy", "chunk_pool"], "description": "Optional storage backend selector (defaults to legacy for full compatibility)." }
            },
            "required": ["path"]
        }
    })]
}

pub fn dispatch(store: &SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    if name != "mla_register" { return Err(MlaError::not_found("unknown tool")); }
    if !auth.has_permission(PermissionClass::Register) { return Err(MlaError::forbidden("register permission required")); }

    let arg_path = args.get("path").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let arg_source_name = args.get("source_name").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let canonical_path = match (arg_path, arg_source_name) {
        (Some(p), Some(s)) if p != s => {
            return Err(MlaError::invalid("conflicting path and source_name"));
        }
        (Some(p), _) => p,
        (None, Some(s)) => s,
        (None, None) => {
            return Err(MlaError::invalid("path is required"));
        }
    };
    let bytes: Vec<u8> = if let Some(s) = args.get("content_utf8").and_then(|v| v.as_str()) {
        s.as_bytes().to_vec()
    } else if let Some(s) = args.get("content_base64").and_then(|v| v.as_str()) {
        decode_base64(s)?
    } else {
        return Err(MlaError::invalid("missing content"));
    };

    let actual_sha = sha256_hex(&bytes);
    if let Some(expected) = args.get("expected_sha256").and_then(|v| v.as_str()) {
        if expected != actual_sha {
            return Err(MlaError::invalid(format!("sha256 mismatch: expected {}, got {}", expected, actual_sha)));
        }
    }

    let ext = std::path::Path::new(canonical_path).extension().and_then(|e| e.to_str()).unwrap_or("bin").to_string();
    let tmp_dir = store.root().join(".mla-tmp");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| MlaError::internal(e.to_string()))?;
    static REG_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = REG_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = tmp_dir.join(format!("reg-{}-{}-{}.{}", actual_sha, std::process::id(), seq, ext));
    std::fs::write(&tmp_path, &bytes).map_err(|e| MlaError::internal(e.to_string()))?;

    let scope_id = args.get("scope_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let storage_mode = args.get("storage_mode").and_then(|v| v.as_str()).unwrap_or("legacy");
    if let Some(s) = scope_id {
        if !auth.allows_scope(s) {
            return Err(MlaError::forbidden(format!("scope '{}' not permitted", s)));
        }
    }

    let res = match storage_mode {
        "chunk_pool" => {
            let scope = scope_id.unwrap_or("default");
            if !auth.allows_scope(scope) {
                return Err(MlaError::forbidden(format!("scope '{}' not permitted", scope)));
            }
            store.register_file_in_chunk_pool(&tmp_path, Some(canonical_path), scope)
        }
        "legacy" | "auto" => store.register_file_with_logical_path(&tmp_path, Some(canonical_path)),
        other => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(MlaError::invalid(format!("unknown storage_mode: {other}")));
        }
    };
    let _ = std::fs::remove_file(&tmp_path);
    let reg = res?;
    let mut val = serde_json::to_value(reg).map_err(|e| MlaError::internal(e.to_string()))?;
    if storage_mode == "chunk_pool" {
        if let Some(obj) = val.as_object_mut() {
            obj.insert("storage_backend".into(), serde_json::json!("chunk_pool"));
            obj.insert("scope_id".into(), serde_json::json!(scope_id.unwrap_or("default")));
        }
    }
    Ok(val)
}

fn decode_base64(input: &str) -> Result<Vec<u8>, MlaError> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        return Err(MlaError::invalid("invalid base64 length"));
    }
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            vals[i] = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => { pad += 1; 0 }
                _ => return Err(MlaError::invalid("invalid base64 char")),
            };
        }
        let n = ((vals[0] as u32) << 18) | ((vals[1] as u32) << 12) | ((vals[2] as u32) << 6) | (vals[3] as u32);
        out.push((n >> 16) as u8);
        if pad < 2 { out.push((n >> 8) as u8); }
        if pad < 1 { out.push(n as u8); }
    }
    Ok(out)
}
