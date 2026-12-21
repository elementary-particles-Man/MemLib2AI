use memlib2ai_core::media::{
    is_already_compressed, load_media_manifest, select_immediate_codec, ConversionParams,
    MediaCodec, MediaEncoder, MediaError, MediaJob, MediaJobQueue, MediaJobState, MediaKind,
    PreservationPolicy,
};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mla_acc_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn dir_size(path: &Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    let mut total = 0u64;
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            total += dir_size(&entry.path());
        } else {
            total += meta.len();
        }
    }
    total
}

struct SlowShrinkingEncoder {
    sleep: Duration,
}

impl MediaEncoder for SlowShrinkingEncoder {
    fn supports(&self, _codec: MediaCodec) -> bool {
        true
    }
    fn encode(
        &self,
        _input: &Path,
        output: &Path,
        _codec: MediaCodec,
        _params: &ConversionParams,
    ) -> Result<String, MediaError> {
        std::thread::sleep(self.sleep);
        let payload = b"tiny-encoded";
        fs::write(output, payload)?;
        Ok(sha256_hex(payload))
    }
}

struct ExpandingEncoder;

impl MediaEncoder for ExpandingEncoder {
    fn supports(&self, _codec: MediaCodec) -> bool {
        true
    }
    fn encode(
        &self,
        input: &Path,
        output: &Path,
        _codec: MediaCodec,
        _params: &ConversionParams,
    ) -> Result<String, MediaError> {
        let mut bytes = fs::read(input)?;
        bytes.extend_from_slice(&vec![0xAA; 256]);
        fs::write(output, &bytes)?;
        Ok(sha256_hex(&bytes))
    }
}

