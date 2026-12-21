//! Pre-fix reproduction tests for MLA-REFINE-005 / CR-005-P1B-004.
//! Written first to reproduce defects in commit 637680e,
//! and expected to PASS after remediation.

use memlib2ai_core::mla::{dispatch_tool, tool_definitions, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::json;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_cr4_repro_{}_{}_{}",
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
fn cr4_02_corrupt_legacy_original_rejected_on_range_read() {
    let root = temp_dir("cr4_02");
    let store = SourceStore::open(&root);
    let body = "# Legacy Verify\n\n## Prompt:\n\n0123456789abcdef\n";
    let reg = dispatch_tool(
        &store,
        &auth_for("pj-a"),
        "mla_register",
        json!({"path": "leg.md", "content_utf8": body, "scope_id": "pj-a", "storage_mode": "legacy"}),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();
    let mid = reg["memory_id"].as_str().unwrap();

    // Corrupt original.md on disk
    let orig = root.join("sources").join(sha).join("original.md");
    fs::write(&orig, b"CORRUPTED_BYTES_0123456789").unwrap();

    // Range read via source_by_memory_id MUST reject corrupt legacy original!
    let doc = store.source_by_memory_id("pj-a", mid);
    assert!(
        doc.is_err(),
        "CR4-02: source_by_memory_id must reject corrupt legacy original before range read"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr4_04_same_memory_id_different_sha_must_be_rejected_not_overwritten() {
    let root = temp_dir("cr4_04");
    let store = SourceStore::open(&root);
    let auth = auth_for("pj-a");
    let body1 = "# First\n\n## Prompt:\n\nalpha content\n";
    let body2 = "# Second\n\n## Prompt:\n\nbeta content\n";

    let r1 = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "a.md", "content_utf8": body1, "scope_id": "pj-a", "memory_id": "fixed-id", "storage_mode": "chunk_pool"}),
    )
    .unwrap();
    assert_eq!(r1["source_sha256"], sha256_hex(body1.as_bytes()));

    // Registering DIFFERENT bytes under the same (scope_id, memory_id) MUST fail (no silent overwrite)
    let r2 = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "b.md", "content_utf8": body2, "scope_id": "pj-a", "memory_id": "fixed-id", "storage_mode": "chunk_pool"}),
    );
    assert!(
        r2.is_err(),
        "CR4-04: different SHA under existing (scope_id, memory_id) must be rejected"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cr4_07_mcp_tool_schemas_expose_memory_id_and_scope_id() {
    let defs = tool_definitions();
    for tool_name in [
        "mla_inspect",
        "mla_search",
        "mla_children",
        "mla_read",
        "mla_read_many",
        "mla_verify",
    ] {
        let def = defs
            .iter()
            .find(|d| d["name"] == tool_name)
            .unwrap_or_else(|| panic!("missing tool {tool_name}"));
        let props = def["inputSchema"]["properties"].as_object().unwrap();
        assert!(
            props.contains_key("memory_id") && props.contains_key("scope_id"),
            "CR4-07: {tool_name} inputSchema must expose memory_id and scope_id"
        );
    }
}
