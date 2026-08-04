use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value};
use uni_edit_rs::candidate::{self, PreparedCandidate};
use uni_edit_rs::fs_safety::MetadataSnapshot;
use uni_edit_rs::profile::{self, LoadedFile};
use uni_edit_rs::publication::{self, PublicationIo, RealPublicationIo};
use uni_edit_rs::{UeResult, UniEditError};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

const CONFIG: &str = "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n";

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(config: Option<&str>) -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-publication-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        if let Some(config) = config {
            fs::write(path.join(".uni-edit.toml"), config).unwrap();
        }
        Self { path }
    }

    fn write(&self, name: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, raw).unwrap();
        path
    }

    fn stage_paths(&self) -> Vec<PathBuf> {
        fs::read_dir(&self.path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".uni-edit-stage-")
            })
            .collect()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

fn prepared(workspace: &Workspace, before: &[u8], after: &str) -> PreparedCandidate {
    let path = workspace.write("sample.txt", before);
    let loaded = profile::load_file(&path, None).unwrap();
    candidate::prepare_text_candidate(loaded, after.to_string(), 1, 1, String::from("before"))
        .unwrap()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FaultPoint {
    Create,
    Write,
    SyncData,
    Close,
    Metadata,
    SyncMetadata,
    TargetBarrier,
    ConfigBarrier,
    Replace,
    Reload,
    PostConfigBarrier,
    Verify,
    TargetRace,
}

struct FailingIo {
    inner: RealPublicationIo,
    point: FaultPoint,
    cleanup_fails: bool,
    config_calls: usize,
}

impl FailingIo {
    fn new(point: FaultPoint) -> Self {
        Self {
            inner: RealPublicationIo,
            point,
            cleanup_fails: false,
            config_calls: 0,
        }
    }

    fn injected(&self, point: FaultPoint) -> UeResult<()> {
        if self.point == point {
            Err(UniEditError::new(
                "injected_failure",
                format!("injected {point:?} failure"),
            ))
        } else {
            Ok(())
        }
    }
}

impl PublicationIo for FailingIo {
    type StageHandle = File;

    fn create_stage(&mut self, target: &Path) -> UeResult<(PathBuf, Self::StageHandle)> {
        self.injected(FaultPoint::Create)?;
        self.inner.create_stage(target)
    }

    fn write_all(
        &mut self,
        target: &Path,
        handle: &mut Self::StageHandle,
        data: &[u8],
    ) -> UeResult<()> {
        self.injected(FaultPoint::Write)?;
        self.inner.write_all(target, handle, data)
    }

    fn sync_data(&mut self, target: &Path, handle: &mut Self::StageHandle) -> UeResult<()> {
        self.injected(FaultPoint::SyncData)?;
        self.inner.sync_data(target, handle)
    }

    fn close_stage(&mut self, target: &Path, handle: Self::StageHandle) -> UeResult<()> {
        if self.point == FaultPoint::Close {
            drop(handle);
            return self.injected(FaultPoint::Close);
        }
        self.inner.close_stage(target, handle)
    }

    fn preserve_metadata(
        &mut self,
        target: &Path,
        staged: &Path,
        metadata: &MetadataSnapshot,
    ) -> UeResult<()> {
        self.injected(FaultPoint::Metadata)?;
        self.inner.preserve_metadata(target, staged, metadata)
    }

    fn sync_metadata(&mut self, target: &Path, staged: &Path) -> UeResult<()> {
        self.injected(FaultPoint::SyncMetadata)?;
        self.inner.sync_metadata(target, staged)
    }

    fn target_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()> {
        if self.point == FaultPoint::TargetRace {
            fs::write(&candidate.loaded.path, b"external\n").unwrap();
        } else {
            self.injected(FaultPoint::TargetBarrier)?;
        }
        self.inner.target_barrier(candidate)
    }

    fn config_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()> {
        self.config_calls += 1;
        if self.point == FaultPoint::ConfigBarrier && self.config_calls == 1 {
            self.injected(FaultPoint::ConfigBarrier)?;
        }
        if self.point == FaultPoint::PostConfigBarrier && self.config_calls == 2 {
            self.injected(FaultPoint::PostConfigBarrier)?;
        }
        self.inner.config_barrier(candidate)
    }

    fn replace(&mut self, staged: &Path, target: &Path) -> UeResult<()> {
        self.injected(FaultPoint::Replace)?;
        self.inner.replace(staged, target)
    }

    fn reload(&mut self, candidate: &PreparedCandidate) -> UeResult<LoadedFile> {
        self.injected(FaultPoint::Reload)?;
        self.inner.reload(candidate)
    }

    fn verify(&mut self, loaded: &LoadedFile) -> UeResult<Map<String, Value>> {
        self.injected(FaultPoint::Verify)?;
        self.inner.verify(loaded)
    }

    fn cleanup_stage(&mut self, staged: &Path) -> UeResult<()> {
        if self.cleanup_fails {
            return Err(UniEditError::new(
                "injected_cleanup_failure",
                "injected cleanup failure",
            ));
        }
        self.inner.cleanup_stage(staged)
    }
}

#[test]
fn changed_candidate_publishes_exact_bytes_and_verifies() {
    let workspace = Workspace::new(Some(CONFIG));
    let candidate = prepared(&workspace, b"before\n", "after\n");
    let expected = candidate.output_bytes.clone();

    let payload = publication::publish_prepared(&candidate).unwrap();

    assert_eq!(fs::read(&candidate.loaded.path).unwrap(), expected);
    assert_eq!(payload["changed"], true);
    assert_eq!(payload["after_sha256"], candidate.candidate.profile.sha256);
    assert_eq!(payload["match_count"], 1);
    assert_eq!(payload["verified"]["ok"], true);
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn every_precommit_boundary_failure_preserves_target_and_cleans_stage() {
    for point in [
        FaultPoint::Create,
        FaultPoint::Write,
        FaultPoint::SyncData,
        FaultPoint::Close,
        FaultPoint::Metadata,
        FaultPoint::SyncMetadata,
        FaultPoint::TargetBarrier,
        FaultPoint::ConfigBarrier,
        FaultPoint::Replace,
    ] {
        let workspace = Workspace::new(Some(CONFIG));
        let candidate = prepared(&workspace, b"before\n", "after\n");
        let mut io = FailingIo::new(point);

        let error = publication::publish_prepared_with(&candidate, &mut io).unwrap_err();

        assert_eq!(error.code, "injected_failure", "{point:?}");
        assert_eq!(
            fs::read(&candidate.loaded.path).unwrap(),
            b"before\n",
            "{point:?}"
        );
        assert!(workspace.stage_paths().is_empty(), "{point:?}");
    }
}

#[test]
fn cleanup_failure_reports_the_exact_retained_artifact() {
    let workspace = Workspace::new(Some(CONFIG));
    let candidate = prepared(&workspace, b"before\n", "after\n");
    let mut io = FailingIo::new(FaultPoint::Write);
    io.cleanup_fails = true;

    let error = publication::publish_prepared_with(&candidate, &mut io).unwrap_err();

    assert_eq!(error.code, "write_recovery_required");
    assert_eq!(fs::read(&candidate.loaded.path).unwrap(), b"before\n");
    let stages = workspace.stage_paths();
    assert_eq!(stages.len(), 1);
    let staged = stages[0].canonicalize().unwrap();
    let staged = staged.to_string_lossy();
    let details: std::collections::HashMap<_, _> = error.details.into_iter().collect();
    assert_eq!(details["cause_error"], "injected_failure");
    assert_eq!(details["staging_path"].as_str().unwrap(), staged.as_ref());
    assert_eq!(
        details["recovery_required"][0].as_str().unwrap(),
        staged.as_ref()
    );
}

#[test]
fn final_target_race_preserves_external_bytes() {
    let workspace = Workspace::new(Some(CONFIG));
    let candidate = prepared(&workspace, b"before\n", "after\n");
    let mut io = FailingIo::new(FaultPoint::TargetRace);

    let error = publication::publish_prepared_with(&candidate, &mut io).unwrap_err();

    assert_eq!(error.code, "concurrent_modification");
    assert_eq!(fs::read(&candidate.loaded.path).unwrap(), b"external\n");
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn postcommit_failures_are_reported_without_unsafe_rollback() {
    for point in [
        FaultPoint::Reload,
        FaultPoint::PostConfigBarrier,
        FaultPoint::Verify,
    ] {
        let workspace = Workspace::new(Some(CONFIG));
        let candidate = prepared(&workspace, b"before\n", "after\n");
        let expected = candidate.output_bytes.clone();
        let mut io = FailingIo::new(point);

        let error = publication::publish_prepared_with(&candidate, &mut io).unwrap_err();

        assert_eq!(error.code, "injected_failure", "{point:?}");
        assert_eq!(
            fs::read(&candidate.loaded.path).unwrap(),
            expected,
            "{point:?}"
        );
        let details: std::collections::HashMap<_, _> = error.details.into_iter().collect();
        assert_eq!(
            details["publication_state"],
            Value::String(String::from("committed_unverified")),
            "{point:?}"
        );
        assert_eq!(
            details["candidate_revision"], candidate.candidate.profile.sha256,
            "{point:?}"
        );
        assert_eq!(
            details["recovery_required"][0].as_str().unwrap(),
            candidate.loaded.path.to_string_lossy(),
            "{point:?}"
        );
        assert!(workspace.stage_paths().is_empty(), "{point:?}");
    }
}

#[test]
fn unchanged_candidate_still_rejects_a_target_race() {
    let workspace = Workspace::new(Some(CONFIG));
    let candidate = prepared(&workspace, b"before\n", "before\n");
    assert!(!candidate.changed());
    let mut io = FailingIo::new(FaultPoint::TargetRace);

    let error = publication::publish_prepared_with(&candidate, &mut io).unwrap_err();

    assert_eq!(error.code, "concurrent_modification");
    assert_eq!(fs::read(&candidate.loaded.path).unwrap(), b"external\n");
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn changed_or_newly_discovered_configuration_makes_the_plan_stale() {
    let workspace = Workspace::new(Some(CONFIG));
    let candidate = prepared(&workspace, b"before\n", "after\n");
    fs::write(
        workspace.path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-crlf\"\nmanaged = true\n",
    )
    .unwrap();

    let error = publication::publish_prepared(&candidate).unwrap_err();

    assert_eq!(error.code, "concurrent_modification");
    assert_eq!(fs::read(&candidate.loaded.path).unwrap(), b"before\n");
    assert!(workspace.stage_paths().is_empty());

    let workspace = Workspace::new(None);
    let candidate = prepared(&workspace, b"before\n", "after\n");
    fs::write(workspace.path.join(".uni-edit.toml"), CONFIG).unwrap();

    let error = publication::publish_prepared(&candidate).unwrap_err();

    assert_eq!(error.code, "concurrent_modification");
    assert_eq!(fs::read(&candidate.loaded.path).unwrap(), b"before\n");
    assert!(workspace.stage_paths().is_empty());
}

#[cfg(windows)]
#[test]
fn publication_preserves_windows_readonly_metadata() {
    let workspace = Workspace::new(Some(CONFIG));
    let candidate = prepared(&workspace, b"before\n", "after\n");
    let mut permissions = fs::metadata(&candidate.loaded.path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&candidate.loaded.path, permissions).unwrap();
    let candidate = {
        let loaded = profile::load_file(&candidate.loaded.path, None).unwrap();
        candidate::prepare_text_candidate(
            loaded,
            "after\n".to_string(),
            1,
            1,
            String::from("before"),
        )
        .unwrap()
    };

    let result = publication::publish_prepared(&candidate).unwrap();

    assert_eq!(result["changed"], Value::Bool(true));
    assert_eq!(fs::read(&candidate.loaded.path).unwrap(), b"after\n");
    assert!(
        fs::metadata(&candidate.loaded.path)
            .unwrap()
            .permissions()
            .readonly()
    );
    assert!(workspace.stage_paths().is_empty());
}

#[cfg(unix)]
#[test]
fn publication_preserves_posix_mode_and_supported_xattrs() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let workspace = Workspace::new(Some(CONFIG));
    let candidate = prepared(&workspace, b"before\n", "after\n");
    fs::set_permissions(&candidate.loaded.path, fs::Permissions::from_mode(0o751)).unwrap();
    let candidate = {
        let loaded = profile::load_file(&candidate.loaded.path, None).unwrap();
        candidate::prepare_text_candidate(
            loaded,
            "after\n".to_string(),
            1,
            1,
            String::from("before"),
        )
        .unwrap()
    };

    let attribute = if cfg!(target_os = "macos") {
        "com.uni-edit.publication-test"
    } else {
        "user.uni_edit_publication_test"
    };
    if let Err(error) = xattr::set(&candidate.loaded.path, attribute, b"preserve-me") {
        if matches!(
            error.kind(),
            std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied
        ) {
            return;
        }
        panic!("cannot set test xattr: {error}");
    }
    let candidate = {
        let loaded = profile::load_file(&candidate.loaded.path, None).unwrap();
        candidate::prepare_text_candidate(
            loaded,
            "after\n".to_string(),
            1,
            1,
            String::from("before"),
        )
        .unwrap()
    };

    publication::publish_prepared(&candidate).unwrap();

    assert_eq!(
        fs::metadata(&candidate.loaded.path).unwrap().mode() & 0o7777,
        0o751
    );
    assert_eq!(
        xattr::get(&candidate.loaded.path, attribute)
            .unwrap()
            .unwrap(),
        b"preserve-me"
    );
}
