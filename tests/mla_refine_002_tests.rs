use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{classify_logical_path, LogicalPathKind, SourceStore};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mla_refine002_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn full_auth() -> AuthContext {
    AuthContext {
        subject: "refine002".into(),
        permissions: vec![PermissionClass::Read, PermissionClass::Register],
        allowed_scopes: vec!["*".into()],
    }
}

#[test]
fn a_temp_files_in_sources_dir_are_excluded() {
    let dir = temp_dir("temp_exclude");
    let store = SourceStore::open(&dir);
    let auth = full_auth();

    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "notes/clean.md", "content_utf8": "real original body" }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();

    // Write a dot-prefixed temp file that sorts BEFORE "original.md"
    let stray = dir.join("sources").join(sha).join(".original.tmp-999-0");
    std::fs::write(&stray, b"CORRUPT TEMP").unwrap();

    let doc = store.source(sha).unwrap();
    assert!(
        doc.path().file_name().and_then(|n| n.to_str()) == Some("original.md"),
        "expected original.md, got {:?}",
        doc.path()
    );
    let bytes = doc
        .read_byte_range(memlib2ai_core::source::ByteRange::new(0, 18).unwrap())
        .unwrap();
    assert_eq!(bytes, b"real original body");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_concurrent_register_forget_and_list_remain_consistent() {
    let dir = temp_dir("reg_forget_race");
    let store = Arc::new(SourceStore::open(&dir));
    let auth = full_auth();

    let victim = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "notes/victim.md", "content_utf8": "to be forgotten" }),
    )
    .unwrap();
    let victim_sha = victim["source_sha256"].as_str().unwrap().to_string();

    let s1 = Arc::clone(&store);
    let vsha = victim_sha.clone();
    let forgetter = thread::spawn(move || s1.forget_source(&vsha, &[]));

    let s2 = Arc::clone(&store);
    let reader = thread::spawn(move || {
        for _ in 0..10 {
            let _ = s2.list_records().unwrap();
        }
    });

    let s3 = Arc::clone(&store);
    let writer = thread::spawn(move || {
        let a = full_auth();
        for i in 0..6 {
            let _ = dispatch_tool(
                &s3,
                &a,
                "mla_register",
                json!({ "path": format!("notes/other{i}.md"), "content_utf8": format!("other content {i}") }),
            )
            .unwrap();
        }
    });

    forgetter.join().unwrap().unwrap();
    reader.join().unwrap();
    writer.join().unwrap();

    // Victim must stay forgotten and unreadable.
    assert!(store.source(&victim_sha).is_err());
    let records = store.list_records().unwrap();
    assert_eq!(records.len(), 7);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn b_sha_arg_unification_and_register_metadata() {
    let dir = temp_dir("api_unify");
    let store = SourceStore::open(&dir);
    let auth = full_auth();

    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "docs/spec.md", "content_utf8": "# Spec\n\n## Prompt:\n\nhello\n" }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();
    assert_eq!(reg["byte_len"], reg["size_bytes"]);
    assert_eq!(reg["relative_path"], "docs/spec.md");

    // Re-registering same bytes with a different logical path preserves saved primary metadata and adds alias.
    let reg2 = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "pj-a/alias-spec.md", "content_utf8": "# Spec\n\n## Prompt:\n\nhello\n" }),
    )
    .unwrap();
    assert_eq!(reg2["already_present"], true);
    assert_eq!(reg2["size_bytes"], reg["size_bytes"]);
    assert_eq!(reg2["relative_path"], "docs/spec.md");

    // mla_inspect accepts canonical `sha` AND compat `source_sha256`.
    let i1 = dispatch_tool(&store, &auth, "mla_inspect", json!({ "sha": sha })).unwrap();
    let i2 = dispatch_tool(&store, &auth, "mla_inspect", json!({ "source_sha256": sha })).unwrap();
    assert_eq!(i1["source_sha256"], i2["source_sha256"]);
    assert_eq!(i1["aliases"], json!(["pj-a/alias-spec.md"]));
    assert_eq!(i1["logical_path_kind"], "Canonical");

    // Conflicting sha and source_sha256 must return INVALID_INPUT across tools.
    let other = "0".repeat(64);
    for (tool, extra) in [
        ("mla_inspect", json!({})),
        ("mla_children", json!({})),
        ("mla_search", json!({"needle_utf8": "hello"})),
        ("mla_read", json!({"start": 0, "end": 4, "resolution": "RAW"})),
        ("mla_verify", json!({"expected_generation": "x"})),
    ] {
        let mut args = extra;
        args["sha"] = json!(sha);
        args["source_sha256"] = json!(other);
        let err = dispatch_tool(&store, &auth, tool, args).unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT", "tool={tool} did not reject conflict");
    }

    // Alias is discoverable via mla_find_sources without duplicating original.
    let found = dispatch_tool(&store, &auth, "mla_find_sources", json!({ "query": "pj-a/alias-spec" })).unwrap();
    assert_eq!(found["sources"].as_array().unwrap().len(), 1);
    assert_eq!(found["sources"][0]["source_sha256"], sha);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_invalid_logical_paths_rejected_and_legacy_reg_classified() {
    let dir = temp_dir("logical_meta");
    let store = SourceStore::open(&dir);
    let auth = full_auth();

    for bad in ["", "   ", "/", "..", "a\0b.md", "bad\nname.md"] {
        let res = dispatch_tool(
            &store,
            &auth,
            "mla_register",
            json!({ "path": bad, "content_utf8": "body" }),
        );
        if bad.trim().is_empty() {
            assert_eq!(res.unwrap_err().code, "INVALID_INPUT");
        } else {
            assert_eq!(res.unwrap_err().code, "INVALID_INPUT", "bad={bad:?}");
        }
    }
    assert_eq!(classify_logical_path(Some("reg-abc123.md")), LogicalPathKind::LegacyTempUnknown);
    assert_eq!(classify_logical_path(Some("notes/real.md")), LogicalPathKind::Canonical);
    assert_eq!(classify_logical_path(None), LogicalPathKind::Missing);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn d_resolutions_r0_to_r3_and_raw_have_distinct_real_outputs() {
    let dir = temp_dir("resolutions");
    let store = SourceStore::open(&dir);
    let auth = full_auth();

    let body = "# Title\n\n## Prompt:\n\nhello world\n\n## Response:\n\nanswer text\n";
    let reg = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({ "path": "chat.md", "content_utf8": body }),
    )
    .unwrap();
    let sha = reg["source_sha256"].as_str().unwrap();

    let r0 = dispatch_tool(&store, &auth, "mla_read", json!({ "sha": sha, "resolution": "R0" })).unwrap();
    let r1 = dispatch_tool(&store, &auth, "mla_read", json!({ "sha": sha, "resolution": "R1" })).unwrap();
    let r2 = dispatch_tool(&store, &auth, "mla_read", json!({ "sha": sha, "ordinal": 1, "resolution": "R2" })).unwrap();
    let r3 = dispatch_tool(&store, &auth, "mla_read", json!({ "sha": sha, "ordinal": 1, "resolution": "R3" })).unwrap();
    let raw = dispatch_tool(&store, &auth, "mla_read", json!({ "sha": sha, "start": 0, "end": 7, "resolution": "RAW" })).unwrap();

    assert_eq!(r0["bytes"].as_array().unwrap().len(), 0);
    assert_eq!(r0["status"], "OK");
    assert!(!r1["bytes"].as_array().unwrap().is_empty());
    assert!(r1["payload_utf8"].as_str().unwrap().contains("node_id"));
    assert!(r2["payload_utf8"].as_str().unwrap().contains("## Prompt:"));
    assert_eq!(r3["payload_utf8"].as_str().unwrap().trim(), "hello world");
    assert_ne!(r2["payload_utf8"], r3["payload_utf8"]);
    assert_eq!(r2["receipt"]["source_map_verified"], true);
    assert_eq!(r3["receipt"]["source_map_verified"], true);

    let raw_bytes: Vec<u8> = raw["bytes"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u8).collect();
    assert_eq!(raw_bytes, b"# Title");

    let _ = std::fs::remove_dir_all(&dir);
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn http_req(port: u16, method: &str, path: &str, body: Option<&str>, token: Option<&str>) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n").unwrap();
    if let Some(t) = token {
        write!(stream, "Authorization: Bearer {t}\r\n").unwrap();
    }
    write!(stream, "Content-Length: {}\r\nConnection: close\r\n\r\n", body.map(|b| b.len()).unwrap_or(0)).unwrap();
    if let Some(b) = body {
        write!(stream, "{b}").unwrap();
    }
    stream.flush().unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn e_oauth_refresh_rotation_and_revoke_work() {
    let dir = temp_dir("oauth_rot_rev");
    let port = free_port();
    let root = dir.clone();
    thread::spawn(move || {
        let bind = format!("127.0.0.1:{port}");
        memlib2ai_core::mla::http::serve_http(root, &bind, "owner-tok".into(), full_auth()).unwrap();
    });
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() { break; }
        thread::sleep(std::time::Duration::from_millis(30));
    }

    let reg = http_req(port, "POST", "/oauth/register", Some(&json!({"redirect_uris":["http://127.0.0.1/cb"]}).to_string()), None);
    let cid = serde_json::from_str::<serde_json::Value>(reg.split_once("\r\n\r\n").unwrap().1).unwrap()["client_id"].as_str().unwrap().to_string();
    let auth = http_req(port, "GET", &format!("/oauth/authorize?client_id={cid}&redirect_uri=http://127.0.0.1/cb"), None, None);
    let code = auth.lines().find(|l| l.to_ascii_lowercase().starts_with("location:")).unwrap().split("code=").nth(1).unwrap().split('&').next().unwrap().trim().to_string();
    let tok1_raw = http_req(port, "POST", "/oauth/token", Some(&json!({"code":code,"client_id":cid,"redirect_uri":"http://127.0.0.1/cb"}).to_string()), None);
    let tok1: serde_json::Value = serde_json::from_str(tok1_raw.split_once("\r\n\r\n").unwrap().1).unwrap();
    let access1 = tok1["access_token"].as_str().unwrap().to_string();
    let refresh1 = tok1["refresh_token"].as_str().unwrap().to_string();

    // Rotate refresh token
    let tok2_raw = http_req(port, "POST", "/oauth/token", Some(&json!({"grant_type":"refresh_token","refresh_token":refresh1,"client_id":cid}).to_string()), None);
    assert!(tok2_raw.contains("200 OK"));
    let tok2: serde_json::Value = serde_json::from_str(tok2_raw.split_once("\r\n\r\n").unwrap().1).unwrap();
    let refresh2 = tok2["refresh_token"].as_str().unwrap().to_string();
    assert_ne!(refresh1, refresh2);

    // Old refresh token is now rejected (rotated/revoked)
    let old_try = http_req(port, "POST", "/oauth/token", Some(&json!({"grant_type":"refresh_token","refresh_token":refresh1,"client_id":cid}).to_string()), None);
    assert!(old_try.contains("400 Bad Request"));

    // Revoke active access token
    let rev = http_req(port, "POST", "/oauth/revoke", Some(&json!({"token":access1}).to_string()), None);
    assert!(rev.contains("200 OK"));
    let after = http_req(port, "POST", "/mcp", Some(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string()), Some(&access1));
    assert!(after.contains("401"));

    let _ = std::fs::remove_dir_all(&dir);
}
