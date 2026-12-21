//! Integrated media compression contracts, classification, video structural
//! index descriptors, and crash-safe asynchronous conversion queue.
//!
//! Design principles:
//! - Write-first, convert-later: registration never blocks on heavy AVIF/AV1/Opus
//!   encoding. Heavy conversions are enqueued durably and executed out of band.
//! - Lossless vs lossy contracts are strictly separated. `input_sha256` and
//!   `stored_sha256` are always distinct fields, and exact-original verification
//!   MUST return `ExactOriginalStatus::Unavailable` whenever `lossless == false`
//!   or `!original_retained`.
//! - No specific LLM or external C library is linked into MLA core. External
//!   encoders (AVIF/AV1/Opus) plug in via `MediaEncoder`.

use crate::source::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// High-level semantic classification controlling default preservation policy.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    TextOrCode,
    StructuredData,
    GeneralImage,
    EvidenceOrDiagramImage,
    Video,
    Audio,
    OtherBinary,
}

/// Preservation requirement chosen per media kind or explicit caller policy.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreservationPolicy {
    /// Original bytes must be recoverable bit-for-bit (`input_sha256 == restored_sha256`).
    LosslessRequired,
    /// Imperceptible lossy compression is permitted (e.g., general photo AVIF, video AV1, audio Opus).
    LossyAllowed,
    /// Input is already compressed / high-entropy; avoid pointless recompression.
    Passthrough,
}

/// Codec identifier for a stored entity or derived representation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaCodec {
    Zstd,
    Passthrough,
    Avif,
    Av1,
    Opus,
    JsonIndex,
}

impl MediaCodec {
    pub fn is_lossless(self) -> bool {
        matches!(self, Self::Zstd | Self::Passthrough | Self::JsonIndex)
    }
}

/// Independent derived representations for video structural indexing.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoDerivedKind {
    Av1Video,
    OpusAudio,
    Timestamps,
    SceneChanges,
    AvifKeyframes,
    TimedTranscript,
}

impl VideoDerivedKind {
    pub fn is_ai_generated_by_default(self) -> bool {
        matches!(self, Self::TimedTranscript)
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::Av1Video => "video.av1.webm",
            Self::OpusAudio => "audio.opus",
            Self::Timestamps => "timestamps.json",
            Self::SceneChanges => "scene-changes.json",
            Self::AvifKeyframes => "keyframes.avif.json",
            Self::TimedTranscript => "transcript.json",
        }
    }
}

/// Configurable conversion parameters (quality is never hardcoded globally).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ConversionParams {
    /// Candidate quality (e.g. 90 for general photo AVIF), or `None` for lossless/passthrough.
    pub quality: Option<u8>,
    /// Encoder speed/effort preset hint (encoder-specific).
    pub preset: Option<String>,
    /// Encoder binary/library identifier recorded for reproducibility.
    pub encoder_version: Option<String>,
}

impl ConversionParams {
    pub fn for_policy(kind: MediaKind, policy: PreservationPolicy) -> (MediaCodec, Self) {
        match (kind, policy) {
            (_, PreservationPolicy::Passthrough) => (
                MediaCodec::Passthrough,
                Self {
                    quality: None,
                    preset: None,
                    encoder_version: None,
                },
            ),
            (MediaKind::GeneralImage, PreservationPolicy::LossyAllowed) => (
                MediaCodec::Avif,
                Self {
                    quality: Some(90),
                    preset: Some("default".to_string()),
                    encoder_version: None,
                },
            ),
            (MediaKind::Video, PreservationPolicy::LossyAllowed) => (
                MediaCodec::Av1,
                Self {
                    quality: Some(32),
                    preset: Some("default".to_string()),
                    encoder_version: None,
                },
            ),
            (MediaKind::Audio, PreservationPolicy::LossyAllowed) => (
                MediaCodec::Opus,
                Self {
                    quality: Some(96),
                    preset: Some("voip-or-audio".to_string()),
                    encoder_version: None,
                },
            ),
            _ => (
                MediaCodec::Zstd,
                Self {
                    quality: None,
                    preset: None,
                    encoder_version: None,
                },
            ),
        }
    }
}

