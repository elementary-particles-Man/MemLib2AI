use memlib2ai_core::media::{
    load_media_manifest, ExternalCliEncoder, HostUnavailableEncoder, MediaCodec, MediaJobQueue,
    MediaJobState, MediaKind,
};
use memlib2ai_core::media_integration::{
    extract_data_uris, load_pointerized_markdown_for, process_markdown_media,
    reconstruct_markdown_from_pointerized, resolve_media_pointer, resolve_media_pointer_raw,
    scan_existing_markdown_binaries, MediaPointer,
};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, ByteRange, SourceStore};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "mla_media_int_001_{}_{}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn b64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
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
}

fn auth_all(scope: &str) -> AuthContext {
    AuthContext {
        subject: "test-admin".to_string(),
        permissions: vec![
            PermissionClass::Read,
            PermissionClass::Register,
            PermissionClass::OwnerAdmin,
        ],
        allowed_scopes: vec![scope.to_string()],
    }
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = fs::read_dir(path) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                total += dir_size(&p);
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn generate_real_fixtures(dir: &Path) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    // 1. Real PNG image (gradient 320x240 so AVIF compresses well)
    let img_path = dir.join("sample.png");
    let st = Command::new("magick")
        .args(["-size", "320x240", "gradient:blue-gold", img_path.to_str().unwrap()])
        .status()
        .expect("magick required");
    assert!(st.success(), "magick image generation failed");
    let img_bytes = fs::read(&img_path).unwrap();

    // 2. Real PDF generated with gs from PostScript (contains searchable text)
    let ps_path = dir.join("sample.ps");
    let pdf_path = dir.join("sample.pdf");
    let ps = b"%!PS-Adobe-3.0\n/Helvetica findfont 18 scalefont setfont\n72 720 moveto (MLA Media Integration PDF Acceptance Test) show\n72 690 moveto (Searchable text preserved after optimize.) show\nshowpage\n";
    fs::write(&ps_path, ps).unwrap();
    let st = Command::new("gs")
        .args([
            "-q",
            "-dNOPAUSE",
            "-dBATCH",
            "-sDEVICE=pdfwrite",
            &format!("-sOutputFile={}", pdf_path.display()),
            ps_path.to_str().unwrap(),
        ])
        .status()
        .expect("gs required");
    assert!(st.success(), "gs pdf generation failed");
    let pdf_bytes = fs::read(&pdf_path).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    // 3. Real MP4 video (1s testsrc 160x120)
    let vid_path = dir.join("sample.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-loglevel", "error",
            "-f", "lavfi", "-i", "testsrc=duration=1:size=160x120:rate=10",
            "-c:v", "mpeg4", "-pix_fmt", "yuv420p",
            vid_path.to_str().unwrap(),
        ])
        .status()
        .expect("ffmpeg required");
    assert!(st.success(), "ffmpeg video generation failed");
    let vid_bytes = fs::read(&vid_path).unwrap();

    // 4. Real WAV audio (1s 440Hz sine)
    let aud_path = dir.join("sample.wav");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-loglevel", "error",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
            aud_path.to_str().unwrap(),
        ])
        .status()
        .expect("ffmpeg required");
    assert!(st.success(), "ffmpeg audio generation failed");
    let aud_bytes = fs::read(&aud_path).unwrap();

    (img_bytes, pdf_bytes, vid_bytes, aud_bytes)
}

