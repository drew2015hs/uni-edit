// Fail-closed existing-file publication shared by replace, patch, and apply.
//
// The state machine consumes only immutable PreparedCandidate bytes. ADR-0045
// defines target/config barriers, cleanup reporting, and post-commit semantics.

use crate::candidate::PreparedCandidate;
use crate::config;
use crate::fs_safety::{self, MetadataSnapshot};
use crate::profile::{self, LoadedFile};
use crate::verify;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

pub trait PublicationIo {
    type StageHandle;

    fn create_stage(&mut self, target: &Path) -> UeResult<(PathBuf, Self::StageHandle)>;
    fn write_all(
        &mut self,
        target: &Path,
        handle: &mut Self::StageHandle,
        data: &[u8],
    ) -> UeResult<()>;
    fn sync_data(&mut self, target: &Path, handle: &mut Self::StageHandle) -> UeResult<()>;
    fn close_stage(&mut self, target: &Path, handle: Self::StageHandle) -> UeResult<()>;
    fn preserve_metadata(
        &mut self,
        target: &Path,
        staged: &Path,
        metadata: &MetadataSnapshot,
    ) -> UeResult<()>;
    fn sync_metadata(&mut self, target: &Path, staged: &Path) -> UeResult<()>;
    fn target_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()>;
    fn config_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()>;
    fn replace(&mut self, staged: &Path, target: &Path) -> UeResult<()>;
    fn reload(&mut self, candidate: &PreparedCandidate) -> UeResult<LoadedFile>;
    fn verify(&mut self, loaded: &LoadedFile) -> UeResult<Map<String, Value>>;
    fn cleanup_stage(&mut self, staged: &Path) -> UeResult<()>;
}

pub struct RealPublicationIo;

impl PublicationIo for RealPublicationIo {
    type StageHandle = File;

    fn create_stage(&mut self, target: &Path) -> UeResult<(PathBuf, Self::StageHandle)> {
        let parent = target.parent().ok_or_else(|| {
            UniEditError::new(
                "write_failed",
                format!("target has no parent directory: {}", target.display()),
            )
        })?;
        for _ in 0..128 {
            let serial = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let staged = parent.join(format!(
                ".uni-edit-stage-{}-{serial}.tmp",
                std::process::id()
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged)
            {
                Ok(handle) => return Ok((staged, handle)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(write_error(target, "create sibling staging file", error));
                }
            }
        }
        Err(UniEditError::new(
            "write_failed",
            format!(
                "cannot allocate a unique sibling staging file for {}",
                target.display()
            ),
        ))
    }

    fn write_all(
        &mut self,
        target: &Path,
        handle: &mut Self::StageHandle,
        data: &[u8],
    ) -> UeResult<()> {
        handle
            .write_all(data)
            .map_err(|error| write_error(target, "write staged candidate", error))
    }

    fn sync_data(&mut self, target: &Path, handle: &mut Self::StageHandle) -> UeResult<()> {
        handle
            .sync_all()
            .map_err(|error| write_error(target, "sync staged candidate", error))
    }

    fn close_stage(&mut self, target: &Path, handle: Self::StageHandle) -> UeResult<()> {
        close_file(handle).map_err(|error| write_error(target, "close staged candidate", error))
    }

    fn preserve_metadata(
        &mut self,
        target: &Path,
        staged: &Path,
        metadata: &MetadataSnapshot,
    ) -> UeResult<()> {
        preserve_platform_metadata(target, staged, metadata)
    }

    fn sync_metadata(&mut self, target: &Path, staged: &Path) -> UeResult<()> {
        #[cfg(windows)]
        let handle = open_windows_stage_for_sync(target, staged)?;
        #[cfg(not(windows))]
        let handle = File::open(staged)
            .map_err(|error| metadata_error(target, "open prepared staging file", error))?;
        handle
            .sync_all()
            .map_err(|error| metadata_error(target, "sync prepared staging file", error))
    }

    fn target_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()> {
        fs_safety::assert_path_unchanged(
            &candidate.loaded.path,
            &candidate.loaded.raw,
            candidate.loaded.metadata.as_ref(),
        )
    }

    fn config_barrier(&mut self, candidate: &PreparedCandidate) -> UeResult<()> {
        assert_configuration_unchanged(&candidate.loaded)
    }

    fn replace(&mut self, staged: &Path, target: &Path) -> UeResult<()> {
        #[cfg(windows)]
        {
            replace_windows_stage(staged, target)
        }
        #[cfg(not(windows))]
        {
            fs::rename(staged, target).map_err(|error| {
                UniEditError::new(
                    "write_failed",
                    format!(
                        "cannot atomically replace {} from {}: {error}",
                        target.display(),
                        staged.display()
                    ),
                )
            })
        }
    }

    fn reload(&mut self, candidate: &PreparedCandidate) -> UeResult<LoadedFile> {
        let explicit = if candidate.loaded.config.explicit {
            candidate.loaded.config.config_path.as_ref()
        } else {
            None
        };
        profile::load_file(&candidate.loaded.path, explicit)
    }

    fn verify(&mut self, loaded: &LoadedFile) -> UeResult<Map<String, Value>> {
        verify::verify_loaded(loaded)
    }

    fn cleanup_stage(&mut self, staged: &Path) -> UeResult<()> {
        match fs::remove_file(staged) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(UniEditError::new(
                "write_cleanup_failed",
                format!("cannot remove staging file {}: {error}", staged.display()),
            )),
        }
    }
}

