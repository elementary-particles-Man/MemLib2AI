use crate::media::{
    classify_media, default_policy_for, load_media_manifest, save_media_manifest,
    select_immediate_codec, ConversionParams, MediaCodec, MediaJob,
    MediaJobQueue, MediaJobState, MediaKind, MediaManifest, PreservationPolicy,
};
use crate::mla::{AuthContext, MlaError};
use crate::source::{sha256_hex, ByteRange, SourceStore};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedBinary {
    pub mime: String,
    pub extension: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub media_kind: MediaKind,
    pub start: usize,
    pub end: usize,
    pub kind_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaPointer {
    pub scope_id: String,
    pub memory_id: String,
    pub sha256: String,
    pub media_kind: String,
    pub bytes: u64,
}

impl MediaPointer {
    pub fn format_uri(&self) -> String {
        format!(
            "mla://media/{}/{}?sha256={}&kind={}&bytes={}",
            self.scope_id, self.memory_id, self.sha256, self.media_kind, self.bytes
        )
    }

    pub fn parse(uri: &str) -> Option<Self> {
        let rest = uri.strip_prefix("mla://media/")?;
        let (path_part, query_part) = rest.split_once('?')?;
        let mut parts = path_part.split('/');
        let scope_id = parts.next()?;
        let memory_id = parts.next()?;
        if parts.next().is_some() || scope_id.is_empty() || memory_id.is_empty() {
            return None;
        }
        let mut sha256: Option<String> = None;
        let mut kind: Option<String> = None;
        let mut bytes: Option<u64> = None;
        for pair in query_part.split('&') {
            let mut kv = pair.splitn(2, '=');
            let key = kv.next()?;
            let value = kv.next()?;
            match key {
                "sha256" => sha256 = Some(value.to_string()),
                "kind" => kind = Some(value.to_string()),
                "bytes" => bytes = Some(value.parse().ok()?),
                _ => return None,
            }
        }
        Some(Self {
            scope_id: scope_id.to_string(),
            memory_id: memory_id.to_string(),
            sha256: sha256?,
            media_kind: kind?,
            bytes: bytes?,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PointerizedEntry {
    pub pointer: MediaPointer,
    pub mime: String,
    pub extension: String,
    pub media_kind: MediaKind,
    pub codec: MediaCodec,
    pub target_codec: MediaCodec,
    pub job_id: Option<String>,
    pub deduplicated: bool,
    pub input_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestorationEntry {
    pub pointer_uri: String,
    pub mime: String,
    pub sha256: String,
    pub scope_id: String,
    pub memory_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpanSegment {
    pub pointerized_start: usize,
    pub pointerized_end: usize,
    pub original_start: usize,
    pub original_end: usize,
}

/// Maps a byte span in pointerized Markdown back to its exact byte span in the original
/// Markdown. Returns `None` if the span crosses a replaced binary pointer or cannot be
/// mapped unambiguously (never fabricates a fake original position).
pub fn map_pointerized_span_to_original(
    segments: &[SpanSegment],
    ptr_start: usize,
    ptr_end: usize,
) -> Option<(usize, usize)> {
    if ptr_start > ptr_end {
        return None;
    }
    for seg in segments {
        if ptr_start >= seg.pointerized_start && ptr_end <= seg.pointerized_end {
            let off_start = ptr_start - seg.pointerized_start;
            let off_end = ptr_end - seg.pointerized_start;
            return Some((seg.original_start + off_start, seg.original_start + off_end));
        }
    }
    None
}

/// Computes exact text-only byte-range correspondences between original and pointerized MD.
pub fn build_span_segments(
    original_len: usize,
    replacements: &[(usize, usize, usize)], // (orig_start, orig_end, replacement_len), sorted asc
) -> Vec<SpanSegment> {
    let mut segs = Vec::new();
    let mut orig_cursor = 0usize;
    let mut ptr_cursor = 0usize;
    for &(orig_start, orig_end, rep_len) in replacements {
        if orig_start > orig_cursor {
            let chunk_len = orig_start - orig_cursor;
            segs.push(SpanSegment {
                pointerized_start: ptr_cursor,
                pointerized_end: ptr_cursor + chunk_len,
                original_start: orig_cursor,
                original_end: orig_start,
            });
            ptr_cursor += chunk_len;
        }
        ptr_cursor += rep_len;
        orig_cursor = orig_end;
    }
    if orig_cursor < original_len {
        let chunk_len = original_len - orig_cursor;
        segs.push(SpanSegment {
            pointerized_start: ptr_cursor,
            pointerized_end: ptr_cursor + chunk_len,
            original_start: orig_cursor,
            original_end: original_len,
        });
    }
    segs
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PointerizedReport {
    pub md_sha256: String,
    pub scope_id: String,
    pub md_memory_id: Option<String>,
    #[serde(default)]
    pub logical_rep_key: String,
    pub input_md_bytes: u64,
    pub pointerized_md_bytes: u64,
    pub entries: Vec<PointerizedEntry>,
    #[serde(default)]
    pub restoration: Vec<RestorationEntry>,
    #[serde(default)]
    pub span_segments: Vec<SpanSegment>,
    pub pointerized_path: Option<PathBuf>,
}

/// Deterministic, collision-free key isolating derived representations by
/// `(scope_id, memory_id, md_sha256)`.
pub fn logical_rep_key(scope_id: &str, memory_id: Option<&str>, md_sha256: &str) -> String {
    let identity = format!("{}\0{}", scope_id, memory_id.unwrap_or(""));
    format!("{}-{}", md_sha256, &sha256_hex(identity.as_bytes())[..16])
}

fn codec_extension(codec: MediaCodec) -> &'static str {
    match codec {
        MediaCodec::Avif => "avif",
        MediaCodec::Av1 => "webm",
        MediaCodec::Opus => "ogg",
        MediaCodec::PdfOptimize => "pdf",
        MediaCodec::Zstd => "zst",
        MediaCodec::Passthrough => "bin",
        MediaCodec::JsonIndex => "json",
    }
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), MlaError> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| MlaError::internal(format!("mkdir failed: {e}")))?;
    }
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), seq));
    if let Err(e) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(MlaError::internal(format!("write failed: {e}")));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(MlaError::internal(format!("rename failed: {e}")));
    }
    Ok(())
}

