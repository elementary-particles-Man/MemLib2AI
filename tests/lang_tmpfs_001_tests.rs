use memlib2ai_core::lang_tmpfs::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_root(name: &str) -> (PathBuf, Cleanup) {
    let root = std::env::temp_dir().join(format!(
        "mla-lang-tmpfs-{}-{}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let cleanup = Cleanup(root.clone());
    (root, cleanup)
}

fn make_tmpfs(name: &str, capacity: u64, owner: &str) -> (LangTmpfs, PathBuf, Cleanup) {
    let (root, cleanup) = make_root(name);
    let tmpfs = LangTmpfs::new(root.clone(), capacity, owner).unwrap();
    (tmpfs, root, cleanup)
}

#[test]
fn test_001_allocation_and_defaults() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("alloc", DEFAULT_CAPACITY_BYTES, "alice");
    assert_eq!(DEFAULT_CAPACITY_BYTES, 64 * 1024 * 1024);
    assert_eq!(tmpfs.capacity(), DEFAULT_CAPACITY_BYTES);
    assert_eq!(tmpfs.used(), 0);
    assert_eq!(tmpfs.available(), DEFAULT_CAPACITY_BYTES);

    tmpfs.allocate("a", 1024, "alice").unwrap();
    assert_eq!(tmpfs.used(), 1024);
    assert_eq!(tmpfs.available(), DEFAULT_CAPACITY_BYTES - 1024);

    assert_eq!(
        tmpfs.allocate("a", 1024, "alice").unwrap_err(),
        LangTmpfsError::AlreadyExists
    );
    assert_eq!(
        tmpfs.allocate("b", 0, "alice").unwrap_err(),
        LangTmpfsError::InvalidInput
    );
    assert_eq!(
        tmpfs.allocate("", 10, "alice").unwrap_err(),
        LangTmpfsError::InvalidInput
    );
    assert_eq!(tmpfs.used(), 1024);
}

#[test]
fn test_002_write_read_binary_and_offsets() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("write_read", 4096, "alice");
    tmpfs.allocate("bin", 256, "alice").unwrap();

    let data: Vec<u8> = (0u16..=255u16).map(|v| v as u8).collect();
    tmpfs.write("bin", 0, &data, "alice").unwrap();
    assert_eq!(tmpfs.read("bin", 0, 256, "alice").unwrap(), data);

    // Partial offset write / read
    tmpfs.write("bin", 10, &[0xAA, 0xBB, 0xCC], "alice").unwrap();
    assert_eq!(tmpfs.read("bin", 10, 3, "alice").unwrap(), vec![0xAA, 0xBB, 0xCC]);
    assert_eq!(tmpfs.read("bin", 0, 10, "alice").unwrap(), data[0..10].to_vec());

    // len == 0
    assert!(tmpfs.read("bin", 0, 0, "alice").unwrap().is_empty());

    // Out of bounds
    assert_eq!(
        tmpfs.write("bin", 256, &[1], "alice").unwrap_err(),
        LangTmpfsError::InvalidInput
    );
    assert_eq!(
        tmpfs.write("bin", 255, &[1, 2], "alice").unwrap_err(),
        LangTmpfsError::InvalidInput
    );
    assert_eq!(
        tmpfs.read("bin", 256, 1, "alice").unwrap_err(),
        LangTmpfsError::InvalidInput
    );
    assert_eq!(
        tmpfs.read("bin", 255, 2, "alice").unwrap_err(),
        LangTmpfsError::InvalidInput
    );
    assert_eq!(
        tmpfs.read("bin", 0, 257, "alice").unwrap_err(),
        LangTmpfsError::InvalidInput
    );
}

#[test]
fn test_003_capacity_management() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("capacity", DEFAULT_CAPACITY_BYTES, "alice");
    tmpfs.allocate("big", DEFAULT_CAPACITY_BYTES, "alice").unwrap();
    assert_eq!(tmpfs.used(), DEFAULT_CAPACITY_BYTES);
    assert_eq!(tmpfs.available(), 0);
    let (used, cap) = tmpfs.status();
    assert_eq!(used, DEFAULT_CAPACITY_BYTES);
    assert_eq!(cap, DEFAULT_CAPACITY_BYTES);
    let detailed = tmpfs.detailed_status();
    assert_eq!(detailed.capacity_bytes, DEFAULT_CAPACITY_BYTES);
    assert_eq!(detailed.used_bytes, DEFAULT_CAPACITY_BYTES);
    assert_eq!(detailed.available_bytes, 0);
    assert_eq!(detailed.allocation_count, 1);
    assert_eq!(detailed.mount_path, tmpfs.root());

    tmpfs.free("big", "alice").unwrap();
    assert_eq!(tmpfs.used(), 0);
    assert_eq!(tmpfs.available(), DEFAULT_CAPACITY_BYTES);
    assert_eq!(tmpfs.detailed_status().allocation_count, 0);
}