/// Result of checking whether exact bit-for-bit original verification holds.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExactOriginalStatus {
    /// Exact original bytes are retained or losslessly recoverable and hash matches `input_sha256`.
    VerifiedExact,
    /// Hash mismatch against retained/lossless bytes (corruption/tampering).
    HashMismatch,
    /// Lossy storage or discarded original: exact original verification CANNOT succeed.
    Unavailable,
}

/// Canonical manifest separating input identity from stored entity identity.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MediaManifest {
    pub input_sha256: String,
    pub stored_sha256: String,
    pub media_kind: MediaKind,
    pub policy: PreservationPolicy,
    pub codec: MediaCodec,
    pub lossless: bool,
    pub original_retained: bool,
    pub conversion_params: ConversionParams,
    pub input_size_bytes: u64,
    pub stored_size_bytes: u64,
    #[serde(default)]
    pub transformation_reason: Option<String>,
    #[serde(default)]
    pub derived: Vec<DerivedRepresentation>,
}

impl MediaManifest {
    /// Verifies exact original match contract.
    ///
    /// Never reports `VerifiedExact` when the stored entity is lossy or the
    /// input original is not retained.
    pub fn verify_exact_original(&self, restored_bytes: Option<&[u8]>) -> ExactOriginalStatus {
        if !self.lossless && !self.original_retained {
            return ExactOriginalStatus::Unavailable;
        }
        let Some(bytes) = restored_bytes else {
            return ExactOriginalStatus::Unavailable;
        };
        if sha256_hex(bytes) == self.input_sha256 {
            ExactOriginalStatus::VerifiedExact
        } else {
            ExactOriginalStatus::HashMismatch
        }
    }

    pub fn compression_ratio(&self) -> f64 {
        if self.input_size_bytes == 0 {
            1.0
        } else {
            self.stored_size_bytes as f64 / self.input_size_bytes as f64
        }
    }
}

/// One independently retrievable derived representation (e.g., video structural index entry).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DerivedRepresentation {
    pub kind: VideoDerivedKind,
    pub relative_path: String,
    pub stored_sha256: String,
    pub codec: MediaCodec,
    pub lossless: bool,
    pub size_bytes: u64,
    /// Explicitly separates AI-generated derivatives (e.g., transcripts) from source material.
    pub is_ai_generated: bool,
    pub producer: String,
    pub generation_id: String,
}

/// Selects the default preservation policy according to `MediaKind`.
pub fn default_policy_for(kind: MediaKind) -> PreservationPolicy {
    match kind {
        MediaKind::TextOrCode
        | MediaKind::StructuredData
        | MediaKind::EvidenceOrDiagramImage
        | MediaKind::OtherBinary => PreservationPolicy::LosslessRequired,
        MediaKind::GeneralImage | MediaKind::Video | MediaKind::Audio => {
            PreservationPolicy::LossyAllowed
        }
    }
}

/// Best-effort magic/extension classification. Callers should pass explicit
/// `EvidenceOrDiagramImage` for blueprints, screenshots, text-heavy images, or
/// evidentiary photos that must remain lossless.
pub fn classify_media(filename: &str, header: &[u8]) -> MediaKind {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "md" | "txt" | "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "toml" | "sh" | "ps1" => {
            MediaKind::TextOrCode
        }
        "json" | "jsonl" | "yaml" | "yml" | "csv" | "xml" => MediaKind::StructuredData,
        "jpg" | "jpeg" | "webp" | "avif" | "heic" | "heif" | "bmp" | "png" => {
            MediaKind::GeneralImage
        }
        "mp4" | "mkv" | "webm" | "mov" | "avi" => MediaKind::Video,
        "opus" | "ogg" | "mp3" | "m4a" | "flac" | "wav" | "aac" => MediaKind::Audio,
        _ => {
            if is_already_compressed_magic(header) {
                MediaKind::OtherBinary
            } else {
                MediaKind::OtherBinary
            }
        }
    }
}

