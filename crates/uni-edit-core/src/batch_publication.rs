// Recoverable version 2 batch publication over immutable prepared candidates.
//
// ADR-0049 defines the all-stage barrier, ordered per-path commit, reverse
// conditional rollback, and truthful recovery reporting implemented here.

use crate::apply_spec::PreparedBatch;
use crate::candidate::PreparedCandidate;
use crate::config;
use crate::fs_safety::{self, MetadataSnapshot};
use crate::profile;
use crate::publication::{self, PublicationIo, RealPublicationIo};
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

struct PlanState {
    forward: Option<PathBuf>,
    rollback: Option<PathBuf>,
    committed_metadata: Option<MetadataSnapshot>,
    replaced: bool,
    status: String,
    result_sha256: Option<String>,
    verification: Option<Map<String, Value>>,
    error: Option<String>,
}

impl PlanState {
    fn new(candidate: &PreparedCandidate) -> Self {
        Self {
            forward: None,
            rollback: None,
            committed_metadata: None,
            replaced: false,
            status: "preflighted".to_string(),
            result_sha256: Some(candidate.loaded.profile.sha256.clone()),
            verification: None,
            error: None,
        }
    }
}

struct ExecutionFailure {
    index: usize,
    error: UniEditError,
}

pub fn publish_batch(batch: &PreparedBatch) -> UeResult<Map<String, Value>> {
    publish_batch_with(batch, &mut RealPublicationIo)
}

pub fn publish_batch_with<I: PublicationIo>(
    batch: &PreparedBatch,
    io: &mut I,
) -> UeResult<Map<String, Value>> {
    let mut states = batch
        .candidates
        .iter()
        .map(PlanState::new)
        .collect::<Vec<_>>();

    if let Err(error) = stage_all(batch, &mut states, io) {
        let retained = cleanup_all(&mut states, io);
        return Err(stage_failure(error, retained));
    }

    if let Err(failure) = execute_batch(batch, &mut states, io) {
        return Ok(rollback_batch(batch, &mut states, io, failure));
    }

    let retained = cleanup_all(&mut states, io);
    if retained.is_empty() {
        Ok(batch_result(
            batch,
            &states,
            true,
            "committed",
            None,
            None,
            &[],
        ))
    } else {
        Ok(batch_result(
            batch,
            &states,
            false,
            "committed",
            Some("batch_cleanup_failed"),
            Some("batch committed, but one or more staging artifacts could not be removed"),
            &retained,
        ))
    }
}

/// Publish through the pre-write typed response budget check when the caller
/// enforces the typed result budget, else through the plain batch path.
pub fn publish_batch_optionally_budgeted(
    batch: &PreparedBatch,
    budget: Option<usize>,
) -> UeResult<Map<String, Value>> {
    if let Some(budget) = budget {
        check_typed_batch_result_budget(batch, budget)?;
    }
    publish_batch(batch)
}

/// Refuse a batch whose serialized typed response would exceed the frozen
/// result budget, before any staging or commit. The estimate simulates the
/// success-path batch result (committed/unchanged statuses, candidate hashes,
/// no error or recovery fields) and measures the raw payload with the same
/// escaped duplication as the single-file estimator; the projected agent view
/// only shrinks it, and a failure response can only add bounded status, error,
/// and recovery text on top of this shape.
pub fn check_typed_batch_result_budget(batch: &PreparedBatch, budget: usize) -> UeResult<()> {
    let states = batch
        .candidates
        .iter()
        .map(|candidate| {
            let mut state = PlanState::new(candidate);
            if candidate.changed() {
                state.status = "committed".to_string();
                state.result_sha256 = Some(candidate.candidate.profile.sha256.clone());
            } else {
                state.status = "unchanged".to_string();
            }
            state
        })
        .collect::<Vec<_>>();
    let payload = batch_result(batch, &states, true, "committed", None, None, &[]);
    let estimated = publication::typed_payload_estimate_bytes(&payload);
    if estimated > budget {
        return Err(UniEditError::new(
            "response_too_large",
            format!(
                "typed batch result would serialize to about {estimated} bytes, exceeding the frozen {budget}-byte typed result budget; no files were modified. Split the batch or use the native CLI."
            ),
        ));
    }
    Ok(())
}

