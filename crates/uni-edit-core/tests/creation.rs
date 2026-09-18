use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use uni_edit_rs::creation::{self, CreationIo, RealCreationIo, create_exclusive_verified_with};
use uni_edit_rs::fs_safety::{FileSnapshot, MetadataSnapshot};
use uni_edit_rs::{UeResult, UniEditError};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-creation-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Fault {
    None,
    PartialWrite,
    Sync,
    Close,
    ReloadReplace,
    Cleanup,
}

struct FailingIo {
    inner: RealCreationIo,
    fault: Fault,
    writes: usize,
}

impl FailingIo {
    fn new(fault: Fault) -> Self {
        Self {
            inner: RealCreationIo::default(),
            fault,
            writes: 0,
        }
    }
}

impl CreationIo for FailingIo {
    type Handle = File;

    fn open_exclusive(&mut self, path: &Path) -> UeResult<Self::Handle> {
        self.inner.open_exclusive(path)
    }

    fn write_chunk(
        &mut self,
        path: &Path,
        handle: &mut Self::Handle,
        data: &[u8],
    ) -> UeResult<usize> {
        if self.fault == Fault::PartialWrite {
            self.writes += 1;
            if self.writes == 1 {
                let count = data.len().min(2);
                return self.inner.write_chunk(path, handle, &data[..count]);
            }
            return Err(UniEditError::new(
                "injected_failure",
                "injected write failure",
            ));
        }
        self.inner.write_chunk(path, handle, data)
    }

    fn sync_data(&mut self, path: &Path, handle: &mut Self::Handle) -> UeResult<()> {
        if self.fault == Fault::Sync {
            return Err(UniEditError::new(
                "injected_failure",
                "injected sync failure",
            ));
        }
        self.inner.sync_data(path, handle)
    }

    fn snapshot_handle(
        &mut self,
        path: &Path,
        handle: &Self::Handle,
    ) -> UeResult<MetadataSnapshot> {
        self.inner.snapshot_handle(path, handle)
    }

    fn close_handle(&mut self, path: &Path, handle: Self::Handle) -> UeResult<()> {
        if self.fault == Fault::Close {
            drop(handle);
            return Err(UniEditError::new(
                "injected_failure",
                "injected close failure",
            ));
        }
        self.inner.close_handle(path, handle)
    }

    fn reload(&mut self, path: &Path) -> UeResult<FileSnapshot> {
        if self.fault == Fault::ReloadReplace {
            fs::remove_file(path).unwrap();
            fs::write(path, b"external\n").unwrap();
        }
        self.inner.reload(path)
    }

    fn cleanup_owned(
        &mut self,
        path: &Path,
        expected_raw: &[u8],
        expected_metadata: Option<&MetadataSnapshot>,
    ) -> UeResult<bool> {
        if self.fault == Fault::Cleanup {
            return Ok(false);
        }
        self.inner
            .cleanup_owned(path, expected_raw, expected_metadata)
    }
}

#[test]
fn creates_exclusively_and_returns_validated_result() {
    let workspace = Workspace::new();
    let path = workspace.path.join("fresh.txt");

    let length =
        creation::create_exclusive_verified(&path, b"hello\n", |snapshot| Ok(snapshot.raw.len()))
            .unwrap();

    assert_eq!(length, 6);
    assert_eq!(fs::read(path).unwrap(), b"hello\n");
}

#[test]
fn rejects_every_existing_directory_entry_without_overwriting() {
    let workspace = Workspace::new();
    for name in ["file", "directory"] {
        let path = workspace.path.join(name);
        if name == "file" {
            fs::write(&path, b"keep\n").unwrap();
        } else {
            fs::create_dir(&path).unwrap();
        }
        let error = creation::create_exclusive_verified(&path, b"new\n", |_| Ok(())).unwrap_err();
        assert_eq!(error.code, "path_exists");
    }

    #[cfg(unix)]
    {
        let path = workspace.path.join("dangling");
        std::os::unix::fs::symlink("missing", &path).unwrap();
        let error = creation::create_exclusive_verified(&path, b"new\n", |_| Ok(())).unwrap_err();
        assert_eq!(error.code, "path_exists");
        assert!(path.symlink_metadata().unwrap().file_type().is_symlink());
    }
}

#[test]
fn rejects_missing_parent_without_creating_it() {
    let workspace = Workspace::new();
    let parent = workspace.path.join("missing");
    let error =
        creation::create_exclusive_verified(&parent.join("fresh.txt"), b"new\n", |_| Ok(()))
            .unwrap_err();
    assert_eq!(error.code, "parent_not_found");
    assert!(!parent.exists());
}

#[test]
fn partial_write_sync_close_and_validation_failures_remove_owned_entry() {
    for fault in [Fault::PartialWrite, Fault::Sync, Fault::Close] {
        let workspace = Workspace::new();
        let path = workspace.path.join("fresh.txt");
        let mut io = FailingIo::new(fault);
        let error =
            create_exclusive_verified_with(&path, b"hello\n", &mut io, |_| Ok(())).unwrap_err();
        assert_eq!(error.code, "injected_failure");
        assert!(!path.exists());
    }

    let workspace = Workspace::new();
    let path = workspace.path.join("fresh.txt");
    let error = creation::create_exclusive_verified(&path, b"hello\n", |_| {
        Err::<(), _>(UniEditError::new(
            "post_write_verification_failed",
            "injected validation failure",
        ))
    })
    .unwrap_err();
    assert_eq!(error.code, "post_write_verification_failed");
    assert!(!path.exists());
}

