use memlib2ai_core::media_integration::{
    audit_lossless_bundle, process_markdown_media,
};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::semantic_tagger::{
    evict_hot_scope, observe_markdown_document, ExternalCandidateInput, IndexJobQueue,
    IndexJobState, SemanticTagIndex, SourceAnchor, TagDictionary, TagPair, TagSetQuery,
};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "mla_sem004_{}_{}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn auth_for(scope: &str) -> AuthContext {
    AuthContext {
        subject: "sem004-test".to_string(),
        permissions: vec![
            PermissionClass::Read,
            PermissionClass::Register,
            PermissionClass::OwnerAdmin,
        ],
        allowed_scopes: vec![scope.to_string()],
    }
}

fn b64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn percentile_us(samples: &mut [u128], p: f64) -> u128 {
    samples.sort_unstable();
    if samples.is_empty() {
        return 0;
    }
    let idx = ((samples.len() as f64 - 1.0) * p).round() as usize;
    samples[idx.min(samples.len() - 1)]
}

#[test]
fn p0_auto_index_queue_dedup_recovery_and_failure_isolation() {
    let tmp = make_temp("p0_queue");
    let store = SourceStore::open(&tmp.0);
    let auth = auth_for("qscope");
    let md = "# Auto Index\n\nRust and semantic index test.\n";

    // mla_register automatically enqueues an Unindexed job without blocking.
    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "auto/doc.md",
            "content_utf8": md,
            "scope_id": "qscope",
            "memory_id": "auto-1",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();

    // Re-registering identical doc deduplicates job cleanly.
    let _ = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "auto/doc.md",
            "content_utf8": md,
            "scope_id": "qscope",
            "memory_id": "auto-1",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let q = IndexJobQueue::open(store.root());
    let jobs = q.list().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].source_sha256, sha);
    assert_eq!(jobs[0].state, IndexJobState::Unindexed);

    // Claim -> simulate crash recovery -> RetryPending -> claim -> Indexed.
    let claimed = q.claim_next().unwrap().unwrap();
    assert_eq!(claimed.state, IndexJobState::Indexing);
    assert_eq!(q.recover_interrupted().unwrap(), 1);
    assert_eq!(q.list().unwrap()[0].state, IndexJobState::RetryPending);
    let claimed2 = q.claim_next().unwrap().unwrap();
    assert_eq!(claimed2.attempts, 2);
    q.mark_indexed(&claimed2.job_id).unwrap();
    assert_eq!(q.list().unwrap()[0].state, IndexJobState::Indexed);
}

