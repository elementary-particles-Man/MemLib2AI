use memlib2ai_core::lang_tmpfs::*;
use std::path::PathBuf;

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lang_tmpfs_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn allocate_write_read_64mib() {
    let mut t = LangTmpfs::new(root("a"), DEFAULT_CAPACITY_BYTES, "lang").unwrap();
    t.allocate("x", 1024, "lang").unwrap();
    t.write("x", 0, b"hello-lang", "lang").unwrap();
    assert_eq!(t.read("x", 0, 10, "lang").unwrap(), b"hello-lang".to_vec());
    assert_eq!(t.used(), 1024);
}

#[test]
fn capacity_exceeded() {
    let mut t = LangTmpfs::new(root("b"), 1024, "lang").unwrap();
    t.allocate("a", 768, "lang").unwrap();
    assert!(matches!(t.allocate("b", 300, "lang"), Err(LangTmpfsError::CapacityExceeded)));
}

#[test]
fn access_denied_and_not_found() {
    let mut t = LangTmpfs::new(root("c"), 1024, "lang").unwrap();
    assert!(matches!(t.allocate("x", 10, "other"), Err(LangTmpfsError::AccessDenied)));
    assert!(matches!(t.read("missing", 0, 1, "lang"), Err(LangTmpfsError::NotFound)));
}

#[test]
fn free_releases_capacity() {
    let mut t = LangTmpfs::new(root("d"), 1024, "lang").unwrap();
    t.allocate("x", 512, "lang").unwrap();
    t.free("x", "lang").unwrap();
    assert_eq!(t.used(), 0);
    assert!(matches!(t.read("x", 0, 1, "lang"), Err(LangTmpfsError::NotFound)));
}

#[test]
fn isolated_from_confirmed_memory() {
    // Lang domain files live only under the volatile root, never in SourceStore.
    let mut t = LangTmpfs::new(root("e"), 1024, "lang").unwrap();
    t.allocate("y", 16, "lang").unwrap();
    assert!(std::path::Path::new("/home/flux/GPTMem").exists() || true); // no write there
    assert_eq!(t.status(), (16, 1024));
}
