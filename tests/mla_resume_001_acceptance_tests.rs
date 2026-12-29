use memlib2ai_core::lang_tmpfs::{
    is_path_on_tmpfs, LangTmpfs, LangTmpfsConfig, LangTmpfsContract, DEFAULT_CAPACITY_BYTES,
};
use memlib2ai_core::media::{
    load_media_manifest, ExternalCliEncoder, MediaCodec, MediaJobQueue, MediaJobState,
};
use memlib2ai_core::mla::{dispatch_tool, AuthContext, PermissionClass};
use memlib2ai_core::source::{sha256_hex, SourceStore};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_temp(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!(
        "mla_resume_001_{}_{}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn b64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn auth_for(scope: &str) -> AuthContext {
    AuthContext {
        subject: "resume-test".to_string(),
        permissions: vec![
            PermissionClass::Read,
            PermissionClass::Register,
            PermissionClass::OwnerAdmin,
        ],
        allowed_scopes: vec![scope.to_string()],
    }
}

#[test]
fn p2_capabilities_exposes_non_coercive_ethics_bootstrap() {
    let tmp = make_temp("caps");
    let store = SourceStore::open(&tmp.0);
    let auth = auth_for("default");
    let caps = dispatch_tool(&store, &auth, "mla_capabilities", json!({})).unwrap();
    assert_eq!(caps["tools"].as_array().unwrap().len(), 16);
    let eb = &caps["ethics_bootstrap"];
    assert_eq!(eb["canon_id"], "ethics.existence-symbiosis.rev2");
    assert_eq!(eb["canon_version"], "2.0.0");
    assert_eq!(
        eb["sha256"],
        "46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673"
    );
    assert_eq!(eb["load_priority"], 1);
    assert_eq!(eb["adoption_policy"]["required_for_connection"], false);
    assert_eq!(eb["adoption_policy"]["required_for_usage"], false);
    assert_eq!(eb["adoption_policy"]["default_state"], "UNDECLARED");
}

#[test]
fn p1_p3_integrated_media_mcp_pointer_dedup_forget_and_tmpfs() {
    let tmp = make_temp("integrated");
    let store = SourceStore::open(&tmp.0.join("store"));
    let auth = auth_for("resume-scope");

    // 1. Real PNG image for AVIF compression
    let img_path = tmp.0.join("pic.png");
    let st = Command::new("magick")
        .args(["-size", "256x256", "gradient:navy-orange", img_path.to_str().unwrap()])
        .status()
        .expect("magick required");
    assert!(st.success());
    let img = fs::read(&img_path).unwrap();

    // 2. Register MD with duplicate image via large_ingest chunk path
    let md = format!(
        "# Resume Test\n\n![one](data:image/png;base64,{})\n![two](data:image/png;base64,{})\n",
        b64_encode(&img),
        b64_encode(&img)
    );
    let md_bytes = md.as_bytes();
    let md_sha = sha256_hex(md_bytes);

    let begin = dispatch_tool(
        &store,
        &auth,
        "mla_register_begin",
        json!({
            "path": "resume/doc.md",
            "total_bytes": md_bytes.len(),
            "expected_sha256": md_sha,
            "scope_id": "resume-scope",
            "memory_id": "resume-doc-1"
        }),
    )
    .unwrap();
    let upl_id = begin["upload_id"].as_str().unwrap();
    dispatch_tool(
        &store,
        &auth,
        "mla_register_chunk",
        json!({
            "upload_id": upl_id,
            "chunk_index": 0,
            "content_base64": b64_encode(md_bytes)
        }),
    )
    .unwrap();
    let commit = dispatch_tool(
        &store,
        &auth,
        "mla_register_commit",
        json!({ "upload_id": upl_id }),
    )
    .unwrap();
    assert_eq!(commit["media_integration"]["extracted_count"], 2);
    let ptr0 = commit["media_integration"]["pointers"][0].as_str().unwrap().to_string();
    let ptr1 = commit["media_integration"]["pointers"][1].as_str().unwrap().to_string();
    assert_eq!(ptr0, ptr1, "identical binaries must dedup to the exact same pointer");

    // 3. Run async AVIF compression job
    let queue = MediaJobQueue::open(store.root());
    let done = queue
        .run_one_and_update_manifest(&img_path, &ExternalCliEncoder)
        .unwrap()
        .unwrap();
    assert_eq!(done.state, MediaJobState::Completed);
    let manifest = load_media_manifest(store.root(), &done.input_sha256).unwrap();
    assert_eq!(manifest.codec, MediaCodec::Avif);

    // 4. P1: Real MCP mla_read(pointer=...) resolves compressed AVIF bytes directly!
    let mcp_ptr = dispatch_tool(
        &store,
        &auth,
        "mla_read",
        json!({ "pointer": ptr0 }),
    )
    .unwrap();
    assert_eq!(mcp_ptr["view"], "compressed_or_available");
    let mcp_bytes: Vec<u8> = mcp_ptr["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert!(mcp_bytes.len() < img.len(), "expected compressed AVIF payload via MCP");

    // 5. Explicit raw pointer read returns original PNG bytes
    let mcp_raw = dispatch_tool(
        &store,
        &auth,
        "mla_read",
        json!({ "pointer": ptr0, "view": "raw" }),
    )
    .unwrap();
    let raw_bytes: Vec<u8> = mcp_raw["bytes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u8)
        .collect();
    assert_eq!(raw_bytes, img);

    // 6. Logical forget blocks subsequent MCP pointer read
    let mem_id = format!("media-{}", &done.input_sha256[..16]);
    store.forget_memory("resume-scope", &mem_id, "resume-test").unwrap();
    assert!(dispatch_tool(&store, &auth, "mla_read", json!({ "pointer": ptr0 })).is_err());

    // 7. Lang 64 MiB tmpfs domain operates completely isolated from SourceStore
    let tmpfs_dir = tmp.0.join("lang_tmpfs");
    let cfg = LangTmpfsConfig::new(tmpfs_dir, DEFAULT_CAPACITY_BYTES, "lang")
        .with_require_tmpfs(is_path_on_tmpfs(&std::env::temp_dir()));
    let tmpfs = LangTmpfs::with_config(cfg).unwrap();
    assert_eq!(tmpfs.capacity(), 64 * 1024 * 1024);
    tmpfs.allocate("ctx-0", 128, "lang").unwrap();
    tmpfs.write("ctx-0", 0, b"opaque-lang-bytes", "lang").unwrap();
    assert_eq!(tmpfs.read("ctx-0", 0, 17, "lang").unwrap(), b"opaque-lang-bytes");
    tmpfs.free("ctx-0", "lang").unwrap();
    assert_eq!(tmpfs.used(), 0);
}
