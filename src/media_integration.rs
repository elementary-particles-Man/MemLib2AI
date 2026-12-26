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
pub struct PointerizedReport {
    pub md_sha256: String,
    pub scope_id: String,
    pub md_memory_id: Option<String>,
    pub input_md_bytes: u64,
    pub pointerized_md_bytes: u64,
    pub entries: Vec<PointerizedEntry>,
    pub pointerized_path: Option<PathBuf>,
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
    if extracted.is_empty() {
        return Ok(PointerizedReport {
            md_sha256: md_sha256.to_string(),
            scope_id: scope_id.to_string(),
            md_memory_id: md_memory_id.map(|s| s.to_string()),
            input_md_bytes: md_bytes.len() as u64,
            pointerized_md_bytes: md_bytes.len() as u64,
            entries: Vec::new(),
            pointerized_path: None,
        });
    }
    let mut entries: Vec<PointerizedEntry> = Vec::new();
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
                original_retained: true,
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
                retain_original: true,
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
            memory_id,
            sha256: bin.sha256.clone(),
            media_kind: media_kind_slug(bin.media_kind).to_string(),
            bytes: bin.bytes.len() as u64,
        };
        replacements.push((bin.start, bin.end, pointer.format_uri()));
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
    let mut pointerized = text.to_string();
    for (start, end, uri) in replacements.iter().rev() {
        pointerized.replace_range(*start..*end, uri);
    }
    let dir = store.root().join("representations").join(md_sha256);
    fs::create_dir_all(&dir).map_err(|e| MlaError::invalid(format!("mkdir failed: {}", e)))?;
    let md_path = dir.join("pointerized.md");
    fs::write(&md_path, pointerized.as_bytes()).map_err(|e| MlaError::invalid(format!("write failed: {}", e)))?;
    let report = PointerizedReport {
        md_sha256: md_sha256.to_string(),
        scope_id: scope_id.to_string(),
        md_memory_id: md_memory_id.map(|s| s.to_string()),
        input_md_bytes: md_bytes.len() as u64,
        pointerized_md_bytes: pointerized.len() as u64,
        entries,
        pointerized_path: Some(md_path.clone()),
    };
    let json_path = dir.join("pointerized.json");
    let json = serde_json::to_string_pretty(&report).map_err(|e| MlaError::invalid(format!("serialize failed: {}", e)))?;
    fs::write(&json_path, json).map_err(|e| MlaError::invalid(format!("write failed: {}", e)))?;
    Ok(report)
}

pub fn load_pointerized_markdown(root: &Path, md_sha256: &str) -> Option<String> {
    fs::read_to_string(root.join("representations").join(md_sha256).join("pointerized.md")).ok()
}

pub fn load_pointerized_report(root: &Path, md_sha256: &str) -> Option<PointerizedReport> {
    let data = fs::read_to_string(root.join("representations").join(md_sha256).join("pointerized.json")).ok()?;
    serde_json::from_str(&data).ok()
}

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
    let doc = store.source_for_record(&rec)?;
    let range = ByteRange::new(0, doc.byte_len())?;
    let bytes = doc.read_byte_range(range)?;
    let manifest = load_media_manifest(store.root(), &ptr.sha256).ok();
    Ok((ptr, manifest, bytes))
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
