use super::{AuthContext, MlaError};
use crate::source::{sha256_hex, SourceStore};
use sha2::{Digest, Sha256};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_TOTAL_BYTES: u64 = 1 << 30;
const MAX_STAGING_BYTES: u64 = 2 << 30;
const MAX_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug)]
struct IngestMeta {
    upload_id: String,
    scope_id: String,
    memory_id: String,
    logical_path: String,
    total_bytes: u64,
    expected_sha256: String,
    chunk_size: u64,
    status: String, // pending | committed | aborted
}

fn ingest_dir(root: &Path) -> PathBuf { root.join(".mla-ingest") }
fn upload_dir(root: &Path, id: &str) -> PathBuf { ingest_dir(root).join(id) }
fn meta_path(root: &Path, id: &str) -> PathBuf { upload_dir(root, id).join("meta.json") }

fn load_meta(root: &Path, id: &str) -> Result<IngestMeta, MlaError> {
    if !valid_upload_id(id) { return Err(MlaError::invalid("invalid upload_id")); }
    let p = meta_path(root, id);
    let text = fs::read_to_string(&p).map_err(|e| MlaError::invalid(format!("unknown upload_id {id}: {e}")))?;
    serde_json::from_str(&text).map_err(|e| MlaError::invalid(format!("corrupt meta: {e}")))
}

fn save_meta(root: &Path, meta: &IngestMeta) -> Result<(), MlaError> {
    let dir = upload_dir(root, &meta.upload_id);
    fs::create_dir_all(&dir).map_err(|e| MlaError::internal(e.to_string()))?;
    let tmp = dir.join("meta.json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(meta).map_err(|e| MlaError::internal(e.to_string()))?)
        .map_err(|e| MlaError::internal(e.to_string()))?;
    fs::rename(&tmp, meta_path(root, &meta.upload_id)).map_err(|e| MlaError::internal(e.to_string()))?;
    Ok(())
}

fn check_auth(auth: &AuthContext, meta: &IngestMeta) -> Result<(), MlaError> {
    if !auth.can_register() {
        return Err(MlaError::forbidden("register permission required"));
    }
    if !auth.allows_scope(&meta.scope_id) {
        return Err(MlaError::forbidden(format!("scope '{}' not permitted on resume", meta.scope_id)));
    }
    Ok(())
}

fn new_upload_id() -> String {
    let mut rnd = [0u8; 16];
    let got = fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut rnd)).is_ok();
    let seed = if got {
        rnd.iter().map(|b| format!("{b:02x}")).collect::<String>()
    } else {
        format!("{:x}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos())
    };
    format!("upl_{seed}_{}", std::process::id())
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn valid_upload_id(id: &str) -> bool {
    let rest = id.strip_prefix("upl_").unwrap_or("");
    let parts: Vec<&str> = rest.split('_').collect();
    parts.len() == 2
        && parts[0].len() == 32 && parts[0].chars().all(|c| c.is_ascii_hexdigit())
        && !parts[1].is_empty() && parts[1].chars().all(|c| c.is_ascii_digit())
}

struct IngestLock { file: fs::File }
impl IngestLock {
    fn acquire(root: &Path, id: &str) -> Result<Self, MlaError> {
        if !valid_upload_id(id) { return Err(MlaError::invalid("invalid upload_id")); }
        let dir = upload_dir(root, id);
        fs::create_dir_all(&dir).map_err(|e| MlaError::internal(e.to_string()))?;
        let file = OpenOptions::new().create(true).read(true).write(true).open(dir.join(".lock"))
            .map_err(|e| MlaError::internal(e.to_string()))?;
        #[cfg(unix)]
        unsafe {
            use std::os::unix::io::AsRawFd;
            extern "C" { fn flock(fd: i32, operation: i32) -> i32; }
            if flock(file.as_raw_fd(), 2) != 0 { return Err(MlaError::internal("lock failed")); }
        }
        Ok(Self { file })
    }
}
impl Drop for IngestLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            use std::os::unix::io::AsRawFd;
            extern "C" { fn flock(fd: i32, operation: i32) -> i32; }
            flock(self.file.as_raw_fd(), 8);
        }
    }
}