pub fn mime_to_extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/gif" => "gif",
        "application/pdf" => "pdf",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "audio/ogg" | "audio/opus" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mp4" => "m4a",
        "audio/flac" => "flac",
        _ => "bin",
    }
}

pub fn decode_base64_strict(input: &str) -> Result<Vec<u8>, String> {
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return Err("empty base64 input".to_string());
    }
    let mut data_part = &cleaned[..];
    let mut padding = 0usize;
    while data_part.ends_with('=') {
        padding += 1;
        data_part = &data_part[..data_part.len() - 1];
    }
    if padding > 2 {
        return Err("invalid base64 padding".to_string());
    }
    if data_part.len() % 4 == 1 {
        return Err("invalid base64 length".to_string());
    }
    for c in data_part.chars() {
        if !c.is_ascii_alphanumeric() && c != '+' && c != '/' {
            return Err("invalid base64 character".to_string());
        }
    }
    let mut bits: u32 = 0;
    let mut bits_len = 0u32;
    let mut out = Vec::new();
    for c in data_part.chars() {
        let v: u32 = match c {
            'A'..='Z' => c as u32 - 'A' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 26,
            '0'..='9' => c as u32 - '0' as u32 + 52,
            '+' => 62,
            '/' => 63,
            _ => return Err("invalid base64 character".to_string()),
        };
        bits = (bits << 6) | v;
        bits_len += 6;
        if bits_len >= 8 {
            bits_len -= 8;
            out.push((bits >> bits_len) as u8);
        }
    }
    Ok(out)
}

pub fn media_kind_slug(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::TextOrCode => "text_or_code",
        MediaKind::StructuredData => "structured_data",
        MediaKind::GeneralImage => "general_image",
        MediaKind::EvidenceOrDiagramImage => "evidence_or_diagram_image",
        MediaKind::Pdf => "pdf",
        MediaKind::Video => "video",
        MediaKind::Audio => "audio",
        MediaKind::OtherBinary => "other_binary",
    }
}

