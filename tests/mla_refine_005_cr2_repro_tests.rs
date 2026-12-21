//! Pre-fix reproduction tests for MLA-REFINE-005 / CR-005-P1B-002.
//! Written first to reproduce residual defects in commit 2bdb764,
//! and expected to PASS after remediation.

use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::SourceStore;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr2_repro_{}_{}_{}",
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
fn cr2_01_same_sha_different_path_and_scope_have_distinct_memory_ids() {
    let root = temp_dir("cr2_01");
    let store = SourceStore::open(&root);
    let body = "# Shared Doc\n\n## Prompt:\n\nsame content across scopes\n";

    let r_a = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_register",
        json!({
            "path": "a/doc.md",
            "content_utf8": body,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();
    let r_b = dispatch_tool(
        &store,
        &auth_for("pj-b"),
        "mla_register",
        json!({
            "path": "b/doc.md",
            "content_utf8": body,
            "scope_id": "pj-b",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();

    assert_eq!(r_a["source_sha256"], r_b["source_sha256"]);
    let mid_a = r_a.get("memory_id").and_then(|v| v.as_str()).unwrap_or("");
    let mid_b = r_b.get("memory_id").and_then(|v| v.as_str()).unwrap_or("");
    assert!(!mid_a.is_empty() && !mid_b.is_empty(), "CR2-01: memory_id must be returned");
    assert_ne!(
        mid_a, mid_b,
        "CR2-01: same SHA in different scopes/paths must have distinct memory_id"
    );

    // Client B MUST be able to see its own logical memory
    let list_b = dispatch_tool(&store, &auth_for("pj-b"), "mla_list_sources", json!({})).unwrap();
    assert_eq!(
        list_b["sources"].as_array().unwrap().len(),
        1,
        "CR2-01: pj-b must see its own logical memory even when SHA matches pj-a"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr2_03_forbidden_register_leaves_no_temp_file_and_status_filters_scope() {
    let root = temp_dir("cr2_03");
    let store = SourceStore::open(&root);
    let body = "# Secret\n\n## Prompt:\n\nalpha\n";

    // Register into pj-a
    dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_register",
        json!({
            "path": "a/secret.md",
            "content_utf8": body,
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap();

    // Forbidden registration into pj-a by pj-b client must leave zero files in .mla-tmp
    let err = dispatch_tool(
        &store,
        &auth_for("pj-b"),
        "mla_register",
        json!({
            "path": "a/stolen.md",
            "content_utf8": "nope",
            "scope_id": "pj-a",
            "storage_mode": "chunk_pool"
        }),
    )
    .unwrap_err();
    assert_eq!(err.code, "FORBIDDEN");

    let tmp_dir = root.join(".mla-tmp");
    let leftover = if tmp_dir.exists() {
        fs::read_dir(&tmp_dir).unwrap().count()
    } else {
        0
    };
    assert_eq!(leftover, 0, "CR2-03: forbidden register must leave 0 temp files in .mla-tmp");

    // mla_status for pj-b must NOT leak pj-a's source count
    let status_b = dispatch_tool(&store, &auth_for("pj-b"), "mla_status", json!({})).unwrap();
    assert_eq!(
        status_b["source_count"].as_u64().unwrap(),
        0,
        "CR2-03: mla_status must not leak count of unauthorized scopes"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr2_04_auto_storage_mode_selects_chunk_pool_for_large_text_and_reports_backend() {
    let root = temp_dir("cr2_04");
    let store = SourceStore::open(&root);
    let large = "# Large Doc\n\n## Prompt:\n\n".to_string() + &"memory line 0123456789\n".repeat(120);
    let r = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_register",
        json!({
            "path": "auto/large.md",
            "content_utf8": large,
            "scope_id": "pj-a",
            "storage_mode": "auto"
        }),
    )
    .unwrap();
    assert_eq!(
        r.get("storage_backend").and_then(|v| v.as_str()),
        Some("chunk_pool"),
        "CR2-04: storage_mode='auto' must actually select chunk_pool for >=1KiB text and report it"
    );
    let _ = fs::remove_dir_all(&root);
}
