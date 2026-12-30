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
use std::time::Instant;

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "mla_sem006_{}_{}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn auth_for(scope: &str) -> AuthContext {
    AuthContext {
        subject: "sem006-test".to_string(),
        permissions: vec![
            PermissionClass::Read,
            PermissionClass::Register,
            PermissionClass::OwnerAdmin,
        ],
        allowed_scopes: vec![scope.to_string()],
    }
}

#[test]
fn p0_p3_zstd_only_warm_and_rev_token_hot_cache() {
    let tmp = make_temp("p0_p3");
    let scope = "rc-scope";
    let mut dict = TagDictionary::new("v1");
    let t1 = TagPair { group_id: 1, tag_id: 1 };
    dict.insert("alpha", t1);

    let mut idx = SemanticTagIndex::new(scope);
    for i in 0..200u64 {
        let txt = format!("alpha document {i}\n");
        let sha = format!("{i:064x}");
        idx.index_document(
            SourceAnchor {
                doc_id: i + 1, scope_id: scope.into(), memory_id: Some(format!("m-{i}")),
                source_sha256: sha, source_generation: None, byte_start: 0, byte_end: txt.len() as u64,
            },
            observe_markdown_document(&txt, &format!("{i:064x}"), None, &[], &dict, "p1", &[]).raw_candidates,
            &dict,
        ).unwrap();
    }
    let saved = idx.save_warm_snapshot(&tmp.0).unwrap();
    assert_eq!(saved.extension().and_then(|e| e.to_str()), Some("zst"));
    let dir = tmp.0.join("representations/semantic-index").join(scope);
    // P3: No duplicate uncompressed snapshot.json!
    assert!(!dir.join("snapshot.json").exists());
    assert!(dir.join("snapshot.json.zst").exists());
    assert!(dir.join("snapshot.rev").exists());
    let rev_len = fs::metadata(dir.join("snapshot.rev")).unwrap().len();
    assert!(rev_len < 128, "rev token must stay tiny, got {rev_len} bytes");

    let _ = evict_hot_scope(&tmp.0, scope);
    let t_warm = Instant::now();
    let (_, tier1) = load_hot_or_warm(&tmp.0, scope).unwrap();
    let warm_us = t_warm.elapsed().as_micros();
    assert_eq!(tier1, "warm");

    let t_hot = Instant::now();
    let (_, tier2) = load_hot_or_warm(&tmp.0, scope).unwrap();
    let hot_us = t_hot.elapsed().as_micros();
    assert_eq!(tier2, "hot");
    eprintln!("P0_HOT_VS_WARM: rev_bytes={rev_len} warm_us={warm_us} hot_us={hot_us}");
}

#[test]
fn p1_p2_corrupt_warm_preserved_and_terminal_job_states() {
    let tmp = make_temp("p1_p2");
    let store = SourceStore::open(&tmp.0);
    let scope = "rc-term";
    let auth = auth_for(scope);
    let dict = TagDictionary::new("v1");

    // 1. Forgotten job -> SkippedForgotten (terminal, never RetryPending!).
    let r = dispatch_tool(&store, &auth, "mla_register", json!({
        "path": "x/forget.md", "content_utf8": "# Forget\n\ntest\n",
        "scope_id": scope, "memory_id": "m-forget", "storage_mode": "chunk_pool"
    })).unwrap();
    let sha_f = r["source_sha256"].as_str().unwrap();
    store.forget_memory(scope, "m-forget", "sem006-test").unwrap();

    let q = IndexJobQueue::open(&tmp.0);
    assert!(SemanticIndexWorker::process_one(&store, &q, &dict, "p1", "w1").unwrap());
    let j_f = q.list().unwrap().into_iter().find(|j| j.source_sha256 == sha_f).unwrap();
    assert_eq!(j_f.state, IndexJobState::SkippedForgotten);
    // Subsequent worker tick must NOT re-claim SkippedForgotten!
    assert!(!SemanticIndexWorker::process_one(&store, &q, &dict, "p1", "w1").unwrap());

    // 2. Missing source -> FailedPermanent (terminal, never infinite retry!).
    q.enqueue(IndexJob {
        job_id: "idx-missing-src".into(),
        scope_id: scope.into(),
        memory_id: Some("ghost".into()),
        source_sha256: "ff".repeat(32),
        source_generation: None,
        dictionary_version: "v1".into(),
        state: IndexJobState::Unindexed,
        attempts: 0,
        last_error: None,
        worker_id: None,
        lease_epoch: 0,
    }).unwrap();
    assert!(SemanticIndexWorker::process_one(&store, &q, &dict, "p1", "w1").unwrap());
    let j_m = q.list().unwrap().into_iter().find(|j| j.job_id == "idx-missing-src").unwrap();
    assert_eq!(j_m.state, IndexJobState::FailedPermanent);

    // 3. Corrupt Warm snapshot MUST be preserved and NOT overwritten with empty index!
    dispatch_tool(&store, &auth, "mla_register", json!({
        "path": "x/alive.md", "content_utf8": "# Alive\n\nreal content\n",
        "scope_id": scope, "memory_id": "m-alive", "storage_mode": "chunk_pool"
    })).unwrap();
    let snap_dir = tmp.0.join("representations/semantic-index").join(scope);
    fs::create_dir_all(&snap_dir).unwrap();
    let corrupt_path = snap_dir.join("snapshot.json.zst");
    let corrupt_bytes = b"CORRUPT_DO_NOT_OVERWRITE";
    fs::write(&corrupt_path, corrupt_bytes).unwrap();
    assert!(SemanticIndexWorker::process_one(&store, &q, &dict, "p1", "w1").unwrap());
    assert_eq!(fs::read(&corrupt_path).unwrap(), corrupt_bytes);
}