pub fn target_codec_for(kind: MediaKind, policy: PreservationPolicy) -> (MediaCodec, ConversionParams) {
    ConversionParams::for_policy(kind, policy)
}

pub fn extract_data_uris(markdown: &str) -> Vec<ExtractedBinary> {
    let mut results = Vec::new();
    let bytes = markdown.as_bytes();
    let mut in_fence = false;
    let mut fence_marker: Option<char> = None;
    let mut line_start = 0usize;
    let mut idx = 0usize;
    while idx <= bytes.len() {
        let is_line_end = idx >= bytes.len() || bytes[idx] == b'\n';
        if is_line_end {
            let line = &markdown[line_start..idx];
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                let marker = if trimmed.starts_with("```") { '`' } else { '~' };
                if !in_fence {
                    in_fence = true;
                    fence_marker = Some(marker);
                } else if fence_marker == Some(marker) {
                    in_fence = false;
                    fence_marker = None;
                }
            } else if !in_fence {
                scan_line(markdown, line_start, idx, &mut results);
            }
            idx += 1;
            line_start = idx;
            continue;
        }
        idx += 1;
    }
    results
}

fn scan_line(markdown: &str, line_start: usize, line_end: usize, results: &mut Vec<ExtractedBinary>) {
    let mut i = line_start;
    while i < line_end {
        if markdown.as_bytes()[i] == b'`' {
            let rest = &markdown[i..line_end];
            if let Some(close_rel) = rest[1..].find('`') {
                i += 1 + close_rel + 1;
                continue;
            } else {
                break;
            }
        }
        if markdown.as_bytes()[i..].starts_with(b"data:") {
            if let Some(end_rel) = find_data_end(markdown, i, line_end) {
                let end = i + end_rel;
                if let Some(bin) = parse_data_uri(markdown, i, end) {
                    results.push(bin);
                }
                i = end;
                continue;
            } else {
                break;
            }
        }
        i += 1;
    }
}

fn find_data_end(markdown: &str, start: usize, line_end: usize) -> Option<usize> {
    let mut i = start;
    while i < line_end {
        let c = markdown.as_bytes()[i];
        if c == b')' || c == b'"' || c == b'\'' || c == b'>' || c.is_ascii_whitespace() {
            return Some(i - start);
        }
        i += 1;
    }
    Some(line_end - start)
}

fn parse_data_uri(markdown: &str, start: usize, end: usize) -> Option<ExtractedBinary> {
    let token = &markdown[start..end];
    let after_data = &token[5..];
    let comma = after_data.find(',')?;
    let header = &after_data[..comma];
    let payload = &after_data[comma + 1..];
    if payload.is_empty() {
        return None;
    }
    let parts: Vec<&str> = header.split(';').collect();
    let mime = parts.first().unwrap_or(&"application/octet-stream").trim();
    if !parts.iter().any(|p| p.trim() == "base64") {
        return None;
    }
    let decoded = decode_base64_strict(payload).ok()?;
    if decoded.is_empty() {
        return None;
    }
    let extension = mime_to_extension(mime);
    let sha256 = sha256_hex(&decoded);
    let kind_hint = format!("embedded.{}", extension);
    let media_kind = classify_media(&kind_hint, &decoded);
    Some(ExtractedBinary {
        mime: mime.to_string(),
        extension: extension.to_string(),
        bytes: decoded,
        sha256,
        media_kind,
        start,
        end,
        kind_hint,
    })
}