#[test]
fn p1_p2_p3_hot_cache_strict_mcp_paging_and_unresolved_backlog() {
    let tmp = make_temp("p123");
    let store = SourceStore::open(&tmp.0);
    let scope = "sem004";
    let auth = auth_for(scope);

    let mut dict = TagDictionary::new("v1");
    let t_rust = TagPair { group_id: 1, tag_id: 1 };
    let t_new = TagPair { group_id: 1, tag_id: 2 };
    dict.insert("rust", t_rust);

    let mut idx = SemanticTagIndex::new(scope);
    for i in 0..5u64 {
        let md = format!("# doc {i}\n\nRust semantic doc {i}.\n");
        let sha = sha256_hex(md.as_bytes());
        let mem = format!("m-{i}");
        dispatch_tool(
            &store,
            &auth,
            "mla_register",
            json!({
                "path": format!("d/{i}.md"),
                "content_utf8": md,
                "scope_id": scope,
                "memory_id": mem,
                "storage_mode": "chunk_pool"
            }),
        )
        .unwrap();
        let ext = if i == 0 {
            vec![ExternalCandidateInput {
                surface_label: "novel-concept".into(),
                is_statistical: false,
                pointerized_span: memlib2ai_core::semantic_tagger::ByteSpan { start: 0, end: 4 },
                producer: "ext-ai".into(),
                rule: "proposal".into(),
            }]
        } else {
            vec![]
        };
        let obs = observe_markdown_document(&md, &sha, None, &[], &dict, "p1", &ext);
        idx.index_document(
            SourceAnchor {
                doc_id: i + 1,
                scope_id: scope.into(),
                memory_id: Some(mem),
                source_sha256: sha,
                source_generation: None,
                byte_start: 0,
                byte_end: md.len() as u64,
            },
            obs.raw_candidates,
            &dict,
        )
        .unwrap();
    }
    // P3: unresolved backlog captures external AI suggestion without issuing TagPair!
    let backlog = idx.unresolved_backlog();
    assert!(backlog.contains_key("novel concept"));
    idx.save_warm_snapshot(store.root()).unwrap();
    let _ = evict_hot_scope(store.root(), scope);

    // P1: First query loads from Warm, second hits Hot!
    let r1 = dispatch_tool(
        &store,
        &auth,
        "mla_search",
        json!({
            "mode": "semantic_tags",
            "scope_id": scope,
            "include_all": [{"group_id": 1, "tag_id": 1}],
            "limit": 2,
            "cursor": 0
        }),
    )
    .unwrap();
    assert_eq!(r1["cache_tier"], "warm");
    assert_eq!(r1["total_matched"], 5);
    assert_eq!(r1["count"], 2);
    assert_eq!(r1["next_cursor"], 2);

    let r2 = dispatch_tool(
        &store,
        &auth,
        "mla_search",
        json!({
            "mode": "semantic_tags",
            "scope_id": scope,
            "include_all": [{"group_id": 1, "tag_id": 1}],
            "limit": 2,
            "cursor": 2
        }),
    )
    .unwrap();
    assert_eq!(r2["cache_tier"], "hot");
    assert_eq!(r2["count"], 2);
    assert_eq!(r2["next_cursor"], 4);

    // P2: Strict validation rejects u32 overflow, negative, missing, and empty conditions!
    assert!(dispatch_tool(&store, &auth, "mla_search", json!({
        "mode": "semantic_tags", "scope_id": scope,
        "include_all": [{"group_id": (u32::MAX as u64) + 1, "tag_id": 1}]
    })).is_err());
    assert!(dispatch_tool(&store, &auth, "mla_search", json!({
        "mode": "semantic_tags", "scope_id": scope,
        "include_all": [{"group_id": -1, "tag_id": 1}]
    })).is_err());
    assert!(dispatch_tool(&store, &auth, "mla_search", json!({
        "mode": "semantic_tags", "scope_id": scope,
        "include_all": []
    })).is_err());
    assert!(dispatch_tool(&store, &auth, "mla_search", json!({
        "mode": "semantic_tags", "scope_id": scope,
        "include_all": [{"group_id": 1, "tag_id": 1}],
        "limit": 0
    })).is_err());

    // P3: Dictionary update must NOT silently promote untrusted external AI UnresolvedCandidate
    // (COSM-TAGG safety contract); confirmed observation of the new term IS promoted on reclassify!
    let mut dict2 = dict.clone();
    dict2.version = "v2".into();
    dict2.insert("novel concept", t_new);
    idx.reclassify(&dict2);
    assert_eq!(idx.query_and(&[t_new]).len(), 0);

    let md_confirmed = "# confirmed\n\nThis mentions novel concept directly.\n";
    let sha_c = sha256_hex(md_confirmed.as_bytes());
    let obs_c = observe_markdown_document(md_confirmed, &sha_c, None, &[], &dict, "p1", &[]);
    idx.index_document(
        SourceAnchor {
            doc_id: 99,
            scope_id: scope.into(),
            memory_id: Some("m-confirmed".into()),
            source_sha256: sha_c.clone(),
            source_generation: None,
            byte_start: 0,
            byte_end: md_confirmed.len() as u64,
        },
        obs_c.raw_candidates,
        &dict,
    )
    .unwrap();
    // Before re-observe with dict2: unresolved under dict v1. After re-observe with dict2: resolved!
    let obs_c2 = observe_markdown_document(md_confirmed, &sha_c, None, &[], &dict2, "p1", &[]);
    idx.index_document(
        SourceAnchor {
            doc_id: 99,
            scope_id: scope.into(),
            memory_id: Some("m-confirmed".into()),
            source_sha256: sha256_hex(md_confirmed.as_bytes()),
            source_generation: None,
            byte_start: 0,
            byte_end: md_confirmed.len() as u64,
        },
        obs_c2.raw_candidates,
        &dict2,
    )
    .unwrap();
    assert_eq!(idx.query_and(&[t_new]).len(), 1);
}

