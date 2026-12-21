use memlib2ai_core::media::{
    classify_media, default_policy_for, index_video_derivatives, is_already_compressed,
    load_media_manifest, save_media_manifest, select_immediate_codec, ConversionParams,
    DerivedRepresentation, ExactOriginalStatus, HostUnavailableEncoder, MediaCodec, MediaJob,
    MediaJobQueue, MediaJobState, MediaKind, MediaManifest, PreservationPolicy, VideoDerivedKind,
};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceError, SourceStore};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Arc;
use std::thread;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mla_refine003_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn full_auth() -> AuthContext {
    AuthContext {
        subject: "refine003".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["*".into()],
    }
}

#[test]
fn idx_rebuilds_when_missing_or_corrupt_and_ignores_stray_tmp() {
    let dir = temp_dir("idx_rebuild");
    let store = SourceStore::open(&dir);
    let auth = full_auth();

    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "notes/a.md", "content_utf8": "alpha content for idx" }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();
    let idx_path = dir.join("catalog/sources.idx");

    // 1. Delete sources.idx -> lookup rebuilds cleanly
    let _ = fs::remove_file(&idx_path);
    let stray_idx = dir.join("catalog/.sources.idx.tmp-999-0");
    let stray_orig = dir.join("sources").join(sha).join(".original.tmp-999-0");
    fs::write(&stray_idx, b"GARBAGE").unwrap();
    fs::write(&stray_orig, b"GARBAGE").unwrap();
    let doc = store.source(sha).unwrap();
    assert_eq!(doc.expected_sha256(), sha);
    assert!(doc.path().file_name().and_then(|n| n.to_str()) == Some("original.md"));
    assert!(idx_path.is_file(), "sources.idx should be rebuilt");

    // 2. Corrupt sources.idx (bad magic / truncated) -> lookup still succeeds
    fs::write(&idx_path, b"BADMAGIC123").unwrap();
    let store2 = SourceStore::open(&dir);
    let doc2 = store2.source(sha).unwrap();
    assert_eq!(doc2.expected_sha256(), sha);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn idx_handles_external_append_and_multiple_store_handles() {
    let dir = temp_dir("idx_external_append");
    let store_a = SourceStore::open(&dir);
    let store_b = SourceStore::open(&dir);
    let auth = full_auth();

    let r1 = dispatch_tool(
        &store_a,
        &auth,
        "mla_register",
        json!({ "path": "notes/one.md", "content_utf8": "first record" }),
    )
    .unwrap();
    let sha1 = r1["source_sha256"].as_str().unwrap();
    assert!(store_b.source(sha1).is_ok());

    // Simulate an external process appending a second record directly to sources.jsonl
    let body2 = b"second external record";
    let sha2 = sha256_hex(body2);
    let src_dir2 = dir.join("sources").join(&sha2);
    fs::create_dir_all(&src_dir2).unwrap();
    fs::write(src_dir2.join("original.md"), body2).unwrap();
    let catalog = dir.join("catalog/sources.jsonl");
    let ext_rec = json!({
        "source_id": sha2,
        "source_sha256": sha2,
        "source_generation": format!("original:{sha2}:{}", body2.len() * 8),
        "relative_path": "notes/two.md",
        "size_bytes": body2.len()
    });
    let mut f = OpenOptions::new().append(true).open(&catalog).unwrap();
    writeln!(f, "{ext_rec}").unwrap();
    f.sync_all().unwrap();

    // Cached store_a must detect the tail growth and find sha2.
    assert_eq!(store_a.source(&sha2).unwrap().byte_len(), body2.len() as u64);
    assert_eq!(store_b.source(&sha2).unwrap().byte_len(), body2.len() as u64);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn idx_forget_and_concurrent_ops_stay_consistent() {
    let dir = temp_dir("idx_forget_conc");
    let store = Arc::new(SourceStore::open(&dir));
    let auth = full_auth();

    let victim = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "notes/victim.md", "content_utf8": "forget me cleanly" }),
    )
    .unwrap();
    let victim_sha = victim["source_sha256"].as_str().unwrap().to_string();
    // Ensure index is populated
    let _ = store.source(&victim_sha).unwrap();

    let s1 = Arc::clone(&store);
    let vsha = victim_sha.clone();
    let t_forget = thread::spawn(move || s1.forget_source(&vsha, &[]));

    let s2 = Arc::clone(&store);
    let t_write = thread::spawn(move || {
        let a = full_auth();
        for i in 0..8 {
            dispatch_tool(
                &s2,
                &a,
                "mla_register",
                json!({ "path": format!("notes/n{i}.md"), "content_utf8": format!("body {i}") }),
            )
            .unwrap();
        }
    });

    let s3 = Arc::clone(&store);
    let t_read = thread::spawn(move || {
        for _ in 0..16 {
            let _ = s3.list_records().unwrap();
        }
    });

    t_forget.join().unwrap().unwrap();
    t_write.join().unwrap();
    t_read.join().unwrap();

    assert!(matches!(
        store.source(&victim_sha),
        Err(SourceError::SourceForgotten(_))
    ));
    assert_eq!(store.list_records().unwrap().len(), 9);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn media_policies_contracts_and_already_compressed_detection() {
    assert_eq!(default_policy_for(MediaKind::TextOrCode), PreservationPolicy::LosslessRequired);
    assert_eq!(default_policy_for(MediaKind::StructuredData), PreservationPolicy::LosslessRequired);
    assert_eq!(default_policy_for(MediaKind::EvidenceOrDiagramImage), PreservationPolicy::LosslessRequired);
    assert_eq!(default_policy_for(MediaKind::GeneralImage), PreservationPolicy::LossyAllowed);
    assert_eq!(default_policy_for(MediaKind::Video), PreservationPolicy::LossyAllowed);
    assert_eq!(default_policy_for(MediaKind::Audio), PreservationPolicy::LossyAllowed);

    let (codec, params) = ConversionParams::for_policy(MediaKind::GeneralImage, PreservationPolicy::LossyAllowed);
    assert_eq!(codec, MediaCodec::Avif);
    assert_eq!(params.quality, Some(90));

    let (vcodec, _) = ConversionParams::for_policy(MediaKind::Video, PreservationPolicy::LossyAllowed);
    assert_eq!(vcodec, MediaCodec::Av1);
    let (acodec, _) = ConversionParams::for_policy(MediaKind::Audio, PreservationPolicy::LossyAllowed);
    assert_eq!(acodec, MediaCodec::Opus);

    assert_eq!(classify_media("photo.jpg", &[]), MediaKind::GeneralImage);
    assert!(is_already_compressed("x.bin", &[0xFF, 0xD8, 0xFF, 0xE0]));
    assert!(is_already_compressed("x.bin", b"\x00\x00\x00\x18ftypavif"));
    assert!(is_already_compressed("x.bin", &[0x28, 0xB5, 0x2F, 0xFD]));
    assert_eq!(
        select_immediate_codec(MediaKind::Video, PreservationPolicy::LossyAllowed, "clip.mp4", b"\x00\x00\x00\x18ftypmp42"),
        MediaCodec::Passthrough
    );
    assert_eq!(
        select_immediate_codec(MediaKind::TextOrCode, PreservationPolicy::LosslessRequired, "a.rs", b"fn main(){}"),
        MediaCodec::Zstd
    );

    // Lossy-only manifest must NEVER report VerifiedExact
    let lossy_manifest = MediaManifest {
        input_sha256: sha256_hex(b"orig"),
        stored_sha256: sha256_hex(b"avif-bytes"),
        media_kind: MediaKind::GeneralImage,
        policy: PreservationPolicy::LossyAllowed,
        codec: MediaCodec::Avif,
        lossless: false,
        original_retained: false,
        conversion_params: params,
        input_size_bytes: 4,
        stored_size_bytes: 10,
        transformation_reason: Some("general photo AVIF q90".into()),
        derived: vec![],
    };
    assert_eq!(lossy_manifest.verify_exact_original(Some(b"avif-bytes")), ExactOriginalStatus::Unavailable);
    assert_eq!(lossy_manifest.verify_exact_original(None), ExactOriginalStatus::Unavailable);

    // Lossless manifest verifies exact match and detects tampering
    let lossless_manifest = MediaManifest {
        input_sha256: sha256_hex(b"orig"),
        stored_sha256: sha256_hex(b"orig"),
        media_kind: MediaKind::EvidenceOrDiagramImage,
        policy: PreservationPolicy::LosslessRequired,
        codec: MediaCodec::Zstd,
        lossless: true,
        original_retained: true,
        conversion_params: ConversionParams::for_policy(MediaKind::EvidenceOrDiagramImage, PreservationPolicy::LosslessRequired).1,
        input_size_bytes: 4,
        stored_size_bytes: 4,
        transformation_reason: None,
        derived: vec![],
    };
    assert_eq!(lossless_manifest.verify_exact_original(Some(b"orig")), ExactOriginalStatus::VerifiedExact);
    assert_eq!(lossless_manifest.verify_exact_original(Some(b"tampered")), ExactOriginalStatus::HashMismatch);
}

