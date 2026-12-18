use pageindex2gpt_core::pia::config::{load, save, PiaConfig};
use pageindex2gpt_core::pia::{dispatch_tool, tool_definitions, AuthContext, PermissionClass};
use pageindex2gpt_core::source::SourceStore;
use serde_json::json;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pia_fix_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn fix01_config_version_and_different_roots() {
    let dir_a = temp_dir("root_a");
    let dir_b = temp_dir("root_b");
    let cfg_path = dir_a.join("pia-config.json");

    let mut cfg = PiaConfig::default();
    assert_eq!(cfg.config_version, 1);
    cfg.root = dir_a.clone();
    save(&cfg_path, &cfg).unwrap();

    let loaded_a = load(&cfg_path).unwrap();
    assert_eq!(loaded_a.root, dir_a);
    assert_eq!(loaded_a.config_version, 1);

    let mut cfg_b = loaded_a.clone();
    cfg_b.root = dir_b.clone();
    let cfg_b_path = dir_b.join("pia-config.json");
    save(&cfg_b_path, &cfg_b).unwrap();
    let loaded_b = load(&cfg_b_path).unwrap();
    assert_ne!(loaded_a.root, loaded_b.root);

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn fix02_and_fix04_retrieval_and_auth_checks() {
    let root = temp_dir("retrieval");
    let store = SourceStore::open(&root);
    let sample_path = root.join("sample.txt");
    std::fs::write(&sample_path, b"hello world hello pia").unwrap();
    let rec = store.register_file(&sample_path).unwrap();

    let auth_ok = AuthContext {
        subject: "test".into(),
        permissions: vec![PermissionClass::Read],
        allowed_scopes: vec![rec.source_sha256.clone()],
    };
    let auth_denied = AuthContext {
        subject: "denied".into(),
        permissions: vec![],
        allowed_scopes: vec![rec.source_sha256.clone()],
    };

    // Auth check
    assert!(dispatch_tool(&store, &auth_denied, "pia_search", json!({"sha": rec.source_sha256, "needle_utf8": "hello"})).is_err());

    // pia_search with needle_hex
    let res = dispatch_tool(&store, &auth_ok, "pia_search", json!({"sha": rec.source_sha256, "needle_hex": "68656c6c6f", "limit": 1})).unwrap();
    assert_eq!(res["matches"].as_array().unwrap().len(), 1);
    assert!(res["next_cursor"].is_number());
    assert!(res["receipt"].is_object());

    // pia_read with RAW and bit range
    let read_res = dispatch_tool(&store, &auth_ok, "pia_read", json!({"sha": rec.source_sha256, "bit_start": 0, "bit_end": 40, "resolution": "RAW"})).unwrap();
    assert_eq!(read_res["bytes"].as_array().unwrap().len(), 5);

    // pia_read_many partial vs complete
    let many_res = dispatch_tool(&store, &auth_ok, "pia_read_many", json!({
        "sha": rec.source_sha256,
        "ranges": [[0, 5], [6, 11]],
        "total_budget_bytes": 6
    })).unwrap();
    assert_eq!(many_res["status"], "partial");

    // pia_verify generation check
    let gen = rec.source_generation.clone();
    let ver_ok = dispatch_tool(&store, &auth_ok, "pia_verify", json!({"sha": rec.source_sha256, "expected_generation": gen})).unwrap();
    assert_eq!(ver_ok["verified"], true);
    let ver_ng = dispatch_tool(&store, &auth_ok, "pia_verify", json!({"sha": rec.source_sha256, "expected_generation": "wrong-gen"})).unwrap();
    assert_eq!(ver_ng["verified"], false);

    // tool_definitions count
    assert_eq!(tool_definitions().len(), 13);

    let _ = std::fs::remove_dir_all(&root);
}