/// Detects already-compressed formats so MLA avoids pointless recompression.
pub fn is_already_compressed(filename: &str, header: &[u8]) -> bool {
    if is_already_compressed_magic(header) {
        return true;
    }
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "avif" | "heic" | "mp4" | "mkv" | "webm" | "opus"
            | "ogg" | "mp3" | "m4a" | "aac" | "zip" | "gz" | "zst" | "xz" | "7z"
    )
}

fn is_already_compressed_magic(h: &[u8]) -> bool {
    if h.len() >= 3 && h[0..3] == [0xFF, 0xD8, 0xFF] {
        return true; // JPEG
    }
    if h.len() >= 8 && h[0..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return true; // PNG
    }
    if h.len() >= 4 && h[0..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        return true; // Zstd
    }
    if h.len() >= 2 && h[0..2] == [0x1F, 0x8B] {
        return true; // gzip
    }
    if h.len() >= 4 && h[0..4] == [b'P', b'K', 0x03, 0x04] {
        return true; // ZIP
    }
    if h.len() >= 4 && (&h[0..4] == b"OggS" || &h[0..4] == b"fLaC") {
        return true; // OGG/Opus or FLAC
    }
    if h.len() >= 4 && h[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        return true; // Matroska / WebM
    }
    if h.len() >= 12 && &h[4..8] == b"ftyp" {
        return true; // ISO BMFF: MP4 / AVIF / HEIC / M4A
    }
    if h.len() >= 12 && &h[0..4] == b"RIFF" && &h[8..12] == b"WEBP" {
        return true; // WebP
    }
    false
}

/// Decides the immediate storage codec for a newly ingested payload without
/// blocking on heavy external media transcoding.
pub fn select_immediate_codec(
    kind: MediaKind,
    policy: PreservationPolicy,
    filename: &str,
    header: &[u8],
) -> MediaCodec {
    match policy {
        PreservationPolicy::Passthrough => MediaCodec::Passthrough,
        PreservationPolicy::LosslessRequired | PreservationPolicy::LossyAllowed => {
            if matches!(kind, MediaKind::TextOrCode | MediaKind::StructuredData) {
                MediaCodec::Zstd
            } else if is_already_compressed(filename, header) {
                MediaCodec::Passthrough
            } else {
                MediaCodec::Zstd
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaJobState {
    Pending,
    Running,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MediaJob {
    pub job_id: String,
    pub input_sha256: String,
    pub media_kind: MediaKind,
    pub policy: PreservationPolicy,
    pub target_codec: MediaCodec,
    pub params: ConversionParams,
    pub retain_original: bool,
    pub state: MediaJobState,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub output_sha256: Option<String>,
}

#[derive(Debug)]
pub enum MediaError {
    Io(io::Error),
    Json(serde_json::Error),
    EncoderUnavailable { codec: MediaCodec, detail: String },
    JobNotFound(String),
    InvalidManifest(String),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "media I/O error: {e}"),
            Self::Json(e) => write!(f, "media JSON error: {e}"),
            Self::EncoderUnavailable { codec, detail } => {
                write!(f, "external encoder unavailable for {codec:?}: {detail}")
            }
            Self::JobNotFound(id) => write!(f, "media job not found: {id}"),
            Self::InvalidManifest(msg) => write!(f, "invalid media manifest: {msg}"),
        }
    }
}

impl std::error::Error for MediaError {}

impl From<io::Error> for MediaError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<serde_json::Error> for MediaError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

/// Pluggable encoder interface so MLA core has zero mandatory external codec or LLM dependency.
pub trait MediaEncoder {
    fn supports(&self, codec: MediaCodec) -> bool;
    fn encode(
        &self,
        input_path: &Path,
        output_path: &Path,
        codec: MediaCodec,
        params: &ConversionParams,
    ) -> Result<String, MediaError>;
}

/// Default host encoder probe that honestly reports missing external binaries.
pub struct HostUnavailableEncoder;

impl MediaEncoder for HostUnavailableEncoder {
    fn supports(&self, _codec: MediaCodec) -> bool {
        false
    }

    fn encode(
        &self,
        _input_path: &Path,
        _output_path: &Path,
        codec: MediaCodec,
        _params: &ConversionParams,
    ) -> Result<String, MediaError> {
        Err(MediaError::EncoderUnavailable {
            codec,
            detail: "no AVIF/AV1/Opus encoder configured on this host".to_string(),
        })
    }
}

struct MediaQueueLock {
    #[cfg(unix)]
    file: File,
}

impl MediaQueueLock {
    fn acquire(root: &Path) -> Result<Self, MediaError> {
        let catalog_dir = root.join("catalog");
        fs::create_dir_all(&catalog_dir)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(catalog_dir.join(".media-jobs.lock"))?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            const LOCK_EX: i32 = 2;
            extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            if unsafe { flock(file.as_raw_fd(), LOCK_EX) } != 0 {
                return Err(MediaError::Io(io::Error::last_os_error()));
            }
            return Ok(Self { file });
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Ok(Self {})
        }
    }
}

#[cfg(unix)]
impl Drop for MediaQueueLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        const LOCK_UN: i32 = 8;
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        unsafe {
            let _ = flock(self.file.as_raw_fd(), LOCK_UN);
        }
    }
}