#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn windows_writable_permissions(permissions: &fs::Permissions) -> fs::Permissions {
    let mut writable = permissions.clone();
    writable.set_readonly(false);
    writable
}

#[cfg(windows)]
fn replace_windows_stage(staged: &Path, target: &Path) -> UeResult<()> {
    let original_permissions = fs::metadata(target)
        .map_err(|error| write_error(target, "inspect replacement target", error))?
        .permissions();
    let was_readonly = original_permissions.readonly();
    if was_readonly {
        let writable_permissions = windows_writable_permissions(&original_permissions);
        fs::set_permissions(target, writable_permissions)
            .map_err(|error| write_error(target, "make replacement target writable", error))?;
    }

    match fs::rename(staged, target) {
        Ok(()) => Ok(()),
        Err(error) => {
            if was_readonly
                && let Err(restore_error) = fs::set_permissions(target, original_permissions)
            {
                return Err(UniEditError::with_details(
                    "write_recovery_required",
                    format!(
                        "cannot atomically replace {} from {}: {error}; cannot restore target permissions: {restore_error}",
                        target.display(),
                        staged.display()
                    ),
                    vec![
                        ("cause_error".to_string(), json!("write_failed")),
                        (
                            "recovery_required".to_string(),
                            json!([target.to_string_lossy(), staged.to_string_lossy()]),
                        ),
                    ],
                ));
            }
            Err(UniEditError::new(
                "write_failed",
                format!(
                    "cannot atomically replace {} from {}: {error}",
                    target.display(),
                    staged.display()
                ),
            ))
        }
    }
}

#[cfg(windows)]
fn open_windows_stage_for_sync(target: &Path, staged: &Path) -> UeResult<File> {
    let original_permissions = fs::metadata(staged)
        .map_err(|error| metadata_error(target, "inspect prepared staging file", error))?
        .permissions();
    if !original_permissions.readonly() {
        return OpenOptions::new()
            .write(true)
            .open(staged)
            .map_err(|error| metadata_error(target, "open prepared staging file", error));
    }

    let writable_permissions = windows_writable_permissions(&original_permissions);
    fs::set_permissions(staged, writable_permissions)
        .map_err(|error| metadata_error(target, "make prepared staging file writable", error))?;
    let opened = OpenOptions::new().write(true).open(staged);
    if let Err(error) = fs::set_permissions(staged, original_permissions) {
        return Err(metadata_error(
            target,
            "restore prepared staging file permissions",
            error,
        ));
    }
    opened.map_err(|error| metadata_error(target, "open prepared staging file", error))
}