fn staging_total(root: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = fs::read_dir(ingest_dir(root)) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn decode_base64(input: &str) -> Result<Vec<u8>, MlaError> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        return Err(MlaError::invalid("invalid base64 length"));
    }
    if clean.iter().enumerate().any(|(i, &b)| b == b'=' && i + 2 < clean.len()) { return Err(MlaError::invalid("base64 padding only allowed at end")); }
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

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({"name":"mla_register_begin","description":"Begin resumable large-original registration. Returns upload_id and negotiated chunk size.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"total_bytes":{"type":"integer","minimum":1},"expected_sha256":{"type":"string"},"chunk_size_bytes":{"type":"integer","minimum":1},"scope_id":{"type":"string"},"memory_id":{"type":"string"}},"required":["path","total_bytes","expected_sha256"]}}),
        serde_json::json!({"name":"mla_register_chunk","description":"Upload one chunk (base64) of a begun registration. Idempotent for identical bytes.","inputSchema":{"type":"object","properties":{"upload_id":{"type":"string"},"chunk_index":{"type":"integer","minimum":0},"content_base64":{"type":"string"}},"required":["upload_id","chunk_index","content_base64"]}}),
        serde_json::json!({"name":"mla_register_status","description":"Received ranges and next chunk index for resume.","inputSchema":{"type":"object","properties":{"upload_id":{"type":"string"}},"required":["upload_id"]}}),
        serde_json::json!({"name":"mla_register_commit","description":"Verify whole SHA-256 and register as a single original. Idempotent.","inputSchema":{"type":"object","properties":{"upload_id":{"type":"string"}},"required":["upload_id"]}}),
        serde_json::json!({"name":"mla_register_abort","description":"Abort an uncommitted upload and remove staging.","inputSchema":{"type":"object","properties":{"upload_id":{"type":"string"}},"required":["upload_id"]}}),
    ]
}

fn begin(store: &SourceStore, auth: &AuthContext, args: &serde_json::Value) -> Result<serde_json::Value, MlaError> {
    if !auth.can_register() { return Err(MlaError::forbidden("register permission required")); }
    let path = args.get("path").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).ok_or_else(|| MlaError::invalid("path required"))?;
    let total_bytes = args.get("total_bytes").and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("total_bytes required"))?;
    let expected_sha256 = args.get("expected_sha256").and_then(|v| v.as_str()).unwrap_or("");
    if !is_sha256(expected_sha256) { return Err(MlaError::invalid("expected_sha256 must be 64 hex chars")); }
    if total_bytes == 0 || total_bytes > MAX_TOTAL_BYTES { return Err(MlaError::invalid("total_bytes out of range (1..1GiB)")); }
    if staging_total(&store.root()) + total_bytes > MAX_STAGING_BYTES { return Err(MlaError::invalid("uncommitted staging quota exceeded")); }
    let scope_id = args.get("scope_id").and_then(|v| v.as_str()).unwrap_or("default");
    if !auth.allows_scope(scope_id) { return Err(MlaError::forbidden(format!("scope '{scope_id}' not permitted"))); }
    let memory_id = args.get("memory_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string())
        .unwrap_or_else(|| format!("large-{}", &expected_sha256[..16]));
    if store.is_memory_forgotten(scope_id, &memory_id) {
        return Err(MlaError::forbidden(format!("memory_id '{memory_id}' is forgotten")));
    }
    let chunk_size = args.get("chunk_size_bytes").and_then(|v| v.as_u64()).unwrap_or(1024 * 1024).clamp(64 * 1024, MAX_CHUNK_BYTES);
    let meta = IngestMeta {
        upload_id: new_upload_id(),
        scope_id: scope_id.to_string(),
        memory_id: memory_id.to_string(),
        logical_path: path.to_string(),
        total_bytes,
        expected_sha256: expected_sha256.to_string(),
        chunk_size,
        status: "pending".to_string(),
    };
    save_meta(&store.root(), &meta)?;
    Ok(serde_json::json!({
        "upload_id": meta.upload_id,
        "chunk_size_bytes": chunk_size,
        "total_bytes": total_bytes,
        "expected_sha256": expected_sha256,
        "scope_id": scope_id,
        "memory_id": memory_id,
        "status": "pending"
    }))
}