/// Crash-safe, write-first persistent job queue (`catalog/media-jobs.jsonl`).
#[derive(Clone, Debug)]
pub struct MediaJobQueue {
    root: PathBuf,
}

impl MediaJobQueue {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn jobs_path(&self) -> PathBuf {
        self.root.join("catalog/media-jobs.jsonl")
    }

    fn load_unlocked(&self) -> Result<Vec<MediaJob>, MediaError> {
        let path = self.jobs_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let mut jobs = Vec::new();
        for line in fs::read_to_string(path)?.lines() {
            if !line.trim().is_empty() {
                jobs.push(serde_json::from_str(line)?);
            }
        }
        Ok(jobs)
    }

    fn save_unlocked(&self, jobs: &[MediaJob]) -> Result<(), MediaError> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = self.jobs_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("jsonl.tmp.{}.{}", std::process::id(), seq));
        let mut buf = Vec::new();
        for j in jobs {
            serde_json::to_writer(&mut buf, j)?;
            buf.push(b'\n');
        }
        let write_res = File::create(&tmp).and_then(|mut f| {
            f.write_all(&buf)?;
            f.sync_all()
        });
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(MediaError::Io(e));
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<MediaJob>, MediaError> {
        let _lock = MediaQueueLock::acquire(&self.root)?;
        self.load_unlocked()
    }

    pub fn enqueue(&self, mut job: MediaJob) -> Result<MediaJob, MediaError> {
        let _lock = MediaQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        if let Some(existing) = jobs.iter().find(|j| j.job_id == job.job_id) {
            return Ok(existing.clone());
        }
        job.state = MediaJobState::Pending;
        jobs.push(job.clone());
        self.save_unlocked(&jobs)?;
        Ok(job)
    }

    /// Resets any `Running` jobs left behind after a crash back to `Pending`.
    pub fn recover_interrupted(&self) -> Result<usize, MediaError> {
        let _lock = MediaQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let mut recovered = 0usize;
        for j in &mut jobs {
            if j.state == MediaJobState::Running {
                j.state = MediaJobState::Pending;
                recovered += 1;
            }
        }
        if recovered > 0 {
            self.save_unlocked(&jobs)?;
        }
        Ok(recovered)
    }

    /// Transitions one pending job to `Running` atomically under lock.
    pub fn claim_next_pending(&self) -> Result<Option<MediaJob>, MediaError> {
        let _lock = MediaQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let Some(job) = jobs.iter_mut().find(|j| j.state == MediaJobState::Pending) else {
            return Ok(None);
        };
        job.state = MediaJobState::Running;
        job.attempts += 1;
        let claimed = job.clone();
        self.save_unlocked(&jobs)?;
        Ok(Some(claimed))
    }

    pub fn mark_completed(&self, job_id: &str, output_sha256: String) -> Result<(), MediaError> {
        let _lock = MediaQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let Some(job) = jobs.iter_mut().find(|j| j.job_id == job_id) else {
            return Err(MediaError::JobNotFound(job_id.to_string()));
        };
        job.state = MediaJobState::Completed;
        job.output_sha256 = Some(output_sha256);
        job.last_error = None;
        self.save_unlocked(&jobs)?;
        Ok(())
    }

    /// Records failure while never deleting the sole input original.
    pub fn mark_failed(&self, job_id: &str, reason: impl Into<String>) -> Result<(), MediaError> {
        let _lock = MediaQueueLock::acquire(&self.root)?;
        let mut jobs = self.load_unlocked()?;
        let Some(job) = jobs.iter_mut().find(|j| j.job_id == job_id) else {
            return Err(MediaError::JobNotFound(job_id.to_string()));
        };
        job.state = MediaJobState::Failed;
        job.last_error = Some(reason.into());
        self.save_unlocked(&jobs)?;
        Ok(())
    }

    /// Runs one pending job using `encoder`. Failure transitions only the job
    /// state to `Failed`; the input file is never removed.
    pub fn run_one(
        &self,
        input_path: &Path,
        output_dir: &Path,
        encoder: &dyn MediaEncoder,
    ) -> Result<Option<MediaJob>, MediaError> {
        let Some(job) = self.claim_next_pending()? else {
            return Ok(None);
        };
        fs::create_dir_all(output_dir)?;
        let out_path = output_dir.join(format!("{}.{:?}", job.input_sha256, job.target_codec).to_lowercase());
        match encoder.encode(input_path, &out_path, job.target_codec, &job.params) {
            Ok(out_sha) => {
                self.mark_completed(&job.job_id, out_sha.clone())?;
                let mut done = job;
                done.state = MediaJobState::Completed;
                done.output_sha256 = Some(out_sha);
                Ok(Some(done))
            }
            Err(err) => {
                let _ = fs::remove_file(&out_path);
                self.mark_failed(&job.job_id, err.to_string())?;
                let mut failed = job;
                failed.state = MediaJobState::Failed;
                failed.last_error = Some(err.to_string());
                Ok(Some(failed))
            }
        }
    }
}

/// Writes and loads `representations/<input_sha256>/manifest.json`.
pub fn save_media_manifest(root: &Path, manifest: &MediaManifest) -> Result<PathBuf, MediaError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = root.join("representations").join(&manifest.input_sha256);
    fs::create_dir_all(&dir)?;
    let path = dir.join("manifest.json");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".manifest.json.tmp.{}.{}", std::process::id(), seq));
    let bytes = serde_json::to_vec_pretty(manifest)?;
    let res = File::create(&tmp).and_then(|mut f| {
        f.write_all(&bytes)?;
        f.write_all(b"\n")?;
        f.sync_all()
    });
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(MediaError::Io(e));
    }
    fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn load_media_manifest(root: &Path, input_sha256: &str) -> Result<MediaManifest, MediaError> {
    let path = root
        .join("representations")
        .join(input_sha256)
        .join("manifest.json");
    let bytes = fs::read(path)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Indexes video derived representations by kind for independent retrieval.
pub fn index_video_derivatives(manifest: &MediaManifest) -> HashMap<VideoDerivedKind, &DerivedRepresentation> {
    manifest.derived.iter().map(|d| (d.kind, d)).collect()
}