pub fn publish_prepared(candidate: &PreparedCandidate) -> UeResult<Map<String, Value>> {
    publish_prepared_with(candidate, &mut RealPublicationIo)
}

/// Publish with a pre-write typed response budget check. Typed write paths
/// pass `TYPED_RESULT_BUDGET_BYTES`; CLI paths keep `publish_prepared`.
pub fn publish_prepared_with_budget(
    candidate: &PreparedCandidate,
    budget: usize,
) -> UeResult<Map<String, Value>> {
    check_typed_result_budget(candidate, budget)?;
    publish_prepared_with(candidate, &mut RealPublicationIo)
}

/// Publish through the budget check when the caller enforces the typed result
/// budget, else through the plain publication path.
pub fn publish_prepared_optionally_budgeted(
    candidate: &PreparedCandidate,
    budget: Option<usize>,
) -> UeResult<Map<String, Value>> {
    publish_prepared_optionally_budgeted_extras(candidate, budget, None)
}

/// Publish with an optional typed result budget and additional response
/// fields (resolver evidence) that the final response will carry.
pub fn publish_prepared_optionally_budgeted_extras(
    candidate: &PreparedCandidate,
    budget: Option<usize>,
    extras: Option<&Map<String, Value>>,
) -> UeResult<Map<String, Value>> {
    match budget {
        Some(budget) => {
            check_typed_result_budget_extras(candidate, budget, extras)?;
            publish_prepared(candidate)
        }
        None => publish_prepared(candidate),
    }
}

pub fn publish_prepared_with<I: PublicationIo>(
    candidate: &PreparedCandidate,
    io: &mut I,
) -> UeResult<Map<String, Value>> {
    let changed = candidate.changed();
    if changed {
        publish_changed(candidate, io)?;
    } else {
        io.target_barrier(candidate)?;
        io.config_barrier(candidate)?;
    }

    let refreshed = match post_publication(candidate, io) {
        Ok(value) => value,
        Err(error) if changed => return Err(committed_error(error, candidate)),
        Err(error) => return Err(error),
    };
    let verification = match io.verify(&refreshed) {
        Ok(value) => value,
        Err(error) if changed => return Err(committed_error(error, candidate)),
        Err(error) => return Err(error),
    };
    match write_payload(candidate, &refreshed, verification) {
        Ok(payload) => Ok(payload),
        Err(error) if changed => Err(committed_error(error, candidate)),
        Err(error) => Err(error),
    }
}

pub fn stage_bytes_with<I: PublicationIo>(
    target: &Path,
    data: &[u8],
    metadata: &MetadataSnapshot,
    io: &mut I,
) -> UeResult<PathBuf> {
    fs_safety::ensure_supported_metadata(target, Some(metadata))?;
    let (staged, mut handle) = io.create_stage(target)?;
    if let Err(error) = io.write_all(target, &mut handle, data) {
        drop(handle);
        return Err(cleanup_after_failure(io, &staged, error));
    }
    if let Err(error) = io.sync_data(target, &mut handle) {
        drop(handle);
        return Err(cleanup_after_failure(io, &staged, error));
    }
    if let Err(error) = io.close_stage(target, handle) {
        return Err(cleanup_after_failure(io, &staged, error));
    }
    if let Err(error) = io.preserve_metadata(target, &staged, metadata) {
        return Err(cleanup_after_failure(io, &staged, error));
    }
    if let Err(error) = io.sync_metadata(target, &staged) {
        return Err(cleanup_after_failure(io, &staged, error));
    }
    Ok(staged)
}