fn chunk(store: &SourceStore, auth: &AuthContext, args: &serde_json::Value) -> Result<serde_json::Value, MlaError> {
    let upload_id = args.get("upload_id").and_then(|v| v.as_str()).unwrap_or("");
    let _lock = IngestLock::acquire(&store.root(), upload_id)?;
    let meta = load_meta(&store.root(), upload_id)?;
    check_auth(auth, &meta)?;
    if meta.status == "committed" { return Err(MlaError::invalid("upload already committed")); }
    if meta.status == "aborted" { return Err(MlaError::invalid("upload aborted")); }
    let chunk_index = args.get("chunk_index").and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("chunk_index required"))?;
    let total_chunks = (meta.total_bytes + meta.chunk_size - 1) / meta.chunk_size;
    if chunk_index >= total_chunks { return Err(MlaError::invalid("chunk_index out of range")); }
    let expected_len = if chunk_index + 1 == total_chunks {
        meta.total_bytes - chunk_index * meta.chunk_size
    } else {
        meta.chunk_size
    };
    let bytes = decode_base64(args.get("content_base64").and_then(|v| v.as_str()).unwrap_or(""))?;
    if bytes.len() as u64 != expected_len {
        return Err(MlaError::invalid(format!("chunk length mismatch: expected {expected_len}, got {}", bytes.len())));
    }
    let dir = upload_dir(&store.root(), upload_id).join("chunks");
    fs::create_dir_all(&dir).map_err(|e| MlaError::internal(e.to_string()))?;
    let final_path = dir.join(format!("{chunk_index}.bin"));
    if final_path.exists() {
        // Idempotent re-send: same hash is a no-op, different bytes are rejected.
        let existing = fs::read(&final_path).map_err(|e| MlaError::internal(e.to_string()))?;
        if sha256_hex(&existing) == sha256_hex(&bytes) {
            return Ok(serde_json::json!({"upload_id": upload_id, "chunk_index": chunk_index, "duplicate": true, "status": "received"}));
        }
        return Err(MlaError::invalid("duplicate chunk_index with different bytes"));
    }
    let tmp = dir.join(format!("{chunk_index}.bin.tmp"));
    fs::write(&tmp, &bytes).map_err(|e| MlaError::internal(e.to_string()))?;
    fs::rename(&tmp, &final_path).map_err(|e| MlaError::internal(e.to_string()))?;
    fs::write(dir.join(format!("{chunk_index}.sha256")), sha256_hex(&bytes)).map_err(|e| MlaError::internal(e.to_string()))?;
    Ok(serde_json::json!({"upload_id": upload_id, "chunk_index": chunk_index, "duplicate": false, "sha256": sha256_hex(&bytes), "status": "received"}))
}

fn status(store: &SourceStore, auth: &AuthContext, args: &serde_json::Value) -> Result<serde_json::Value, MlaError> {
    let upload_id = args.get("upload_id").and_then(|v| v.as_str()).unwrap_or("");
    let meta = load_meta(&store.root(), upload_id)?;
    check_auth(auth, &meta)?;
    let dir = upload_dir(&store.root(), upload_id).join("chunks");
    let mut received: Vec<u64> = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            if let Some(stem) = e.path().file_stem().and_then(|s| s.to_str()) {
                if let Ok(idx) = stem.parse::<u64>() {
                    if e.path().extension().and_then(|x| x.to_str()) == Some("bin") {
                        received.push(idx);
                    }
                }
            }
        }
    }
    received.sort_unstable();
    let total_chunks = (meta.total_bytes + meta.chunk_size - 1) / meta.chunk_size;
    let next = (0..total_chunks).find(|i| !received.contains(i));
    Ok(serde_json::json!({
        "upload_id": upload_id, "status": meta.status,
        "total_chunks": total_chunks, "received": received,
        "next_chunk_index": next, "chunk_size_bytes": meta.chunk_size,
        "total_bytes": meta.total_bytes, "expected_sha256": meta.expected_sha256,
        "scope_id": meta.scope_id, "memory_id": meta.memory_id
    }))
}

