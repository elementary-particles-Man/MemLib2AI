use memlib2ai_core::mla::{dispatch_tool, tool_definitions, AuthContext, PermissionClass};
use memlib2ai_core::source::SourceStore;
use serde_json::json;

fn setup(name: &str) -> (std::path::PathBuf, SourceStore, AuthContext, String, String) {
    let root = std::env::temp_dir().join(format!("mla_contract_001_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = SourceStore::open(&root);
    let path = root.join("sample.txt");
    std::fs::write(&path, b"hello world hello mla").unwrap();
    let rec = store.register_file(&path).unwrap();
    let auth = AuthContext {
        subject: "test".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec![rec.source_sha256.clone()],
    };
    (root, store, auth, rec.source_sha256.clone(), rec.source_generation.clone())
}

fn schema(name: &str) -> serde_json::Value {
    tool_definitions()
        .into_iter()
        .find(|t| t["name"] == json!(name))
        .expect("tool present")["inputSchema"].clone()
}

#[test]
fn contract_001_schemas_match_runtime() {
    // verify: sha required + anyOf expected/source
    let s = schema("mla_verify");
    assert_eq!(s["required"], json!(["sha"]));
    assert_eq!(s["anyOf"], json!([{"required": ["expected_generation"]}, {"required": ["source_generation"]}]));

    // inspect: anyOf sha / source_sha256 (sha listed first)
    let s = schema("mla_inspect");
    assert_eq!(s["anyOf"], json!([{"required": ["sha"]}, {"required": ["source_sha256"]}]));

    // search: supports both fulltext (sha + needle) and semantic_tags (mode + scope_id + TagPair sets)
    let s = schema("mla_search");
    assert!(s["properties"]["sha"].is_object());
    assert!(s["properties"]["needle_utf8"].is_object());
    assert!(s["properties"]["needle_hex"].is_object());
    assert!(s["properties"]["mode"]["enum"].as_array().unwrap().contains(&json!("semantic_tags")));
    assert!(s["properties"]["include_all"].is_object());
    assert!(s["properties"]["include_any"].is_object());
    assert!(s["properties"]["exclude"].is_object());

    // read: sha + conditional RAW range (explicit RAW and omitted default)
    let s = schema("mla_read");
    assert_eq!(s["required"], json!(["sha"]));
    assert!(s["allOf"][0]["if"]["properties"]["resolution"]["enum"].as_array().unwrap().contains(&json!("RAW")));
    assert!(s["allOf"][0]["then"]["anyOf"][0]["required"].as_array().unwrap().contains(&json!("start")));
    assert!(s["allOf"][1]["if"]["not"]["required"].as_array().unwrap().contains(&json!("resolution")));

    // register: path + anyOf content (runtime requires one)
    let s = schema("mla_register");
    assert_eq!(s["required"], json!(["path"]));
    assert_eq!(s["anyOf"], json!([{"required": ["content_utf8"]}, {"required": ["content_base64"]}]));

    // unchanged tools keep plain required
    assert_eq!(schema("mla_find_sources")["required"], json!(["query"]));
    assert_eq!(schema("mla_children")["required"], json!(["sha"]));
    assert_eq!(schema("mla_read_many")["required"], json!(["sha", "ranges", "total_budget_bytes"]));
}

#[test]
fn contract_001_runtime_cases() {
    let (root, store, auth, sha, gen) = setup("runtime");
    // verify: omitted -> INVALID_INPUT; alias alone ok; both: expected_generation wins
    assert!(dispatch_tool(&store, &auth, "mla_verify", json!({"sha": sha})).is_err());
    assert_eq!(dispatch_tool(&store, &auth, "mla_verify", json!({"sha": sha, "source_generation": gen})).unwrap()["verified"], true);
    assert_eq!(dispatch_tool(&store, &auth, "mla_verify", json!({"sha": sha, "expected_generation": gen, "source_generation": "wrong"})).unwrap()["verified"], true);
    assert_eq!(dispatch_tool(&store, &auth, "mla_verify", json!({"sha": sha, "expected_generation": "wrong", "source_generation": gen})).unwrap()["verified"], false);
    assert_eq!(dispatch_tool(&store, &auth, "mla_verify", json!({"sha": sha, "expected_generation": "wrong"})).unwrap()["verified"], false);

    // inspect: sha and alias alone both work
    assert!(dispatch_tool(&store, &auth, "mla_inspect", json!({"sha": sha})).is_ok());
    assert!(dispatch_tool(&store, &auth, "mla_inspect", json!({"source_sha256": sha})).is_ok());
    assert!(dispatch_tool(&store, &auth, "mla_inspect", json!({})).is_err());

    // search: needle required
    assert!(dispatch_tool(&store, &auth, "mla_search", json!({"sha": sha})).is_err());
    assert!(dispatch_tool(&store, &auth, "mla_search", json!({"sha": sha, "needle_utf8": "hello"})).is_ok());
    assert!(dispatch_tool(&store, &auth, "mla_search", json!({"sha": sha, "needle_hex": "68656c6c6f"})).is_ok());

    // read: RAW (explicit and omitted default) needs range; R1 allows omission
    assert!(dispatch_tool(&store, &auth, "mla_read", json!({"sha": sha, "resolution": "RAW"})).is_err());
    assert!(dispatch_tool(&store, &auth, "mla_read", json!({"sha": sha})).is_err());
    assert!(dispatch_tool(&store, &auth, "mla_read", json!({"sha": sha, "start": 0, "end": 5, "resolution": "RAW"})).is_ok());
    assert!(dispatch_tool(&store, &auth, "mla_read", json!({"sha": sha, "bit_start": 0, "bit_end": 40, "resolution": "RAW"})).is_ok());
    assert!(dispatch_tool(&store, &auth, "mla_read", json!({"sha": sha, "resolution": "R1"})).is_ok());
    assert!(dispatch_tool(&store, &auth, "mla_read", json!({"sha": sha, "resolution": "R3"})).is_ok());

    // RAW full read: bytes are integer array; SHA-256 of bytes == sha
    let full = dispatch_tool(&store, &auth, "mla_read", json!({"sha": sha, "start": 0, "end": 21, "resolution": "RAW"})).unwrap();
    let bytes: Vec<u8> = full["bytes"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u8).collect();
    assert_eq!(bytes, b"hello world hello mla");
    let _ = std::fs::remove_dir_all(&root);
}
