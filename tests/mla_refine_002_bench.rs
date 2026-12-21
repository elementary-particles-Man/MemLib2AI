use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::SourceStore;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

fn dir_size_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                total += dir_size_bytes(&p);
            } else if let Ok(m) = p.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn rss_kb() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
            for line in s.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    return rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
                }
            }
        }
    }
    0
}

fn full_auth() -> AuthContext {
    AuthContext {
        subject: "bench".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["*".into()],
    }
}

fn bench_case(label: &str, count: usize, body_bytes: usize) {
    let root = std::env::temp_dir().join(format!("mla_bench_{}_{}_{}", label, count, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = Arc::new(SourceStore::open(&root));
    let auth = full_auth();
    let pad = "a".repeat(body_bytes.saturating_sub(64));

    let t_reg = Instant::now();
    let mut shas = Vec::with_capacity(count);
    for i in 0..count {
        let content = format!("# Doc {i}\n\n## Prompt:\n\nneedle-{i} {pad}\n");
        let reg = dispatch_tool(
            &store,
            &auth,
            "mla_register",
            json!({ "path": format!("bench/doc-{i}.md"), "content_utf8": content }),
        )
        .unwrap();
        shas.push(reg["source_sha256"].as_str().unwrap().to_string());
    }
    let reg_ms = t_reg.elapsed().as_secs_f64() * 1000.0;
    let disk_bytes = dir_size_bytes(&root);
    let sample_sha = shas[count / 2].clone();
    let sample_needle = format!("needle-{}", count / 2);

    // Search + read across concurrency 1 / 3 / 10 / 32
    for conc in [1usize, 3, 10, 32] {
        let t0 = Instant::now();
        let mut xfer = 0usize;
        let handles: Vec<_> = (0..conc)
            .map(|_| {
                let s = Arc::clone(&store);
                let sha = sample_sha.clone();
                let nd = sample_needle.clone();
                thread::spawn(move || {
                    let a = full_auth();
                    let sr = dispatch_tool(&s, &a, "mla_search", json!({"sha": sha, "needle_utf8": nd, "limit": 5})).unwrap();
                    let rd = dispatch_tool(&s, &a, "mla_read", json!({"sha": sha, "start": 0, "end": 256, "resolution": "RAW"})).unwrap();
                    sr.to_string().len() + rd.to_string().len()
                })
            })
            .collect();
        for h in handles {
            xfer += h.join().unwrap();
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!(
            "BENCH label={label} n={count} body={body_bytes}B conc={conc} reg_total_ms={reg_ms:.1} sr_rd_ms={elapsed_ms:.2} xfer_bytes={xfer} disk_bytes={disk_bytes} rss_kb={}",
            rss_kb()
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore]
fn synthetic_perf_matrix() {
    bench_case("kb", 100, 2048);
    bench_case("kb", 1000, 2048);
    bench_case("mb", 100, 1024 * 1024);
    // 10,000 KB-class synthetic store (disposable /tmp only)
    bench_case("kb", 10_000, 2048);
}