#[test]
fn test_004_concurrent_access() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("concurrent", DEFAULT_CAPACITY_BYTES, "alice");
    let shared = Arc::new(tmpfs);
    let mut handles = Vec::new();
    for t in 0..8u32 {
        let s = Arc::clone(&shared);
        handles.push(std::thread::spawn(move || {
            for i in 0..5u32 {
                let id = format!("t{}-{}", t, i);
                s.allocate(&id, 64, "alice").unwrap();
                let data: Vec<u8> = (0..64u8).map(|v| v.wrapping_add((t as u8) * 7 + i as u8)).collect();
                s.write(&id, 0, &data, "alice").unwrap();
                assert_eq!(s.read(&id, 0, 64, "alice").unwrap(), data);
                s.free(&id, "alice").unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(shared.used(), 0);
    assert_eq!(shared.detailed_status().allocation_count, 0);
}

#[test]
fn test_005_access_management_and_traversal() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("access", 4096, "alice");
    tmpfs.allocate("secret", 16, "alice").unwrap();
    tmpfs.write("secret", 0, &[1, 2, 3], "alice").unwrap();

    assert_eq!(
        tmpfs.read("secret", 0, 3, "bob").unwrap_err(),
        LangTmpfsError::AccessDenied
    );
    assert_eq!(
        tmpfs.write("secret", 0, &[9], "bob").unwrap_err(),
        LangTmpfsError::AccessDenied
    );
    assert_eq!(
        tmpfs.free("secret", "bob").unwrap_err(),
        LangTmpfsError::AccessDenied
    );
    assert_eq!(
        tmpfs.allocate("other", 16, "bob").unwrap_err(),
        LangTmpfsError::AccessDenied
    );
    assert_eq!(
        tmpfs.list_ids("bob").unwrap_err(),
        LangTmpfsError::AccessDenied
    );
    assert_eq!(
        tmpfs.read("secret", 0, 3, "").unwrap_err(),
        LangTmpfsError::AccessDenied
    );
    assert_eq!(
        tmpfs.allocate("x", 16, "").unwrap_err(),
        LangTmpfsError::AccessDenied
    );

    for bad in ["../evil", "/etc/passwd", "a/b", ".", ".."] {
        assert_eq!(
            tmpfs.allocate(bad, 16, "alice").unwrap_err(),
            LangTmpfsError::InvalidInput,
            "id={bad}"
        );
        assert_eq!(
            tmpfs.read(bad, 0, 1, "alice").unwrap_err(),
            LangTmpfsError::InvalidInput,
            "id={bad}"
        );
    }
    assert_eq!(tmpfs.used(), 16);
}

#[test]
fn test_006_capacity_exceeded() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("exceeded", 1024, "alice");
    tmpfs.allocate("a", 1024, "alice").unwrap();
    assert_eq!(
        tmpfs.allocate("b", 1, "alice").unwrap_err(),
        LangTmpfsError::CapacityExceeded
    );
    assert_eq!(tmpfs.used(), 1024);

    let (tmpfs2, _r2, _c2) = make_tmpfs("exceeded_max", 1024, "alice");
    assert_eq!(
        tmpfs2.allocate("huge", u64::MAX, "alice").unwrap_err(),
        LangTmpfsError::CapacityExceeded
    );
    assert_eq!(tmpfs2.used(), 0);
}

#[test]
fn test_007_not_found_and_lost() {
    let (tmpfs, root, _cleanup) = make_tmpfs("lost", 4096, "alice");
    assert_eq!(
        tmpfs.read("missing", 0, 1, "alice").unwrap_err(),
        LangTmpfsError::NotFound
    );
    assert_eq!(
        tmpfs.write("missing", 0, &[1], "alice").unwrap_err(),
        LangTmpfsError::NotFound
    );
    assert_eq!(
        tmpfs.free("missing", "alice").unwrap_err(),
        LangTmpfsError::NotFound
    );

    // External deletion -> Lost
    tmpfs.allocate("victim", 16, "alice").unwrap();
    tmpfs.write("victim", 0, &[1, 2, 3, 4], "alice").unwrap();
    fs::remove_file(root.join("victim")).unwrap();
    assert_eq!(
        tmpfs.read("victim", 0, 4, "alice").unwrap_err(),
        LangTmpfsError::Lost
    );
    assert_eq!(
        tmpfs.write("victim", 0, &[9], "alice").unwrap_err(),
        LangTmpfsError::Lost
    );
    tmpfs.free("victim", "alice").unwrap();
    assert_eq!(tmpfs.used(), 0);

    // Truncation via set_len(0) -> Lost
    tmpfs.allocate("victim2", 16, "alice").unwrap();
    tmpfs.write("victim2", 0, &[1, 2, 3, 4], "alice").unwrap();
    let f = fs::OpenOptions::new().write(true).open(root.join("victim2")).unwrap();
    f.set_len(0).unwrap();
    drop(f);
    assert_eq!(
        tmpfs.read("victim2", 0, 4, "alice").unwrap_err(),
        LangTmpfsError::Lost
    );
    tmpfs.free("victim2", "alice").unwrap();
    assert_eq!(tmpfs.used(), 0);
}

#[test]
fn test_008_free_releases() {
    let (tmpfs, root, _cleanup) = make_tmpfs("free", 4096, "alice");
    tmpfs.allocate("f1", 32, "alice").unwrap();
    assert!(root.join("f1").exists());
    tmpfs.free("f1", "alice").unwrap();
    assert!(!root.join("f1").exists());
    assert_eq!(tmpfs.used(), 0);
    assert_eq!(
        tmpfs.read("f1", 0, 1, "alice").unwrap_err(),
        LangTmpfsError::NotFound
    );
    assert_eq!(
        tmpfs.free("f1", "alice").unwrap_err(),
        LangTmpfsError::NotFound
    );
    tmpfs.allocate("f1", 32, "alice").unwrap();
    assert_eq!(tmpfs.used(), 32);
}

#[test]
fn test_009_non_interference() {
    let (tmpfs, root, _cleanup) = make_tmpfs("non_interference", 4096, "alice");
    tmpfs.allocate("isolated", 16, "alice").unwrap();
    let p = root.join("isolated");
    assert!(p.starts_with(&root));
    assert!(p.exists());
    assert!(!p.starts_with("/home/flux/GPTMem"));
    assert_eq!(tmpfs.root(), root.as_path());
    assert!(!tmpfs.root().starts_with("/home/flux/GPTMem"));
}

#[test]
fn test_010_real_tmpfs() {
    let tmp_dir = std::env::temp_dir();
    if !is_path_on_tmpfs(&tmp_dir) {
        return;
    }
    let (root, cleanup) = make_root("real_tmpfs");
    let config = LangTmpfsConfig::new(root.clone(), 4096, "alice").with_require_tmpfs(true);
    let tmpfs = LangTmpfs::with_config(config).unwrap();
    assert!(tmpfs.is_tmpfs());
    assert_eq!(tmpfs.detailed_status().is_tmpfs, true);
    drop(cleanup);
}

#[test]
fn test_011_trait_object() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("trait", 4096, "alice");
    let obj: Arc<dyn LangTmpfsContract> = Arc::new(tmpfs);
    obj.allocate("via_trait", 16, "alice").unwrap();
    obj.write("via_trait", 0, &[42, 43], "alice").unwrap();
    assert_eq!(obj.read("via_trait", 0, 2, "alice").unwrap(), vec![42, 43]);
    assert_eq!(obj.detailed_status().allocation_count, 1);
    obj.free("via_trait", "alice").unwrap();
    assert_eq!(obj.detailed_status().allocation_count, 0);
}

#[test]
fn test_012_list_ids_sorted() {
    let (tmpfs, _root, _cleanup) = make_tmpfs("list_sorted", 4096, "alice");
    tmpfs.allocate("b", 16, "alice").unwrap();
    tmpfs.allocate("a", 16, "alice").unwrap();
    tmpfs.allocate("c", 16, "alice").unwrap();
    assert_eq!(tmpfs.list_ids("alice").unwrap(), vec!["a", "b", "c"]);
    tmpfs.free("b", "alice").unwrap();
    assert_eq!(tmpfs.list_ids("alice").unwrap(), vec!["a", "c"]);
}

#[test]
fn test_013_config_and_status_helpers() {
    let (root, _cleanup) = make_root("config");
    let config = LangTmpfsConfig::new(root.clone(), 2048, "alice").with_require_tmpfs(false);
    assert_eq!(config.capacity_bytes, 2048);
    assert_eq!(config.mount_path, root);
    assert_eq!(config.owner, "alice");
    assert!(!config.require_tmpfs);
    let tmpfs = LangTmpfs::with_config(config).unwrap();
    assert_eq!(tmpfs.capacity(), 2048);
    assert_eq!(tmpfs.root(), root.as_path());
    assert_eq!(tmpfs.status(), (0, 2048));
    assert_eq!(DEFAULT_MOUNT_PATH, "/run/mla-lang-tmpfs");
    let _ = is_path_on_tmpfs(Path::new("/"));
}