#[test]
fn long_encode_maintains_worker_lease_and_heartbeat() {
    let root = temp_dir("hb_lease");
    let input = root.join("input.bin");
    let input_bytes = vec![42u8; 1024];
    fs::write(&input, &input_bytes).unwrap();
    let sha = sha256_hex(&input_bytes);

    let q = MediaJobQueue::open(&root);
    q.enqueue(MediaJob {
        job_id: "job-hb-1".into(),
        input_sha256: sha.clone(),
        media_kind: MediaKind::GeneralImage,
        policy: PreservationPolicy::LossyAllowed,
        target_codec: MediaCodec::Avif,
        params: ConversionParams::for_policy(MediaKind::GeneralImage, PreservationPolicy::LossyAllowed).1,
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

    let done = q
        .run_one_and_update_manifest_with_lease(
            &input,
            &SlowShrinkingEncoder {
                sleep: Duration::from_millis(1200),
            },
            "worker-alpha",
            Duration::from_millis(150),
        )
        .unwrap()
        .unwrap();

    assert_eq!(done.state, MediaJobState::Completed);
    assert_eq!(done.worker_id.as_deref(), Some("worker-alpha"));
    assert!(done.lease_epoch >= 1);
    assert!(done.heartbeat_epoch_secs.is_some());

    let manifest = load_media_manifest(&root, &sha).unwrap();
    assert_eq!(manifest.codec, MediaCodec::Avif);
    assert!(manifest.stored_size_bytes < manifest.input_size_bytes);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stale_worker_cannot_overwrite_reclaimed_job_or_manifest() {
    let root = temp_dir("stale_fence");
    let q = MediaJobQueue::open(&root);
    let sha = sha256_hex(b"sample");

    q.enqueue(MediaJob {
        job_id: "job-fence-1".into(),
        input_sha256: sha.clone(),
        media_kind: MediaKind::GeneralImage,
        policy: PreservationPolicy::LossyAllowed,
        target_codec: MediaCodec::Avif,
        params: ConversionParams::for_policy(MediaKind::GeneralImage, PreservationPolicy::LossyAllowed).1,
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

    let job_a = q.claim_next_pending_for_worker("worker-a").unwrap().unwrap();
    assert_eq!(job_a.lease_epoch, 1);

    // Lease expires and gets recovered
    let recovered = q.recover_interrupted().unwrap();
    assert_eq!(recovered, 1);

    // Worker B reclaims with incremented fencing epoch
    let job_b = q.claim_next_pending_for_worker("worker-b").unwrap().unwrap();
    assert_eq!(job_b.lease_epoch, 2);
    assert_eq!(job_b.worker_id.as_deref(), Some("worker-b"));

    // Stale Worker A attempts to heartbeat, complete, or fail -> all MUST be rejected
    assert!(matches!(
        q.heartbeat_fenced(&job_a.job_id, "worker-a", job_a.lease_epoch),
        Err(MediaError::StaleLease(_))
    ));
    assert!(matches!(
        q.mark_completed_fenced(&job_a.job_id, "worker-a", job_a.lease_epoch, "stale-sha".into()),
        Err(MediaError::StaleLease(_))
    ));
    assert!(matches!(
        q.mark_failed_fenced(&job_a.job_id, "worker-a", job_a.lease_epoch, "stale-err"),
        Err(MediaError::StaleLease(_))
    ));

    // Worker B commits cleanly
    q.mark_completed_fenced(&job_b.job_id, "worker-b", job_b.lease_epoch, "good-sha".into())
        .unwrap();
    let final_job = q.list().unwrap().pop().unwrap();
    assert_eq!(final_job.state, MediaJobState::Completed);
    assert_eq!(final_job.output_sha256.as_deref(), Some("good-sha"));
    assert_eq!(final_job.worker_id.as_deref(), Some("worker-b"));
    assert_eq!(final_job.lease_epoch, 2);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn size_regression_falls_back_to_passthrough() {
    let root = temp_dir("size_reg");
    let input = root.join("text.png");
    let input_bytes = vec![7u8; 512];
    fs::write(&input, &input_bytes).unwrap();
    let sha = sha256_hex(&input_bytes);

    let q = MediaJobQueue::open(&root);
    q.enqueue(MediaJob {
        job_id: "job-reg-1".into(),
        input_sha256: sha.clone(),
        media_kind: MediaKind::GeneralImage,
        policy: PreservationPolicy::LossyAllowed,
        target_codec: MediaCodec::Avif,
        params: ConversionParams::for_policy(MediaKind::GeneralImage, PreservationPolicy::LossyAllowed).1,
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

    let done = q
        .run_one_and_update_manifest(&input, &ExpandingEncoder)
        .unwrap()
        .unwrap();
    assert_eq!(done.state, MediaJobState::Completed);

    let manifest = load_media_manifest(&root, &sha).unwrap();
    assert_eq!(manifest.codec, MediaCodec::Passthrough);
    assert_eq!(manifest.stored_size_bytes, manifest.input_size_bytes);
    assert!(manifest.lossless);
    assert!(manifest
        .transformation_reason
        .as_deref()
        .unwrap_or("")
        .contains("fallback_passthrough_size_regression"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mcp_e2e_and_total_storage_and_policy_consistency() {
    let root = temp_dir("mcp_e2e_storage");
    let store = SourceStore::open(&root);
    let auth = AuthContext {
        subject: "accept".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["*".into()],
    };

    let content = "# Acceptance Test\n".repeat(100);
    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "docs/accept.md", "content_utf8": content }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap().to_string();

    let insp = dispatch_tool(&store, &auth, "mla_inspect", json!({ "sha": sha })).unwrap();
    assert_eq!(insp["relative_path"], "docs/accept.md");
    let gen = insp["source_generation"].as_str().unwrap().to_string();

    let rd = dispatch_tool(
        &store,
        &auth,
        "mla_read",
        json!({ "sha": sha, "start": 0, "end": content.len(), "resolution": "RAW" }),
    )
    .unwrap();
    let got: Vec<u8> = rd["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(got, content.as_bytes());

    let ver = dispatch_tool(
        &store,
        &auth,
        "mla_verify",
        json!({ "sha": sha, "expected_generation": gen }),
    )
    .unwrap();
    assert_eq!(ver["verified"], true);

    // Policy consistency check
    assert!(is_already_compressed("photo.jpg", &[0xFF, 0xD8, 0xFF, 0xE0]));
    assert!(is_already_compressed("shot.png", &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    assert_eq!(
        select_immediate_codec(MediaKind::GeneralImage, PreservationPolicy::LossyAllowed, "shot.png", &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        MediaCodec::Passthrough
    );
    assert_eq!(
        select_immediate_codec(MediaKind::TextOrCode, PreservationPolicy::LosslessRequired, "doc.md", b"# hi"),
        MediaCodec::Zstd
    );

    // Total storage measurement including retained original
    let src_bytes = dir_size(&root.join("sources"));
    let norm_bytes = dir_size(&root.join("normalized"));
    let cat_bytes = dir_size(&root.join("catalog"));
    let rep_bytes = dir_size(&root.join("representations"));
    eprintln!(
        "ACCEPTANCE_STORAGE input={}B sources={}B normalized={}B catalog={}B representations={}B total={}B",
        content.len(),
        src_bytes,
        norm_bytes,
        cat_bytes,
        rep_bytes,
        src_bytes + norm_bytes + cat_bytes + rep_bytes
    );

    let _ = fs::remove_dir_all(&root);
}
