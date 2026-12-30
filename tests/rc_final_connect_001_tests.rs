use memlib2ai_core::mla::config::{load, save, MlaConfig, NetworkConfig};
use memlib2ai_core::semantic_tagger::{load_dictionary_or_default, TagDictionary, TagPair};
use std::fs;
use std::path::PathBuf;

fn tmp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mla_rc_fc001_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn addendum01_default_network_config_is_0_0_0_0_18000() {
    let cfg = MlaConfig::default();
    assert_eq!(cfg.network.bind_address, "0.0.0.0");
    assert_eq!(cfg.network.port, 18000);
    assert_eq!(
        cfg.resolve_bind_addr(None, None, None, None).unwrap(),
        "0.0.0.0:18000"
    );
}

#[test]
fn addendum01_json_override_and_precedence() {
    let dir = tmp_dir("precedence");
    let cfg_path = dir.join("mla.json");
    fs::write(
        &cfg_path,
        r#"{"network":{"bind_address":"127.0.0.1","port":18222}}"#,
    )
    .unwrap();
    let cfg = load(&cfg_path).unwrap();
    assert_eq!(
        cfg.resolve_bind_addr(None, None, None, None).unwrap(),
        "127.0.0.1:18222"
    );
    // Env overrides JSON
    assert_eq!(
        cfg.resolve_bind_addr(None, None, None, Some("127.0.0.1:18333"))
            .unwrap(),
        "127.0.0.1:18333"
    );
    // CLI --bind overrides env and JSON
    assert_eq!(
        cfg.resolve_bind_addr(Some("127.0.0.1:18444"), None, None, Some("127.0.0.1:18333"))
            .unwrap(),
        "127.0.0.1:18444"
    );
    // CLI --bind-address / --port overrides env and JSON
    assert_eq!(
        cfg.resolve_bind_addr(None, Some("0.0.0.0"), Some("18555"), Some("127.0.0.1:18333"))
            .unwrap(),
        "0.0.0.0:18555"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn addendum01_legacy_http_bind_compat_and_invalid_rejected() {
    let dir = tmp_dir("legacy_invalid");
    let legacy_path = dir.join("mla-config.json");
    fs::write(&legacy_path, r#"{"http_bind":"127.0.0.1:18130"}"#).unwrap();
    let legacy = load(&legacy_path).unwrap();
    assert_eq!(
        legacy.resolve_bind_addr(None, None, None, None).unwrap(),
        "127.0.0.1:18130"
    );

    // Invalid IP
    let bad_ip = dir.join("bad_ip.json");
    fs::write(
        &bad_ip,
        r#"{"network":{"bind_address":"not-an-ip","port":18000}}"#,
    )
    .unwrap();
    assert!(load(&bad_ip).is_err());

    // Port 0
    let bad_port = dir.join("bad_port.json");
    fs::write(
        &bad_port,
        r#"{"network":{"bind_address":"127.0.0.1","port":0}}"#,
    )
    .unwrap();
    assert!(load(&bad_port).is_err());

    // Save rejects invalid
    let mut invalid = MlaConfig::default();
    invalid.network = NetworkConfig {
        bind_address: "999.999.999.999".into(),
        port: 18000,
    };
    assert!(save(&dir.join("out.json"), &invalid).is_err());

    // Invalid env / CLI rejected explicitly
    let ok = MlaConfig::default();
    assert!(ok
        .resolve_bind_addr(None, None, None, Some("bad:addr"))
        .is_err());
    assert!(ok.resolve_bind_addr(Some("127.0.0.1:0"), None, None, None).is_err());
    assert!(ok
        .resolve_bind_addr(None, None, Some("notaport"), None)
        .is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p0_dictionary_loader_reads_existing_or_empty_default() {
    let dir = tmp_dir("dict");
    let empty = load_dictionary_or_default(&dir);
    assert_eq!(empty.version, "default");
    assert!(empty.resolve("cosm").is_none());

    let dict_dir = dir.join("representations").join("semantic-index");
    fs::create_dir_all(&dict_dir).unwrap();
    let mut dict = TagDictionary::new("v-test-1");
    dict.insert("COSM", TagPair { group_id: 1, tag_id: 42 });
    fs::write(
        dict_dir.join("dictionary.json"),
        serde_json::to_string_pretty(&dict).unwrap(),
    )
    .unwrap();

    let loaded = load_dictionary_or_default(&dir);
    assert_eq!(loaded.version, "v-test-1");
    assert_eq!(
        loaded.resolve("cosm"),
        Some(TagPair { group_id: 1, tag_id: 42 })
    );
    let _ = fs::remove_dir_all(&dir);
}
