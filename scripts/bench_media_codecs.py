#!/usr/bin/env python3
"""Synthetic 9-media real-encoder benchmark for MLA-REFINE-004.
Uses only disposable /tmp fixtures (never touches production MLA dictionary).
Measures: input_bytes, stored_bytes, ratio, encode_ms, decode_ms, peak_rss_kb, PSNR, SSIM.
"""
import json, os, pathlib, re, resource, shutil, subprocess, sys, time

ROOT = pathlib.Path("/tmp/mla-media-bench")
if ROOT.exists():
    shutil.rmtree(ROOT)
ROOT.mkdir(parents=True)

def run_measured(cmd):
    r0 = resource.getrusage(resource.RUSAGE_CHILDREN)
    t0 = time.perf_counter()
    p = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    r1 = resource.getrusage(resource.RUSAGE_CHILDREN)
    if p.returncode != 0:
        raise RuntimeError(f"cmd failed ({p.returncode}): {cmd}\n{p.stderr[-400:]}")
    cpu_ms = ((r1.ru_utime - r0.ru_utime) + (r1.ru_stime - r0.ru_stime)) * 1000.0
    return dt_ms, cpu_ms, r1.ru_maxrss, p.stderr

def img_metrics(ref_png, test_avif):
    dec = test_avif.with_suffix(".dec.png")
    dec_ms, _, _, _ = run_measured(["avifdec", str(test_avif), str(dec)])
    _, _, _, stderr = run_measured([
        "ffmpeg", "-y", "-i", str(ref_png), "-i", str(dec),
        "-lavfi", "[0:v][1:v]psnr;[0:v][1:v]ssim", "-f", "null", "-"
    ])
    psnr_m = re.search(r"average:([0-9.inf]+)", stderr)
    ssim_m = re.search(r"All:([0-9.]+)", stderr)
    dec.unlink(missing_ok=True)
    return dec_ms, (psnr_m.group(1) if psnr_m else "n/a"), (ssim_m.group(1) if ssim_m else "n/a")

def vid_metrics(ref_mp4, test_webm):
    dec_ms, _, _, _ = run_measured(["ffmpeg", "-y", "-loglevel", "error", "-i", str(test_webm), "-f", "null", "-"])
    _, _, _, stderr = run_measured([
        "ffmpeg", "-y", "-i", str(ref_mp4), "-i", str(test_webm),
        "-lavfi", "[0:v][1:v]psnr;[0:v][1:v]ssim", "-f", "null", "-"
    ])
    psnr_m = re.search(r"average:([0-9.inf]+)", stderr)
    ssim_m = re.search(r"All:([0-9.]+)", stderr)
    return dec_ms, (psnr_m.group(1) if psnr_m else "n/a"), (ssim_m.group(1) if ssim_m else "n/a")

# Generate deterministic synthetic fixtures for all 9 media classes
fixtures = {}

# 1. General photo (smooth gradient + natural texture)
photo = ROOT / "photo.png"
run_measured(["ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=1", "-frames:v", "1", str(photo)])
fixtures["general_photo"] = photo

# 2. Screenshot (UI layout)
shot = ROOT / "screenshot.png"
run_measured(["magick", "-size", "1280x720", "xc:#1e222a",
              "-fill", "#2b303b", "-draw", "rectangle 0,0 1280,48",
              "-fill", "#282c34", "-draw", "rectangle 16,64 300,704",
              "-fill", "#f8f9fa", "-draw", "rectangle 320,64 1260,704",
              "-fill", "#222222", "-pointsize", "22", "-annotate", "+350+120", "MLA Memory Dashboard - Status: OK (49/49 PASS)",
              "-fill", "#444444", "-pointsize", "16", "-annotate", "+350+170", "Index: catalog/sources.idx | Latency: 0.23 ms | RSS: 32 MB",
              str(shot)])
fixtures["screenshot"] = shot

# 3. Text-heavy image
textimg = ROOT / "text_heavy.png"
txt = "\n".join(f"Line {i:02d}: SHA-256 verification and deterministic retrieval contract 0123456789ABCDEF" for i in range(1, 24))
run_measured(["magick", "-size", "1280x720", "xc:white", "-fill", "black", "-pointsize", "20", "-annotate", "+30+40", txt, str(textimg)])
fixtures["text_heavy_image"] = textimg

# 4. Chart / diagram
chart = ROOT / "chart.png"
run_measured(["magick", "-size", "1280x720", "xc:white",
              "-stroke", "#cccccc", "-strokewidth", "1", "-draw", "line 100,100 1180,100 line 100,250 1180,250 line 100,400 1180,400 line 100,550 1180,550",
              "-stroke", "#000000", "-strokewidth", "3", "-draw", "line 100,80 100,600 line 100,600 1180,600",
              "-stroke", "#0066cc", "-strokewidth", "4", "-fill", "none", "-draw", "polyline 120,560 320,480 520,350 720,240 920,170 1140,120",
              "-stroke", "none", "-fill", "#000000", "-pointsize", "20", "-annotate", "+420+50", "Throughput vs Concurrency (Synthetic)",
              str(chart)])
fixtures["chart_diagram"] = chart

# 5. Short video (5s, 640x360 @ 24fps)
vid_short = ROOT / "video_short.mp4"
run_measured(["ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=5",
              "-c:v", "libx264", "-crf", "20", "-pix_fmt", "yuv420p", str(vid_short)])
fixtures["video_short_5s"] = vid_short

# 6. Longer video (20s, 640x360 @ 24fps)
vid_long = ROOT / "video_long.mp4"
run_measured(["ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=20",
              "-c:v", "libx264", "-crf", "20", "-pix_fmt", "yuv420p", str(vid_long)])
