use memlib2ai_core::media_integration::{load_pointerized_report_for, process_markdown_media};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::semantic_tagger::{
    evict_hot_scope, load_hot_or_warm, observe_markdown_document, IndexJob, IndexJobQueue,
    IndexJobState, SemanticIndexWorker, SemanticTagIndex, SourceAnchor, TagDictionary, TagPair,
    TagSetQuery,
};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "mla_sem005_{}_{}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn auth_for(scope: &str) -> AuthContext {
    AuthContext {
        subject: "sem005-test".to_string(),
        permissions: vec![
            PermissionClass::Read,
            PermissionClass::Register,
            PermissionClass::OwnerAdmin,
        ],
        allowed_scopes: vec![scope.to_string()],
    }
}

#[test]
fn p0_p5_resident_worker_e2e_and_forget_non_resurrection() {
    let tmp = make_temp("worker_e2e");
    let store = SourceStore::open(&tmp.0);
    let scope = "worker-scope";
    let auth = auth_for(scope);

    let mut dict = TagDictionary::new("v1");
    let t_rust = TagPair { group_id: 1, tag_id: 1 };
    let t_media = TagPair { group_id: 1, tag_id: 2 };
    dict.insert("rust", t_rust);
    dict.insert("media", t_media);

    // Register 2 documents (auto-enqueued into IndexJobQueue).
    let r1 = dispatch_tool(&store, &auth, "mla_register", json!({
        "path": "a/doc1.md", "content_utf8": "# Doc1\n\nRust and media pipeline.\n",
        "scope_id": scope, "memory_id": "m-1", "storage_mode": "chunk_pool"
    })).unwrap();
    let r2 = dispatch_tool(&store, &auth, "mla_register", json!({
        "path": "a/doc2.md", "content_utf8": "# Doc2\n\nRust only document.\n",
        "scope_id": scope, "memory_id": "m-2", "storage_mode": "chunk_pool"
    })).unwrap();
    let _ = (r1, r2);

    // Start resident worker in isolated test environment.
    let mut worker = SemanticIndexWorker::start(
        tmp.0.clone(),
        dict.clone(),
        "p1".to_string(),
        "worker-1".to_string(),
        Duration::from_millis(20),
    );
    let q = IndexJobQueue::open(&tmp.0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let jobs = q.list().unwrap();
        if jobs.len() == 2 && jobs.iter().all(|j| j.state == IndexJobState::Indexed) {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    worker.stop();
    let jobs = q.list().unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs.iter().all(|j| j.state == IndexJobState::Indexed));

    // Query via real MCP mla_search(mode="semantic_tags") -> Warm then Hot (Arc-shared)!
    let _ = evict_hot_scope(&tmp.0, scope);
    let s1 = dispatch_tool(&store, &auth, "mla_search", json!({
        "mode": "semantic_tags", "scope_id": scope,
        "include_all": [{"group_id": 1, "tag_id": 1}]
    })).unwrap();
    assert_eq!(s1["cache_tier"], "warm");
    assert_eq!(s1["count"], 2);

    let s2 = dispatch_tool(&store, &auth, "mla_search", json!({
        "mode": "semantic_tags", "scope_id": scope,
        "include_all": [{"group_id": 1, "tag_id": 1}]
    })).unwrap();
    assert_eq!(s2["cache_tier"], "hot");
    assert_eq!(s2["count"], 2);

    // Logical forget immediately hides m-1 and survives restart/reload.
    store.forget_memory(scope, "m-1", "sem005-test").unwrap();
    let _ = evict_hot_scope(&tmp.0, scope);
    let s3 = dispatch_tool(&store, &auth, "mla_search", json!({
        "mode": "semantic_tags", "scope_id": scope,
        "include_all": [{"group_id": 1, "tag_id": 1}]
    })).unwrap();
    assert_eq!(s3["count"], 1);
    assert_eq!(s3["anchors"][0]["memory_id"], "m-2");
}

#[test]
fn p1_concurrent_enqueue_and_fenced_claim() {
    let tmp = make_temp("p1_conc");
    let q = Arc::new(IndexJobQueue::open(&tmp.0));
    let mut handles = Vec::new();
    for t in 0..4u32 {
        let qc = Arc::clone(&q);
        handles.push(thread::spawn(move || {
            for i in 0..10u32 {
                let sha = sha256_hex(format!("doc-{t}-{i}").as_bytes());
                let jid = IndexJobQueue::make_job_id("s", &sha, Some(&format!("m-{t}-{i}")), "v1");
                qc.enqueue(IndexJob {
                    job_id: jid,
                    scope_id: "s".into(),
                    memory_id: Some(format!("m-{t}-{i}")),
                    source_sha256: sha,
                    source_generation: None,
                    dictionary_version: "v1".into(),
                    state: IndexJobState::Unindexed,
                    attempts: 0,
                    last_error: None,
                    worker_id: None,
                    lease_epoch: 0,
                })
                .unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    // Zero lost jobs under concurrent flock-protected enqueue!
    assert_eq!(q.list().unwrap().len(), 40);

    // Fencing: stale worker cannot overwrite after recovery + reclaim.
    let c1 = q.claim_next_for_worker("w1").unwrap().unwrap();
    assert_eq!(q.recover_interrupted().unwrap(), 1);
    let c2 = q.claim_next_for_worker("w2").unwrap().unwrap();
    assert_eq!(c1.job_id, c2.job_id);
    assert!(c2.lease_epoch > c1.lease_epoch);
    assert!(q.mark_indexed_fenced(&c1.job_id, "w1", c1.lease_epoch).is_err());
    assert!(q.mark_indexed_fenced(&c2.job_id, "w2", c2.lease_epoch).is_ok());
}

#[test]
fn p2_arc_hot_cache_shares_pointer_and_invalidates_same_size_update() {
    let tmp = make_temp("p2_arc");
    let scope = "arc-scope";
    let mut dict = TagDictionary::new("v1");
    let t1 = TagPair { group_id: 1, tag_id: 1 };
    dict.insert("alpha", t1);

    let mut idx = SemanticTagIndex::new(scope);
    idx.index_document(
        SourceAnchor {
            doc_id: 1, scope_id: scope.into(), memory_id: Some("m1".into()),
            source_sha256: "aa".repeat(32), source_generation: None, byte_start: 0, byte_end: 5,
        },
        observe_markdown_document("alpha\n", &"aa".repeat(32), None, &[], &dict, "p1", &[]).raw_candidates,
        &dict,
    ).unwrap();
    idx.save_warm_snapshot(&tmp.0).unwrap();
    let _ = evict_hot_scope(&tmp.0, scope);

    let (a1, tier1) = load_hot_or_warm(&tmp.0, scope).unwrap();
    let (a2, tier2) = load_hot_or_warm(&tmp.0, scope).unwrap();
    assert_eq!(tier1, "warm");
    assert_eq!(tier2, "hot");
    assert!(Arc::ptr_eq(&a1, &a2), "Hot cache must share Arc without cloning index");

    // Same-byte-length replacement with different content must invalidate Hot cache!
    let mut idx2 = SemanticTagIndex::new(scope);
    idx2.index_document(
        SourceAnchor {
            doc_id: 1, scope_id: scope.into(), memory_id: Some("m2".into()),
            source_sha256: "aa".repeat(32), source_generation: None, byte_start: 0, byte_end: 5,
        },
        observe_markdown_document("alpha\n", &"aa".repeat(32), None, &[], &dict, "p1", &[]).raw_candidates,
        &dict,
    ).unwrap();
    idx2.save_warm_snapshot(&tmp.0).unwrap();
    let (a3, tier3) = load_hot_or_warm(&tmp.0, scope).unwrap();
    assert_eq!(tier3, "warm");
    assert!(!Arc::ptr_eq(&a1, &a3));
}

#[test]
fn p4_compressed_only_metadata_readback() {
    let tmp = make_temp("p4_zst_only");
    let store = SourceStore::open(&tmp.0);
    let scope = "zst-only";
    let mut pdf = b"%PDF-1.5\n".to_vec();
    pdf.extend_from_slice(&vec![b'%'; 512]);
    pdf.extend_from_slice(b"\n%%EOF\n");
    let b64 = {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut o = String::new();
        for c in pdf.chunks(3) {
            let n = ((c[0] as u32) << 16) | ((*c.get(1).unwrap_or(&0) as u32) << 8) | (*c.get(2).unwrap_or(&0) as u32);
            o.push(T[((n >> 18) & 63) as usize] as char);
            o.push(T[((n >> 12) & 63) as usize] as char);
            o.push(if c.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
            o.push(if c.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
        }
        o
    };
    let md = format!("# zst\n\n[p](data:application/pdf;base64,{b64})\n");
    let sha = sha256_hex(md.as_bytes());
    let rep = process_markdown_media(&store, &sha, md.as_bytes(), scope, Some("m-zst")).unwrap();
    let dir = tmp.0.join("representations").join("by-memory").join(&rep.logical_rep_key);
    assert!(dir.join("pointerized.meta.zst").exists());
    // Remove uncompressed JSON in isolated test dir to prove zst-only readback works!
    fs::remove_file(dir.join("pointerized.json")).unwrap();
    let loaded = load_pointerized_report_for(&tmp.0, scope, Some("m-zst"), &sha).unwrap();
    assert_eq!(loaded.md_sha256, sha);
    assert_eq!(loaded.entries.len(), 1);
}

#[test]
fn p3_p6_scaled_1000_and_10000_benchmark_and_breakdown() {
    let tmp = make_temp("p6_scale");
    let scope = "scale-10k";
    let mut dict = TagDictionary::new("v1");
    let tags = [
        ("rust", TagPair { group_id: 1, tag_id: 1 }),
        ("mla", TagPair { group_id: 1, tag_id: 2 }),
        ("tmpfs", TagPair { group_id: 1, tag_id: 3 }),
        ("media", TagPair { group_id: 1, tag_id: 4 }),
        ("semantic", TagPair { group_id: 1, tag_id: 5 }),
        ("ethics", TagPair { group_id: 1, tag_id: 6 }),
    ];
    for (k, v) in tags {
        dict.insert(k, v);
    }

    for n in [1_000usize, 10_000usize] {
        let mut idx = SemanticTagIndex::new(scope);
        let t_build = Instant::now();
        for i in 0..n {
            let kw1 = tags[i % tags.len()].0;
            let kw2 = tags[(i + 1) % tags.len()].0;
            let txt = format!("# Synth {i}\n\nNote on {kw1} and {kw2} in corpus.\n");
            let sha = format!("{i:064x}");
            let obs = observe_markdown_document(&txt, &sha, None, &[], &dict, "p1", &[]);
            idx.index_document(
                SourceAnchor {
                    doc_id: i as u64 + 1,
                    scope_id: scope.into(),
                    memory_id: Some(format!("d-{i}")),
                    source_sha256: sha,
                    source_generation: None,
                    byte_start: 0,
                    byte_end: txt.len() as u64,
                },
                obs.raw_candidates,
                &dict,
            )
            .unwrap();
        }
        let build_ms = t_build.elapsed().as_secs_f64() * 1000.0;
        let snap = idx.save_warm_snapshot(&tmp.0).unwrap();
        let json_bytes = fs::metadata(&snap).unwrap().len();
        let zst_bytes = fs::metadata(snap.with_extension("json.zst")).map(|m| m.len()).unwrap_or(0);
        let breakdown = idx.component_byte_breakdown();

        let query = TagSetQuery {
            include_all: vec![tags[0].1, tags[1].1],
            include_any: vec![],
            exclude: vec![],
        };
        let t_hot = Instant::now();
        let hits = idx.query_compound(&query).len();
        let hot_us = t_hot.elapsed().as_micros();

        // Exact expected count: i % 6 == 0 (kw1=rust, kw2=mla) -> ceil(n / 6).
        let expected = (n + 5) / 6;
        assert_eq!(hits, expected);

        eprintln!(
            "P6_SCALE: n={n} build_ms={build_ms:.2} json_bytes={json_bytes} zst_bytes={zst_bytes} hot_us={hot_us} hits={hits} breakdown={breakdown:?}"
        );
    }
}
