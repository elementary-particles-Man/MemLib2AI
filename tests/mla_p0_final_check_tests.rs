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

// ============================================================================
// MLA-P0-LOGICAL-FORGET-FINAL-CHECK-002: Supplemental FC-02 acceptance tests
// ============================================================================

#[test]
fn fc02_002_reg_race_worker() {
    let Ok(root) = std::env::var("MLA_FC02_002_REG_ROOT") else {
        return;
    };
    let body = std::env::var("MLA_FC02_002_REG_BODY").unwrap();
    let target_id = std::env::var("MLA_FC02_002_REG_ID").unwrap();
    let ready_flag = PathBuf::from(std::env::var("MLA_FC02_002_REG_READY").unwrap());
    let done_flag = PathBuf::from(std::env::var("MLA_FC02_002_REG_DONE").unwrap());
    let stats_path = PathBuf::from(std::env::var("MLA_FC02_002_REG_STATS").unwrap());

    let store = SourceStore::open(&root);
    let auth = auth_for(&["*"]);

    // Signal ready to parent before entering concurrent register loop
    fs::write(&ready_flag, b"ready").unwrap();

    let mut reg_ok = 0u64;
    let mut reg_err = 0u64;
    let mut race_iters = 0u64;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        race_iters += 1;
        match dispatch_tool(
            &store,
            &auth,
            "mla_register",
            json!({
                "path": "u/race.md",
                "content_utf8": body,
                "memory_id": target_id,
                "storage_mode": "legacy"
            }),
        ) {
            Ok(_) => reg_ok += 1,
            Err(_) => {
                reg_err += 1;
                if done_flag.exists() {
                    break;
                }
            }
        }
        std::thread::yield_now();
    }

    // After forget is committed, a fresh register attempt MUST be rejected specifically due to tombstone
    let post_err = dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({
            "path": "u/race.md",
            "content_utf8": body,
            "memory_id": target_id,
            "storage_mode": "legacy"
        }),
    )
    .expect_err("re-registration after forget must be rejected");
    let post_err_msg = format!("{post_err:?}").to_lowercase();
    let post_forget_rejected = post_err_msg.contains("forgotten") || post_err_msg.contains("forbidden");

    fs::write(
        &stats_path,
        format!(
            "{{\"reg_ok\":{reg_ok},\"reg_err\":{reg_err},\"race_iters\":{race_iters},\"post_forget_rejected\":{post_forget_rejected},\"post_err\":\"{}\"}}",
            post_err_msg.replace('"', "'")
        ),
    )
    .unwrap();
    assert!(post_forget_rejected, "re-registration after forget must be rejected by tombstone, got: {post_err_msg}");
}

