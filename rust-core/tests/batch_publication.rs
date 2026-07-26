use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};
use uni_edit_rs::apply_spec::PreparedBatch;
use uni_edit_rs::batch_publication;
use uni_edit_rs::candidate::{self, PreparedCandidate};
use uni_edit_rs::fs_safety::MetadataSnapshot;
use uni_edit_rs::profile::{self, LoadedFile};
use uni_edit_rs::publication::{PublicationIo, RealPublicationIo};
use uni_edit_rs::{UeResult, UniEditError};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

const CONFIG: &str = "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n";

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-batch-publication-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join(".uni-edit.toml"), CONFIG).unwrap();
        Self { path }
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

fn prepared_batch(workspace: &Workspace) -> PreparedBatch {
    let mut candidates = Vec::new();
    for (index, (name, before, after)) in [
        ("first.txt", b"first before\n".as_slice(), "first after\n"),
        (
            "second.txt",
            b"second before\n".as_slice(),
            "second after\n",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let path = workspace.path.join(name);
        fs::write(&path, before).unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        candidates.push(
            candidate::prepare_text_candidate(
                loaded,
                after.to_string(),
                index + 1,
                1,
                "before".to_string(),
            )
            .unwrap(),
        );
    }
    PreparedBatch {
        root: workspace.path.clone(),
        config_path: workspace.path.join(".uni-edit.toml"),
        candidates,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fault {
    ThirdStageWrite,
    SecondInitialBarrierRace,
    SecondCommit,
    ExternalThenSecondCommit,
    SecondVerification,
    Cleanup,
}

struct FaultIo {
    inner: RealPublicationIo,
    fault: Fault,
    stage_writes: usize,
    target_barriers: usize,
    replacements: usize,
    verifications: usize,
    external_target: Option<PathBuf>,
}

impl FaultIo {
    fn new(fault: Fault) -> Self {
        Self {
            inner: RealPublicationIo,
            fault,
            stage_writes: 0,
            target_barriers: 0,
            replacements: 0,
            verifications: 0,
            external_target: None,
        }
    }

    fn injected(message: &str) -> UniEditError {
        UniEditError::new("injected_failure", message)
    }
}

impl PublicationIo for FaultIo {
    type StageHandle = File;

    fn create_stage(&mut self, target: &Path) -> UeResult<(PathBuf, Self::StageHandle)> {
        self.inner.create_stage(target)
    }

    fn write_all(
        &mut self,
        target: &Path,
        handle: &mut Self::StageHandle,
        data: &[u8],
    ) -> UeResult<()> {
        self.stage_writes += 1;
        if self.fault == Fault::ThirdStageWrite && self.stage_writes == 3 {
            return Err(Self::injected("injected batch staging failure"));
        }
        self.inner.write_all(target, handle, data)
    }

    fn sync_data(&mut self, target: &Path, handle: &mut Self::StageHandle) -> UeResult<()> {
        self.inner.sync_data(target, handle)
    }

    fn close_stage(&mut self, target: &Path, handle: Self::StageHandle) -> UeResult<()> {
        self.inner.close_stage(target, handle)
    }

    fn preserve_metadata(
        &mut self,
        target: &Path,
        staged: &Path,
        metadata: &MetadataSnapshot,
    ) -> UeResult<()> {
        self.inner.preserve_metadata(target, staged, metadata)
    }

    fn sync_metadata(&mut self, target: &Path, staged: &Path) -> UeResult<()> {
        self.inner.sync_metadata(target, staged)
    }

    fn target_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()> {
        self.target_barriers += 1;
        if self.fault == Fault::SecondInitialBarrierRace && self.target_barriers == 2 {
            fs::write(&candidate.loaded.path, b"external second\n").unwrap();
        }
        self.inner.target_barrier(candidate)
    }

    fn config_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()> {
        self.inner.config_barrier(candidate)
    }

    fn replace(&mut self, staged: &Path, target: &Path) -> UeResult<()> {
        self.replacements += 1;
        if self.replacements == 2 {
            if self.fault == Fault::ExternalThenSecondCommit {
                fs::write(
                    self.external_target.as_ref().unwrap(),
                    b"external committed target\n",
                )
                .unwrap();
                return Err(Self::injected("injected second commit failure"));
            }
            if self.fault == Fault::SecondCommit {
                return Err(Self::injected("injected second commit failure"));
            }
        }
        self.inner.replace(staged, target)
    }

    fn reload(&mut self, candidate: &PreparedCandidate) -> UeResult<LoadedFile> {
        self.inner.reload(candidate)
    }

    fn verify(&mut self, loaded: &LoadedFile) -> UeResult<Map<String, Value>> {
        self.verifications += 1;
        if self.fault == Fault::SecondVerification && self.verifications == 2 {
            return Ok(json!({
                "ok": false,
                "issues": ["injected verification failure"]
            })
            .as_object()
            .unwrap()
            .clone());
        }
        self.inner.verify(loaded)
    }

    fn cleanup_stage(&mut self, staged: &Path) -> UeResult<()> {
        if self.fault == Fault::Cleanup {
            return Err(Self::injected("injected cleanup failure"));
        }
        self.inner.cleanup_stage(staged)
    }
}

#[test]
fn commits_every_candidate_and_removes_recovery_images() {
    let workspace = Workspace::new();
    let batch = prepared_batch(&workspace);

    let payload = batch_publication::publish_batch(&batch).unwrap();

    assert_eq!(payload["ok"], true);
    assert_eq!(payload["status"], "committed");
    assert_eq!(payload["changed_count"], 2);
    assert_eq!(payload["verified"]["ok"], true);
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first after\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"second after\n"
    );
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn staging_failure_changes_no_target_and_cleans_every_image() {
    let workspace = Workspace::new();
    let batch = prepared_batch(&workspace);
    let mut io = FaultIo::new(Fault::ThirdStageWrite);

    let error = batch_publication::publish_batch_with(&batch, &mut io).unwrap_err();

    assert_eq!(error.code, "injected_failure");
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first before\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"second before\n"
    );
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn all_target_barrier_race_prevents_the_first_commit() {
    let workspace = Workspace::new();
    let batch = prepared_batch(&workspace);
    let mut io = FaultIo::new(Fault::SecondInitialBarrierRace);

    let payload = batch_publication::publish_batch_with(&batch, &mut io).unwrap();

    assert_eq!(payload["ok"], false);
    assert_eq!(payload["status"], "rolled_back");
    assert_eq!(payload["files"][0]["status"], "not_committed");
    assert_eq!(payload["files"][1]["status"], "not_committed");
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first before\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"external second\n"
    );
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn caught_second_commit_failure_rolls_back_in_reverse() {
    let workspace = Workspace::new();
    let batch = prepared_batch(&workspace);
    let mut io = FaultIo::new(Fault::SecondCommit);

    let payload = batch_publication::publish_batch_with(&batch, &mut io).unwrap();

    assert_eq!(payload["ok"], false);
    assert_eq!(payload["status"], "rolled_back");
    assert_eq!(payload["files"][0]["status"], "rolled_back");
    assert_eq!(payload["files"][1]["status"], "not_committed");
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first before\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"second before\n"
    );
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn rollback_refuses_to_overwrite_an_external_committed_change() {
    let workspace = Workspace::new();
    let batch = prepared_batch(&workspace);
    let mut io = FaultIo::new(Fault::ExternalThenSecondCommit);
    io.external_target = Some(workspace.path.join("first.txt"));

    let payload = batch_publication::publish_batch_with(&batch, &mut io).unwrap();

    assert_eq!(payload["ok"], false);
    assert_eq!(payload["status"], "partial_commit");
    assert_eq!(payload["files"][0]["status"], "rollback_refused");
    assert_eq!(payload["files"][1]["status"], "not_committed");
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"external committed target\n"
    );
    assert_eq!(
        payload["recovery_required"][0].as_str().unwrap(),
        batch.candidates[0].loaded.path.to_string_lossy()
    );
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn verification_failure_rolls_back_every_proven_candidate() {
    let workspace = Workspace::new();
    let batch = prepared_batch(&workspace);
    let mut io = FaultIo::new(Fault::SecondVerification);

    let payload = batch_publication::publish_batch_with(&batch, &mut io).unwrap();

    assert_eq!(payload["ok"], false);
    assert_eq!(payload["status"], "rolled_back");
    assert_eq!(payload["error"], "batch_verification_failed");
    assert_eq!(payload["files"][0]["status"], "rolled_back");
    assert_eq!(payload["files"][1]["status"], "rolled_back");
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first before\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"second before\n"
    );
    assert!(workspace.stage_paths().is_empty());
}

#[test]
fn cleanup_residue_reports_committed_targets_and_exact_artifacts() {
    let workspace = Workspace::new();
    let batch = prepared_batch(&workspace);
    let mut io = FaultIo::new(Fault::Cleanup);

    let payload = batch_publication::publish_batch_with(&batch, &mut io).unwrap();

    assert_eq!(payload["ok"], false);
    assert_eq!(payload["status"], "committed");
    assert_eq!(payload["error"], "batch_cleanup_failed");
    assert_eq!(payload["recovery_required"].as_array().unwrap().len(), 2);
    assert_eq!(workspace.stage_paths().len(), 2);
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first after\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"second after\n"
    );
}
