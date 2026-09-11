use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use uni_edit_rs::{fs_safety, profile};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-fs-safety-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    fn write(&self, name: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, raw).unwrap();
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

#[test]
fn loaded_files_retain_the_handle_snapshot_but_raw_candidates_do_not() {
    let workspace = Workspace::new();
    let path = workspace.write("sample.txt", b"alpha\n");

    let loaded = profile::load_file(&path, None).unwrap();
    let metadata = loaded.metadata.as_ref().expect("real load has metadata");
    assert_eq!(metadata.link_count, Some(1));
    assert_eq!(metadata.version.size, 6);

    let candidate = profile::load_raw_file(
        loaded.path.clone(),
        b"beta\n".to_vec(),
        loaded.config.clone(),
        loaded.rule.clone(),
    )
    .unwrap();
    assert!(candidate.metadata.is_none());
    let error =
        fs_safety::ensure_supported_metadata(&path, candidate.metadata.as_ref()).unwrap_err();
    assert_eq!(error.code, "unsupported_metadata");
}

#[test]
fn final_snapshot_barrier_detects_byte_changes() {
    let workspace = Workspace::new();
    let path = workspace.write("sample.txt", b"alpha\n");
    let snapshot = fs_safety::read_path_snapshot(&path, true).unwrap();

    fs::write(&path, b"external\n").unwrap();
    let error = fs_safety::assert_path_unchanged(&path, &snapshot.raw, Some(&snapshot.metadata))
        .unwrap_err();
    assert_eq!(error.code, "concurrent_modification");
    assert_eq!(fs::read(&path).unwrap(), b"external\n");
}

#[test]
fn directories_are_not_file_snapshots() {
    let workspace = Workspace::new();
    let error = fs_safety::read_path_snapshot(Path::new(&workspace.path), true).unwrap_err();
    assert_eq!(error.code, "file_not_found");
}

#[cfg(any(unix, windows))]
#[test]
fn hard_links_are_detected_by_identity_and_rejected_before_mutation() {
    let workspace = Workspace::new();
    let path = workspace.write("sample.txt", b"alpha\n");
    let alias = workspace.path.join("alias.txt");
    fs::hard_link(&path, &alias).unwrap();

    let first = fs_safety::read_path_snapshot(&path, true).unwrap();
    let second = fs_safety::read_path_snapshot(&alias, true).unwrap();
    assert!(fs_safety::same_identity(&first.metadata, &second.metadata));
    assert_eq!(first.metadata.link_count, Some(2));

    let error = fs_safety::ensure_supported_metadata(&path, Some(&first.metadata)).unwrap_err();
    assert_eq!(error.code, "unsupported_metadata");
    assert!(error.message.contains("2 links"));
    assert_eq!(fs::read(&alias).unwrap(), b"alpha\n");
}