fn publish_changed<I: PublicationIo>(candidate: &PreparedCandidate, io: &mut I) -> UeResult<()> {
    let target = &candidate.loaded.path;
    let metadata = candidate.loaded.metadata.as_ref().ok_or_else(|| {
        UniEditError::new(
            "concurrent_modification",
            format!("missing file snapshot for {}", target.display()),
        )
    })?;
    let staged = stage_bytes_with(target, &candidate.output_bytes, metadata, io)?;
    if let Err(error) = io.target_barrier(candidate) {
        return Err(cleanup_after_failure(io, &staged, error));
    }
    if let Err(error) = io.config_barrier(candidate) {
        return Err(cleanup_after_failure(io, &staged, error));
    }
    if let Err(error) = io.replace(&staged, target) {
        return Err(cleanup_after_failure(io, &staged, error));
    }
    Ok(())
}

fn post_publication<I: PublicationIo>(
    candidate: &PreparedCandidate,
    io: &mut I,
) -> UeResult<LoadedFile> {
    let refreshed = io.reload(candidate)?;
    if refreshed.raw != candidate.output_bytes {
        return Err(UniEditError::new(
            "concurrent_modification",
            format!(
                "file changed while completing write: {}",
                candidate.loaded.path.display()
            ),
        ));
    }
    io.config_barrier(candidate)?;
    Ok(refreshed)
}

