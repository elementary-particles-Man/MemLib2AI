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

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputFormat {
    Auto,
    Utf8,
    Base64,
    Bytes,
}

fn parse_output_format(args: &serde_json::Value, default: OutputFormat) -> Result<OutputFormat, MlaError> {
    match args.get("output_format") {
        None | Some(serde_json::Value::Null) => Ok(default),
        Some(serde_json::Value::String(s)) => match s.as_str() {
            "auto" => Ok(OutputFormat::Auto),
            "utf8" => Ok(OutputFormat::Utf8),
            "base64" => Ok(OutputFormat::Base64),
            "bytes" => Ok(OutputFormat::Bytes),
            _ => Err(MlaError::invalid(format!(
                "invalid output_format '{}': expected auto|utf8|base64|bytes",
                s
            ))),
        },
        Some(_) => Err(MlaError::invalid(
            "invalid output_format: expected string (auto|utf8|base64|bytes)",
        )),
    }
}

/// Strictly adjust `[req_start, req_end)` inward to valid UTF-8 character boundaries
/// without replacing bytes, stripping BOM/CRLF, or normalizing Unicode.
fn read_utf8_boundary_adjusted(
    doc: &crate::source::SourceDocument,
    req_start: u64,
    req_end: u64,
    total_len: u64,
    strict_utf8: bool,
) -> Result<(u64, u64, Vec<u8>, Option<String>), MlaError> {
    if req_end < req_start {
        return Err(MlaError::invalid("end < start"));
    }
    if req_end > total_len {
        return Err(MlaError::invalid(format!(
            "range {}..{} exceeds source byte_len {}",
            req_start, req_end, total_len
        )));
    }
    if req_start == req_end {
        return Ok((req_start, req_end, Vec::new(), Some(String::new())));
    }
    let raw = doc.read_byte_range(ByteRange::new(req_start, req_end)?)?;
    // Advance start past any leading UTF-8 continuation bytes (0x80..=0xBF) if mid-character.
    let mut lead_skip = 0usize;
    if req_start > 0 {
        while lead_skip < raw.len() && lead_skip < 3 && (raw[lead_skip] & 0xC0) == 0x80 {
            lead_skip += 1;
        }
    }
    let candidate = &raw[lead_skip..];
    if candidate.is_empty() {
        if strict_utf8 {
            return Err(MlaError::invalid(
                "range splits a single UTF-8 character; use base64 or bytes for arbitrary byte offsets",
            ));
        }
        return Ok((req_start, req_end, raw, None));
    }
    // Check for embedded NUL bytes (binary masquerading as text extension).
    if candidate.contains(&0u8) {
        if strict_utf8 {
            return Err(MlaError::invalid(
                "source bytes contain NUL byte (binary data); use base64 or bytes",
            ));
        }
        return Ok((req_start, req_end, raw, None));
    }
    match std::str::from_utf8(candidate) {
        Ok(s) => {
            let actual_start = req_start + lead_skip as u64;
            Ok((actual_start, req_end, candidate.to_vec(), Some(s.to_string())))
        }
        Err(err) => {
            let valid_up_to = err.valid_up_to();
            if err.error_len().is_none() && valid_up_to > 0 {
                // Incomplete multi-byte sequence at chunk end: trim back deterministically!
                let valid_slice = &candidate[..valid_up_to];
                let s = std::str::from_utf8(valid_slice)
                    .map_err(|e| MlaError::invalid(format!("invalid UTF-8: {}", e)))?;
                let actual_start = req_start + lead_skip as u64;
                let actual_end = actual_start + valid_up_to as u64;
                Ok((actual_start, actual_end, valid_slice.to_vec(), Some(s.to_string())))
            } else if err.error_len().is_none() && valid_up_to == 0 {
                if strict_utf8 {
                    return Err(MlaError::invalid(
                        "range ends inside a multi-byte UTF-8 character; widen range or use base64/bytes",
                    ));
                }
                Ok((req_start, req_end, raw, None))
            } else if strict_utf8 {
                Err(MlaError::invalid(format!(
                    "invalid UTF-8 byte sequence at offset {}: use base64 or bytes",
                    req_start + lead_skip as u64 + valid_up_to as u64
                )))
            } else {
                Ok((req_start, req_end, raw, None))
            }
        }
    }
}