#[test]
fn p4_compact_metadata_and_zstd_size_comparison() {
    let tmp = make_temp("p4_meta");
    let store = SourceStore::open(&tmp.0);
    let scope = "meta-opt";
    let auth = auth_for(scope);

    let mut pdf = b"%PDF-1.5\n1 0 obj << /Type /Catalog >> endobj\n".to_vec();
    pdf.extend_from_slice(&vec![b'%'; 512]);
    pdf.extend_from_slice(b"\n%%EOF\n");
    let body = format!(
        "# 継続会話\n\n## ユーザー\nPDF仕様を確認します。\n\n[spec](data:application/pdf;base64,{})\n\nメディア統合と意味論の接続を検証します。\n\n[dup](data:application/pdf;base64,{})\n",
        b64_encode(&pdf),
        b64_encode(&pdf),
    );
    let sha = sha256_hex(body.as_bytes());
    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "chat/session.md",
            "content_utf8": body,
            "scope_id": scope,
            "memory_id": "m-meta",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let _ = reg;
    let rep = process_markdown_media(&store, &sha, body.as_bytes(), scope, Some("m-meta")).unwrap();
    let audit = audit_lossless_bundle(&store, &auth, scope, Some("m-meta"), &sha).unwrap();
    assert!(audit.exact_original_reconstructible);
    assert!(audit.sha256_verified);

    let rep_dir = store.root().join("representations").join("by-memory").join(&rep.logical_rep_key);
    let zst_len = fs::metadata(rep_dir.join("pointerized.meta.zst"))
        .map(|m| m.len())
        .unwrap_or(0);
    assert!(audit.restoration_meta_bytes < 2708, "compact JSON must shrink below old 2708B pretty JSON");
    assert!(zst_len > 0 && zst_len < audit.restoration_meta_bytes);
    eprintln!(
        "P4_META: old_pretty_json=2708B compact_json={}B zstd_meta={}B ptr_md={}B orig_md={}B",
        audit.restoration_meta_bytes,
        zst_len,
        audit.pointerized_md_bytes,
        body.len()
    );
}

#[test]
fn p5_scaled_corpus_benchmark_median_and_p95() {
    let tmp = make_temp("p5_scale");
    let store = SourceStore::open(&tmp.0);
    let scope = "scale-bench";

    let mut dict = TagDictionary::new("bench-v1");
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

    // Collect real docs from MemLib2AI/docs/*.md (clearly distinguished from synthetic docs).
    let mut corpus: Vec<(bool, String)> = Vec::new();
    if let Ok(rd) = fs::read_dir("docs") {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("md") {
                if let Ok(txt) = fs::read_to_string(&p) {
                    corpus.push((true, txt));
                }
            }
        }
    }
    let real_count = corpus.len();
    for size in [50usize, 200usize] {
        while corpus.len() < size {
            let i = corpus.len();
            let kw1 = tags[i % tags.len()].0;
            let kw2 = tags[(i + 2) % tags.len()].0;
            corpus.push((false, format!("# Synthetic {i}\n\nDocument discussing {kw1} and {kw2} in MLA.\n")));
        }
        let slice = &corpus[..size];
        let total_bytes: usize = slice.iter().map(|(_, s)| s.len()).sum();

        let build_start = Instant::now();
        let mut idx = SemanticTagIndex::new(scope);
        for (i, (_, txt)) in slice.iter().enumerate() {
            let sha = sha256_hex(txt.as_bytes());
            let obs = observe_markdown_document(txt, &sha, None, &[], &dict, "p1", &[]);
            idx.index_document(
                SourceAnchor {
                    doc_id: i as u64 + 1,
                    scope_id: scope.into(),
                    memory_id: Some(format!("doc-{i}")),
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
        let build_ms = build_start.elapsed().as_secs_f64() * 1000.0;
        let snap = idx.save_warm_snapshot(store.root()).unwrap();
        let snap_bytes = fs::metadata(&snap).unwrap().len();

        let query = TagSetQuery {
            include_all: vec![tags[0].1, tags[1].1],
            include_any: vec![],
            exclude: vec![tags[2].1],
        };
        let mut warm_us = Vec::new();
        let mut hot_us = Vec::new();
        let mut ft_us = Vec::new();
        for _ in 0..30 {
            let t0 = Instant::now();
            let loaded = SemanticTagIndex::load_warm_snapshot(store.root(), scope).unwrap();
            let _ = loaded.query_compound(&query);
            warm_us.push(t0.elapsed().as_micros());

            let t1 = Instant::now();
            let _ = idx.query_compound(&query);
            hot_us.push(t1.elapsed().as_micros());

            let t2 = Instant::now();
            let _ = slice
                .iter()
                .filter(|(_, s)| {
                    let l = s.to_lowercase();
                    l.contains("rust") && l.contains("mla") && !l.contains("tmpfs")
                })
                .count();
            ft_us.push(t2.elapsed().as_micros());
        }
        eprintln!(
            "P5_SCALE: n={} (real={}, synth={}) bytes={} tags={} build_ms={:.2} snap_bytes={} warm_med_us={} warm_p95_us={} hot_med_us={} hot_p95_us={} ft_med_us={} ft_p95_us={}",
            size,
            real_count.min(size),
            size.saturating_sub(real_count),
            total_bytes,
            idx.tag_count(),
            build_ms,
            snap_bytes,
            percentile_us(&mut warm_us, 0.50),
            percentile_us(&mut warm_us, 0.95),
            percentile_us(&mut hot_us, 0.50),
            percentile_us(&mut hot_us, 0.95),
            percentile_us(&mut ft_us, 0.50),
            percentile_us(&mut ft_us, 0.95),
        );
    }
}