fn write_payload(
    candidate: &PreparedCandidate,
    refreshed: &LoadedFile,
    verification: Map<String, Value>,
) -> UeResult<Map<String, Value>> {
    let mut payload = Map::new();
    payload.insert("changed".to_string(), json!(candidate.changed()));
    payload.insert(
        "before_sha256".to_string(),
        json!(candidate.loaded.profile.sha256),
    );
    payload.insert("after_sha256".to_string(), json!(refreshed.profile.sha256));
    payload.insert("match_count".to_string(), json!(candidate.match_count));
    payload.insert("matched_text".to_string(), json!(candidate.last_active_old));
    payload.insert(
        "profile".to_string(),
        Value::Object(candidate.candidate.profile.to_map()),
    );
    let mut verified = Map::new();
    verified.insert(
        "ok".to_string(),
        verification
            .get("ok")
            .cloned()
            .unwrap_or(Value::Bool(false)),
    );
    verified.insert(
        "issues".to_string(),
        verification
            .get("issues")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    payload.insert("verified".to_string(), Value::Object(verified));
    if verification.get("ok").and_then(Value::as_bool) == Some(true) {
        // Re-derive the same explicit config binding the caller used so
        // successor minting never re-discovers policy (ADR-0059/0060).
        let explicit_config = if candidate.loaded.config.explicit {
            candidate.loaded.config.config_path.as_ref()
        } else {
            None
        };
        crate::successor_proof::attach_successor_fields(
            &mut payload,
            candidate,
            refreshed,
            explicit_config,
        )?;
    }
    Ok(payload)
}

/// Build the write payload publication would emit for this candidate without
/// touching the filesystem. Used to enforce typed response budgets before any
/// write; a real publication reproduces these fields when no race occurs.
pub fn simulated_write_payload(candidate: &PreparedCandidate) -> UeResult<Map<String, Value>> {
    let mut verification = Map::new();
    verification.insert("ok".to_string(), json!(true));
    verification.insert("issues".to_string(), Value::Array(Vec::new()));
    write_payload(candidate, &candidate.candidate, verification)
}

/// Frozen typed result budget from the E0 contract (corpus/typed_contract.json).
pub const TYPED_RESULT_BUDGET_BYTES: usize = 65_536;
/// JSON-RPC wrapper, content/structuredContent duplication keys, isError, and
/// id-length variance margin for envelope size estimation.
const TYPED_ENVELOPE_OVERHEAD_BYTES: usize = 512;

/// Refuse a write whose serialized typed response would exceed the frozen
/// result budget, before any bytes change on disk. The estimate simulates the
/// publication payload, projects the additive agent view (the shape typed
/// results actually carry), and counts the payload twice for the MCP content /
/// structuredContent duplication (E0; ADR-0056 envelope).
pub fn check_typed_result_budget(candidate: &PreparedCandidate, budget: usize) -> UeResult<()> {
    check_typed_result_budget_extras(candidate, budget, None)
}

/// Measure the final typed response shape exactly: the payload is carried
/// twice (structuredContent plus content[0].text as an escaped JSON string),
/// so the escaped serialization is measured instead of estimating from raw
/// payload bytes. `extras` are response-only fields (resolver evidence) that
/// the final response adds after publication.
pub fn check_typed_result_budget_extras(
    candidate: &PreparedCandidate,
    budget: usize,
    extras: Option<&Map<String, Value>>,
) -> UeResult<()> {
    let estimated = typed_result_estimate_bytes(candidate, extras)?;
    if estimated > budget {
        return Err(UniEditError::new(
            "response_too_large",
            format!(
                "typed write result would serialize to about {estimated} bytes, exceeding the frozen {budget}-byte typed result budget; the file was not modified. Use a smaller replacement, the native CLI, or a bounded read to continue."
            ),
        ));
    }
    Ok(())
}

/// Upper bound on the full JSON-RPC response bytes for publishing `candidate`
/// (plus response-only `extras`): escaped payload duplication for
/// structuredContent and content[0].text, plus the envelope overhead.
pub fn typed_result_estimate_bytes(
    candidate: &PreparedCandidate,
    extras: Option<&Map<String, Value>>,
) -> UeResult<usize> {
    // Measure the projection the typed surface actually returns (ADR-0073):
    // the full publication payload also carries the matched old text and the
    // file profile, which never reach a typed response and made large but
    // legal writes look oversized.
    let mut payload = agent_write_view(&simulated_write_payload(candidate)?);
    if let Some(extras) = extras {
        for (key, value) in extras {
            payload.insert(key.clone(), value.clone());
        }
    }
    Ok(typed_payload_estimate_bytes(&payload))
}

/// Measure a response payload the way the typed envelope carries it: the
/// payload JSON embedded as an escaped string and duplicated for
/// structuredContent and content[0].text, plus the envelope overhead. Shared
/// by the single-file and batch pre-write budget checks.
pub fn typed_payload_estimate_bytes(payload: &Map<String, Value>) -> usize {
    let payload_json = String::from_utf8_lossy(&crate::jsonu::compact_json_line(&Value::Object(
        payload.clone(),
    )))
    .into_owned();
    // Embedding the payload JSON as a string escapes it once; the envelope
    // carries that escaped form twice (structuredContent and content text).
    let escaped_bytes = serde_json::to_string(&payload_json)
        .map(|value| value.len())
        .unwrap_or(usize::MAX);
    escaped_bytes
        .saturating_mul(2)
        .saturating_add(TYPED_ENVELOPE_OVERHEAD_BYTES)
}

/// Project a publication payload into the additive agent/typed write view:
/// verified status plus the bounded successor fields, without the bulky
/// profile or matched-text blocks.
pub fn agent_write_view(payload: &Map<String, Value>) -> Map<String, Value> {
    let verified = payload.get("verified").and_then(Value::as_object);
    let ok = verified
        .and_then(|value| value.get("ok"))
        .and_then(Value::as_bool)
        == Some(true);
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(ok));
    if let Some(changed) = payload.get("changed") {
        result.insert("changed".to_string(), changed.clone());
    }
    if let Some(revision) = payload.get("after_sha256") {
        result.insert("revision".to_string(), revision.clone());
    }
    if let Some(matches) = payload.get("match_count") {
        result.insert("matches".to_string(), matches.clone());
    }
    if let Some(changed_range) = payload.get("changed_range") {
        result.insert("changed_range".to_string(), changed_range.clone());
    }
    if let Some(changed_ranges) = payload.get("changed_ranges") {
        result.insert("changed_ranges".to_string(), changed_ranges.clone());
    }
    if let Some(successor_proof) = payload.get("successor_proof") {
        result.insert("successor_proof".to_string(), successor_proof.clone());
    }
    if let Some(omitted) = payload.get("successor_proof_omitted") {
        result.insert("successor_proof_omitted".to_string(), omitted.clone());
    }
    if let Some(issues) = verified
        .and_then(|value| value.get("issues"))
        .and_then(Value::as_array)
        && !issues.is_empty()
    {
        result.insert("issues".to_string(), Value::Array(issues.clone()));
    }
    result
}