pub fn process_markdown_media(
    store: &SourceStore,
    md_sha256: &str,
    md_bytes: &[u8],
    scope_id: &str,
    md_memory_id: Option<&str>,
) -> Result<PointerizedReport, MlaError> {
    let text = std::str::from_utf8(md_bytes).unwrap_or("");
    let extracted = extract_data_uris(text);
    let rep_key = logical_rep_key(scope_id, md_memory_id, md_sha256);
    if extracted.is_empty() {
        return Ok(PointerizedReport {
            md_sha256: md_sha256.to_string(),
            scope_id: scope_id.to_string(),
            md_memory_id: md_memory_id.map(|s| s.to_string()),
            logical_rep_key: rep_key,
            input_md_bytes: md_bytes.len() as u64,
            pointerized_md_bytes: md_bytes.len() as u64,
            entries: Vec::new(),
            restoration: Vec::new(),
            span_segments: vec![SpanSegment {
                pointerized_start: 0,
                pointerized_end: md_bytes.len(),
                original_start: 0,
                original_end: md_bytes.len(),
            }],
            pointerized_path: None,
        });
    }
    let mut entries: Vec<PointerizedEntry> = Vec::new();
    let mut restoration: Vec<RestorationEntry> = Vec::new();
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    for bin in &extracted {
        let memory_id = format!("media-{}", &bin.sha256[..16]);
        let logical_path = format!("media/{}/embedded.{}", &bin.sha256[..16], bin.extension);
        let tmp_dir = store.root().join(".mla-tmp");
        fs::create_dir_all(&tmp_dir).map_err(|e| MlaError::internal(e.to_string()))?;
        let stage_path = tmp_dir.join(format!(
            "media-{}-{}.{}",
            &bin.sha256[..16],
            std::process::id(),
            bin.extension
        ));
        fs::write(&stage_path, &bin.bytes).map_err(|e| MlaError::internal(e.to_string()))?;
        let reg_res = store.register_streamed_file_in_chunk_pool_with_id(
            &stage_path,
            Some(&logical_path),
            scope_id,
            Some(&memory_id),
        );
        let _ = fs::remove_file(&stage_path);
        let (reg, _rec) =
            reg_res.map_err(|e| MlaError::invalid(format!("register failed: {}", e)))?;
        let deduplicated = reg.already_present;
        let policy = default_policy_for(bin.media_kind);
        let retain_original = policy == PreservationPolicy::LosslessRequired;
        let immediate_codec = select_immediate_codec(bin.media_kind, policy, &logical_path, &bin.bytes);
        let (target_codec, params) = ConversionParams::for_policy(bin.media_kind, policy);
        if !deduplicated && load_media_manifest(store.root(), &bin.sha256).is_err() {
            let manifest = MediaManifest {
                input_sha256: bin.sha256.clone(),
                stored_sha256: bin.sha256.clone(),
                media_kind: bin.media_kind,
                policy,
                codec: immediate_codec,
                lossless: immediate_codec.is_lossless(),
                original_retained: retain_original,
                conversion_params: params.clone(),
                input_size_bytes: bin.bytes.len() as u64,
                stored_size_bytes: bin.bytes.len() as u64,
                transformation_reason: Some(format!("immediate_ingest ({:?})", immediate_codec)),
                derived: Vec::new(),
            };
            let _ = save_media_manifest(store.root(), &manifest);
        }
        let mut job_id: Option<String> = None;
        if target_codec != MediaCodec::Passthrough && target_codec != MediaCodec::Zstd {
            let jid = format!("job-{}-{:?}", &bin.sha256[..16], target_codec).to_ascii_lowercase();
            let job = MediaJob {
                job_id: jid.clone(),
                input_sha256: bin.sha256.clone(),
                media_kind: bin.media_kind,
                policy,
                target_codec,
                params,
                retain_original,
                state: MediaJobState::Pending,
                attempts: 0,
                last_error: None,
                output_sha256: None,
                worker_id: None,
                heartbeat_epoch_secs: None,
                lease_epoch: 0,
            };
            let queue = MediaJobQueue::open(store.root());
            if queue.enqueue(job).is_ok() {
                job_id = Some(jid);
            }
        }
        let pointer = MediaPointer {
            scope_id: scope_id.to_string(),
            memory_id: memory_id.clone(),
            sha256: bin.sha256.clone(),
            media_kind: media_kind_slug(bin.media_kind).to_string(),
            bytes: bin.bytes.len() as u64,
        };
        let uri = pointer.format_uri();
        restoration.push(RestorationEntry {
            pointer_uri: uri.clone(),
            mime: bin.mime.clone(),
            sha256: bin.sha256.clone(),
            scope_id: scope_id.to_string(),
            memory_id,
        });
        replacements.push((bin.start, bin.end, uri));
        entries.push(PointerizedEntry {
            pointer,
            mime: bin.mime.clone(),
            extension: bin.extension.clone(),
            media_kind: bin.media_kind,
            codec: immediate_codec,
            target_codec,
            job_id,
            deduplicated,
            input_size_bytes: bin.bytes.len() as u64,
        });
    }
    let rep_lens: Vec<(usize, usize, usize)> = replacements
        .iter()
        .map(|(s, e, u)| (*s, *e, u.len()))
        .collect();
    let span_segments = build_span_segments(md_bytes.len(), &rep_lens);
    let mut pointerized = text.to_string();
    for (start, end, uri) in replacements.iter().rev() {
        pointerized.replace_range(*start..*end, uri);
    }
    let dir = store.root().join("representations").join("by-memory").join(&rep_key);
    let md_path = dir.join("pointerized.md");
    atomic_write_bytes(&md_path, pointerized.as_bytes())?;
    let report = PointerizedReport {
        md_sha256: md_sha256.to_string(),
        scope_id: scope_id.to_string(),
        md_memory_id: md_memory_id.map(|s| s.to_string()),
        logical_rep_key: rep_key,
        input_md_bytes: md_bytes.len() as u64,
        pointerized_md_bytes: pointerized.len() as u64,
        entries,
        restoration,
        span_segments,
        pointerized_path: Some(md_path),
    };
    let json_path = dir.join("pointerized.json");
    let json = serde_json::to_vec(&report)
        .map_err(|e| MlaError::invalid(format!("serialize failed: {}", e)))?;
    atomic_write_bytes(&json_path, &json)?;
    // P4: Also store compact zstd-compressed metadata when it shrinks bytes.
    if let Ok(compressed) = zstd::encode_all(json.as_slice(), 3) {
        if compressed.len() < json.len() {
            let _ = atomic_write_bytes(&dir.join("pointerized.meta.zst"), &compressed);
        }
    }
    Ok(report)
}