fn stage_all<I: PublicationIo>(
    batch: &PreparedBatch,
    states: &mut [PlanState],
    io: &mut I,
) -> UeResult<()> {
    for (candidate, state) in batch.candidates.iter().zip(states.iter_mut()) {
        if !candidate.changed() {
            continue;
        }
        let metadata = candidate.loaded.metadata.as_ref().ok_or_else(|| {
            UniEditError::new(
                "concurrent_modification",
                format!(
                    "missing file snapshot for {}",
                    candidate.loaded.path.display()
                ),
            )
        })?;
        state.forward = Some(publication::stage_bytes_with(
            &candidate.loaded.path,
            &candidate.output_bytes,
            metadata,
            io,
        )?);
        state.rollback = Some(publication::stage_bytes_with(
            &candidate.loaded.path,
            &candidate.loaded.raw,
            metadata,
            io,
        )?);
    }
    Ok(())
}

fn execute_batch<I: PublicationIo>(
    batch: &PreparedBatch,
    states: &mut [PlanState],
    io: &mut I,
) -> Result<(), ExecutionFailure> {
    for (index, candidate) in batch.candidates.iter().enumerate() {
        checked(index, io.target_barrier(candidate))?;
        checked(index, io.config_barrier(candidate))?;
    }

    for (index, candidate) in batch.candidates.iter().enumerate() {
        if !candidate.changed() {
            states[index].status = "unchanged".to_string();
            continue;
        }
        checked(index, io.target_barrier(candidate))?;
        checked(index, io.config_barrier(candidate))?;
        let staged = states[index]
            .forward
            .clone()
            .ok_or_else(|| ExecutionFailure {
                index,
                error: UniEditError::new(
                    "batch_stage_failed",
                    format!(
                        "missing staged candidate for {}",
                        candidate.loaded.path.display()
                    ),
                ),
            })?;
        states[index].status = "committing".to_string();
        checked(index, io.replace(&staged, &candidate.loaded.path))?;
        states[index].forward = None;
        states[index].replaced = true;

        let snapshot = checked_value(
            index,
            fs_safety::read_path_snapshot(&candidate.loaded.path, false),
        )?;
        states[index].committed_metadata = Some(snapshot.metadata);
        states[index].result_sha256 = Some(profile::sha256_hex(&snapshot.raw));
        if snapshot.raw != candidate.output_bytes {
            return Err(ExecutionFailure {
                index,
                error: UniEditError::new(
                    "concurrent_modification",
                    format!(
                        "file changed while completing batch write: {}",
                        candidate.loaded.path.display()
                    ),
                ),
            });
        }

        let refreshed = checked_value(index, io.reload(candidate))?;
        if refreshed.raw != candidate.output_bytes {
            return Err(ExecutionFailure {
                index,
                error: UniEditError::new(
                    "concurrent_modification",
                    format!(
                        "file changed while completing batch write: {}",
                        candidate.loaded.path.display()
                    ),
                ),
            });
        }
        checked(index, io.config_barrier(candidate))?;
        states[index].status = "committed".to_string();
    }

    barrier_live(batch, states, io)?;

    for (index, candidate) in batch.candidates.iter().enumerate() {
        if !candidate.changed() {
            continue;
        }
        let refreshed = checked_value(index, io.reload(candidate))?;
        let verification = checked_value(index, io.verify(&refreshed))?;
        states[index].verification = Some(compact_verification(&verification));
        if verification.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(ExecutionFailure {
                index,
                error: UniEditError::new(
                    "batch_verification_failed",
                    format!(
                        "post-write verification failed for {}",
                        candidate.loaded.path.display()
                    ),
                ),
            });
        }
    }

    barrier_live(batch, states, io)
}

fn barrier_live<I: PublicationIo>(
    batch: &PreparedBatch,
    states: &[PlanState],
    io: &mut I,
) -> Result<(), ExecutionFailure> {
    for (index, (candidate, state)) in batch.candidates.iter().zip(states.iter()).enumerate() {
        if state.replaced {
            checked(
                index,
                fs_safety::assert_path_unchanged(
                    &candidate.loaded.path,
                    &candidate.output_bytes,
                    state.committed_metadata.as_ref(),
                ),
            )?;
        } else {
            checked(index, io.target_barrier(candidate))?;
        }
        checked(index, io.config_barrier(candidate))?;
    }
    Ok(())
}

fn checked(index: usize, result: UeResult<()>) -> Result<(), ExecutionFailure> {
    result.map_err(|error| ExecutionFailure { index, error })
}