pub fn assert_configuration_unchanged(loaded: &LoadedFile) -> UeResult<()> {
    if let Some(source) = &loaded.config.source {
        let config_path = loaded.config.config_path.as_ref().ok_or_else(|| {
            stale_policy_error(
                loaded,
                "loaded configuration has a source snapshot but no path",
            )
        })?;
        fs_safety::assert_snapshot_unchanged(config_path, &source.raw, Some(&source.metadata))
            .map_err(|error| stale_policy_from_error(loaded, error))?;
    } else if loaded.config.config_path.is_some() {
        return Err(stale_policy_error(
            loaded,
            "loaded configuration has a path but no source snapshot",
        ));
    }

    let explicit = if loaded.config.explicit {
        loaded.config.config_path.as_ref()
    } else {
        None
    };
    let live = config::discover_config(&loaded.path, explicit)
        .map_err(|error| stale_policy_from_error(loaded, error))?;
    if live.config_path != loaded.config.config_path
        || config::resolve_lexical(&live.root_dir)
            != config::resolve_lexical(&loaded.config.root_dir)
    {
        return Err(stale_policy_error(
            loaded,
            "active configuration path or root changed",
        ));
    }
    let live_rule = live
        .resolve_for(&loaded.path)
        .map_err(|error| stale_policy_from_error(loaded, error))?;
    if live_rule != loaded.rule {
        return Err(stale_policy_error(
            loaded,
            "effective encoding, newline, managed state, or matched rule changed",
        ));
    }
    Ok(())
}

fn stale_policy_from_error(loaded: &LoadedFile, error: UniEditError) -> UniEditError {
    let mut stale = stale_policy_error(
        loaded,
        format!("cannot prove active configuration: {}", error.message),
    );
    stale
        .details
        .push(("cause_error".to_string(), json!(error.code)));
    stale
}

fn stale_policy_error(loaded: &LoadedFile, reason: impl AsRef<str>) -> UniEditError {
    UniEditError::new(
        "concurrent_modification",
        format!(
            "configuration changed after planning {}: {}",
            loaded.path.display(),
            reason.as_ref()
        ),
    )
}

fn cleanup_after_failure<I: PublicationIo>(
    io: &mut I,
    staged: &Path,
    cause: UniEditError,
) -> UniEditError {
    match io.cleanup_stage(staged) {
        Ok(()) => cause,
        Err(cleanup) => UniEditError::with_details(
            "write_recovery_required",
            format!(
                "{}; staging file was retained at {}; inspect before recovery",
                cause.message,
                staged.display()
            ),
            vec![
                ("cause_error".to_string(), json!(cause.code)),
                ("cleanup_error".to_string(), json!(cleanup.message)),
                ("staging_path".to_string(), json!(staged.to_string_lossy())),
                (
                    "recovery_required".to_string(),
                    json!([staged.to_string_lossy()]),
                ),
            ],
        ),
    }
}

fn committed_error(mut error: UniEditError, candidate: &PreparedCandidate) -> UniEditError {
    push_detail(
        &mut error,
        "publication_state",
        json!("committed_unverified"),
    );
    push_detail(
        &mut error,
        "candidate_revision",
        json!(candidate.candidate.profile.sha256),
    );
    push_detail(
        &mut error,
        "recovery_required",
        json!([candidate.loaded.path.to_string_lossy()]),
    );
    error
}

fn push_detail(error: &mut UniEditError, key: &str, value: Value) {
    if !error.details.iter().any(|(existing, _)| existing == key) {
        error.details.push((key.to_string(), value));
    }
}

fn write_error(target: &Path, operation: &str, error: std::io::Error) -> UniEditError {
    UniEditError::new(
        "write_failed",
        format!("cannot {operation} for {}: {error}", target.display()),
    )
}

