# MLA Integrated Media Compression Architecture (`MLA-REFINE-003 / 004`)

## Core Principle
> **Write memory first, defer heavy transcoding.**

MLA is a general-purpose external memory substrate. Preservation policy is selected by information nature and empirical compression measurements rather than forcing uniform lossless storage across every medium.

## Runtime Encoder Integration (`ExternalCliEncoder`)
Zero compile-time C/crate dependencies are added to `Cargo.toml`. External CLI encoders are probed dynamically at runtime via `ExternalCliEncoder::probe_available()`:
- `avifenc` / `avifdec` (`libavif-bin`) — AVIF images
- `ffmpeg` / `ffprobe` (`libsvtav1`, `libopus`) — AV1 video & Opus audio
- `zstd` — lossless text/structured/binary compression

All encoder outputs are written to a unique temp file in the destination directory, verified non-empty, synced (`sync_all`), SHA-256 hashed, and atomically renamed into place so incomplete/partial derivatives are never published.

## Empirical Benchmark Results (2026-12-22, isolated `/tmp/mla-media-bench`)

9 synthetic media classes measured with `scripts/bench_media_codecs.py`:

| Media | Input (B) | Codec / Setting | Output (B) | Ratio | Encode (ms) | Decode (ms) | PSNR (dB) | SSIM |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `general_photo` (PNG) | 106,840 | `avif q=75` | 46,338 | **0.434** | 83.3 | 39.4 | 46.30 | 0.8819 |
| `general_photo` (PNG) | 106,840 | `avif q=85` | 59,151 | **0.554** | 93.7 | 38.3 | 48.17 | 0.8888 |
| `general_photo` (PNG) | 106,840 | `avif q=90` | 65,931 | **0.617** | 97.6 | 37.7 | 48.86 | 0.8918 |
| `general_photo` (PNG) | 106,840 | `avif lossless` | 107,609 | 1.007 | 139.1 | 41.6 | inf | 1.0000 |
| `screenshot` (PNG) | 34,612 | `avif q=75` | 6,814 | **0.197** | 84.4 | 58.7 | 56.59 | 0.9995 |
| `screenshot` (PNG) | 34,612 | `avif q=85` | 8,326 | **0.241** | 96.6 | 60.9 | 61.15 | 0.9998 |
| `screenshot` (PNG) | 34,612 | `avif q=90` | 9,523 | **0.275** | 93.1 | 57.7 | 66.37 | 0.99996 |
| `text_heavy_image` (PNG) | 86,690 | `avif q=60` | 109,981 | **1.269 (worse)** | 117.5 | 31.6 | 44.27 | 0.9990 |
| `text_heavy_image` (PNG) | 86,690 | `avif q=90` | 157,861 | **1.821 (worse)** | 113.9 | 32.1 | 54.94 | 0.9999 |
| `text_heavy_image` (PNG) | 86,690 | `avif lossless` | 258,327 | **2.980 (worse)** | 114.6 | 31.x | inf | 1.0000 |
| `chart_diagram` (PNG) | 41,773 | `avif q=75` | 6,042 | **0.145** | 665.9 | — | 56.60 | 0.99992 |
| `chart_diagram` (PNG) | 41,773 | `avif q=85` | 7,902 | **0.189** | 671.6 | — | 62.25 | 0.99997 |
| `chart_diagram` (PNG) | 41,773 | `avif q=90` | 9,691 | **0.232** | 694.0 | — | 67.04 | 0.99999 |
| `video_short_5s` (H.264 MP4) | 588,210 | `av1 crf=35, p=8` | 342,601 | 0.582 | 709.9 | 80.3 | 27.94 | 0.9664 |
| `video_short_5s` (H.264 MP4) | 588,210 | `av1 crf=42, p=8` | 191,033 | **0.325** | 726.2 | 75.0 | 27.87 | 0.9622 |
| `video_long_20s` (H.264 MP4) | 2,356,961 | `av1 crf=35, p=8` | 1,378,219 | 0.585 | 1776.5 | 212.4 | 27.61 | 0.9653 |
| `video_long_20s` (H.264 MP4) | 2,356,961 | `av1 crf=42, p=8` | 770,994 | **0.327** | 1808.1 | 160.8 | 27.54 | 0.9612 |
| `speech_audio_10s` (WAV) | 960,078 | `opus 24kbps` | 36,757 | **0.038** | 89.6 | 58.6 | n/a | n/a |
| `speech_audio_10s` (WAV) | 960,078 | `opus 48kbps` | 64,996 | **0.068** | 91.6 | 61.0 | n/a | n/a |
| `music_audio_10s` (WAV) | 1,920,078 | `opus 64kbps` | 88,024 | **0.046** | 115.9 | 63.4 | n/a | n/a |
| `music_audio_10s` (WAV) | 1,920,078 | `opus 96kbps` | 108,696 | **0.057** | 131.0 | 67.3 | n/a | n/a |
| `already_compressed_bin` (`.zst`) | 262,163 | `zstd recompress` | 262,185 | **1.000 (+22B)** | 3.1 | 0.0 | lossless | 1.0 |

## Recommended Initial Policy (Data-Driven)
| Media Kind | Recommended Default | Rationale |
| --- | --- | --- |
| Text / Code / Structured Data | `MEM_EXPAND` + `Zstd` (`LosslessRequired`) | Single-byte fidelity required |
| Text-Heavy / Evidence Images | **Keep PNG / `Zstd` (`LosslessRequired`)** | AVIF was **1.27×–2.98× larger** than PNG on dense text |
| General Photos | **AVIF `q=85`** (or `q=75` for storage-constrained) | 0.43×–0.55× size, PSNR 46–48 dB; `q=90` yields diminishing return (0.62×) |
| Screenshots & Diagrams (non-evidence) | **AVIF `q=85`** | 0.19×–0.24× size, PSNR 61–62 dB, SSIM > 0.9998 |
| Video | **AV1 (SVT-AV1) `crf=42, preset=8` (async)** | 0.33× vs H.264 MP4, SSIM > 0.961 |
| Speech Audio | **Opus `24–32 kbps`** | 0.038× (26:1) vs WAV |
| Music Audio | **Opus `64–96 kbps`** | 0.046×–0.057× (18–22:1) vs WAV |
| Already-Compressed Binary | **`Passthrough`** | Recompressing `.zst` added +22 B and wasted CPU |

> **Size-regression guard**: Any lossy transcode that produces `stored_size_bytes >= input_size_bytes` should NOT replace a smaller lossless input.

## Qualitative Verification Boundary
- **OCR / AI perceptual recognition**: Not quantitatively executed in this run (no OCR/VLM scorer invoked). Marked `NOT_RUN` — PSNR/SSIM alone are auxiliary metrics.

## Worker Lease & Fault Tolerance
- `MediaJob` tracks `worker_id` and `heartbeat_epoch_secs`.
- `recover_stale_running(stale_after_secs)` leaves active workers with fresh heartbeats untouched.
- `claim_next_pending_for_worker()` runs under `catalog/.media-jobs.lock` (POSIX `flock`) preventing double-claims across concurrent workers.
- Failed encodes remove temp outputs and preserve the sole input original.
- `run_one_and_update_manifest()` atomically updates `representations/<input_sha256>/manifest.json` only after successful encoding.