fixtures["video_long_20s"] = vid_long

# 7. Speech-like audio (10s mono 48kHz)
speech = ROOT / "speech.wav"
run_measured(["ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "aevalsrc=0.4*sin(2*PI*220*t)*(0.5+0.5*sin(2*PI*3*t)):s=48000:d=10", str(speech)])
fixtures["speech_audio_10s"] = speech

# 8. Music-like audio (10s stereo 48kHz)
music = ROOT / "music.wav"
run_measured(["ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "aevalsrc=0.25*(sin(2*PI*261.6*t)+sin(2*PI*329.6*t)+sin(2*PI*392.0*t)):s=48000:d=10", "-ac", "2", str(music)])
fixtures["music_audio_10s"] = music

# 9. Already-compressed binary (random + zstd)
comp_bin = ROOT / "already_compressed.zst"
raw_rand = ROOT / "rand.bin"
raw_rand.write_bytes(os.urandom(256 * 1024))
run_measured(["zstd", "-q", "-f", "-o", str(comp_bin), str(raw_rand)])
fixtures["already_compressed_bin"] = comp_bin

results = []

# Image sweeps (AVIF q=60,75,85,90,95 + lossless)
for name in ["general_photo", "screenshot", "text_heavy_image", "chart_diagram"]:
    src = fixtures[name]
    in_b = src.stat().st_size
    for q in ["60", "75", "85", "90", "95", "lossless"]:
        out = ROOT / f"{name}.q{q}.avif"
        cmd = ["avifenc", "-s", "6"]
        if q == "lossless":
            cmd += ["--lossless", str(src), str(out)]
        else:
            cmd += ["-q", q, str(src), str(out)]
        enc_ms, cpu_ms, rss_kb, _ = run_measured(cmd)
        out_b = out.stat().st_size
        dec_ms, psnr, ssim = img_metrics(src, out)
        results.append({
            "media": name, "codec": "avif", "setting": f"q={q}",
            "in_bytes": in_b, "out_bytes": out_b, "ratio": round(out_b / in_b, 3),
            "enc_ms": round(enc_ms, 1), "dec_ms": round(dec_ms, 1),
            "cpu_ms": round(cpu_ms, 1), "peak_rss_kb": rss_kb,
            "psnr_db": psnr, "ssim": ssim,
        })

# Video sweeps (AV1 SVT-AV1 preset 8 crf=28,35,42,50)
for name in ["video_short_5s", "video_long_20s"]:
    src = fixtures[name]
    in_b = src.stat().st_size
    for crf in ["28", "35", "42", "50"]:
        out = ROOT / f"{name}.crf{crf}.webm"
        enc_ms, cpu_ms, rss_kb, _ = run_measured([
            "ffmpeg", "-y", "-loglevel", "error", "-i", str(src),
            "-c:v", "libsvtav1", "-crf", crf, "-preset", "8", "-an", "-f", "webm", str(out)
        ])
        out_b = out.stat().st_size
        dec_ms, psnr, ssim = vid_metrics(src, out)
        results.append({
            "media": name, "codec": "av1-svtav1", "setting": f"crf={crf},p=8",
            "in_bytes": in_b, "out_bytes": out_b, "ratio": round(out_b / in_b, 3),
            "enc_ms": round(enc_ms, 1), "dec_ms": round(dec_ms, 1),
            "cpu_ms": round(cpu_ms, 1), "peak_rss_kb": rss_kb,
            "psnr_db": psnr, "ssim": ssim,
        })

# Audio sweeps (Opus 24/48/64/96 kbps)
for name in ["speech_audio_10s", "music_audio_10s"]:
    src = fixtures[name]
    in_b = src.stat().st_size
    for br in ["24", "48", "64", "96"]:
        out = ROOT / f"{name}.{br}k.ogg"
        enc_ms, cpu_ms, rss_kb, _ = run_measured([
            "ffmpeg", "-y", "-loglevel", "error", "-i", str(src),
            "-vn", "-c:a", "libopus", "-b:a", f"{br}k", "-f", "ogg", str(out)
        ])
        out_b = out.stat().st_size
        dec_ms, _, _, _ = run_measured(["ffmpeg", "-y", "-loglevel", "error", "-i", str(out), "-f", "null", "-"])
        results.append({
            "media": name, "codec": "opus", "setting": f"{br}kbps",
            "in_bytes": in_b, "out_bytes": out_b, "ratio": round(out_b / in_b, 3),
            "enc_ms": round(enc_ms, 1), "dec_ms": round(dec_ms, 1),
            "cpu_ms": round(cpu_ms, 1), "peak_rss_kb": rss_kb,
            "psnr_db": "n/a", "ssim": "n/a",
        })

# Already-compressed binary recompression comparison
src = fixtures["already_compressed_bin"]
in_b = src.stat().st_size
reout = ROOT / "recomp.zst"
enc_ms, cpu_ms, rss_kb, _ = run_measured(["zstd", "-q", "-f", "-o", str(reout), str(src)])
out_b = reout.stat().st_size
results.append({
    "media": "already_compressed_bin", "codec": "zstd-recompress", "setting": "default",
    "in_bytes": in_b, "out_bytes": out_b, "ratio": round(out_b / in_b, 3),
    "enc_ms": round(enc_ms, 1), "dec_ms": 0.0,
    "cpu_ms": round(cpu_ms, 1), "peak_rss_kb": rss_kb,
    "psnr_db": "lossless", "ssim": "1.0",
})

print(json.dumps(results, indent=2))
shutil.rmtree(ROOT, ignore_errors=True)