pub fn tool_definitions() -> Vec<serde_json::Value> {
    vec![
        json!({"name":"mla_search","description":"Search for needle in source doc, or query semantic tag sets with mode='semantic_tags'","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"mode":{"type":"string","enum":["fulltext","semantic_tags"]},"needle_utf8":{"type":"string"},"needle_hex":{"type":"string"},"include_all":{"type":"array"},"include_any":{"type":"array"},"exclude":{"type":"array"},"bit_len":{"type":"integer"},"cursor":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1},"budget_bytes":{"type":"integer"}}}}),
        json!({"name":"mla_children","description":"List children of node","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"limit":{"type":"integer"}},"required":["sha"]}}),
        json!({"name":"mla_read","description":"Read byte or bit range from source doc. Separates resolution (RAW/R0..R3), view (pointerized/raw), and output_format (auto/utf8/base64/bytes). Explicit RAW with omitted output_format preserves bytes[] for backwards compatibility.","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"start":{"type":"integer"},"end":{"type":"integer"},"bit_start":{"type":"integer"},"bit_end":{"type":"integer"},"resolution":{"type":"string","enum":["R0","R1","R2","R3","RAW"]},"view":{"type":"string","enum":["pointerized","raw"],"description":"Requests pointerized Markdown when available (falls back cleanly to raw when not generated/unneeded), or explicit 'raw' original."},"output_format":{"type":"string","enum":["auto","utf8","base64","bytes"],"description":"Wire encoding: auto (strict UTF-8 text or base64 binary), utf8 (strict UTF-8 string with boundary adjustment), base64, or legacy bytes[]."}},"required":["sha"]}}),
        json!({"name":"mla_read_many","description":"Read multiple byte ranges with budget. Supports output_format (auto/utf8/base64/bytes; defaults to bytes for legacy compatibility).","inputSchema":{"type":"object","properties":{"sha":{"type":"string"},"memory_id":{"type":"string"},"scope_id":{"type":"string"},"ranges":{"type":"array"},"total_budget_bytes":{"type":"integer"},"output_format":{"type":"string","enum":["auto","utf8","base64","bytes"]}},"required":["sha","ranges","total_budget_bytes"]}}),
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

    let explicit_output_fmt = args.get("output_format").is_some_and(|v| !v.is_null());

    if view_arg == Some("pointerized") {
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
            let out_fmt = parse_output_format(&args, OutputFormat::Utf8)?;
            let ptr_bytes = ptr_md.as_bytes();
            let payload_sha = crate::source::sha256_hex(ptr_bytes);
            let mut obj = serde_json::Map::new();
            obj.insert("view".into(), json!("pointerized"));
            obj.insert("requested_view".into(), json!("pointerized"));
            obj.insert("effective_view".into(), json!("pointerized"));
            obj.insert("fallback_reason".into(), serde_json::Value::Null);
            obj.insert("sha".into(), json!(sha));
            obj.insert("scope_id".into(), json!(rec_scope));
            obj.insert("memory_id".into(), json!(rec_mem));
            obj.insert("byte_len".into(), json!(ptr_bytes.len()));
            obj.insert("media_integration".into(), json!(report));
            match out_fmt {
                OutputFormat::Bytes => {
                    obj.insert("output_format".into(), json!("bytes"));
                    obj.insert("bytes".into(), json!(ptr_bytes));
                }
                OutputFormat::Base64 => {
                    obj.insert("output_format".into(), json!("base64"));
                    obj.insert("content_base64".into(), json!(encode_base64(ptr_bytes)));
                }
                OutputFormat::Auto | OutputFormat::Utf8 => {
                    obj.insert("output_format".into(), json!("utf8"));
                    if explicit_output_fmt {
                        obj.insert("content_utf8".into(), json!(ptr_md));
                    } else {
                        obj.insert("payload_utf8".into(), json!(ptr_md));
                    }
                }
            }
            obj.insert("receipt".into(), json!({
                "sha": sha,
                "source_generation": resolved.as_ref().and_then(|r| r.source_generation.clone()),
                "byte_len": ptr_bytes.len(),
                "payload_sha256": payload_sha
            }));
            return Ok(serde_json::Value::Object(obj));
        }
        // Fallback cleanly to original doc (never bypassing auth, scope, forgotten, or corruption!).
        let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
        let total_len = doc.byte_len();
        let req_start = args.get("start").and_then(|v| v.as_u64()).unwrap_or(0);
        let req_end = args.get("end").and_then(|v| v.as_u64()).unwrap_or(total_len);
        let out_fmt = parse_output_format(&args, OutputFormat::Auto)?;
        let (actual_start, actual_end, slice, maybe_utf8, actual_fmt_str) = match out_fmt {
            OutputFormat::Bytes => {
                if req_end < req_start || req_end > total_len {
                    return Err(MlaError::invalid(format!("range {}..{} exceeds source byte_len {}", req_start, req_end, total_len)));
                }
                let b = doc.read_byte_range(ByteRange::new(req_start, req_end)?)?;
                (req_start, req_end, b, None, "bytes")
            }
            OutputFormat::Base64 => {
                if req_end < req_start || req_end > total_len {
                    return Err(MlaError::invalid(format!("range {}..{} exceeds source byte_len {}", req_start, req_end, total_len)));
                }
                let b = doc.read_byte_range(ByteRange::new(req_start, req_end)?)?;
                (req_start, req_end, b, None, "base64")
            }
            OutputFormat::Utf8 => {
                let (a_s, a_e, b, txt) = read_utf8_boundary_adjusted(&doc, req_start, req_end, total_len, true)?;
                (a_s, a_e, b, txt, "utf8")
            }
            OutputFormat::Auto => {
                let (a_s, a_e, b, txt) = read_utf8_boundary_adjusted(&doc, req_start, req_end, total_len, false)?;
                let fmt = if txt.is_some() { "utf8" } else { "base64" };
                (a_s, a_e, b, txt, fmt)
            }
        };
        let payload_sha = crate::source::sha256_hex(&slice);
        let partial = actual_end < total_len;
        let next_start = if partial { Some(actual_end) } else { None };
        let mut obj = serde_json::Map::new();
        obj.insert("view".into(), json!("raw"));
        obj.insert("requested_view".into(), json!("pointerized"));
        obj.insert("effective_view".into(), json!("raw"));
        obj.insert("fallback_reason".into(), json!("no_pointerized_artifact_no_embedded_media"));
        obj.insert("resolution".into(), json!("RAW"));
        obj.insert("output_format".into(), json!(actual_fmt_str));
        obj.insert("sha".into(), json!(sha));
        obj.insert("requested_start".into(), json!(req_start));
        obj.insert("requested_end".into(), json!(req_end));
        obj.insert("start".into(), json!(actual_start));
        obj.insert("end".into(), json!(actual_end));
        obj.insert("next_start".into(), json!(next_start));
        obj.insert("partial".into(), json!(partial));
        match actual_fmt_str {
            "utf8" => {
                obj.insert("content_utf8".into(), json!(maybe_utf8.unwrap_or_default()));
            }
            "base64" => {
                obj.insert("content_base64".into(), json!(encode_base64(&slice)));
            }
            _ => {
                obj.insert("bytes".into(), json!(slice));
            }
        }
        obj.insert("receipt".into(), json!({
            "sha": sha,
            "source_generation": doc.record().and_then(|r| r.source_generation.clone()),
            "byte_len": slice.len(),
            "payload_sha256": payload_sha
        }));
        return Ok(serde_json::Value::Object(obj));
    }

    // Default Markdown read returns pointerized body when no explicit raw view/resolution/output_format is requested.
    if view_arg.is_none() && resolution_arg.is_none() && !explicit_output_fmt {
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
                "requested_view": "pointerized",
                "effective_view": "pointerized",
                "fallback_reason": null,
                "output_format": "utf8",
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
        let is_bit_req = args.get("bit_start").and_then(|v| v.as_u64()).is_some()
            && args.get("bit_end").and_then(|v| v.as_u64()).is_some();
        let (byte_start, byte_end) = if is_bit_req {
            let bs = args.get("bit_start").and_then(|v| v.as_u64()).unwrap();
            let be = args.get("bit_end").and_then(|v| v.as_u64()).unwrap();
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
        let total_len = doc.byte_len();
        if byte_end < byte_start || byte_end > total_len {
            return Err(MlaError::invalid(format!(
                "range {}..{} exceeds source byte_len {}",
                byte_start, byte_end, total_len
            )));
        }
        // Preserve legacy bytes[] when explicit RAW/raw is called with omitted output_format.
        let default_fmt = if !is_bit_req && (resolution_arg == Some("RAW") || view_arg == Some("raw")) {
            OutputFormat::Bytes
        } else if is_bit_req {
            OutputFormat::Bytes
        } else {
            OutputFormat::Auto
        };
        let out_fmt = parse_output_format(&args, default_fmt)?;
        let (actual_start, actual_end, slice, maybe_utf8, actual_fmt_str) = match out_fmt {
            OutputFormat::Bytes => {
                let b = doc.read_byte_range(ByteRange::new(byte_start, byte_end)?)?;
                (byte_start, byte_end, b, None, "bytes")
            }
            OutputFormat::Base64 => {
                let b = doc.read_byte_range(ByteRange::new(byte_start, byte_end)?)?;
                (byte_start, byte_end, b, None, "base64")
            }
            OutputFormat::Utf8 => {
                let (a_s, a_e, b, txt) = read_utf8_boundary_adjusted(&doc, byte_start, byte_end, total_len, true)?;
                (a_s, a_e, b, txt, "utf8")
            }
            OutputFormat::Auto => {
                let (a_s, a_e, b, txt) = read_utf8_boundary_adjusted(&doc, byte_start, byte_end, total_len, false)?;
                let fmt = if txt.is_some() { "utf8" } else { "base64" };
                (a_s, a_e, b, txt, fmt)
            }
        };
        let payload_sha = crate::source::sha256_hex(&slice);
        let partial = actual_end < total_len;
        let next_start = if partial { Some(actual_end) } else { None };
        let mut obj = serde_json::Map::new();
        obj.insert("resolution".into(), json!("RAW"));
        obj.insert("requested_view".into(), json!(view_arg.unwrap_or("raw")));
        obj.insert("effective_view".into(), json!("raw"));
        obj.insert("fallback_reason".into(), serde_json::Value::Null);
        obj.insert("output_format".into(), json!(actual_fmt_str));
        obj.insert("requested_start".into(), json!(byte_start));
        obj.insert("requested_end".into(), json!(byte_end));
        obj.insert("start".into(), json!(actual_start));
        obj.insert("end".into(), json!(actual_end));
        obj.insert("next_start".into(), json!(next_start));
        obj.insert("partial".into(), json!(partial));
        match actual_fmt_str {
            "utf8" => {
                obj.insert("content_utf8".into(), json!(maybe_utf8.unwrap_or_default()));
            }
            "base64" => {
                obj.insert("content_base64".into(), json!(encode_base64(&slice)));
            }
            _ => {
                obj.insert("bytes".into(), json!(slice));
            }
        }
        obj.insert("receipt".into(), json!({
            "sha": sha,
            "source_generation": doc.record().and_then(|r| r.source_generation.clone()),
            "byte_len": slice.len(),
            "payload_sha256": payload_sha
        }));
        return Ok(serde_json::Value::Object(obj));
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
    let out_fmt = parse_output_format(&args, OutputFormat::Bytes)?;
    let doc = open_resolved_doc(store, sha, resolved.as_ref())?;
    let total_len = doc.byte_len();
    let mut used = 0usize;
    let mut results = Vec::new();
    let mut all_complete = true;

    for r in ranges {
        let start = r.get(0).and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("bad range"))?;
        let end = r.get(1).and_then(|v| v.as_u64()).ok_or_else(|| MlaError::invalid("bad range"))?;
        let len = end.saturating_sub(start) as usize;
        if used + len > total_budget_bytes {
            all_complete = false;
            results.push(json!({"requested_start": start, "requested_end": end, "start": start, "end": end, "status": "skipped_budget"}));
            continue;
        }
        let read_res = match out_fmt {
            OutputFormat::Bytes => doc.read_byte_range(ByteRange::new(start, end)?)
                .map(|b| (start, end, b, None, "bytes"))
                .map_err(MlaError::from),
            OutputFormat::Base64 => doc.read_byte_range(ByteRange::new(start, end)?)
                .map(|b| (start, end, b, None, "base64"))
                .map_err(MlaError::from),
            OutputFormat::Utf8 => read_utf8_boundary_adjusted(&doc, start, end, total_len, true)
                .map(|(a_s, a_e, b, txt)| (a_s, a_e, b, txt, "utf8")),
            OutputFormat::Auto => read_utf8_boundary_adjusted(&doc, start, end, total_len, false)
                .map(|(a_s, a_e, b, txt)| {
                    let fmt = if txt.is_some() { "utf8" } else { "base64" };
                    (a_s, a_e, b, txt, fmt)
                }),
        };
        match read_res {
            Ok((a_s, a_e, slice, maybe_utf8, actual_fmt)) => {
                used += slice.len();
                let payload_sha = crate::source::sha256_hex(&slice);
                let partial = a_e < total_len;
                let mut item = serde_json::Map::new();
                item.insert("requested_start".into(), json!(start));
                item.insert("requested_end".into(), json!(end));
                item.insert("start".into(), json!(a_s));
                item.insert("end".into(), json!(a_e));
                item.insert("next_start".into(), json!(if partial { Some(a_e) } else { None }));
                item.insert("partial".into(), json!(partial));
                item.insert("status".into(), json!("ok"));
                item.insert("output_format".into(), json!(actual_fmt));
                item.insert("byte_len".into(), json!(slice.len()));
                item.insert("payload_sha256".into(), json!(payload_sha));
                match actual_fmt {
                    "utf8" => {
                        item.insert("content_utf8".into(), json!(maybe_utf8.unwrap_or_default()));
                    }
                    "base64" => {
                        item.insert("content_base64".into(), json!(encode_base64(&slice)));
                    }
                    _ => {
                        item.insert("bytes".into(), json!(slice));
                    }
                }
                results.push(serde_json::Value::Object(item));
            }
            Err(e) => {
                all_complete = false;
                results.push(json!({"requested_start": start, "requested_end": end, "start": start, "end": end, "status": "error", "error": e.to_string()}));
            }
        }
    }
    Ok(json!({
        "status": if all_complete { "complete" } else { "partial" },
        "output_format": match out_fmt {
            OutputFormat::Auto => "auto",
            OutputFormat::Utf8 => "utf8",
            OutputFormat::Base64 => "base64",
            OutputFormat::Bytes => "bytes",
        },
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

