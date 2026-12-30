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
            "required": ["path"],
            "anyOf": [
                {"required": ["content_utf8"]},
                {"required": ["content_base64"]}
            ]
        }
    })]
}

/// CR4-01: Report returned by startup orphan `.mla-tmp/` cleanup.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TmpCleanupReport {
    pub removed: usize,
    pub skipped_unsafe: usize,
    pub errors: Vec<String>,
}

/// CR3-03 / CR4-01: Removes orphaned `.mla-tmp/reg-<sha>-<pid>-<seq>.<ext>` temp files ONLY
/// when the owning `<pid>` is provably dead on Unix AND the file age exceeds `min_age_secs`
/// (PID reuse protection). Never removes live-process files or swallows errors.
pub fn cleanup_stale_mla_tmp_with_age(
    store_root: &std::path::Path,
    min_age_secs: u64,
) -> TmpCleanupReport {
    let mut report = TmpCleanupReport::default();
    let tmp_dir = store_root.join(".mla-tmp");
    let rd = match std::fs::read_dir(&tmp_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return report,
        Err(e) => {
            report.errors.push(format!("read_dir {}: {e}", tmp_dir.display()));
            return report;
        }
    };
    let now = std::time::SystemTime::now();
    for entry_res in rd {
        let entry = match entry_res {
            Ok(e) => e,
            Err(e) => {
                report.errors.push(format!("dir entry error: {e}"));
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("reg-") {
            report.skipped_unsafe += 1;
            continue;
        }
        let parts: Vec<&str> = name.split('-').collect();
        if parts.len() < 4 {
            report.skipped_unsafe += 1;
            continue;
        }
        let Ok(pid) = parts[2].parse::<u32>() else {
            report.skipped_unsafe += 1;
            continue;
        };
        if pid == 0 || pid == std::process::id() {
            report.skipped_unsafe += 1;
            continue;
        }
        if min_age_secs > 0 {
            let too_fresh = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mt| now.duration_since(mt).ok())
                .is_none_or(|age| age.as_secs() < min_age_secs);
            if too_fresh {
                report.skipped_unsafe += 1;
                continue;
            }
        }
        if is_pid_dead(pid) {
            match std::fs::remove_file(entry.path()) {
                Ok(()) => report.removed += 1,
                Err(e) => report.errors.push(format!("remove {}: {e}", entry.path().display())),
            }
        } else {
            report.skipped_unsafe += 1;
        }
    }
    report
}

pub fn cleanup_stale_mla_tmp(store_root: &std::path::Path) -> usize {
    cleanup_stale_mla_tmp_with_age(store_root, 0).removed
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
fn is_pid_dead(pid: u32) -> bool {
    const ESRCH: i32 = 3;
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let Ok(ipid) = i32::try_from(pid) else {
        return false;
    };
    let rc = unsafe { kill(ipid, 0) };
    if rc == 0 {
        return false;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(ESRCH)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
fn is_pid_dead(_pid: u32) -> bool {
    false // fail safe: never delete unknown PID temp files on unsupported targets
}

pub fn dispatch(store: &SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    if name != "mla_register" { return Err(MlaError::not_found("unknown tool")); }
    if !auth.has_permission(PermissionClass::Register) { return Err(MlaError::forbidden("register permission required")); }

    // CR2-03: Validate scope, storage_mode, path, content, and SHA BEFORE any store write.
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

    // CR5-01: Enforce effective authorization scope for ALL storage modes before any persistence.
    let effective_scope = match selected_mode {
        "chunk_pool" => scope_id.unwrap_or("default"),
        _ => scope_id.unwrap_or(actual_sha.as_str()),
    };
    if !auth.allows_scope(effective_scope) {
        return Err(MlaError::forbidden(format!("scope '{}' not permitted", effective_scope)));
    }

    // CR3-03: Register directly from in-memory bytes (ZERO `.mla-tmp/` file created on disk).
    let (reg, saved_record) = match selected_mode {
        "chunk_pool" => {
            let scope = scope_id.unwrap_or("default");
            store.register_bytes_in_chunk_pool_with_id(
                &bytes,
                &ext,
                Some(canonical_path),
                scope,
                explicit_memory_id,
            )?
        }
        _ => store.register_bytes_legacy_with_scope(
            &bytes,
            &ext,
            Some(canonical_path),
            scope_id,
            explicit_memory_id,
        )?,
    };
    // CR3-01: Return actually persisted backend/scope_id/memory_id from saved_record (never echo args).
    let mut val = serde_json::to_value(reg).map_err(|e| MlaError::internal(e.to_string()))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("selected_storage_mode".into(), serde_json::json!(selected_mode));
        if let Some(ref b) = saved_record.storage_backend {
            obj.insert("storage_backend".into(), serde_json::json!(b));
        } else {
            obj.insert("storage_backend".into(), serde_json::json!("legacy"));
        }
        if let Some(ref s) = saved_record.scope_id {
            obj.insert("scope_id".into(), serde_json::json!(s));
        }
        if let Some(ref m) = saved_record.memory_id {
            obj.insert("memory_id".into(), serde_json::json!(m));
        }
        if ext == "md" {
            // P0: Enqueue semantic indexing asynchronously; failures never fail registration.
            let idx_q = crate::semantic_tagger::IndexJobQueue::open(store.root());
            let jid = crate::semantic_tagger::IndexJobQueue::make_job_id(
                effective_scope,
                &actual_sha,
                saved_record.memory_id.as_deref(),
                "default",
            );
            let _ = idx_q.enqueue(crate::semantic_tagger::IndexJob {
                job_id: jid,
                scope_id: effective_scope.to_string(),
                memory_id: saved_record.memory_id.clone(),
                source_sha256: actual_sha.clone(),
                source_generation: saved_record.source_generation.clone(),
                dictionary_version: "default".to_string(),
                state: crate::semantic_tagger::IndexJobState::Unindexed,
                attempts: 0,
                last_error: None,
                worker_id: None,
                lease_epoch: 0,
            });
            if let Ok(report) = crate::media_integration::process_markdown_media(
                store,
                &actual_sha,
                &bytes,
                effective_scope,
                saved_record.memory_id.as_deref(),
            ) {
                if !report.entries.is_empty() {
                    obj.insert("media_integration".into(), serde_json::json!({
                        "extracted_count": report.entries.len(),
                        "input_md_bytes": report.input_md_bytes,
                        "pointerized_md_bytes": report.pointerized_md_bytes,
                        "pointers": report.entries.iter().map(|e| e.pointer.format_uri()).collect::<Vec<_>>(),
                        "job_ids": report.entries.iter().filter_map(|e| e.job_id.clone()).collect::<Vec<_>>(),
                    }));
                }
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