fn commit(store: &SourceStore, auth: &AuthContext, args: &serde_json::Value) -> Result<serde_json::Value, MlaError> {
    let upload_id = args.get("upload_id").and_then(|v| v.as_str()).unwrap_or("");
    let _lock = IngestLock::acquire(&store.root(), upload_id)?;
    let mut meta = load_meta(&store.root(), upload_id)?;
    check_auth(auth, &meta)?;
    if meta.status == "committed" {
        if let Some(rec) = store.find_records_by_sha(&meta.expected_sha256).ok().and_then(|v| v.into_iter().find(|r| r.memory_id.as_deref() == Some(&meta.memory_id))) {
            return Ok(serde_json::json!({"upload_id": upload_id, "status": "committed", "already_present": true, "source_sha256": rec.source_sha256, "memory_id": meta.memory_id, "byte_len": rec.size_bytes}));
        }
        return Err(MlaError::internal("committed upload has no catalog record; recovery required"));
    }
    if store.is_memory_forgotten(&meta.scope_id, &meta.memory_id) || store.is_forgotten(&meta.expected_sha256).unwrap_or(false) {
        return Err(MlaError::forbidden("memory_id or source forgotten before commit"));
    }
    let dir = upload_dir(&store.root(), upload_id).join("chunks");
    let total_chunks = (meta.total_bytes + meta.chunk_size - 1) / meta.chunk_size;
    let assembled = upload_dir(&store.root(), upload_id).join("assembled.tmp");
    let mut out = fs::File::create(&assembled).map_err(|e| MlaError::internal(e.to_string()))?;
    let mut hasher = sha2::Sha256::new();
    let mut assembled_len: u64 = 0;
    for idx in 0..total_chunks {
        let p = dir.join(format!("{idx}.bin"));
        let data = fs::read(&p).map_err(|_| MlaError::invalid(format!("missing chunk {idx}")))?;
        let recorded = fs::read_to_string(dir.join(format!("{idx}.sha256"))).unwrap_or_default();
        if sha256_hex(&data) != recorded.trim() {
            let _ = fs::remove_file(&assembled);
            return Err(MlaError::invalid(format!("chunk {idx} sha256 mismatch")));
        }
        hasher.update(&data);
        out.write_all(&data).map_err(|e| MlaError::internal(e.to_string()))?;
        assembled_len += data.len() as u64;
    }
    drop(out);
    let whole: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if assembled_len != meta.total_bytes || whole != meta.expected_sha256 {
        let _ = fs::remove_file(&assembled);
        return Err(MlaError::invalid(format!("whole sha256 mismatch: expected {}, got {}", meta.expected_sha256, whole)));
    }
    // Commit via the streaming Chunk Pool path (no full-file RAM load).
    let (reg, saved_rec) = store.register_streamed_file_in_chunk_pool_with_id(
        &assembled,
        Some(&meta.logical_path),
        &meta.scope_id,
        Some(&meta.memory_id),
    ).map_err(|e| MlaError::internal(e.to_string()))?;
    meta.status = "committed".to_string();
    save_meta(&store.root(), &meta)?;
    let media_integration = if Path::new(&meta.logical_path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
    {
        // P0: Enqueue semantic indexing asynchronously; failures never fail commit.
        let idx_q = crate::semantic_tagger::IndexJobQueue::open(store.root());
        let jid = crate::semantic_tagger::IndexJobQueue::make_job_id(
            &meta.scope_id,
            &reg.source_sha256,
            saved_rec.memory_id.as_deref(),
            "default",
        );
        let _ = idx_q.enqueue(crate::semantic_tagger::IndexJob {
            job_id: jid,
            scope_id: meta.scope_id.clone(),
            memory_id: saved_rec.memory_id.clone(),
            source_sha256: reg.source_sha256.clone(),
            source_generation: Some(reg.source_generation.clone()),
            dictionary_version: "default".to_string(),
            state: crate::semantic_tagger::IndexJobState::Unindexed,
            attempts: 0,
            last_error: None,
            worker_id: None,
            lease_epoch: 0,
        });
        fs::read(&assembled).ok().and_then(|md_bytes| {
            crate::media_integration::process_markdown_media(
                store,
                &reg.source_sha256,
                &md_bytes,
                &meta.scope_id,
                saved_rec.memory_id.as_deref(),
            )
            .ok()
            .filter(|r| !r.entries.is_empty())
            .map(|report| serde_json::json!({
                "extracted_count": report.entries.len(),
                "input_md_bytes": report.input_md_bytes,
                "pointerized_md_bytes": report.pointerized_md_bytes,
                "pointers": report.entries.iter().map(|e| e.pointer.format_uri()).collect::<Vec<_>>(),
                "job_ids": report.entries.iter().filter_map(|e| e.job_id.clone()).collect::<Vec<_>>(),
            }))
        })
    } else {
        None
    };
    let _ = fs::remove_file(&assembled);
    let mut out = serde_json::json!({
        "upload_id": upload_id, "status": "committed", "already_present": reg.already_present,
        "source_sha256": reg.source_sha256, "source_generation": reg.source_generation,
        "byte_len": reg.byte_len, "memory_id": meta.memory_id, "scope_id": meta.scope_id
    });
    if let Some(mi) = media_integration {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("media_integration".into(), mi);
        }
    }
    Ok(out)
}