/// Loads pointerized Markdown scoped to `(scope_id, memory_id, md_sha256)`.
pub fn load_pointerized_markdown_for(
    root: &Path,
    scope_id: &str,
    memory_id: Option<&str>,
    md_sha256: &str,
) -> Option<String> {
    let key = logical_rep_key(scope_id, memory_id, md_sha256);
    fs::read_to_string(
        root.join("representations")
            .join("by-memory")
            .join(key)
            .join("pointerized.md"),
    )
    .ok()
}

/// Loads pointerized report scoped to `(scope_id, memory_id, md_sha256)`.
/// P4: Prefers compressed `pointerized.meta.zst` when present, falling back to `pointerized.json`.
pub fn load_pointerized_report_for(
    root: &Path,
    scope_id: &str,
    memory_id: Option<&str>,
    md_sha256: &str,
) -> Option<PointerizedReport> {
    let key = logical_rep_key(scope_id, memory_id, md_sha256);
    let dir = root.join("representations").join("by-memory").join(key);
    let zst_path = dir.join("pointerized.meta.zst");
    if let Ok(compressed) = fs::read(&zst_path) {
        if let Ok(raw) = zstd::decode_all(compressed.as_slice()) {
            if let Ok(report) = serde_json::from_slice(&raw) {
                return Some(report);
            }
        }
    }
    let data = fs::read_to_string(dir.join("pointerized.json")).ok()?;
    serde_json::from_str(&data).ok()
}

pub fn load_pointerized_markdown(root: &Path, md_sha256: &str) -> Option<String> {
    fs::read_to_string(root.join("representations").join(md_sha256).join("pointerized.md")).ok()
}

pub fn load_pointerized_report(root: &Path, md_sha256: &str) -> Option<PointerizedReport> {
    let data = fs::read_to_string(root.join("representations").join(md_sha256).join("pointerized.json")).ok()?;
    serde_json::from_str(&data).ok()
}