#[test]
fn markdown_extraction_skips_code_and_external_urls() {
    let tiny_png = b"\x89PNG\r\n\x1a\nfake";
    let b64 = b64_encode(tiny_png);
    let md = format!(
        "# Title\n\n\
         ![real](data:image/png;base64,{b64})\n\n\
         ![external](https://example.com/pic.png)\n\n\
         Inline code: `data:image/png;base64,{b64}`\n\n\
         ```md\n\
         ![code-example](data:image/png;base64,{b64})\n\
         ```\n\n\
         <img src=\"data:image/png;base64,{b64}\" alt=\"html-img\">\n"
    );
    let extracted = extract_data_uris(&md);
    // Only the markdown image and the HTML img should be extracted (2 total).
    assert_eq!(extracted.len(), 2);
    assert_eq!(extracted[0].bytes, tiny_png);
    assert_eq!(extracted[1].bytes, tiny_png);
    assert_eq!(extracted[0].media_kind, MediaKind::GeneralImage);
}

#[test]
fn full_real_media_pipeline_register_compress_resolve_and_metrics() {
    let tmp = make_temp("full_pipeline");
    let fix = make_temp("fixtures");
    let (img, pdf, vid, aud) = generate_real_fixtures(&fix.0);

    let md = format!(
        "# 会話ログ\n\n\
         ## ユーザー\n\
         画像を添付します。\n\n\
         ![グラデーション](data:image/png;base64,{})\n\n\
         重複画像テスト:\n\
         <img src=\"data:image/png;base64,{}\" alt=\"dup\">\n\n\
         PDF証跡:\n\
         [仕様書](data:application/pdf;base64,{})\n\n\
         動画:\n\
         <video src=\"data:video/mp4;base64,{}\"></video>\n\n\
         音声:\n\
         <audio src=\"data:audio/wav;base64,{}\"></audio>\n\n\
         外部URL（非抽出）: ![ext](https://example.com/no-body.png)\n\n\
         コード例（非抽出）:\n\
         ```text\n\
         data:image/png;base64,{}\n\
         ```\n",
        b64_encode(&img),
        b64_encode(&img),
        b64_encode(&pdf),
        b64_encode(&vid),
        b64_encode(&aud),
        b64_encode(&img),
    );

    let store = SourceStore::open(&tmp.0);
    let auth = auth_all("media-test");

    let reg_start = Instant::now();
    let resp = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "chat/full_media.md",
            "content_utf8": md,
            "scope_id": "media-test",
            "memory_id": "chat-full-001",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let reg_elapsed = reg_start.elapsed();

    let md_sha = resp["source_sha256"].as_str().unwrap().to_string();
    let mi = &resp["media_integration"];
    assert_eq!(mi["extracted_count"].as_u64().unwrap(), 5);
    let pointers: Vec<String> = mi["pointers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    // Duplicate image must yield the exact same logical pointer!
    assert_eq!(pointers[0], pointers[1]);

    // Original RAW read contract is 100% preserved.
    let raw_resp = dispatch_tool(
        &store,
        &auth,
        "mla_read",
        json!({
            "sha": md_sha,
            "scope_id": "media-test",
            "memory_id": "chat-full-001",
            "resolution": "RAW",
            "start": 0,
            "end": md.len()
        }),
    )
    .unwrap();
    let raw_bytes: Vec<u8> = raw_resp["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(raw_bytes, md.as_bytes());

    // FC01: Default mla_read (no view, no resolution) returns pointerized body automatically!
    let ptr_resp = dispatch_tool(
        &store,
        &auth,
        "mla_read",
        json!({
            "sha": md_sha,
            "scope_id": "media-test",
            "memory_id": "chat-full-001"
        }),
    )
    .unwrap();
    assert_eq!(ptr_resp["view"], "pointerized");
    let ptr_md = ptr_resp["payload_utf8"].as_str().unwrap().to_string();
    assert!(ptr_md.contains("# 会話ログ"));
    assert!(ptr_md.contains("## ユーザー"));
    assert!(ptr_md.contains("https://example.com/no-body.png"));
    assert!(ptr_md.contains("```text"));
    assert!(ptr_md.contains(&pointers[0]));
    assert!(ptr_md.contains(&pointers[2]));
    assert!(ptr_md.contains(&pointers[3]));
    assert!(ptr_md.contains(&pointers[4]));
    assert!(ptr_md.len() < md.len() / 5);

    // FC01: mla_search searches pointerized MD, so Base64 payload bytes do NOT match!
    let img_b64_slice = &b64_encode(&img)[..32];
    let search_b64 = dispatch_tool(
        &store,
        &auth,
        "mla_search",
        json!({
            "sha": md_sha,
            "scope_id": "media-test",
            "memory_id": "chat-full-001",
            "needle_utf8": img_b64_slice
        }),
    )
    .unwrap();
    // Only the code-block example line can appear (1 match), never the separated image embeds!
    assert_eq!(search_b64["matches"].as_array().unwrap().len(), 1);

    // Run real async compression jobs via ExternalCliEncoder.
    let queue = MediaJobQueue::open(store.root());
    let encoder = ExternalCliEncoder;
    let comp_start = Instant::now();
    let mut completed_jobs = 0usize;
    while let Some(next) = queue.list().unwrap().into_iter().find(|j| j.state == MediaJobState::Pending) {
        let input_path = fix.0.join(match next.media_kind {
            MediaKind::GeneralImage => "sample.png",
            MediaKind::Pdf => "sample.pdf",
            MediaKind::Video => "sample.mp4",
            MediaKind::Audio => "sample.wav",
            _ => "sample.png",
        });
        let done = queue.run_one_and_update_manifest(&input_path, &encoder).unwrap().unwrap();
        assert_eq!(done.state, MediaJobState::Completed, "job failed: {:?}", done.last_error);
        let manifest = load_media_manifest(store.root(), &done.input_sha256).unwrap();
        // Verify PDF stays readable after optimization/passthrough
        if next.media_kind == MediaKind::Pdf {
            let ext = if manifest.codec == MediaCodec::PdfOptimize { "pdf" } else { "bin" };
            let out_p = store.root().join("representations").join(&done.input_sha256).join(format!("payload.{ext}"));
            let out_b = fs::read(&out_p).unwrap();
            assert!(out_b.starts_with(b"%PDF-"), "PDF output must remain a valid PDF");
        }
        eprintln!(
            "JOB {:?} {:?}->{:?}: {} -> {} bytes (ratio={:.3})",
            next.media_kind,
            manifest.policy,
            manifest.codec,
            manifest.input_size_bytes,
            manifest.stored_size_bytes,
            manifest.compression_ratio()
        );
        completed_jobs += 1;
    }
    let comp_elapsed = comp_start.elapsed();
    assert_eq!(completed_jobs, 4, "img(deduped=1), pdf, vid, aud should enqueue 4 unique jobs");

    // FC04: Pointer identity is completely unchanged after async compression!
    let ptr_md_after = load_pointerized_markdown_for(
        store.root(),
        "media-test",
        Some("chat-full-001"),
        &md_sha,
    )
    .unwrap();
    assert_eq!(ptr_md, ptr_md_after);

    // FC02: Verify retain_original follows PreservationPolicy (lossy=false, lossless=true)!
    let img_manifest = load_media_manifest(store.root(), &sha256_hex(&img)).unwrap();
    let pdf_manifest = load_media_manifest(store.root(), &sha256_hex(&pdf)).unwrap();
    assert!(!img_manifest.original_retained, "GeneralImage (LossyAllowed) must not force retain_original");
    assert!(pdf_manifest.original_retained, "Pdf (LosslessRequired) must retain_original");

    // FC04: resolve_media_pointer returns the ACTUAL COMPRESSED AVIF bytes (smaller than PNG)!
    let (parsed_ptr, m_opt, retrieved_img) = resolve_media_pointer(&store, &auth, &pointers[0]).unwrap();
    assert_eq!(parsed_ptr.sha256, sha256_hex(&img));
    assert_eq!(m_opt.unwrap().codec, MediaCodec::Avif);
    assert!(retrieved_img.len() < img.len(), "expected compressed AVIF bytes, got {} vs {}", retrieved_img.len(), img.len());

    // Explicit raw retrieval still returns exact original PNG bytes when retained in store.
    let (_, _, retrieved_img_raw) = resolve_media_pointer_raw(&store, &auth, &pointers[0]).unwrap();
    assert_eq!(retrieved_img_raw, img);

    let (_, _, retrieved_pdf) = resolve_media_pointer(&store, &auth, &pointers[2]).unwrap();
    assert_eq!(retrieved_pdf, pdf);

    // FC02: Reconstruct original MD bit-for-bit from pointerized MD + restoration metadata + binaries!
    let reconstructed = reconstruct_markdown_from_pointerized(
        &store,
        &auth,
        "media-test",
        Some("chat-full-001"),
        &md_sha,
    )
    .unwrap();
    assert_eq!(sha256_hex(&reconstructed), md_sha);

    // Authorization check: wrong scope is rejected.
    let bad_auth = auth_all("other-scope");
    assert!(resolve_media_pointer(&store, &bad_auth, &pointers[0]).is_err());

    // Forget contract check: forgotten binary cannot be retrieved via pointer.
    store.forget_memory("media-test", &parsed_ptr.memory_id, "test-admin").unwrap();
    assert!(resolve_media_pointer(&store, &auth, &pointers[0]).is_err());

    // Existing MD scanner finds all 5 embedded binaries without mutating original.
    let scanned = scan_existing_markdown_binaries(&store, &md_sha, "media-test", Some("chat-full-001")).unwrap();
    assert_eq!(scanned.len(), 5);

    let total_store_bytes = dir_size(store.root());
    eprintln!(
        "METRICS: input_md={}B pointerized_md={}B total_store={}B reg_ms={:.2} comp_ms={:.2}",
        md.len(),
        ptr_md.len(),
        total_store_bytes,
        reg_elapsed.as_secs_f64() * 1000.0,
        comp_elapsed.as_secs_f64() * 1000.0
    );
}

#[test]
fn large_ingest_chunk_commit_triggers_media_integration_and_failure_keeps_original() {
    let tmp = make_temp("large_ingest");
    let store = SourceStore::open(&tmp.0);
    let auth = auth_all("chunk-scope");
    let tiny = b"\x89PNG\r\n\x1a\nchunked-png-bytes";
    let md = format!("# Chunked\n\n![c](data:image/png;base64,{})\n", b64_encode(tiny));
    let md_bytes = md.as_bytes();
    let md_sha = sha256_hex(md_bytes);

    let begin = dispatch_tool(
        &store,
        &auth,
        "mla_register_begin",
        json!({
            "path": "chat/chunked.md",
            "total_bytes": md_bytes.len(),
            "expected_sha256": md_sha,
            "scope_id": "chunk-scope",
            "memory_id": "chunk-md-001"
        }),
    )
    .unwrap();
    let upload_id = begin["upload_id"].as_str().unwrap();

    dispatch_tool(
        &store,
        &auth,
        "mla_register_chunk",
        json!({
            "upload_id": upload_id,
            "chunk_index": 0,
            "content_base64": b64_encode(md_bytes)
        }),
    )
    .unwrap();

    let commit = dispatch_tool(
        &store,
        &auth,
        "mla_register_commit",
        json!({ "upload_id": upload_id }),
    )
    .unwrap();
    assert_eq!(commit["status"], "committed");
    assert_eq!(commit["media_integration"]["extracted_count"], 1);
    let ptr_uri = commit["media_integration"]["pointers"][0].as_str().unwrap();
    assert!(MediaPointer::parse(ptr_uri).is_some());

    // Simulate encoder failure -> job Failed, original & pointer remain intact!
    let dummy_in = tmp.0.join("dummy.png");
    fs::write(&dummy_in, tiny).unwrap();
    let queue = MediaJobQueue::open(store.root());
    let failed = queue
        .run_one_and_update_manifest(&dummy_in, &HostUnavailableEncoder)
        .unwrap()
        .unwrap();
    assert_eq!(failed.state, MediaJobState::Failed);

    let (_, _, bytes_after_fail) = resolve_media_pointer(&store, &auth, ptr_uri).unwrap();
    assert_eq!(bytes_after_fail, tiny);
    let _ = process_markdown_media(&store, &md_sha, md_bytes, "chunk-scope", Some("chunk-md-001")).unwrap();
    let doc = store.source(&md_sha).unwrap();
    assert_eq!(doc.read_byte_range(ByteRange::new(0, doc.byte_len()).unwrap()).unwrap(), md_bytes);
}

#[test]
fn fc03_logical_representation_isolation_across_scopes_and_memories() {
    let tmp = make_temp("fc03_isolation");
    let store = SourceStore::open(&tmp.0);
    let tiny = b"\x89PNG\r\n\x1a\niso-png";
    let md = format!("# Shared\n\n![img](data:image/png;base64,{})\n", b64_encode(tiny));
    let auth_a = auth_all("scope-a");
    let auth_b = auth_all("scope-b");

    // Register identical MD in scope-a (two distinct memories) and scope-b.
    let r_a1 = dispatch_tool(&store, &auth_a, "mla_register", json!({
        "path": "a/doc1.md", "content_utf8": md, "scope_id": "scope-a", "memory_id": "mem-1", "storage_mode": "chunk_pool"
    })).unwrap();
    let r_a2 = dispatch_tool(&store, &auth_a, "mla_register", json!({
        "path": "a/doc2.md", "content_utf8": md, "scope_id": "scope-a", "memory_id": "mem-2", "storage_mode": "chunk_pool"
    })).unwrap();
    let r_b = dispatch_tool(&store, &auth_b, "mla_register", json!({
        "path": "b/doc1.md", "content_utf8": md, "scope_id": "scope-b", "memory_id": "mem-b", "storage_mode": "chunk_pool"
    })).unwrap();

    let sha = r_a1["source_sha256"].as_str().unwrap();
    assert_eq!(sha, r_a2["source_sha256"].as_str().unwrap());
    assert_eq!(sha, r_b["source_sha256"].as_str().unwrap());

    let ptr_a = r_a1["media_integration"]["pointers"][0].as_str().unwrap().to_string();
    let ptr_b = r_b["media_integration"]["pointers"][0].as_str().unwrap().to_string();
    assert!(ptr_a.contains("mla://media/scope-a/"));
    assert!(ptr_b.contains("mla://media/scope-b/"));
    assert_ne!(ptr_a, ptr_b);

    // Cross-scope pointer resolution MUST be rejected.
    assert!(resolve_media_pointer(&store, &auth_b, &ptr_a).is_err());
    assert!(resolve_media_pointer(&store, &auth_a, &ptr_b).is_err());

    // Forget mem-1 in scope-a; mem-2 (same scope, same SHA) and mem-b (other scope) stay readable!
    store.forget_memory("scope-a", "mem-1", "test-admin").unwrap();
    assert!(dispatch_tool(&store, &auth_a, "mla_read", json!({
        "sha": sha, "scope_id": "scope-a", "memory_id": "mem-1"
    })).is_err());
    let read_a2 = dispatch_tool(&store, &auth_a, "mla_read", json!({
        "sha": sha, "scope_id": "scope-a", "memory_id": "mem-2"
    })).unwrap();
    assert_eq!(read_a2["view"], "pointerized");
    let read_b = dispatch_tool(&store, &auth_b, "mla_read", json!({
        "sha": sha, "scope_id": "scope-b", "memory_id": "mem-b"
    })).unwrap();
    assert_eq!(read_b["view"], "pointerized");
    assert!(read_b["payload_utf8"].as_str().unwrap().contains(&ptr_b));
}