#[test]
fn fc02_002_real_multiprocess_register_vs_forget() {
    let root = temp_dir("fc02_002_reg_race");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["*"]);
    let body = "# FC02-002 Reg vs Forget\n\n## Prompt:\n\n".to_string()
        + &"concurrent register forget payload\n".repeat(40);
    let sha = sha256_hex(body.as_bytes());

    // Pre-register a live sibling sharing the exact same SHA
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/sib.md", "content_utf8": body, "memory_id": "u-sib", "storage_mode": "legacy"}),
    )
    .unwrap();
    // Register target unscoped victim so parent can forget it concurrently with child re-registers
    dispatch_tool(
        &store,
        &auth,
        "mla_register",
        json!({"path": "u/race.md", "content_utf8": body, "memory_id": "u-race", "storage_mode": "legacy"}),
    )
    .unwrap();

    let ready_flag = root.join("reg.ready");
    let done_flag = root.join("reg.done");
    let stats_path = root.join("reg_stats.json");
    let exe = std::env::current_exe().unwrap();
    let mut reg_child = Command::new(&exe)
        .arg("--exact")
        .arg("fc02_002_reg_race_worker")
        .env("MLA_FC02_002_REG_ROOT", &root)
        .env("MLA_FC02_002_REG_BODY", &body)
        .env("MLA_FC02_002_REG_ID", "u-race")
        .env("MLA_FC02_002_REG_READY", &ready_flag)
        .env("MLA_FC02_002_REG_DONE", &done_flag)
        .env("MLA_FC02_002_REG_STATS", &stats_path)
        .spawn()
        .unwrap();

    let wait_deadline = Instant::now() + Duration::from_secs(5);
    while !ready_flag.exists() {
        assert!(Instant::now() < wait_deadline, "reg worker failed to signal ready");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Small spin to maximize overlap with active child registrations
    std::thread::sleep(Duration::from_millis(10));
    store.forget_memory_unscoped("u-race", "fc02-002 concurrent forget").unwrap();
    fs::write(&done_flag, b"done").unwrap();
    assert!(reg_child.wait().unwrap().success());

    let stats: Value = serde_json::from_slice(&fs::read(&stats_path).unwrap()).unwrap();
    eprintln!("FC-02-002 REG VS FORGET STATS: {stats}");
    assert!(stats["race_iters"].as_u64().unwrap() >= 1);
    assert!(stats["reg_ok"].as_u64().unwrap() >= 1, "expected at least one pre-forget idempotent register");
    assert!(stats["reg_err"].as_u64().unwrap() >= 1);
    assert_eq!(stats["post_forget_rejected"].as_bool(), Some(true));

    // Victim must stay forgotten, sibling must remain readable with exact SHA-256
    assert!(store.is_unscoped_memory_forgotten("u-race"));
    let rec_sib = store
        .find_records_by_sha(&sha)
        .unwrap()
        .into_iter()
        .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-sib"))
        .unwrap();
    let sib_bytes = store
        .source_for_record(&rec_sib)
        .unwrap()
        .read_byte_range(ByteRange::new(0, body.len() as u64).unwrap())
        .unwrap();
    assert_eq!(sha256_hex(&sib_bytes), sha);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fc02_002_crash_and_recovery_worker() {
    let Ok(phase) = std::env::var("MLA_FC02_002_PHASE") else {
        return;
    };
    let root = PathBuf::from(std::env::var("MLA_FC02_002_CRASH_ROOT").unwrap());
    let sha = std::env::var("MLA_FC02_002_CRASH_SHA").unwrap();
    let body_len: u64 = std::env::var("MLA_FC02_002_CRASH_LEN").unwrap().parse().unwrap();
    let store = SourceStore::open(&root);
    let auth = auth_for(&["*"]);

    match phase.as_str() {
        "crash_pre_commit" => {
            // Simulate partial internal tmp write BEFORE atomic tombstone rename commits
            let ready_flag = PathBuf::from(std::env::var("MLA_FC02_002_CRASH_READY").unwrap());
            let mem_dir = root.join("forgotten/memories");
            fs::create_dir_all(&mem_dir).unwrap();
            let tmp_path = mem_dir.join(format!(".u-precrash.json.tmp.{}", std::process::id()));
            fs::write(&tmp_path, br#"{"contract_version":1,"state":"for"#).unwrap();
            fs::write(&ready_flag, b"ready").unwrap();
            // Wait for parent SIGKILL
            std::thread::sleep(Duration::from_secs(30));
        }
        "verify_pre_commit" => {
            // Fresh process verifies pre-commit crash did NOT create a committed tombstone
            // and did NOT corrupt either target or sibling.
            assert!(
                !store.is_unscoped_memory_forgotten("u-precrash"),
                "pre-commit crash must not commit tombstone"
            );
            let rec_target = store
                .find_records_by_sha(&sha)
                .unwrap()
                .into_iter()
                .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-precrash"))
                .expect("u-precrash must still exist");
            let data = store
                .source_for_record(&rec_target)
                .unwrap()
                .read_byte_range(ByteRange::new(0, body_len).unwrap())
                .unwrap();
            assert_eq!(sha256_hex(&data), sha);

            let rec_sib = store
                .find_records_by_sha(&sha)
                .unwrap()
                .into_iter()
                .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-sib"))
                .expect("u-sib must still exist");
            let sib_data = store
                .source_for_record(&rec_sib)
                .unwrap()
                .read_byte_range(ByteRange::new(0, body_len).unwrap())
                .unwrap();
            assert_eq!(sha256_hex(&sib_data), sha);
        }
        "crash_post_commit" => {
            // Commit forget contract first, verify tombstone exists, then wait for parent SIGKILL
            let ready_flag = PathBuf::from(std::env::var("MLA_FC02_002_CRASH_READY").unwrap());
            store
                .forget_memory_unscoped("u-postcrash", "fc02-002 post-commit crash")
                .unwrap();
            assert!(store.is_unscoped_memory_forgotten("u-postcrash"));
            fs::write(&ready_flag, b"ready").unwrap();
            std::thread::sleep(Duration::from_secs(30));
        }
        "verify_post_commit" => {
            // Fresh process verifies post-commit crash strictly prevents resurrection
            // even after sources.idx corruption and real GC, while siblings survive intact.
            assert!(
                store.is_unscoped_memory_forgotten("u-postcrash"),
                "post-commit crash must preserve forgotten tombstone"
            );
            let idx = root.join("catalog/sources.idx");
            let _ = fs::remove_file(&idx);
            fs::write(&idx, b"CORRUPT-POST-CRASH").unwrap();

            let rec_post = store
                .find_records_by_sha(&sha)
                .unwrap()
                .into_iter()
                .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-postcrash"))
                .expect("catalog record may remain, but tombstone must block access");
            assert!(store.is_record_forgotten(&rec_post));
            assert!(
                store.source_for_record(&rec_post).is_err(),
                "fresh process must refuse opening forgotten u-postcrash"
            );
            let body = std::env::var("MLA_FC02_002_CRASH_BODY").unwrap();
            let reg_err = dispatch_tool(
                &store,
                &auth,
                "mla_register",
                json!({"path": "u/postcrash.md", "content_utf8": body, "memory_id": "u-postcrash", "storage_mode": "legacy"})
            )
            .expect_err("fresh process must reject re-registration of forgotten u-postcrash");
            let reg_err_msg = format!("{reg_err:?}").to_lowercase();
            assert!(
                reg_err_msg.contains("forgotten") || reg_err_msg.contains("forbidden"),
                "expected tombstone rejection error, got: {reg_err_msg}"
            );

            // Real GC on chunk_pool sibling (empty set = no extra pins; live refs are recomputed internally)
            let pool = ChunkPoolStore::open(&root);
            let _ = pool
                .gc_unreferenced_with_grace("pj-cp", &HashSet::new(), 0, false)
                .unwrap();

            let rec_sib = store
                .find_records_by_sha(&sha)
                .unwrap()
                .into_iter()
                .find(|r| r.scope_id.is_none() && r.memory_id.as_deref() == Some("u-sib"))
                .unwrap();
            let sib_bytes = store
                .source_for_record(&rec_sib)
                .unwrap()
                .read_byte_range(ByteRange::new(0, body_len).unwrap())
                .unwrap();
            assert_eq!(sha256_hex(&sib_bytes), sha);

            let cp_sib = store.source_by_memory_id("pj-cp", "cp-sib").unwrap();
            let cp_bytes = cp_sib
                .read_byte_range(ByteRange::new(0, cp_sib.byte_len()).unwrap())
                .unwrap();
            assert_eq!(sha256_hex(&cp_bytes), sha);
        }
        other => panic!("unexpected phase: {other}"),
    }
}

#[test]
fn fc02_002_crash_before_and_after_commit_recovery() {
    let root = temp_dir("fc02_002_crash");
    let store = SourceStore::open(&root);
    let auth = auth_for(&["*"]);
    let body = "# FC02-002 Crash Recovery\n\n## Prompt:\n\n".to_string()
        + &"crash recovery payload 987654\n".repeat(60);
    let sha = sha256_hex(body.as_bytes());
    let len_str = body.len().to_string();
    let exe = std::env::current_exe().unwrap();

    for (path, mid, scope, mode) in [
        ("u/precrash.md", "u-precrash", None, "legacy"),
        ("u/postcrash.md", "u-postcrash", None, "legacy"),
        ("u/sib.md", "u-sib", None, "legacy"),
        ("c/sib.md", "cp-sib", Some("pj-cp"), "chunk_pool"),
    ] {
        let mut args = json!({
            "path": path,
            "content_utf8": body,
            "memory_id": mid,
            "storage_mode": mode
        });
        if let Some(s) = scope {
            args["scope_id"] = json!(s);
        }
        dispatch_tool(&store, &auth, "mla_register", args).unwrap();
    }

    // Helper: spawn crash child, wait ready, send SIGKILL, verify abnormal termination
    let run_sigkill = |phase: &str, flag_name: &str| {
        let flag = root.join(flag_name);
        let mut child = Command::new(&exe)
            .arg("--exact")
            .arg("fc02_002_crash_and_recovery_worker")
            .env("MLA_FC02_002_PHASE", phase)
            .env("MLA_FC02_002_CRASH_ROOT", &root)
            .env("MLA_FC02_002_CRASH_SHA", &sha)
            .env("MLA_FC02_002_CRASH_LEN", &len_str)
            .env("MLA_FC02_002_CRASH_READY", &flag)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !flag.exists() {
            assert!(Instant::now() < deadline, "{phase} failed to signal ready");
            std::thread::sleep(Duration::from_millis(5));
        }
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert!(!status.success(), "{phase} must terminate abnormally via SIGKILL");
    };

    let run_verify = |phase: &str| {
        let status = Command::new(&exe)
            .arg("--exact")
            .arg("fc02_002_crash_and_recovery_worker")
            .env("MLA_FC02_002_PHASE", phase)
            .env("MLA_FC02_002_CRASH_ROOT", &root)
            .env("MLA_FC02_002_CRASH_SHA", &sha)
            .env("MLA_FC02_002_CRASH_LEN", &len_str)
            .env("MLA_FC02_002_CRASH_BODY", &body)
            .status()
            .unwrap();
        assert!(status.success(), "{phase} recovery process failed");
    };

    // A: Crash BEFORE forget contract commit -> fresh process verifies no tombstone & intact data
    run_sigkill("crash_pre_commit", "pre.ready");
    run_verify("verify_pre_commit");

    // B: Crash AFTER forget contract commit -> fresh process verifies non-resurrection & sibling survival
    run_sigkill("crash_post_commit", "post.ready");
    run_verify("verify_post_commit");

    let _ = fs::remove_dir_all(&root);
}