#[test]
fn media_job_queue_recovers_crash_and_preserves_input_on_encoder_failure() {
    let dir = temp_dir("media_queue");
    let input_path = dir.join("input.jpg");
    fs::write(&input_path, b"\xFF\xD8\xFF\xE0fake-jpeg-bytes").unwrap();
    let sha = sha256_hex(b"\xFF\xD8\xFF\xE0fake-jpeg-bytes");

    let q = MediaJobQueue::open(&dir);
    let (codec, params) = ConversionParams::for_policy(MediaKind::GeneralImage, PreservationPolicy::LossyAllowed);
    q.enqueue(MediaJob {
        job_id: "job-1".into(),
        input_sha256: sha.clone(),
        media_kind: MediaKind::GeneralImage,
        policy: PreservationPolicy::LossyAllowed,
        target_codec: codec,
        params,
        retain_original: true,
        state: MediaJobState::Pending,
        attempts: 0,
        last_error: None,
        output_sha256: None,
        worker_id: None,
        heartbeat_epoch_secs: None,
        lease_epoch: 0,
    })
    .unwrap();

    // Simulate crash while Running
    let claimed = q.claim_next_pending().unwrap().unwrap();
    assert_eq!(claimed.state, MediaJobState::Running);
    assert_eq!(q.recover_interrupted().unwrap(), 1);
    assert_eq!(q.list().unwrap()[0].state, MediaJobState::Pending);

    // Run with unavailable host encoder -> Failed, input file untouched
    let res = q.run_one(&input_path, &dir.join("out"), &HostUnavailableEncoder).unwrap().unwrap();
    assert_eq!(res.state, MediaJobState::Failed);
    assert!(res.last_error.unwrap().contains("unavailable"));
    assert!(input_path.is_file(), "sole input file MUST NOT be deleted on failure");

    // Video structural index + AI-generated transcript metadata round-trip
    let manifest = MediaManifest {
        input_sha256: sha.clone(),
        stored_sha256: sha.clone(),
        media_kind: MediaKind::Video,
        policy: PreservationPolicy::LossyAllowed,
        codec: MediaCodec::Passthrough,
        lossless: true,
        original_retained: true,
        conversion_params: ConversionParams::for_policy(MediaKind::Video, PreservationPolicy::Passthrough).1,
        input_size_bytes: 19,
        stored_size_bytes: 19,
        transformation_reason: Some("write-first passthrough".into()),
        derived: vec![
            DerivedRepresentation {
                kind: VideoDerivedKind::SceneChanges,
                relative_path: VideoDerivedKind::SceneChanges.filename().into(),
                stored_sha256: sha256_hex(b"scenes"),
                codec: MediaCodec::JsonIndex,
                lossless: true,
                size_bytes: 6,
                is_ai_generated: false,
                producer: "mla-scene-detector".into(),
                generation_id: "gen-1".into(),
            },
            DerivedRepresentation {
                kind: VideoDerivedKind::TimedTranscript,
                relative_path: VideoDerivedKind::TimedTranscript.filename().into(),
                stored_sha256: sha256_hex(b"transcript"),
                codec: MediaCodec::JsonIndex,
                lossless: true,
                size_bytes: 10,
                is_ai_generated: true,
                producer: "external-asr".into(),
                generation_id: "gen-1".into(),
            },
        ],
    };
    save_media_manifest(&dir, &manifest).unwrap();
    let loaded = load_media_manifest(&dir, &sha).unwrap();
    let idx = index_video_derivatives(&loaded);
    assert_eq!(idx[&VideoDerivedKind::TimedTranscript].is_ai_generated, true);
    assert_eq!(idx[&VideoDerivedKind::SceneChanges].is_ai_generated, false);

    let _ = fs::remove_dir_all(&dir);
}
