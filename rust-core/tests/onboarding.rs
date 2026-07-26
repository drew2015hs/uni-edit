use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use uni_edit_rs::onboarding;

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-onboarding-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    fn write(&self, relative: &str, raw: &[u8]) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, raw).unwrap();
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

#[test]
fn proposal_is_deterministic_narrow_and_inactive() {
    let workspace = Workspace::new();
    workspace.write("z/plain.txt", b"ok\n");
    workspace.write("legacy.cpp", "// 中文\r\n".as_bytes());
    workspace.write("bom.txt", b"\xef\xbb\xbfx\n");
    workspace.write(".git/ignored.txt", b"\xef\xbb\xbfignored\n");

    let result = onboarding::init_scan(&workspace.path, None, 100, 1024).unwrap();
    assert_eq!(result["scanned"], 3);
    assert_eq!(result["proposed_count"], 2);
    let proposal = fs::read_to_string(workspace.path.join(".uni-edit.proposed.toml")).unwrap();
    assert!(proposal.contains("managed = false"));
    assert!(proposal.contains("glob = \"bom.txt\""));
    assert!(proposal.contains("glob = \"legacy.cpp\""));
    assert!(!proposal.contains("plain.txt"));
    assert!(!proposal.contains("ignored.txt"));
    assert!(proposal.find("bom.txt").unwrap() < proposal.find("legacy.cpp").unwrap());
}

#[test]
fn bounds_are_reported_without_reading_oversize_tail() {
    let workspace = Workspace::new();
    workspace.write("a.txt", b"plain\n");
    workspace.write("b.txt", b"this is over the byte limit\n");
    workspace.write("c.txt", b"not reached\n");

    let result = onboarding::init_scan(&workspace.path, None, 2, 8).unwrap();
    assert_eq!(result["scanned"], 2);
    assert_eq!(result["skipped_count"], 2);
    let skipped = result["skipped"].as_array().unwrap();
    assert!(
        skipped
            .iter()
            .any(|item| item["reason"].as_str().unwrap().contains("max_bytes"))
    );
    assert!(
        skipped
            .iter()
            .any(|item| item["reason"].as_str().unwrap().contains("max_files"))
    );
}

#[test]
fn existing_proposal_and_outside_output_are_rejected() {
    let workspace = Workspace::new();
    workspace.write(".uni-edit.proposed.toml", b"keep\n");
    let error = onboarding::init_scan(&workspace.path, None, 10, 1024).unwrap_err();
    assert_eq!(error.code, "proposal_exists");
    assert_eq!(
        fs::read(workspace.path.join(".uni-edit.proposed.toml")).unwrap(),
        b"keep\n"
    );

    let outside = workspace
        .path
        .parent()
        .unwrap()
        .join("outside-proposal.toml");
    let error = onboarding::init_scan(&workspace.path, Some(&outside), 10, 1024).unwrap_err();
    assert_eq!(error.code, "path_outside_root");
}

#[cfg(unix)]
#[test]
fn scan_never_follows_file_or_directory_symlinks() {
    let workspace = Workspace::new();
    let external = workspace.path.parent().unwrap().join(format!(
        "uni-edit-rust-onboarding-external-{}",
        NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&external).unwrap();
    fs::write(external.join("legacy.txt"), b"\xef\xbb\xbfexternal\n").unwrap();
    std::os::unix::fs::symlink(&external, workspace.path.join("linked-dir")).unwrap();
    std::os::unix::fs::symlink(
        external.join("legacy.txt"),
        workspace.path.join("linked-file"),
    )
    .unwrap();

    let result = onboarding::init_scan(&workspace.path, None, 10, 1024).unwrap();
    assert_eq!(result["scanned"], 0);
    assert_eq!(result["proposed_count"], 0);

    fs::remove_dir_all(external).unwrap();
}
