//! Pre-fix reproduction tests for MLA-REFINE-005 / CR-005-P1B-005.
//! Written first to reproduce defects in commit f9d29c9,
//! and expected to PASS after remediation.

use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr5_repro_{}_{}_{}",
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

fn collect_files(root: &Path) -> Vec<String> {
    if !root.exists() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn cr5_01_restricted_token_cannot_register_unscoped_legacy_without_sha_scope() {
    let root = temp_dir("cr5_01");
    let store = SourceStore::open(&root);
    let body = "# Unscoped Restricted\n\n## Prompt:\n\nshould be forbidden\n";
    let auth_restricted = auth_for(&["pj-a"]);

    let res = dispatch_tool(
        &store,
        &auth_restricted,
        "mla_register",
        json!({"path": "u.md", "content_utf8": body, "storage_mode": "legacy"}),
    );
    assert!(
        res.is_err(),
        "CR5-01: restricted token without '*' or SHA scope must not register unscoped legacy"
    );
    assert_eq!(res.unwrap_err().code, "FORBIDDEN");

    // Token authorized specifically for this SHA IS allowed
    let sha = sha256_hex(body.as_bytes());
    let auth_sha = auth_for(&[&sha]);
    assert!(dispatch_tool(
        &store,
        &auth_sha,
        "mla_register",
        json!({"path": "u.md", "content_utf8": body, "storage_mode": "legacy"}),
    )
    .is_ok());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr5_03_rejected_legacy_conflict_writes_zero_new_physical_files() {
    let root = temp_dir("cr5_03");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["pj-a"]);
    let body1 = "# First\n\n## Prompt:\n\nfirst doc\n";
    let body2 = "# Second Conflict\n\n## Prompt:\n\ndifferent doc under same memory_id\n";

    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "a.md", "content_utf8": body1, "scope_id": "pj-a", "memory_id": "m-fixed", "storage_mode": "legacy"}),
    )
    .unwrap();

    let before = collect_files(&root);

    let err = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "b.md", "content_utf8": body2, "scope_id": "pj-a", "memory_id": "m-fixed", "storage_mode": "legacy"}),
    );
    assert!(err.is_err());

    let after = collect_files(&root);
    assert_eq!(
        before, after,
        "CR5-03: rejected conflicting legacy registration must leave zero new physical files"
    );

    let _ = fs::remove_dir_all(&root);
}