#[test]
fn external_replacement_is_retained_and_reported() {
    let workspace = Workspace::new();
    let path = workspace.path.join("fresh.txt");
    let mut io = FailingIo::new(Fault::ReloadReplace);

    let error = create_exclusive_verified_with(&path, b"ours\n", &mut io, |_| Ok(())).unwrap_err();

    assert_eq!(error.code, "create_recovery_required");
    let details: std::collections::HashMap<_, _> = error.details.iter().cloned().collect();
    assert_eq!(details["cause_error"], "concurrent_modification");
    assert_eq!(fs::read(path).unwrap(), b"external\n");
    assert!(
        error
            .details
            .iter()
            .any(|(key, _)| key == "recovery_required")
    );
}

#[test]
fn refused_cleanup_retains_owned_file_and_reports_recovery() {
    let workspace = Workspace::new();
    let path = workspace.path.join("fresh.txt");
    let mut io = FailingIo::new(Fault::Cleanup);

    let error = create_exclusive_verified_with(&path, b"ours\n", &mut io, |_| {
        Err::<(), _>(UniEditError::new("injected_failure", "validation failed"))
    })
    .unwrap_err();

    assert_eq!(error.code, "create_recovery_required");
    assert_eq!(fs::read(path).unwrap(), b"ours\n");
}

#[test]
fn ordinary_real_io_remains_usable_after_fault_wrappers() {
    let workspace = Workspace::new();
    let path = workspace.path.join("fresh.txt");
    let mut io = FailingIo::new(Fault::None);
    create_exclusive_verified_with(&path, b"ok\n", &mut io, |_| Ok(())).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"ok\n");
}

struct ConfigRewritingIo {
    inner: RealCreationIo,
    config_path: PathBuf,
    reloaded: bool,
}

impl ConfigRewritingIo {
    fn new(config_path: PathBuf) -> Self {
        Self {
            inner: RealCreationIo::default(),
            config_path,
            reloaded: false,
        }
    }
}

impl CreationIo for ConfigRewritingIo {
    type Handle = File;

    fn open_exclusive(&mut self, path: &Path) -> UeResult<Self::Handle> {
        self.inner.open_exclusive(path)
    }

    fn write_chunk(
        &mut self,
        path: &Path,
        handle: &mut Self::Handle,
        data: &[u8],
    ) -> UeResult<usize> {
        self.inner.write_chunk(path, handle, data)
    }

    fn sync_data(&mut self, path: &Path, handle: &mut Self::Handle) -> UeResult<()> {
        self.inner.sync_data(path, handle)
    }

    fn snapshot_handle(
        &mut self,
        path: &Path,
        handle: &Self::Handle,
    ) -> UeResult<MetadataSnapshot> {
        self.inner.snapshot_handle(path, handle)
    }

    fn close_handle(&mut self, path: &Path, handle: Self::Handle) -> UeResult<()> {
        self.inner.close_handle(path, handle)
    }

    fn reload(&mut self, path: &Path) -> UeResult<FileSnapshot> {
        // Rewrite the active configuration between the exclusive write and
        // the validate callback, mimicking an external editor touching
        // .uni-edit.toml while create is in flight.
        if !self.reloaded {
            self.reloaded = true;
            fs::write(
                &self.config_path,
                "[defaults]\nencoding = \"utf-8\"\nnewline = \"crlf\"\nmanaged = true\n",
            )
            .unwrap();
        }
        self.inner.reload(path)
    }

    fn cleanup_owned(
        &mut self,
        path: &Path,
        expected_raw: &[u8],
        expected_metadata: Option<&MetadataSnapshot>,
    ) -> UeResult<bool> {
        self.inner
            .cleanup_owned(path, expected_raw, expected_metadata)
    }
}

#[test]
fn stale_config_during_create_still_fails_and_rolls_back() {
    // Regression guard for the A80 root-cause fix: making discover_config
    // stable for absent targets must not disable the concurrent-config
    // guard. A real config rewrite mid-create still fails closed and the
    // created file is removed.
    let workspace = Workspace::new();
    let config_path = workspace.path.join(".uni-edit.toml");
    fs::write(
        &config_path,
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
    )
    .unwrap();
    let target = workspace.path.join("fresh.txt");
    let data = b"hello\n";

    let (loaded_config, rule) = uni_edit_rs::profile::resolve_config_rule(&target, None).unwrap();
    let candidate =
        uni_edit_rs::profile::load_raw_file(target.clone(), data.to_vec(), loaded_config, rule)
            .unwrap();

    let mut io = ConfigRewritingIo::new(config_path);
    let error = create_exclusive_verified_with(&target, data, &mut io, |_| {
        uni_edit_rs::publication::assert_configuration_unchanged(&candidate)
    })
    .unwrap_err();
    assert_eq!(error.code, "concurrent_modification");
    assert!(
        !target.exists(),
        "rolled-back create must remove the target"
    );
}