fn abort(store: &SourceStore, auth: &AuthContext, args: &serde_json::Value) -> Result<serde_json::Value, MlaError> {
    let upload_id = args.get("upload_id").and_then(|v| v.as_str()).unwrap_or("");
    let _lock = IngestLock::acquire(&store.root(), upload_id)?;
    let meta = load_meta(&store.root(), upload_id)?;
    check_auth(auth, &meta)?;
    if meta.status == "committed" { return Err(MlaError::invalid("cannot abort a committed upload")); }
    let _ = fs::remove_dir_all(upload_dir(&store.root(), upload_id));
    Ok(serde_json::json!({"upload_id": upload_id, "status": "aborted"}))
}

pub fn dispatch(store: &SourceStore, auth: &AuthContext, name: &str, args: serde_json::Value) -> Result<serde_json::Value, MlaError> {
    match name {
        "mla_register_begin" => begin(store, auth, &args),
        "mla_register_chunk" => chunk(store, auth, &args),
        "mla_register_status" => status(store, auth, &args),
        "mla_register_commit" => commit(store, auth, &args),
        "mla_register_abort" => abort(store, auth, &args),
        _ => Err(MlaError::not_found("unknown tool")),
    }
}

/// Orphan recovery: remove pending uploads older than `max_age_secs` (called at HTTP startup).
pub fn cleanup_stale_ingests(root: &Path, max_age_secs: u64) -> usize {
    let mut removed = 0;
    if let Ok(rd) = fs::read_dir(ingest_dir(root)) {
        for e in rd.flatten() {
            let Ok(meta) = load_meta(root, &e.file_name().to_string_lossy()) else { continue; };
            if meta.status != "pending" { continue; }
            let age_ok = e.metadata().ok().and_then(|m| m.modified().ok())
                .map(|t| SystemTime::now().duration_since(t).unwrap_or_default().as_secs() >= max_age_secs)
                .unwrap_or(false);
            if age_ok {
                if fs::remove_dir_all(e.path()).is_ok() { removed += 1; }
            }
        }
    }
    removed
}