fn metadata_error(target: &Path, operation: &str, error: std::io::Error) -> UniEditError {
    UniEditError::new(
        "metadata_preservation_failed",
        format!("cannot {operation} for {}: {error}", target.display()),
    )
}

#[cfg(unix)]
fn close_file(handle: File) -> std::io::Result<()> {
    use std::os::fd::IntoRawFd;

    let descriptor = handle.into_raw_fd();
    // SAFETY: into_raw_fd transfers unique ownership of a live descriptor to
    // this function, and close is called exactly once.
    if unsafe { libc::close(descriptor) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn close_file(handle: File) -> std::io::Result<()> {
    drop(handle);
    Ok(())
}

#[cfg(unix)]
fn preserve_platform_metadata(
    source: &Path,
    target: &Path,
    source_metadata: &MetadataSnapshot,
) -> UeResult<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};

    fs_safety::ensure_supported_metadata(source, Some(source_metadata))?;
    let owner = source_metadata.owner.ok_or_else(|| {
        UniEditError::new(
            "metadata_preservation_failed",
            format!("missing owner metadata for {}", source.display()),
        )
    })?;
    let group = source_metadata.group.ok_or_else(|| {
        UniEditError::new(
            "metadata_preservation_failed",
            format!("missing group metadata for {}", source.display()),
        )
    })?;
    let mode = source_metadata.mode.ok_or_else(|| {
        UniEditError::new(
            "metadata_preservation_failed",
            format!("missing POSIX mode metadata for {}", source.display()),
        )
    })?;

    let current = fs::metadata(target)
        .map_err(|error| metadata_error(source, "read staging metadata", error))?;
    if (current.uid(), current.gid()) != (owner, group) {
        chown(target, Some(owner), Some(group))
            .map_err(|error| metadata_error(source, "preserve owner/group", error))?;
    }
    fs::set_permissions(target, fs::Permissions::from_mode(mode & 0o7777))
        .map_err(|error| metadata_error(source, "preserve POSIX mode", error))?;
    copy_extended_attributes(source, target)
}

#[cfg(not(unix))]
fn preserve_platform_metadata(
    source: &Path,
    target: &Path,
    source_metadata: &MetadataSnapshot,
) -> UeResult<()> {
    fs_safety::ensure_supported_metadata(source, Some(source_metadata))?;
    let mut permissions = fs::metadata(target)
        .map_err(|error| metadata_error(source, "read staging metadata", error))?
        .permissions();
    permissions.set_readonly(source_metadata.readonly);
    fs::set_permissions(target, permissions)
        .map_err(|error| metadata_error(source, "preserve readonly metadata", error))
}

#[cfg(unix)]
fn copy_extended_attributes(source: &Path, target: &Path) -> UeResult<()> {
    let attributes = match xattr::list(source) {
        Ok(attributes) => attributes.collect::<Vec<_>>(),
        Err(error) if xattr_unsupported(&error) => return Ok(()),
        Err(error) => {
            return Err(metadata_error(source, "list extended attributes", error));
        }
    };
    for name in attributes {
        let value = xattr::get(source, &name)
            .map_err(|error| metadata_error(source, "read extended attribute", error))?
            .ok_or_else(|| {
                UniEditError::new(
                    "metadata_preservation_failed",
                    format!(
                        "extended attribute {:?} disappeared while copying {}",
                        name,
                        source.display()
                    ),
                )
            })?;
        xattr::set(target, &name, &value)
            .map_err(|error| metadata_error(source, "write extended attribute", error))?;
    }
    Ok(())
}

#[cfg(unix)]
fn xattr_unsupported(error: &std::io::Error) -> bool {
    if error.kind() == ErrorKind::Unsupported {
        return true;
    }
    let Some(code) = error.raw_os_error() else {
        return false;
    };
    code == libc::ENOTSUP || code == libc::EOPNOTSUPP || code == libc::ENOSYS
}