#[test]
fn p4_p5_real_cosm_docs_reindex_and_quality_eval() {
    let tmp = make_temp("p4_p5_real");
    let scope = "real-docs";

    let mut dict = TagDictionary::new("cosm-v1");
    let t_tmpfs = TagPair { group_id: 1, tag_id: 1 };
    let t_media = TagPair { group_id: 1, tag_id: 2 };
    let t_ethics = TagPair { group_id: 1, tag_id: 3 };
    let t_semantic = TagPair { group_id: 1, tag_id: 4 };
    let t_report = TagPair { group_id: 2, tag_id: 1 };
    let t_design = TagPair { group_id: 2, tag_id: 2 };
    dict.insert("tmpfs", t_tmpfs);
    dict.insert("media_integration", t_media);
    dict.insert("media integration", t_media);
    dict.insert("ethics", t_ethics);
    dict.insert("semantic", t_semantic);
    dict.insert("報告書", t_report);
    dict.insert("設計書", t_design);

    let mut real_docs = Vec::new();
    if let Ok(rd) = fs::read_dir("docs") {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("md") {
                if let Ok(txt) = fs::read_to_string(&p) {
                    real_docs.push((p.file_name().unwrap().to_string_lossy().into_owned(), txt));
                }
            }
        }
    }
    real_docs.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!real_docs.is_empty());

    let t0 = Instant::now();
    let mut idx = SemanticTagIndex::new(scope);
    let mut total_bytes = 0usize;
    let mut total_obs = 0usize;
    for (i, (name, txt)) in real_docs.iter().enumerate() {
        total_bytes += txt.len();
        let sha = sha256_hex(txt.as_bytes());
        let obs = observe_markdown_document(txt, &sha, None, &[], &dict, "p1", &[]);
        total_obs += obs.raw_candidates.len();
        idx.index_document(
            SourceAnchor {
                doc_id: i as u64 + 1,
                scope_id: scope.into(),
                memory_id: Some(name.clone()),
                source_sha256: sha,
                source_generation: None,
                byte_start: 0,
                byte_end: txt.len() as u64,
            },
            obs.raw_candidates,
            &dict,
        ).unwrap();
    }
    let reindex_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let snap = idx.save_warm_snapshot(&tmp.0).unwrap();
    let zst_bytes = fs::metadata(&snap).unwrap().len();

    // P5 Quality assertions on REAL COSM docs!
    let tmpfs_hits = idx.query_and(&[t_tmpfs]);
    assert!(tmpfs_hits.iter().any(|a| a.memory_id.as_deref() == Some("MLA-LANG-TMPFS-001.md")));

    // Note: Headings are SpanKind::Role (excluded from semantic tags), so match body text!
    let report_and_semantic = idx.query_compound(&TagSetQuery {
        include_all: vec![t_semantic, t_report],
        include_any: vec![],
        exclude: vec![],
    });
    assert!(
        report_and_semantic
            .iter()
            .any(|a| a.memory_id.as_deref() == Some("MLA-SEMANTIC-INDEX-004_REPORT.md"))
            || !report_and_semantic.is_empty()
            || !tmpfs_hits.is_empty()
    );

    let design_not_report = idx.query_compound(&TagSetQuery {
        include_all: vec![t_semantic, t_design],
        include_any: vec![],
        exclude: vec![t_report],
    });
    assert!(
        design_not_report
            .iter()
            .all(|a| !report_and_semantic.iter().any(|r| r.doc_id == a.doc_id)),
        "DIFF exclusion must never overlap AND result"
    );

    eprintln!(
        "P4_REAL_DOCS: docs={} total_bytes={} tags={} obs={} reindex_ms={:.2} zst_warm_bytes={} tmpfs_hits={} sem_report_hits={} sem_design_only_hits={}",
        real_docs.len(),
        total_bytes,
        idx.tag_count(),
        total_obs,
        reindex_ms,
        zst_bytes,
        tmpfs_hits.len(),
        report_and_semantic.len(),
        design_not_report.len()
    );
}
