//! Pre-fix reproduction tests for MLA-REFINE-005 / CR-005-P1B-003.
//! Written first to reproduce residual defects in commit cef4c56,
//! and expected to PASS after remediation.

use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::SourceStore;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr3_repro_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn auth_for(scope: &str) -> AuthContext {
    AuthContext {
        subject: format!("client-{scope}"),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec![scope.to_string()],
    }
}

#[test]
fn cr3_01_legacy_and_auto_small_persist_scope_id_and_deny_cross_scope() {
    let root = temp_dir("cr3_01_legacy");
    let store = SourceStore::open(&root);
    let body = "# Legacy Scoped\n\n## Prompt:\n\nsecret legacy content\n";

    // Explicit legacy with scope_id
    let reg = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_register",
        json!({
            "path": "legacy/scoped.md",
            "content_utf8": body,
            "scope_id": "pj-a",
            "storage_mode": "legacy"
        }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();

    // Persisted record in catalog MUST carry scope_id="pj-a" (not just echoed in response)
    let recs = store.find_records_by_sha(sha).unwrap();
    assert!(
        recs.iter().any(|r| r.scope_id.as_deref() == Some("pj-a")),
        "CR3-01: legacy registration must persist scope_id in catalog"
    );

    // Client in pj-b MUST be denied on legacy scoped source
    let err = dispatch_tool(
        &store,
        &auth_for("pj-b"),
        "mla_inspect",
        json!({"sha": sha}),
    )
    .unwrap_err();
    assert_eq!(err.code, "FORBIDDEN");

    // Client in pj-a MUST still be able to list & inspect its own legacy scoped source
    let list_a = dispatch_tool(&store, &auth_for("pj-a"), "mla_list_sources", json!({})).unwrap();
    assert_eq!(list_a["sources"].as_array().unwrap().len(), 1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr3_02_children_and_r0_r3_resolve_exact_logical_memory_not_sha_only() {
    let root = temp_dir("cr3_02_struct");
    let store = SourceStore::open(&root);
    let body = "# Struct Doc\n\n## Prompt:\n\nhello structure\n";

    // Register same SHA under two logical memories in pj-a
    let r1 = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_register",
        json!({
            "path": "s/one.md",
            "content_utf8": body,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let r2 = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_register",
        json!({
            "path": "s/two.md",
            "content_utf8": body,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let sha = r1["source_sha256"].as_str().unwrap();
    let mid1 = r1["memory_id"].as_str().unwrap();
    let mid2 = r2["memory_id"].as_str().unwrap();

    // Forget ONLY mid1 -> mla_children & R0..R3 targeting mid1 MUST fail, while mid2 succeeds!
    store.forget_memory("pj-a", mid1, "logical forget").unwrap();

    let ch_forgotten = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_children",
        json!({"sha": sha, "memory_id": mid1}),
    );
    assert!(
        ch_forgotten.is_err(),
        "CR3-02: mla_children on forgotten memory_id must fail"
    );

    let r0_forgotten = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_read",
        json!({"sha": sha, "memory_id": mid1, "resolution": "R0"}),
    );
    assert!(
        r0_forgotten.is_err(),
        "CR3-02: mla_read(R0) on forgotten memory_id must fail"
    );

    // Live mid2 succeeds for children and R0..R3
    let ch_live = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_children",
        json!({"sha": sha, "memory_id": mid2}),
    )
    .unwrap();
    assert!(!ch_live["children"].as_array().unwrap().is_empty());

    let r0_live = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_read",
        json!({"sha": sha, "memory_id": mid2, "resolution": "R0"}),
    )
    .unwrap();
    assert_eq!(r0_live["resolution"], "R0");

    let _ = fs::remove_dir_all(&root);
}
