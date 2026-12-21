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
                "scope_id": { "type": "string", "description": "Optional authorization scope for chunk_pool or auto storage." },
                "memory_id": { "type": "string", "description": "Optional caller-supplied logical memory ID (independent of SHA-256)." },
                "storage_mode": { "type": "string", "enum": ["auto", "legacy", "chunk_pool"], "description": "Storage backend selector: omitted defaults to legacy; auto selects chunk_pool for >=1KiB byte-aligned text and legacy otherwise." }
            },
            "required": ["path"]
        }
    })]
}

struct TempFileGuard(std::path::PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn dispatch(store: &SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    if name != "mla_register" { return Err(MlaError::not_found("unknown tool")); }
    if !auth.has_permission(PermissionClass::Register) { return Err(MlaError::forbidden("register permission required")); }

    // CR2-03: Validate scope, storage_mode, path, content, and SHA BEFORE creating any temp file.
    let scope_id = args.get("scope_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let storage_mode = args.get("storage_mode").and_then(|v| v.as_str()).unwrap_or("legacy");
    if let Some(s) = scope_id {
        if !auth.allows_scope(s) {
            return Err(MlaError::forbidden(format!("scope '{}' not permitted", s)));
        }
    }
    if !matches!(storage_mode, "legacy" | "auto" | "chunk_pool") {
        return Err(MlaError::invalid(format!("unknown storage_mode: {storage_mode}")));
    }
    let explicit_memory_id = args.get("memory_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty());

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

    let ext = std::path::Path::new(canonical_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "bin".to_string());

    // CR2-04: Honest storage_mode="auto" selection contract.
    let selected_mode = match storage_mode {
        "chunk_pool" => "chunk_pool",
        "auto" if matches!(ext.as_str(), "md" | "txt" | "json" | "html") && bytes.len() >= 1024 => {
            "chunk_pool"
        }
        _ => "legacy",
    };

    if selected_mode == "chunk_pool" {
        let scope = scope_id.unwrap_or("default");
        if !auth.allows_scope(scope) {
            return Err(MlaError::forbidden(format!("scope '{}' not permitted", scope)));
        }
    }

    let tmp_dir = store.root().join(".mla-tmp");
    std::fs::create_dir_all(&tmp_dir).map_err(|e| MlaError::internal(e.to_string()))?;
    static REG_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = REG_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = tmp_dir.join(format!("reg-{}-{}-{}.{}", actual_sha, std::process::id(), seq, ext));
    let _tmp_guard = TempFileGuard(tmp_path.clone());
    std::fs::write(&tmp_path, &bytes).map_err(|e| MlaError::internal(e.to_string()))?;

    let (reg, maybe_mid) = match selected_mode {
        "chunk_pool" => {
            let scope = scope_id.unwrap_or("default");
            let (r, mid) = store.register_file_in_chunk_pool_with_id(
                &tmp_path,
                Some(canonical_path),
                scope,
                explicit_memory_id,
            )?;
            (r, Some(mid))
        }
        _ => {
            let r = store.register_file_with_logical_path(&tmp_path, Some(canonical_path))?;
            (r, None)
        }
    };
    let mut val = serde_json::to_value(reg).map_err(|e| MlaError::internal(e.to_string()))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("selected_storage_mode".into(), serde_json::json!(selected_mode));
        if selected_mode == "chunk_pool" {
            obj.insert("storage_backend".into(), serde_json::json!("chunk_pool"));
            obj.insert("scope_id".into(), serde_json::json!(scope_id.unwrap_or("default")));
            if let Some(mid) = maybe_mid {
                obj.insert("memory_id".into(), serde_json::json!(mid));
            }
        } else {
            obj.insert("storage_backend".into(), serde_json::json!("legacy"));
            if let Some(s) = scope_id {
                obj.insert("scope_id".into(), serde_json::json!(s));
            }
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
