//! Pre-fix reproduction tests for MLA-REFINE-005 / CR-005-P1B-006.
//! Written first to reproduce defects in commit 25b85ab,
//! and expected to PASS after remediation.

use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{SourceError, SourceStore};
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr6_repro_{}_{}_{}",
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

fn auth_for(scopes: &[&str]) -> AuthContext {
    AuthContext {
        subject: format!("client-{}", scopes.join(",")),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: scopes.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn cr6_01_unknown_or_unparseable_tmp_file_must_not_be_deleted() {
    let root = temp_dir("cr6_01");
    let store = SourceStore::open(&root);
    fs::create_dir_all(root.join("sources/abc")).unwrap();
    fs::create_dir_all(root.join("catalog")).unwrap();

    let unknown_1 = root.join("sources/abc/notes.tmp-notapid.txt");
    let unknown_2 = root.join("catalog/custom.tmp.alpha.beta");
    let unknown_3 = root.join("sources/abc/.original.tmp-notnum-0");
    fs::write(&unknown_1, b"keep1").unwrap();
    fs::write(&unknown_2, b"keep2").unwrap();
    fs::write(&unknown_3, b"keep3").unwrap();

    let rep = store.recover_internal_tmp_files();
    assert_eq!(rep.removed, 0, "CR6-01: unparseable/unknown tmp files must NOT be deleted");
    assert!(rep.skipped_unsafe >= 3, "CR6-01: skipped files must be reported");
    assert!(unknown_1.exists());
    assert!(unknown_2.exists());
    assert!(unknown_3.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr6_03_legacy_scoped_logical_forget_isolates_sibling_memory() {
    let root = temp_dir("cr6_03");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["pj-a"]);
    let body = "# Legacy Shared\n\n## Prompt:\n\nshared bytes across two legacy logical memories\n";

    let r1 = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "l/one.md", "content_utf8": body, "scope_id": "pj-a", "memory_id": "leg-m1", "storage_mode": "legacy"}),
    )
    .unwrap();
    let r2 = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "l/two.md", "content_utf8": body, "scope_id": "pj-a", "memory_id": "leg-m2", "storage_mode": "legacy"}),
    )
    .unwrap();
    let sha = r1["source_sha256"].as_str().unwrap();
    let gen = r1["source_generation"].as_str().unwrap();
    assert_eq!(sha, r2["source_sha256"].as_str().unwrap());

    // Logical forget of leg-m1 must succeed without affecting leg-m2
    store.forget_memory("pj-a", "leg-m1", "test logical forget").unwrap();
    assert!(matches!(
        store.source_by_memory_id("pj-a", "leg-m1"),
        Err(SourceError::SourceForgotten(_))
    ));
    let ver2 = dispatch_tool(
        &store,
        &auth,
        "mla_verify",
        json!({"sha": sha, "memory_id": "leg-m2", "scope_id": "pj-a", "expected_generation": gen}),
    )
    .unwrap();
    assert_eq!(ver2["verified"], true);

    let _ = fs::remove_dir_all(&root);
}