/// Resolves a logical media pointer and returns the optimal compressed payload when
/// available (falling back to the stored original if compression is pending or failed).
/// The pointer URI itself never changes before or after compression.
pub fn resolve_media_pointer(
    store: &SourceStore,
    auth: &AuthContext,
    pointer_uri: &str,
) -> Result<(MediaPointer, Option<MediaManifest>, Vec<u8>), MlaError> {
    let ptr = MediaPointer::parse(pointer_uri).ok_or_else(|| MlaError::invalid("invalid pointer"))?;
    if !auth.can_read() || !auth.allows_scope(&ptr.scope_id) {
        return Err(MlaError::forbidden("forbidden"));
    }
    if store.is_memory_forgotten(&ptr.scope_id, &ptr.memory_id) || store.is_forgotten(&ptr.sha256)? {
        return Err(MlaError::forbidden("forgotten"));
    }
    let records = store.find_records_by_sha(&ptr.sha256)?;
    let rec = records
        .into_iter()
        .find(|r| r.scope_id.as_deref() == Some(ptr.scope_id.as_str()) && r.memory_id.as_deref() == Some(ptr.memory_id.as_str()))
        .ok_or_else(|| MlaError::not_found("not found"))?;
    let manifest = load_media_manifest(store.root(), &ptr.sha256).ok();
    if let Some(ref m) = manifest {
        if m.stored_size_bytes <= m.input_size_bytes {
            let ext = codec_extension(m.codec);
            let payload_path = store
                .root()
                .join("representations")
                .join(&ptr.sha256)
                .join(format!("payload.{ext}"));
            if let Ok(compressed_bytes) = fs::read(&payload_path) {
                return Ok((ptr, manifest, compressed_bytes));
            }
        }
    }
    let doc = store.source_for_record(&rec)?;
    let range = ByteRange::new(0, doc.byte_len())?;
    let bytes = doc.read_byte_range(range)?;
    Ok((ptr, manifest, bytes))
}

/// Explicitly resolves the original retained bytes for a media pointer.
pub fn resolve_media_pointer_raw(
    store: &SourceStore,
    auth: &AuthContext,
    pointer_uri: &str,
) -> Result<(MediaPointer, Option<MediaManifest>, Vec<u8>), MlaError> {
    let ptr = MediaPointer::parse(pointer_uri).ok_or_else(|| MlaError::invalid("invalid pointer"))?;
    if !auth.can_read() || !auth.allows_scope(&ptr.scope_id) {
        return Err(MlaError::forbidden("forbidden"));
    }
    if store.is_memory_forgotten(&ptr.scope_id, &ptr.memory_id) || store.is_forgotten(&ptr.sha256)? {
        return Err(MlaError::forbidden("forgotten"));
    }
    let records = store.find_records_by_sha(&ptr.sha256)?;
    let rec = records
        .into_iter()
        .find(|r| r.scope_id.as_deref() == Some(ptr.scope_id.as_str()) && r.memory_id.as_deref() == Some(ptr.memory_id.as_str()))
        .ok_or_else(|| MlaError::not_found("not found"))?;
    let manifest = load_media_manifest(store.root(), &ptr.sha256).ok();
    let doc = store.source_for_record(&rec)?;
    let range = ByteRange::new(0, doc.byte_len())?;
    let bytes = doc.read_byte_range(range)?;
    Ok((ptr, manifest, bytes))
}

/// Audits lossless reconstruction and physical storage breakdown for one logical Markdown document.
/// Never claims exact-original recovery when `original_retained` is false (lossy policy).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageAuditReport {
    pub md_sha256: String,
    pub scope_id: String,
    pub memory_id: Option<String>,
    pub exact_original_reconstructible: bool,
    pub sha256_verified: bool,
    pub pointerized_md_bytes: u64,
    pub restoration_meta_bytes: u64,
    pub separated_binary_bytes: u64,
    pub reconstructed_md_bytes: Option<u64>,
    pub lossy_skipped_count: usize,
}