fn checked_value<T>(index: usize, result: UeResult<T>) -> Result<T, ExecutionFailure> {
    result.map_err(|error| ExecutionFailure { index, error })
}

fn rollback_batch<I: PublicationIo>(
    batch: &PreparedBatch,
    states: &mut [PlanState],
    io: &mut I,
    failure: ExecutionFailure,
) -> Map<String, Value> {
    if let Some(state) = states.get_mut(failure.index)
        && state.error.is_none()
    {
        state.error = Some(failure.error.message.clone());
    }

    let mut rollback_incomplete = false;
    for index in (0..batch.candidates.len()).rev() {
        let candidate = &batch.candidates[index];
        let state = &mut states[index];
        if !state.replaced {
            if candidate.changed() && state.status != "unchanged" {
                state.status = "not_committed".to_string();
            }
            refresh_result_hash(candidate, state);
            if !candidate.changed()
                && state.result_sha256.as_deref() != Some(candidate.loaded.profile.sha256.as_str())
            {
                state.status = "external_change".to_string();
            }
            continue;
        }

        let Some(rollback) = state.rollback.clone() else {
            refuse_rollback(
                candidate,
                state,
                "candidate state could not be proven before rollback".to_string(),
            );
            rollback_incomplete = true;
            continue;
        };
        let Some(committed_metadata) = state.committed_metadata.as_ref() else {
            refuse_rollback(
                candidate,
                state,
                "candidate state could not be proven before rollback".to_string(),
            );
            rollback_incomplete = true;
            continue;
        };

        let rollback_result = (|| -> UeResult<()> {
            fs_safety::assert_path_unchanged(
                &candidate.loaded.path,
                &candidate.output_bytes,
                Some(committed_metadata),
            )?;
            io.replace(&rollback, &candidate.loaded.path)?;
            state.rollback = None;
            state.replaced = false;
            let restored = fs_safety::read_path_snapshot(&candidate.loaded.path, false)?;
            if restored.raw != candidate.loaded.raw {
                return Err(UniEditError::new(
                    "batch_rollback_failed",
                    format!(
                        "rollback verification failed for {}",
                        candidate.loaded.path.display()
                    ),
                ));
            }
            state.result_sha256 = Some(profile::sha256_hex(&restored.raw));
            state.status = "rolled_back".to_string();
            Ok(())
        })();
        if let Err(error) = rollback_result {
            refuse_rollback(candidate, state, error.message);
            rollback_incomplete = true;
        }
    }

    let retained = cleanup_all(states, io);
    let status = if rollback_incomplete {
        "partial_commit"
    } else {
        "rolled_back"
    };
    let mut result = batch_result(
        batch,
        states,
        false,
        status,
        Some(&failure.error.code),
        Some(&failure.error.message),
        &retained,
    );
    if !retained.is_empty() {
        result.insert(
            "cleanup_error".to_string(),
            json!("one or more staging artifacts could not be removed"),
        );
    }
    result
}

fn refuse_rollback(candidate: &PreparedCandidate, state: &mut PlanState, message: String) {
    state.status = "rollback_refused".to_string();
    state.error = Some(message);
    refresh_result_hash(candidate, state);
}

fn refresh_result_hash(candidate: &PreparedCandidate, state: &mut PlanState) {
    state.result_sha256 = fs_safety::read_path_snapshot(&candidate.loaded.path, false)
        .ok()
        .map(|snapshot| profile::sha256_hex(&snapshot.raw));
}

fn cleanup_all<I: PublicationIo>(states: &mut [PlanState], io: &mut I) -> Vec<PathBuf> {
    let mut retained = Vec::new();
    for state in states {
        for slot in [&mut state.forward, &mut state.rollback] {
            let Some(path) = slot.clone() else {
                continue;
            };
            match io.cleanup_stage(&path) {
                Ok(()) => *slot = None,
                Err(_) => retained.push(path),
            }
        }
    }
    retained
}

fn stage_failure(mut error: UniEditError, retained: Vec<PathBuf>) -> UniEditError {
    if retained.is_empty() {
        return error;
    }
    let values = retained
        .iter()
        .map(|path| json!(path.to_string_lossy()))
        .collect::<Vec<_>>();
    if !error.details.iter().any(|(key, _)| key == "cause_error") {
        error
            .details
            .push(("cause_error".to_string(), json!(error.code.clone())));
    }
    error.code = "batch_stage_recovery_required".to_string();
    error.message = format!(
        "{}; one or more batch staging files require recovery",
        error.message
    );
    error
        .details
        .push(("recovery_required".to_string(), Value::Array(values)));
    error
}

