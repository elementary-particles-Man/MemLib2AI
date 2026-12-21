# MLA Integrated Media Compression Architecture (`MLA-REFINE-003`)

## Core Principle
> **Write memory first, defer heavy transcoding.**

MLA is a general-purpose external memory substrate. Preservation policy is selected by information nature rather than forcing uniform lossless storage across every medium:

| Media Kind | First-Candidate Codec | Preservation Policy |
| --- | --- | --- |
| Text / Code | `MEM_EXPAND` + `Zstd` | `LosslessRequired` (bit-exact) |
| Numerical / Structured Data | `Zstd` | `LosslessRequired` (bit-exact) |
| General Image (photos) | `AVIF` (default hint `quality=90`, tunable) | `LossyAllowed` |
| Blueprint / Text-Heavy / Evidence Image | `Zstd` / lossless | `LosslessRequired` |
| Video | `AV1` (first candidate) | `LossyAllowed` (async) |
| Audio | `Opus` (first candidate) | `LossyAllowed` (async) |
| Other Binary | `Zstd` or `Passthrough` | `LosslessRequired` |

## Original Contract & Integrity Separation
Existing registered originals under `sources/<sha256>/original.*` remain immutable and unchanged.

For media stored via `MediaManifest` (`representations/<input_sha256>/manifest.json`):
- `input_sha256`: SHA-256 of bytes received at registration time.
- `stored_sha256`: SHA-256 of the actual stored representation.
- `lossless`: `true` only when bit-exact recovery of input bytes holds.
- `original_retained`: `true` by default; discarding the input original requires an explicit policy decision.
- `conversion_params`: records `quality`, `preset`, and `encoder_version` (no hardcoded global quality).
- **`verify_exact_original()`** MUST return `ExactOriginalStatus::Unavailable` whenever `lossless == false && !original_retained`. It never claims exact original match for a lossy-only artifact.

## Video Structural Index (Independent Derived Representations)
Stored under `representations/<input_sha256>/`:
- `Av1Video` (`video.av1.webm`)
- `OpusAudio` (`audio.opus`)
- `Timestamps` (`timestamps.json`)
- `SceneChanges` (`scene-changes.json`)
- `AvifKeyframes` (`keyframes.avif.json`)
- `TimedTranscript` (`transcript.json` — `is_ai_generated: true`)

AI-generated derivatives record `is_ai_generated`, `producer`, and `generation_id` explicitly so they are never confused with source material. MLA core has **zero dependency on any specific LLM**.

## Asynchronous Write-First Queue
- Persistent queue: `catalog/media-jobs.jsonl` guarded by dedicated `catalog/.media-jobs.lock`.
- States: `pending` → `running` → `completed` / `failed` (atomic temp + `sync_all` + rename).
- Crash recovery: `MediaJobQueue::recover_interrupted()` resets orphaned `running` jobs back to `pending`.
- Failure safety: conversion failure marks only the job state as `failed` and never deletes the sole input copy.
- Already-compressed detection (`is_already_compressed()`) selects `Passthrough` for JPEG/PNG/WebP/AVIF/HEIC/MP4/MKV/WebM/Opus/OGG/ZIP/GZ/Zstd.

## Host Encoder Status & Benchmark Policy (2026-12-22)
On this development host, the following external encoders are **NOT installed**:
- `ffmpeg`, `ffprobe`, `avifenc`, `avifdec`, `SvtAv1EncApp`, `opusenc`

Therefore:
- AVIF/AV1/Opus actual binary transcoding benchmarks (size, encode time, decode latency, PSNR/SSIM) are **`NOT_RUN / BLOCKED`** until encoders are installed.
- `HostUnavailableEncoder` honestly returns `MediaError::EncoderUnavailable` (no fake encoding, no unapproved C dependencies).
- When evaluating quality later, sweep `quality` (e.g., AVIF `70/80/90/95`, AV1 CRF/preset, Opus bitrate) and record size ratio, encode time, retrieval latency, and perceptual quality.
