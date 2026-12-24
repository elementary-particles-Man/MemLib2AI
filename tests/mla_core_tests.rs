use memlib2ai_core::mla::config::{load, save, MlaConfig};
use memlib2ai_core::mla::{dispatch_tool, tool_definitions, AuthContext, PermissionClass};
use memlib2ai_core::source::SourceStore;
use serde_json::json;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mla_test_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn fix01_config_version_and_different_roots() {
    let dir_a = temp_dir("root_a");
    let dir_b = temp_dir("root_b");
    let cfg_path = dir_a.join("mla-config.json");

    let mut cfg = MlaConfig::default();
    assert_eq!(cfg.config_version, 1);
    cfg.root = dir_a.clone();
    save(&cfg_path, &cfg).unwrap();

    let loaded_a = load(&cfg_path).unwrap();
    assert_eq!(loaded_a.root, dir_a);
    assert_eq!(loaded_a.config_version, 1);

    let mut cfg_b = loaded_a.clone();
    cfg_b.root = dir_b.clone();
    let cfg_b_path = dir_b.join("mla-config.json");
    save(&cfg_b_path, &cfg_b).unwrap();
    let loaded_b = load(&cfg_b_path).unwrap();
    assert_ne!(loaded_a.root, loaded_b.root);

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn tc01_and_tc06_register_inspect_and_verify() {
    let root = temp_dir("tc01_tc06");
    let store = SourceStore::open(&root);
    let sample_path = root.join("sample.txt");
    std::fs::write(&sample_path, b"hello world hello mla").unwrap();
    let rec = store.register_file(&sample_path).unwrap();

    let auth = AuthContext {
        subject: "test".into(),
        permissions: vec![PermissionClass::Read],
        allowed_scopes: vec![rec.source_sha256.clone()],
    };

    // TC-01: mla_inspect returns matching source_sha256
    let inspect_res = dispatch_tool(&store, &auth, "mla_inspect", json!({"source_sha256": rec.source_sha256})).unwrap();
    assert_eq!(inspect_res["source_sha256"].as_str().unwrap(), rec.source_sha256.as_str());

    // TC-06: mla_verify with matching generation returns true
    let gen = rec.source_generation.clone();
    let ver_ok = dispatch_tool(&store, &auth, "mla_verify", json!({"sha": rec.source_sha256, "expected_generation": gen})).unwrap();
    assert_eq!(ver_ok["verified"], true);

    // TC-06: mla_verify with mismatched generation returns false
    let ver_ng = dispatch_tool(&store, &auth, "mla_verify", json!({"sha": rec.source_sha256, "expected_generation": "wrong-gen"})).unwrap();
    assert_eq!(ver_ng["verified"], false);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tc02_search_utf8_and_hex() {
    let root = temp_dir("tc02");
    let store = SourceStore::open(&root);
    let sample_path = root.join("sample.txt");
    std::fs::write(&sample_path, b"hello world hello mla").unwrap();
    let rec = store.register_file(&sample_path).unwrap();

    let auth = AuthContext {
        subject: "test".into(),
        permissions: vec![PermissionClass::Read],
        allowed_scopes: vec![rec.source_sha256.clone()],
    };

    // Search with needle_utf8 (limit=1 guarantees next_cursor)
    let res_utf8 = dispatch_tool(&store, &auth, "mla_search", json!({"sha": rec.source_sha256, "needle_utf8": "hello", "limit": 1})).unwrap();
    assert_eq!(res_utf8["matches"].as_array().unwrap().len(), 1);
    assert!(res_utf8["next_cursor"].is_number());
    assert!(res_utf8["receipt"].is_object());

    // Search with needle_hex (hex of "hello", limit=1 guarantees next_cursor)
    let res_hex = dispatch_tool(&store, &auth, "mla_search", json!({"sha": rec.source_sha256, "needle_hex": "68656c6c6f", "limit": 1})).unwrap();
    assert_eq!(res_hex["matches"].as_array().unwrap().len(), 1);
    assert!(res_hex["next_cursor"].is_number());
    assert!(res_hex["receipt"].is_object());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tc03_and_tc04_read_resolutions_and_ranges() {
    let root = temp_dir("tc03_tc04");
    let store = SourceStore::open(&root);
    let sample_path = root.join("sample.txt");
    std::fs::write(&sample_path, b"hello world hello mla").unwrap();
    let rec = store.register_file(&sample_path).unwrap();

    let auth = AuthContext {
        subject: "test".into(),
        permissions: vec![PermissionClass::Read],
        allowed_scopes: vec![rec.source_sha256.clone()],
    };

    // TC-03: RAW byte range read matches exact bytes
    let raw_byte = dispatch_tool(&store, &auth, "mla_read", json!({"sha": rec.source_sha256, "start": 0, "end": 5, "resolution": "RAW"})).unwrap();
    let got_bytes: Vec<u8> = raw_byte["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(got_bytes, b"hello");

    // TC-03: RAW bit range read matches exact bytes
    let raw_bit = dispatch_tool(&store, &auth, "mla_read", json!({"sha": rec.source_sha256, "bit_start": 0, "bit_end": 40, "resolution": "RAW"})).unwrap();
    let got_bits: Vec<u8> = raw_bit["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(got_bits, b"hello");

    // TC-04: R0/R1/R2/R3 resolution reads succeed
    for res in ["R0", "R1", "R2", "R3"] {
        let read_res = dispatch_tool(&store, &auth, "mla_read", json!({"sha": rec.source_sha256, "start": 0, "end": 5, "resolution": res})).unwrap();
        assert!(read_res["bytes"].is_array());
        assert!(read_res["receipt"].is_object());
    }

    // TC-04: mla_read_many partial status when budget is insufficient
    let many_res = dispatch_tool(&store, &auth, "mla_read_many", json!({
        "sha": rec.source_sha256,
        "ranges": [[0, 5], [6, 11]],
        "total_budget_bytes": 6
    })).unwrap();
    assert_eq!(many_res["status"], "partial");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tc10_error_handling_codes() {
    let root = temp_dir("tc10");
    let store = SourceStore::open(&root);
    let sample_path = root.join("sample.txt");
    std::fs::write(&sample_path, b"hello world hello mla").unwrap();
    let rec = store.register_file(&sample_path).unwrap();

    // FORBIDDEN: no permissions
    let auth_denied = AuthContext {
        subject: "denied".into(),
        permissions: vec![],
        allowed_scopes: vec![rec.source_sha256.clone()],
    };
    let err = dispatch_tool(&store, &auth_denied, "mla_search", json!({"sha": rec.source_sha256, "needle_utf8": "hello"})).unwrap_err();
    assert_eq!(err.code, "FORBIDDEN");

    // NOT_FOUND: non-existent SHA (within allowed scope)
    let auth_ok = AuthContext {
        subject: "test".into(),
        permissions: vec![PermissionClass::Read],
        allowed_scopes: vec!["*".into()],
    };
    let err = dispatch_tool(&store, &auth_ok, "mla_inspect", json!({"source_sha256": "nonexistent"})).unwrap_err();
    assert_eq!(err.code, "NOT_FOUND");

    // INVALID_INPUT: missing required argument for mla_inspect
    let err = dispatch_tool(&store, &auth_ok, "mla_inspect", json!({})).unwrap_err();
    assert_eq!(err.code, "INVALID_INPUT");

    // unknown_tool: unrecognized tool name
    let err = dispatch_tool(&store, &auth_ok, "mla_does_not_exist", json!({})).unwrap_err();
    assert_eq!(err.code, "unknown_tool");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tool_definitions_count_is_16() {
    // 11 original + 5 large-ingest (begin/chunk/status/commit/abort)
    assert_eq!(tool_definitions().len(), 16);
}

#[test]
fn discovery_enforces_allowed_scope() {
    let root = temp_dir("scope_filter");
    let store = SourceStore::open(&root);
    let path_a = root.join("a.txt");
    let path_b = root.join("b.txt");
    std::fs::write(&path_a, b"alpha content").unwrap();
    std::fs::write(&path_b, b"beta content").unwrap();
    let rec_a = store.register_file(&path_a).unwrap();
    let rec_b = store.register_file(&path_b).unwrap();

    let auth_a_only = AuthContext {
        subject: "scoped".into(),
        permissions: vec![PermissionClass::Read],
        allowed_scopes: vec![rec_a.source_sha256.clone()],
    };

    let list = dispatch_tool(&store, &auth_a_only, "mla_list_sources", json!({})).unwrap();
    let arr = list["sources"].as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["source_sha256"], rec_a.source_sha256);

    let found_b = dispatch_tool(&store, &auth_a_only, "mla_find_sources", json!({"query": &rec_b.source_sha256})).unwrap();
    assert_eq!(found_b["sources"].as_array().unwrap().len(), 0);

    let err = dispatch_tool(&store, &auth_a_only, "mla_inspect", json!({"source_sha256": &rec_b.source_sha256})).unwrap_err();
    assert_eq!(err.code, "FORBIDDEN");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn register_path_canonical_and_source_name_compat() {
    let root = temp_dir("register_path");
    let store = SourceStore::open(&root);
    let auth = AuthContext {
        subject: "reg-test".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["*".into()],
    };

    // path-only registration preserves .md extension
    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "note.md",
            "content_utf8": "# title\nhello"
        }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();
    let insp = dispatch_tool(&store, &auth, "mla_inspect", json!({"source_sha256": sha})).unwrap();
    assert_eq!(insp["source_type"], "md");
    assert!(insp["relative_path"].as_str().unwrap().ends_with(".md"));

    // conflicting path and source_name are rejected
    let err = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "a.md",
            "source_name": "b.txt",
            "content_utf8": "conflict"
        }),
    )
    .unwrap_err();
    assert_eq!(err.code, "INVALID_INPUT");

    // matching path and source_name succeed
    let same = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "same.md",
            "source_name": "same.md",
            "content_utf8": "same name"
        }),
    )
    .unwrap();
    assert!(same["source_sha256"].is_string());

    // missing both path and source_name is rejected
    let err = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "content_utf8": "no name"
        }),
    )
    .unwrap_err();
    assert_eq!(err.code, "INVALID_INPUT");

    let _ = std::fs::remove_dir_all(&root);
}