fn batch_result(
    batch: &PreparedBatch,
    states: &[PlanState],
    ok: bool,
    status: &str,
    error_code: Option<&str>,
    message: Option<&str>,
    retained: &[PathBuf],
) -> Map<String, Value> {
    let files = batch
        .candidates
        .iter()
        .zip(states.iter())
        .map(|(candidate, state)| batch_file_result(candidate, state, &batch.root))
        .collect::<Vec<_>>();
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(ok));
    result.insert("batch".to_string(), json!(true));
    result.insert("status".to_string(), json!(status));
    result.insert("preview".to_string(), json!(false));
    result.insert("atomic_visibility".to_string(), json!("per_file_only"));
    result.insert("root".to_string(), json!(config::display_path(&batch.root)));
    result.insert(
        "config_path".to_string(),
        json!(config::display_path(&batch.config_path)),
    );
    result.insert("count".to_string(), json!(batch.candidates.len()));
    result.insert(
        "changed_count".to_string(),
        json!(
            batch
                .candidates
                .iter()
                .filter(|candidate| candidate.changed())
                .count()
        ),
    );
    result.insert("files".to_string(), Value::Array(files));

    let verifications = states
        .iter()
        .filter_map(|state| state.verification.as_ref())
        .collect::<Vec<_>>();
    if !verifications.is_empty() {
        let issues = verifications
            .iter()
            .filter_map(|verification| verification.get("issues"))
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>();
        result.insert(
            "verified".to_string(),
            json!({
                "ok": verifications
                    .iter()
                    .all(|item| item.get("ok").and_then(Value::as_bool) == Some(true)),
                "issues": issues,
            }),
        );
    }

    let mut seen = HashSet::new();
    let mut recovery = Vec::new();
    for (candidate, state) in batch.candidates.iter().zip(states.iter()) {
        if state.status == "rollback_refused" {
            let path = config::display_path(&candidate.loaded.path);
            if seen.insert(path.clone()) {
                recovery.push(Value::String(path));
            }
        }
    }
    for path in retained {
        let path = config::display_path(path);
        if seen.insert(path.clone()) {
            recovery.push(Value::String(path));
        }
    }
    if !recovery.is_empty() {
        result.insert("recovery_required".to_string(), Value::Array(recovery));
    }
    if let Some(error_code) = error_code {
        result.insert("error".to_string(), json!(error_code));
    }
    if let Some(message) = message {
        result.insert("message".to_string(), json!(message));
    }
    result
}

fn batch_file_result(candidate: &PreparedCandidate, state: &PlanState, root: &Path) -> Value {
    let relative = candidate
        .loaded
        .path
        .strip_prefix(root)
        .unwrap_or(&candidate.loaded.path);
    let mut result = Map::new();
    result.insert("index".to_string(), json!(candidate.index));
    result.insert(
        "path".to_string(),
        json!(config::display_path(&candidate.loaded.path)),
    );
    result.insert(
        "relative_path".to_string(),
        json!(config::display_path(relative)),
    );
    result.insert("status".to_string(), json!(state.status));
    result.insert("changed".to_string(), json!(candidate.changed()));
    result.insert(
        "before_sha256".to_string(),
        json!(candidate.loaded.profile.sha256),
    );
    result.insert(
        "candidate_sha256".to_string(),
        json!(candidate.candidate.profile.sha256),
    );
    result.insert("after_sha256".to_string(), json!(state.result_sha256));
    result.insert("match_count".to_string(), json!(candidate.match_count));
    result.insert(
        "profile".to_string(),
        Value::Object(candidate.candidate.profile.to_map()),
    );
    if let Some(error) = &state.error {
        result.insert("error".to_string(), json!(error));
    }
    if let Some(verification) = &state.verification {
        result.insert("verified".to_string(), Value::Object(verification.clone()));
    }
    Value::Object(result)
}

fn compact_verification(verification: &Map<String, Value>) -> Map<String, Value> {
    let mut compact = Map::new();
    compact.insert(
        "ok".to_string(),
        verification
            .get("ok")
            .cloned()
            .unwrap_or(Value::Bool(false)),
    );
    compact.insert(
        "issues".to_string(),
        verification
            .get("issues")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    compact
}
