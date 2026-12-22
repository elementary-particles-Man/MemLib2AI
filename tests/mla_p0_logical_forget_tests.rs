//! P0 independent logical forgetting contract tests (MLA-P0-LOGICAL-FORGET).
//! Covers:
//! - Unified tombstone schema (`contract_version: 1`, `state: "forgotten"`)
//! - Unscoped `legacy + explicit memory_id` independent forget (`forgotten/memories/<memory_id>.json`)
//! - Zero collision between unscoped and scoped records using the same `memory_id`
//! - ADD-02: Every MCP read/lookup/verify path blocks forgotten unscoped memory
//! - ADD-03: Authorization check on `forget_memory_unscoped_authorized()`
//! - Index rebuild non-revival & re-registration rejection
//! - Path traversal rejection on `memory_id`

use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, ByteRange, SourceError, SourceStore};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_p0_lf_{}_{}_{}",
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
        subject: format!("sub-{}", scopes.join(",")),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: scopes.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn p0_unscoped_logical_forget_all_mcp_paths_and_index_rebuild() {
    let root = temp_dir("all_paths");
    let store = SourceStore::open(&root);
    let body = "# P0 Logical Forget\n\n## Prompt:\n\nshared unscoped content 0123456789\n";
    let sha = sha256_hex(body.as_bytes());
    let auth = auth_for(&["*"]);

    // Register TWO unscoped legacy records + ONE scoped record sharing the exact same SHA
    let r_victim = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/victim.md", "content_utf8": body, "memory_id": "shared-id", "storage_mode": "legacy"}),
    )
    .unwrap();
    let gen = r_victim["source_generation"].as_str().unwrap();

    let _r_sib_u = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/sib.md", "content_utf8": body, "memory_id": "sib-unscoped", "storage_mode": "legacy"}),
    )
    .unwrap();
    let _r_sib_s = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "s/same_name.md", "content_utf8": body, "scope_id": "pj-a", "memory_id": "shared-id", "storage_mode": "legacy"}),
    )
    .unwrap();

    // Open a handle before forget
    let rec_victim = store
        .find_records_by_sha(&sha)
        .unwrap()
        .into_iter()
        .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("shared-id"))
        .unwrap();
    let doc_before = store.source_for_record(&rec_victim).unwrap();

    // Forget ONLY the unscoped "shared-id"
    store.forget_memory_unscoped("shared-id", "p0 logical forget").unwrap();

    // Verify unified tombstone schema
    let tomb_path = root.join("forgotten/memories/shared-id.json");
    assert!(tomb_path.is_file());
    let tomb: Value = serde_json::from_slice(&fs::read(&tomb_path).unwrap()).unwrap();
    assert_eq!(tomb["contract_version"], 1);
    assert_eq!(tomb["state"], "forgotten");
    assert_eq!(tomb["memory_id"], "shared-id");
    assert!(tomb["scope_id"].is_null());

    // Post-open handle read MUST fail
    assert!(matches!(
        doc_before.read_byte_range(ByteRange::new(0, 8).unwrap()),
        Err(SourceError::SourceForgotten(_))
    ));

    // ADD-02: Every discovery & retrieval MCP tool MUST block or exclude the forgotten unscoped record
    assert_eq!(dispatch_tool(&store, &auth, "mla_status", json!({})).unwrap()["source_count"], 2);
    assert_eq!(
        dispatch_tool(&store, &auth, "mla_list_sources", json!({})).unwrap()["sources"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        dispatch_tool(&store, &auth, "mla_find_sources", json!({"query": "victim.md"})).unwrap()["sources"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Filter to unscoped "shared-id" directly via memory_id
    let rec_u = store
        .find_records_by_sha(&sha)
        .unwrap()
        .into_iter()
        .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("shared-id"))
        .unwrap();
    assert!(store.is_record_forgotten(&rec_u));
    assert!(matches!(
        store.source_for_record(&rec_u),
        Err(SourceError::SourceForgotten(_))
    ));

    for (tool, args) in [
        ("mla_inspect", json!({"sha": sha, "memory_id": "sib-unscoped"})),
        ("mla_search", json!({"sha": sha, "memory_id": "sib-unscoped", "needle_utf8": "shared"})),
        ("mla_children", json!({"sha": sha, "memory_id": "sib-unscoped"})),
        ("mla_read", json!({"sha": sha, "memory_id": "sib-unscoped", "resolution": "R0"})),
        ("mla_read", json!({"sha": sha, "memory_id": "sib-unscoped", "resolution": "RAW", "start": 0, "end": 16})),
        ("mla_read_many", json!({"sha": sha, "memory_id": "sib-unscoped", "ranges": [[0, 8]], "total_budget_bytes": 32})),
        ("mla_verify", json!({"sha": sha, "memory_id": "sib-unscoped", "expected_generation": gen})),
    ] {
        assert!(
            dispatch_tool(&store, &auth, tool, args).is_ok(),
            "sibling unscoped must survive on {tool}"
        );
    }

    // Scoped record with the EXACT SAME memory_id ("shared-id") MUST survive (no cross-scope collision!)
    let sib_scoped = store.source_by_memory_id("pj-a", "shared-id").unwrap();
    let sib_bytes = sib_scoped.read_byte_range(ByteRange::new(0, sib_scoped.byte_len()).unwrap()).unwrap();
    assert_eq!(sha256_hex(&sib_bytes), sha);

    // Re-registration of forgotten unscoped "shared-id" MUST fail
    assert!(dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/victim.md", "content_utf8": body, "memory_id": "shared-id", "storage_mode": "legacy"}),
    )
    .is_err());

    // Delete & corrupt catalog/sources.idx -> forgotten unscoped memory MUST NOT revive
    let idx = root.join("catalog/sources.idx");
    let _ = fs::remove_file(&idx);
    assert!(store.is_record_forgotten(&rec_u));
    fs::write(&idx, b"CORRUPT").unwrap();
    assert!(store.is_record_forgotten(&rec_u));
    assert_eq!(dispatch_tool(&store, &auth, "mla_status", json!({})).unwrap()["source_count"], 2);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn p0_add03_authorized_unscoped_forget_and_path_traversal_rejection() {
    let root = temp_dir("add03");
    let store = SourceStore::open(&root);
    let body = "# Auth Unscoped\n\n## Prompt:\n\nauth check body\n";
    let sha = sha256_hex(body.as_bytes());
    let auth_sha = auth_for(&[&sha]);

    dispatch_tool(
        &store,
        &auth_sha,
        "mla_register",
        json!({"path": "a/u.md", "content_utf8": body, "memory_id": "auth-m1", "storage_mode": "legacy"}),
    )
    .unwrap();

    // Unauthorized caller MUST be rejected without creating any tombstone
    let unauth = store.forget_memory_unscoped_authorized("auth-m1", "steal", &["pj-other".into()]);
    assert!(unauth.is_err());
    assert!(!root.join("forgotten/memories/auth-m1.json").exists());

    // Path traversal memory_id MUST be rejected
    assert!(store.forget_memory_unscoped("../escape", "bad").is_err());
    assert!(store.forget_memory_unscoped("a/b", "bad").is_err());
    assert!(store.forget_memory_unscoped("", "bad").is_err());

    // Authorized caller succeeds
    store
        .forget_memory_unscoped_authorized("auth-m1", "owner request", &[sha.clone()])
        .unwrap();
    assert!(root.join("forgotten/memories/auth-m1.json").is_file());

    // ADD-02: Verify forgotten unscoped record is blocked via explicit scope-less MCP lookup
    for (tool, args) in [
        ("mla_inspect", json!({"sha": sha, "memory_id": "auth-m1"})),
        ("mla_search", json!({"sha": sha, "memory_id": "auth-m1", "needle_utf8": "auth"})),
        ("mla_children", json!({"sha": sha, "memory_id": "auth-m1"})),
        ("mla_read", json!({"sha": sha, "memory_id": "auth-m1", "resolution": "R0"})),
        ("mla_read", json!({"sha": sha, "memory_id": "auth-m1", "resolution": "R1"})),
        ("mla_read", json!({"sha": sha, "memory_id": "auth-m1", "resolution": "R2"})),
        ("mla_read", json!({"sha": sha, "memory_id": "auth-m1", "resolution": "R3"})),
        ("mla_read", json!({"sha": sha, "memory_id": "auth-m1", "resolution": "RAW", "start": 0, "end": 8})),
        ("mla_read_many", json!({"sha": sha, "memory_id": "auth-m1", "ranges": [[0, 8]], "total_budget_bytes": 32})),
        ("mla_verify", json!({"sha": sha, "memory_id": "auth-m1", "expected_generation": format!("original:{sha}:{}", body.len() * 8)})),
    ] {
        let err = dispatch_tool(&store, &auth_sha, tool, args).unwrap_err();
        assert_eq!(err.code, "FORBIDDEN", "ADD-02: {tool} must block forgotten unscoped memory");
    }

    let _ = fs::remove_dir_all(&root);
}
