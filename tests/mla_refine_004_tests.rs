use memlib2ai_core::media::{
    load_media_manifest, ConversionParams, ExactOriginalStatus, ExternalCliEncoder, MediaCodec,
    MediaEncoder, MediaError, MediaJob, MediaJobQueue, MediaJobState, MediaKind,
    PreservationPolicy,
};
use memlib2ai_core::source::sha256_hex;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::thread;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mla_refine004_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct FailingPartialEncoder;

impl MediaEncoder for FailingPartialEncoder {
    fn supports(&self, _codec: MediaCodec) -> bool {
        true
    }
    fn encode(
        &self,
        _input_path: &Path,
        output_path: &Path,
        codec: MediaCodec,
        _params: &ConversionParams,
    ) -> Result<String, MediaError> {
        let _ = fs::write(output_path, b"PARTIAL_GARBAGE");
        Err(MediaError::InvalidManifest(format!(
            "simulated crash during {codec:?}"
        )))
    }
}

#[test]
fn real_external_cli_encoder_converts_avif_av1_opus_and_updates_manifest() {
    let avail = ExternalCliEncoder::probe_available();
    assert!(avail.contains(&"avifenc".to_string()), "avifenc required: {avail:?}");
    assert!(avail.contains(&"ffmpeg".to_string()), "ffmpeg required: {avail:?}");
    assert!(avail.contains(&"zstd".to_string()), "zstd required: {avail:?}");

    let dir = temp_dir("real_enc");
    let enc = ExternalCliEncoder;
    let q = MediaJobQueue::open(&dir);

    // 1. Image -> AVIF via ffmpeg-generated PNG
    let img_in = dir.join("sample.png");
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=1", "-frames:v", "1"])
        .arg(&img_in)
        .status()
        .unwrap();
    assert!(st.success());
    let img_bytes = fs::read(&img_in).unwrap();
    let img_sha = sha256_hex(&img_bytes);
    q.enqueue(MediaJob {
        job_id: "img-avif".into(),
        input_sha256: img_sha.clone(),
        media_kind: MediaKind::GeneralImage,
        policy: PreservationPolicy::LossyAllowed,
        target_codec: MediaCodec::Avif,
        params: ConversionParams { quality: Some(80), preset: Some("default".into()), encoder_version: None },
        retain_original: false,
        state: MediaJobState::Pending,
        attempts: 0,
        last_error: None,
        output_sha256: None,
        worker_id: None,
        heartbeat_epoch_secs: None,
        lease_epoch: 0,
    })
    .unwrap();
    let done_img = q.run_one_and_update_manifest(&img_in, &enc).unwrap().unwrap();
    assert_eq!(done_img.state, MediaJobState::Completed, "err={:?}", done_img.last_error);
    let m_img = load_media_manifest(&dir, &img_sha).unwrap();
    assert!(m_img.stored_size_bytes <= m_img.input_size_bytes);
    if m_img.codec == MediaCodec::Avif {
        assert!(!m_img.lossless);
        assert_ne!(m_img.input_sha256, m_img.stored_sha256);
        assert_eq!(m_img.verify_exact_original(None), ExactOriginalStatus::Unavailable);
    } else {
        assert_eq!(m_img.codec, MediaCodec::Passthrough);
        assert!(m_img
            .transformation_reason
            .as_deref()
            .unwrap_or("")
            .contains("fallback_passthrough_size_regression"));
    }
    // Also verify direct avifenc invocation produces a valid non-empty AVIF output
    let direct_avif = dir.join("direct.avif");
    let avif_sha = enc
        .encode(
            &img_in,
            &direct_avif,
            MediaCodec::Avif,
            &ConversionParams { quality: Some(80), preset: Some("default".into()), encoder_version: None },
        )
        .unwrap();
    assert_ne!(avif_sha, img_sha);
    assert!(fs::metadata(&direct_avif).unwrap().len() > 0);

    // 2. Audio -> Opus
    let aud_in = dir.join("tone.wav");
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=1"])
        .arg(&aud_in)
        .status()
        .unwrap();
    assert!(st.success());
    let aud_out = dir.join("tone.ogg");
    let aud_sha = enc
        .encode(
            &aud_in,
            &aud_out,
            MediaCodec::Opus,
            &ConversionParams { quality: Some(48), preset: None, encoder_version: None },
        )
        .unwrap();
    assert!(aud_out.is_file() && fs::metadata(&aud_out).unwrap().len() > 0);
    assert_eq!(sha256_hex(&fs::read(&aud_out).unwrap()), aud_sha);

    // 3. Video -> AV1
    let vid_in = dir.join("clip.mp4");
    let st = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=15:duration=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&vid_in)
        .status()
        .unwrap();
    assert!(st.success());
    let vid_out = dir.join("clip.webm");
    let vid_sha = enc
        .encode(
            &vid_in,
            &vid_out,
            MediaCodec::Av1,
            &ConversionParams { quality: Some(40), preset: None, encoder_version: None },
        )
        .unwrap();
    assert!(vid_out.is_file() && fs::metadata(&vid_out).unwrap().len() > 0);
    assert_eq!(sha256_hex(&fs::read(&vid_out).unwrap()), vid_sha);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fault_tolerance_worker_lease_no_double_claim_and_no_partial_publish() {
    let dir = temp_dir("fault_tol");
    let q = Arc::new(MediaJobQueue::open(&dir));
    let input = dir.join("orig.bin");
    fs::write(&input, b"precious sole original").unwrap();
    let sha = sha256_hex(b"precious sole original");

    for i in 0..4 {
        q.enqueue(MediaJob {
            job_id: format!("job-{i}"),
            input_sha256: sha.clone(),
            media_kind: MediaKind::OtherBinary,
            policy: PreservationPolicy::LosslessRequired,
            target_codec: MediaCodec::Zstd,
            params: ConversionParams { quality: None, preset: None, encoder_version: None },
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
    }

    // 8 threads race to claim 4 jobs -> each job claimed AT MOST once
    let handles: Vec<_> = (0..8)
        .map(|w| {
            let qq = Arc::clone(&q);
            thread::spawn(move || qq.claim_next_pending_for_worker(&format!("w-{w}")).unwrap())
        })
        .collect();
    let claimed: Vec<_> = handles
        .into_iter()
        .filter_map(|h| h.join().unwrap())
        .collect();
    assert_eq!(claimed.len(), 4);
    let ids: HashSet<_> = claimed.iter().map(|j| j.job_id.clone()).collect();
    assert_eq!(ids.len(), 4, "double-claim detected");

    // Active fresh heartbeat must NOT be recovered by recover_stale_running(60)
    assert_eq!(q.recover_stale_running(60).unwrap(), 0);

    // Explicit full-restart recovery resets all 4
    assert_eq!(q.recover_interrupted().unwrap(), 4);

    // Failing partial encoder must remove partial output and keep original untouched
    let out_dir = dir.join("out");
    let failed = q.run_one(&input, &out_dir, &FailingPartialEncoder).unwrap().unwrap();
    assert_eq!(failed.state, MediaJobState::Failed);
    assert!(!out_dir.join(format!("{sha}.zst")).exists(), "partial output leaked");
    assert!(input.is_file(), "sole input deleted on encoder failure");

    let _ = fs::remove_dir_all(&dir);
}
