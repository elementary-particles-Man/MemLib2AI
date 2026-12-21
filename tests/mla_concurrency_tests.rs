use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::SourceStore;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mla_conc_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("failed to create temp dir");
    dir
}

fn full_auth(subject: &str) -> AuthContext {
    AuthContext {
        subject: subject.into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["*".into()],
    }
}

#[test]
fn logical_path_is_separated_from_temp_filename() {
    let dir = temp_dir("logical_path");
    let store = SourceStore::open(&dir);
    let auth = full_auth("tester");

    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "/notes/../notes/sample.md",
            "content_utf8": "# Sample\nHello world"
        }),
    )
    .expect("register failed");

    let sha = reg["source_sha256"].as_str().unwrap();
    let insp = dispatch_tool(&store, &auth, "mla_inspect", json!({ "source_sha256": sha }))
        .expect("inspect failed");

    let rel = insp["relative_path"].as_str().unwrap();
    assert!(!rel.starts_with("reg-"), "temp filename leaked into catalog: {rel}");
    assert_eq!(rel, "notes/notes/sample.md");
    assert_eq!(insp["source_type"].as_str(), Some("md"));

    // Physical storage path stays content-addressed under sources/<sha256>/original.md
    let source_path = reg["source_path"].as_str().unwrap();
    assert!(source_path.contains(&format!("sources/{sha}/original.md")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_same_and_different_registrations_do_not_corrupt_catalog() {
    let dir = temp_dir("same_and_diff");
    let store = Arc::new(SourceStore::open(&dir));

    let handles: Vec<_> = (0..8)
        .map(|i| {
            let store = Arc::clone(&store);
            thread::spawn(move || {
                let auth = full_auth(&format!("ai-{i}"));
                let (path, content) = if i < 4 {
                    // 4 concurrent registrations of the exact same source content
                    ("notes/shared.md".to_string(), "shared identical content".to_string())
                } else {
                    // 4 concurrent registrations of distinct sources
                    (format!("notes/file{i}.md"), format!("unique body {i}"))
                };
                dispatch_tool(
                    &store,
                    &auth,
                    "mla_register",
                    json!({ "path": path, "content_utf8": content }),
                )
            })
        })
        .collect();

    for h in handles {
        h.join().expect("thread panicked").expect("register failed");
    }

    let records = store.list_records().expect("list records failed");
    assert_eq!(records.len(), 5, "expected 1 shared + 4 unique records");

    let unique: HashSet<&str> = records.iter().map(|r| r.source_sha256.as_str()).collect();
    assert_eq!(unique.len(), 5, "duplicate SHA-256 detected in catalog");
    for r in &records {
        let rel = r.relative_path.as_deref().unwrap_or("");
        assert!(!rel.starts_with("reg-"), "temp filename leaked: {rel}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_registration_with_search_and_read_and_perf_log() {
    let dir = temp_dir("concurrent_rw_perf");
    let store = Arc::new(SourceStore::open(&dir));
    let auth = full_auth("reader");

    let t_reg0 = Instant::now();
    let seed = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "notes/seed.md", "content_utf8": "needle in haystack with enough bytes" }),
    )
    .expect("seed register");
    let seed_reg_us = t_reg0.elapsed().as_micros();
    let seed_sha = seed["source_sha256"].as_str().unwrap().to_string();

    let writer_store = Arc::clone(&store);
    let writers: Vec<_> = (0..4)
        .map(|i| {
            let s = Arc::clone(&writer_store);
            thread::spawn(move || {
                let a = full_auth(&format!("writer-{i}"));
                let t0 = Instant::now();
                dispatch_tool(
                    &s,
                    &a,
                    "mla_register",
                    json!({ "path": format!("notes/gen{i}.md"), "content_utf8": format!("needle {i}") }),
                )
                .expect("concurrent register");
                t0.elapsed().as_micros()
            })
        })
        .collect();

    let t_search = Instant::now();
    let sr = dispatch_tool(
        &store,
        &auth,
        "mla_search",
        json!({ "sha": seed_sha, "needle_utf8": "needle", "limit": 5 }),
    )
    .expect("search during concurrent register");
    let search_us = t_search.elapsed().as_micros();
    assert_eq!(sr["matches"].as_array().unwrap().len(), 1);

    let t_read = Instant::now();
    let rd = dispatch_tool(
        &store,
        &auth,
        "mla_read",
        json!({ "sha": seed_sha, "start": 0, "end": 16, "resolution": "RAW" }),
    )
    .expect("read during concurrent register");
    let read_us = t_read.elapsed().as_micros();
    assert_eq!(rd["bytes"].as_array().unwrap().len(), 16);

    let mut max_writer_us = 0u128;
    for w in writers {
        max_writer_us = max_writer_us.max(w.join().expect("writer panicked"));
    }

    let records = store.list_records().expect("list records");
    assert_eq!(records.len(), 5);
    eprintln!(
        "MLA perf baseline: seed_register={}us max_concurrent_register={}us search={}us read_16b={}us records={}",
        seed_reg_us, max_writer_us, search_us, read_us, records.len()
    );

    let _ = std::fs::remove_dir_all(&dir);
}