pub fn audit_lossless_bundle(
    store: &SourceStore,
    auth: &AuthContext,
    scope_id: &str,
    memory_id: Option<&str>,
    md_sha256: &str,
) -> Result<StorageAuditReport, MlaError> {
    let report = load_pointerized_report_for(store.root(), scope_id, memory_id, md_sha256)
        .ok_or_else(|| MlaError::not_found("pointerized report not found"))?;
    let key = logical_rep_key(scope_id, memory_id, md_sha256);
    let rep_dir = store.root().join("representations").join("by-memory").join(key);
    let meta_bytes = fs::metadata(rep_dir.join("pointerized.json"))
        .map(|m| m.len())
        .unwrap_or(0);

    let mut lossy_skipped = 0usize;
    let mut separated_bytes = 0u64;
    let mut seen_shas = std::collections::BTreeSet::new();
    for entry in &report.entries {
        if seen_shas.insert(entry.pointer.sha256.clone()) {
            separated_bytes += entry.input_size_bytes;
        }
        if let Ok(m) = load_media_manifest(store.root(), &entry.pointer.sha256) {
            if !m.original_retained && !m.lossless {
                lossy_skipped += 1;
            }
        }
    }

    let (reconstructible, verified, reconstructed_len) = if lossy_skipped == 0 {
        match reconstruct_markdown_from_pointerized(store, auth, scope_id, memory_id, md_sha256) {
            Ok(bytes) => (true, sha256_hex(&bytes) == md_sha256, Some(bytes.len() as u64)),
            Err(_) => (false, false, None),
        }
    } else {
        (false, false, None)
    };

    Ok(StorageAuditReport {
        md_sha256: md_sha256.to_string(),
        scope_id: scope_id.to_string(),
        memory_id: memory_id.map(|s| s.to_string()),
        exact_original_reconstructible: reconstructible,
        sha256_verified: verified,
        pointerized_md_bytes: report.pointerized_md_bytes,
        restoration_meta_bytes: meta_bytes,
        separated_binary_bytes: separated_bytes,
        reconstructed_md_bytes: reconstructed_len,
        lossy_skipped_count: lossy_skipped,
    })
}

/// Reconstructs the original Markdown bytes from pointerized MD + restoration metadata
/// + retained original binaries, verifying bit-for-bit equality against `report.md_sha256`.
pub fn reconstruct_markdown_from_pointerized(
    store: &SourceStore,
    auth: &AuthContext,
    scope_id: &str,
    memory_id: Option<&str>,
    md_sha256: &str,
) -> Result<Vec<u8>, MlaError> {
    let report = load_pointerized_report_for(store.root(), scope_id, memory_id, md_sha256)
        .ok_or_else(|| MlaError::not_found("pointerized report not found"))?;
    let mut md = load_pointerized_markdown_for(store.root(), scope_id, memory_id, md_sha256)
        .ok_or_else(|| MlaError::not_found("pointerized markdown not found"))?;
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let encode_b64 = |data: &[u8]| -> String {
        let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
        for chunk in data.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
            out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
        }
        out
    };
    for entry in &report.restoration {
        let (_, _, raw) = resolve_media_pointer_raw(store, auth, &entry.pointer_uri)?;
        let data_uri = format!("data:{};base64,{}", entry.mime, encode_b64(&raw));
        if let Some(pos) = md.find(&entry.pointer_uri) {
            md.replace_range(pos..pos + entry.pointer_uri.len(), &data_uri);
        }
    }
    let out = md.into_bytes();
    if sha256_hex(&out) != md_sha256 {
        return Err(MlaError::internal("reconstructed markdown sha256 mismatch"));
    }
    Ok(out)
}

pub fn scan_existing_markdown_binaries(
    store: &SourceStore,
    md_sha256: &str,
    scope_id: &str,
    memory_id: Option<&str>,
) -> Result<Vec<ExtractedBinary>, MlaError> {
    let records = store.find_records_by_sha(md_sha256)?;
    let rec = records
        .into_iter()
        .find(|r| r.scope_id.as_deref() == Some(scope_id) && memory_id.map(|m| r.memory_id.as_deref() == Some(m)).unwrap_or(true))
        .ok_or_else(|| MlaError::not_found("markdown not found"))?;
    let doc = store.source_for_record(&rec)?;
    let range = ByteRange::new(0, doc.byte_len())?;
    let bytes = doc.read_byte_range(range)?;
    let text = std::str::from_utf8(&bytes).unwrap_or("");
    Ok(extract_data_uris(text))
}
