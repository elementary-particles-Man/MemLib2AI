use memlib2ai_core::media_integration::{
    audit_lossless_bundle, map_pointerized_span_to_original, process_markdown_media,
};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::semantic_tagger::{
    consolidate_candidates, observe_markdown_document, CandidateOrigin, ExternalCandidateInput,
    SemanticTagIndex, SourceAnchor, TagDictionary, TagPair,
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
        "mla_sem003_it_{}_{}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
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

fn auth_for(scope: &str) -> AuthContext {
    AuthContext {
        subject: "sem003-test".to_string(),
        permissions: vec![
            PermissionClass::Read,
            PermissionClass::Register,
            PermissionClass::OwnerAdmin,
        ],
        allowed_scopes: vec![scope.to_string()],
    }
}

#[test]
fn p2_p4_p5_p7_mixed_corpus_benchmark_and_span_binding() {
    let tmp = make_temp("corpus");
    let store = SourceStore::open(&tmp.0);
    let scope = "cosm-bench";
    let auth = auth_for(scope);

    // Real dictionary covering Japanese, English, compound concepts.
    let mut dict = TagDictionary::new("dict-v1");
    let t_media = TagPair { group_id: 1, tag_id: 1 };
    let t_ethics = TagPair { group_id: 1, tag_id: 2 };
    let t_semantic = TagPair { group_id: 1, tag_id: 3 };
    let t_rust = TagPair { group_id: 1, tag_id: 4 };
    let t_pdf = TagPair { group_id: 1, tag_id: 5 };
    dict.insert("メディア統合", t_media);
    dict.insert("存在共生", t_ethics);
    dict.insert("意味論", t_semantic);
    dict.insert("Rust", t_rust);
    dict.insert("PDF", t_pdf);

    // Build 5-document mixed Japanese/English corpus (design, report, chat, research, media MD).
    let mut sample_pdf = b"%PDF-1.5\n1 0 obj << /Type /Catalog >> endobj\n".to_vec();
    sample_pdf.extend_from_slice(&vec![b'%'; 512]);
    sample_pdf.extend_from_slice(b"\n%%EOF\n");
    let sample_pdf = sample_pdf.as_slice();
    let docs: Vec<(&str, String)> = vec![
        ("design/mla.md", "# 設計書\n\nMLAの意味論インデックスをRustで実装する。確定観測と推定候補を分離する。\n".into()),
        ("report/ethics.md", "# 報告書\n\n存在共生の倫理原典は利用開始時に提示するが採用は強要しない。\n".into()),
        ("chat/session.md", format!(
            "# 継続会話\n\n## ユーザー\nPDF仕様を確認します。\n\n[spec](data:application/pdf;base64,{})\n\nメディア統合と意味論の接続を検証します。\n\n[dup](data:application/pdf;base64,{})\n",
            b64_encode(sample_pdf),
            b64_encode(sample_pdf),
        )),
        ("research/tagger.md", "# 研究資料\n\nCOSM-TAGGの意味論観測はRustゼロ依存コアで決定論的に動作する。\n".into()),
        ("notes/mixed.md", "# 技術メモ\n\nRust実装のPDF最適化とメディア統合の比較記録。\n".into()),
    ];

    let mut idx = SemanticTagIndex::new(scope);
    let build_start = Instant::now();
    let mut exact_span_matches = 0usize;
    let mut total_mapped_spans = 0usize;

    for (doc_i, (path, body)) in docs.iter().enumerate() {
        let sha = sha256_hex(body.as_bytes());
        let mem_id = format!("corpus-doc-{doc_i}");
        let reg = dispatch_tool(
            &store,
            &auth,
            "mla_register",
            json!({
                "path": path,
                "content_utf8": body,
                "scope_id": scope,
                "memory_id": mem_id,
                "storage_mode": "chunk_pool"
            }),
        )
        .unwrap();
        let gen = reg["source_generation"].as_str().map(String::from);

        let report = process_markdown_media(&store, &sha, body.as_bytes(), scope, Some(&mem_id)).unwrap();
        let ptr_md = report
            .pointerized_path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .unwrap_or_else(|| body.clone());

        // P5: Verify lossless reconstruction & audit report on the media-attached MD!
        if doc_i == 2 {
            let audit = audit_lossless_bundle(&store, &auth, scope, Some(&mem_id), &sha).unwrap();
            assert!(audit.exact_original_reconstructible);
            assert!(audit.sha256_verified);
            assert!(audit.pointerized_md_bytes < body.len() as u64);
            eprintln!(
                "P5_AUDIT: orig={}B ptr={}B meta={}B sep={}B reconstructed_ok={}",
                body.len(),
                audit.pointerized_md_bytes,
                audit.restoration_meta_bytes,
                audit.separated_binary_bytes,
                audit.sha256_verified
            );
        }

        // P1 + P2: Observe pointerized MD with exact original_span mapping!
        let ext_cands = if doc_i == 0 {
            vec![ExternalCandidateInput {
                surface_label: "llm-suggested-topic".into(),
                is_statistical: true,
                pointerized_span: memlib2ai_core::semantic_tagger::ByteSpan { start: 0, end: 4 },
                producer: "ext-ai-mock".into(),
                rule: "suggestion".into(),
            }]
        } else {
            vec![]
        };
        let obs = observe_markdown_document(
            &ptr_md,
            &sha,
            gen.as_deref(),
            &report.span_segments,
            &dict,
            "p1",
            &ext_cands,
        );
        // Verify every mapped original_span points to the exact same UTF-8 substring!
        for c in &obs.raw_candidates {
            if c.span_kind == memlib2ai_core::semantic_tagger::SpanKind::Content
                && c.provenance.rule == "dict_exact"
            {
                if let Some(os) = c.provenance.original_span {
                    total_mapped_spans += 1;
                    let orig_slice = &body[os.start..os.end];
                    let ptr_slice = &ptr_md[c.provenance.pointerized_span.start..c.provenance.pointerized_span.end];
                    assert_eq!(orig_slice, ptr_slice, "span mismatch in {path}");
                    exact_span_matches += 1;
                }
            }
        }
        // Verify unmappable span crossing pointer returns None (never fabricates fake offset).
        if doc_i == 2 {
            assert_eq!(map_pointerized_span_to_original(&report.span_segments, 0, ptr_md.len()), None);
        }
        // External AI suggestion must stay StatisticalCandidate (never promoted to Confirmed).
        if doc_i == 0 {
            let cons = consolidate_candidates(obs.raw_candidates.clone(), Some(&dict));
            let ext = cons.iter().find(|c| c.normalized_label == "llm suggested topic").unwrap();
            assert_eq!(ext.origin, CandidateOrigin::StatisticalCandidate);
            assert!(ext.resolved_tag.is_none());
        }

        idx.index_document(
            SourceAnchor {
                doc_id: doc_i as u64 + 1,
                scope_id: scope.into(),
                memory_id: Some(mem_id),
                source_sha256: sha,
                source_generation: gen,
                byte_start: 0,
                byte_end: body.len() as u64,
            },
            obs.raw_candidates,
            &dict,
        )
        .unwrap();
    }
    let build_ms = build_start.elapsed().as_secs_f64() * 1000.0;
    assert!(exact_span_matches > 0 && exact_span_matches == total_mapped_spans);

    // Save Warm snapshot & measure size.
    let snap_path = idx.save_warm_snapshot(store.root()).unwrap();
    let snap_bytes = fs::metadata(&snap_path).unwrap().len();

    // P4: Query via real MCP mla_search(mode="semantic_tags") with compound AND/DIFF!
    let q_start = Instant::now();
    let sem_resp = dispatch_tool(
        &store,
        &auth,
        "mla_search",
        json!({
            "mode": "semantic_tags",
            "scope_id": scope,
            "include_all": [{"group_id": 1, "tag_id": 3}],
            "exclude": [{"group_id": 1, "tag_id": 1}]
        }),
    )
    .unwrap();
    let sem_query_us = q_start.elapsed().as_micros();
    // Docs with "意味論" (0, 2, 3) minus doc with "メディア統合" (2) => docs 0 and 3 (2 matches)!
    assert_eq!(sem_resp["count"], 2);

    // Baseline full-text scan timing over the same corpus.
    let ft_start = Instant::now();
    let ft_hits = docs
        .iter()
        .filter(|(_, b)| b.contains("意味論") && !b.contains("メディア統合"))
        .count();
    let ft_query_us = ft_start.elapsed().as_micros();
    assert_eq!(ft_hits, 2);

    // P4: Wrong scope MUST be forbidden!
    let other_auth = auth_for("unauthorized-scope");
    assert!(dispatch_tool(
        &store,
        &other_auth,
        "mla_search",
        json!({
            "mode": "semantic_tags",
            "scope_id": scope,
            "include_all": [{"group_id": 1, "tag_id": 3}]
        }),
    )
    .is_err());

    // P4: Logical forget immediately hides forgotten doc from MCP semantic_tags search!
    store.forget_memory(scope, "corpus-doc-0", "sem003-test").unwrap();
    let after_forget = dispatch_tool(
        &store,
        &auth,
        "mla_search",
        json!({
            "mode": "semantic_tags",
            "scope_id": scope,
            "include_all": [{"group_id": 1, "tag_id": 3}],
            "exclude": [{"group_id": 1, "tag_id": 1}]
        }),
    )
    .unwrap();
    assert_eq!(after_forget["count"], 1);

    eprintln!(
        "P7_BENCH: docs={} build_ms={:.2} snap_bytes={} sem_query_us={} ft_query_us={} exact_spans={}/{}",
        docs.len(),
        build_ms,
        snap_bytes,
        sem_query_us,
        ft_query_us,
        exact_span_matches,
        total_mapped_spans
    );
}
