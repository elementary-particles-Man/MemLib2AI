//! MLA-P0-LOGICAL-FORGET-FINAL-CHECK-001 verification tests:
//! - FC-01: Tombstone existence checks fail closed on ENOTDIR / non-NotFound errors and unsafe IDs
//! - FC-02: Real OS synchronized multi-process READ vs unscoped forget, register vs forget,
//!          sources.idx rebuild, and real GC sibling survival
//! - FC-03: Forgotten logical memory's alias never matches a live sibling sharing the same SHA

use memlib2ai_core::chunk_pool::ChunkPoolStore;
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, ByteRange, SourceStore};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "mla_p0_fc_{}_{}_{}",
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
fn fc01_tombstone_checks_fail_closed_on_enotdir_and_unsafe_id() {
    let root = temp_dir("fc01_fail_closed");
    let store = SourceStore::open(&root);

    // Unsafe memory_id must fail closed
    assert!(store.is_unscoped_memory_forgotten("../escape"));
    assert!(store.is_unscoped_memory_forgotten("a/b"));
    assert!(store.is_unscoped_memory_forgotten(""));

    // Replace `forgotten/memories` with a regular file -> stat inside it returns ENOTDIR (non-NotFound)
    fs::create_dir_all(root.join("forgotten")).unwrap();
    fs::write(root.join("forgotten/memories"), b"not-a-dir").unwrap();
    assert!(
        store.is_unscoped_memory_forgotten("valid-id"),
        "FC-01: ENOTDIR on unscoped tombstone path must fail closed"
    );

    // Replace `scopes/pj-a/tombstones` with a regular file -> ENOTDIR must fail closed
    fs::create_dir_all(root.join("scopes/pj-a")).unwrap();
    fs::write(root.join("scopes/pj-a/tombstones"), b"not-a-dir").unwrap();
    assert!(
        store.is_memory_forgotten("pj-a", "valid-id"),
        "FC-01: ENOTDIR on scoped tombstone path must fail closed"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fc02_unscoped_sync_race_worker() {
    let Ok(root) = std::env::var("MLA_FC02_ROOT") else {
        return;
    };
    let expected_sha = std::env::var("MLA_FC02_SHA").unwrap();
    let ready_flag = PathBuf::from(std::env::var("MLA_FC02_READY").unwrap());
    let done_flag = PathBuf::from(std::env::var("MLA_FC02_DONE").unwrap());
    let stats_path = PathBuf::from(std::env::var("MLA_FC02_STATS").unwrap());

    let store = SourceStore::open(&root);
    let rec = store
        .find_records_by_sha(&expected_sha)
        .unwrap()
        .into_iter()
        .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-victim"))
        .expect("victim record must exist pre-forget");
    let doc = store.source_for_record(&rec).expect("victim open must succeed pre-forget");

    let pre = doc.read_byte_range(ByteRange::new(0, doc.byte_len()).unwrap()).unwrap();
    assert_eq!(sha256_hex(&pre), expected_sha);
    fs::write(&ready_flag, b"ready").unwrap();

    let mut ok_reads = 1u64;
    let mut denied_reads = 0u64;
    let mut race_iters = 0u64;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        race_iters += 1;
        match doc.read_byte_range(ByteRange::new(0, doc.byte_len()).unwrap()) {
            Ok(bytes) => {
                assert_eq!(sha256_hex(&bytes), expected_sha);
                ok_reads += 1;
            }
            Err(_) => {
                denied_reads += 1;
                if done_flag.exists() {
                    break;
                }
            }
        }
        std::thread::yield_now();
    }
    if done_flag.exists() {
        assert!(doc.read_byte_range(ByteRange::new(0, 16).unwrap()).is_err());
        denied_reads += 1;
    }
    fs::write(
        &stats_path,
        format!("{{\"ok_reads\":{ok_reads},\"denied_reads\":{denied_reads},\"race_iters\":{race_iters}}}"),
    )
    .unwrap();
}

#[test]
fn fc02_unscoped_real_multiprocess_read_register_forget_rebuild_and_gc() {
    let root = temp_dir("fc02_mp");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["*"]);
    let body = "# FC02 Unscoped\n\n## Prompt:\n\n".to_string() + &"fc02 race payload 012345\n".repeat(120);
    let sha = sha256_hex(body.as_bytes());

    // Victim unscoped + sibling unscoped + sibling chunk_pool sharing exact same SHA
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/victim.md", "content_utf8": body, "memory_id": "u-victim", "storage_mode": "legacy"}),
    )
    .unwrap();
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/sib.md", "content_utf8": body, "memory_id": "u-sib", "storage_mode": "legacy"}),
    )
    .unwrap();
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "c/sib.md", "content_utf8": body, "scope_id": "pj-cp", "memory_id": "cp-sib", "storage_mode": "chunk_pool"}),
    )
    .unwrap();

    let ready_flag = root.join("child.ready");
    let done_flag = root.join("forget.done");
    let stats_path = root.join("stats.json");
    let exe = std::env::current_exe().unwrap();
    let mut reader = Command::new(&exe)
        .arg("--exact")
        .arg("fc02_unscoped_sync_race_worker")
        .env("MLA_FC02_ROOT", &root)
        .env("MLA_FC02_SHA", &sha)
        .env("MLA_FC02_READY", &ready_flag)
        .env("MLA_FC02_DONE", &done_flag)
        .env("MLA_FC02_STATS", &stats_path)
        .spawn()
        .unwrap();

    let wait_deadline = Instant::now() + Duration::from_secs(5);
    while !ready_flag.exists() {
        assert!(Instant::now() < wait_deadline, "child failed to signal ready");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Forget unscoped victim and race re-registration + real GC on chunk_pool sibling
    store.forget_memory_unscoped("u-victim", "fc02 forget").unwrap();
    let _ = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/victim.md", "content_utf8": body, "memory_id": "u-victim", "storage_mode": "legacy"}),
    )
    .expect_err("re-registration of forgotten unscoped victim must fail");
    let pool = ChunkPoolStore::open(&root);
    let _ = pool.gc_unreferenced_with_grace("pj-cp", &HashSet::new(), 0, false).unwrap();
    fs::write(&done_flag, b"done").unwrap();
    assert!(reader.wait().unwrap().success());

    let stats: Value = serde_json::from_slice(&fs::read(&stats_path).unwrap()).unwrap();
    eprintln!("FC-02 UNSCOPED SYNC RACE STATS: {stats}");
    assert!(stats["ok_reads"].as_u64().unwrap() >= 1);
    assert!(stats["denied_reads"].as_u64().unwrap() >= 1);

    // Delete & corrupt sources.idx -> victim MUST stay forgotten, both siblings MUST survive
    let idx = root.join("catalog/sources.idx");
    let _ = fs::remove_file(&idx);
    fs::write(&idx, b"CORRUPT").unwrap();

    let rec_v = store
        .find_records_by_sha(&sha)
        .unwrap()
        .into_iter()
        .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-victim"))
        .unwrap();
    assert!(store.is_record_forgotten(&rec_v));

    let rec_usib = store
        .find_records_by_sha(&sha)
        .unwrap()
        .into_iter()
        .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-sib"))
        .unwrap();
    let usib_bytes = store
        .source_for_record(&rec_usib)
        .unwrap()
        .read_byte_range(ByteRange::new(0, body.len() as u64).unwrap())
        .unwrap();
    assert_eq!(sha256_hex(&usib_bytes), sha);

    let cp_sib = store.source_by_memory_id("pj-cp", "cp-sib").unwrap();
    let cp_bytes = cp_sib.read_byte_range(ByteRange::new(0, cp_sib.byte_len()).unwrap()).unwrap();
    assert_eq!(sha256_hex(&cp_bytes), sha);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fc03_forgotten_logical_memory_alias_does_not_leak_to_live_sibling() {
    let root = temp_dir("fc03_alias");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["*"]);
    let body = "# FC03 Alias\n\n## Prompt:\n\nshared bytes for alias isolation\n";
    let sha = sha256_hex(body.as_bytes());

    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/v.md", "content_utf8": body, "memory_id": "u-v", "storage_mode": "legacy"}),
    )
    .unwrap();
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/live.md", "content_utf8": body, "memory_id": "u-live", "storage_mode": "legacy"}),
    )
    .unwrap();

    // Append an alias specifically bound to the victim unscoped memory_id "u-v"
    let alias_line = json!({
        "source_sha256": sha,
        "relative_path": "secret-alias-of-victim.md",
        "memory_id": "u-v"
    });
    let alias_path = root.join("catalog/aliases.jsonl");
    fs::write(&alias_path, format!("{alias_line}\n")).unwrap();

    // Forget "u-v" -> searching victim's alias must NOT return "u-live"
    store.forget_memory_unscoped("u-v", "fc03 forget").unwrap();
    let found = dispatch_tool(
        &store,
        &auth,
        "mla_find_sources",
        json!({"query": "secret-alias-of-victim"}),
    )
    .unwrap();
    assert_eq!(
        found["sources"].as_array().unwrap().len(),
        0,
        "FC-03: alias of forgotten memory must not match live sibling sharing SHA"
    );

    let insp = dispatch_tool(
        &store,
        &auth,
        "mla_inspect",
        json!({"sha": sha, "memory_id": "u-live"}),
    )
    .unwrap();
    assert_eq!(insp["aliases"].as_array().unwrap().len(), 0);

    let _ = fs::remove_dir_all(&root);
}
