//! Declarative batch editing core (A83, ADR-0068).
//!
//! `uni_edit_batch` runs an ordered step list (read / replace / patch /
//! create / verify) server-side, threading revision credentials between
//! steps in process. Write steps authorized by `revision_of` resolve the
//! reference by minting an in-memory successor proof through the existing
//! construction and immediately consuming it through the existing
//! validation path, so no new matching or security logic exists here and
//! the proof envelope never leaves the process. The batch adds sequencing,
//! reference resolution, and one curated envelope; every write goes through
//! the unchanged publication pipeline.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::candidate;
use crate::config;
use crate::creation;
use crate::narrowing::FindNarrowing;
use crate::profile::{self, FileProfile, LoadedFile};
use crate::publication;
use crate::read;
use crate::semantic_diff;
use crate::structured_edit;
use crate::successor_proof::{self, LineRange};
use crate::unified_diff;
use crate::verify;
use crate::{ReadArgs, UeResult, UniEditError};

/// Upper bound on batch length (section 2 rule 5 of the A83 plan).
pub const MAX_BATCH_STEPS: usize = 16;

/// Failure wording mirroring the apply partial-commit guidance (ADR-0032):
/// per-path atomicity, completed writes stay written.
const PARTIAL_NEXT_ACTION: &str = "The batch stopped at the first failing step; completed writes stay written. Inspect each recovery_required path, then re-read and continue; the operation is atomic per path, not across paths.";

/// Failure wording when the batch stopped before any file changed.
const NOT_COMMITTED_NEXT_ACTION: &str = "The batch stopped at the first failing step and no file was changed. Fix that step and rerun the whole batch.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Read,
    Replace,
    Patch,
    Create,
    Verify,
}

impl StepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            StepKind::Read => "read",
            StepKind::Replace => "replace",
            StepKind::Patch => "patch",
            StepKind::Create => "create",
            StepKind::Verify => "verify",
        }
    }
}

/// Exactly one authorization for a write step (section 2 rule 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteAuth {
    RevisionOf(String),
    ExpectHash(String),
}

#[derive(Debug)]
pub enum StepBody {
    Read {
        file: PathBuf,
        lines: Option<String>,
        find: Option<String>,
        occurrence: Option<i64>,
        context: Option<i64>,
    },
    Replace {
        file: PathBuf,
        old: String,
        new: String,
        auth: WriteAuth,
    },
    Patch {
        file: PathBuf,
        diff: String,
        auth: WriteAuth,
    },
    Create {
        file: PathBuf,
        content: String,
        encoding: Option<String>,
        newline: Option<String>,
    },
    Verify {
        file: PathBuf,
    },
}

#[derive(Debug)]
pub struct BatchStep {
    pub id: Option<String>,
    /// 1-based position in the submitted array, for messages about unnamed steps.
    pub position: usize,
    pub body: StepBody,
}

impl BatchStep {
    pub fn kind(&self) -> StepKind {
        match &self.body {
            StepBody::Read { .. } => StepKind::Read,
            StepBody::Replace { .. } => StepKind::Replace,
            StepBody::Patch { .. } => StepKind::Patch,
            StepBody::Create { .. } => StepKind::Create,
            StepBody::Verify { .. } => StepKind::Verify,
        }
    }

    pub fn file(&self) -> &Path {
        match &self.body {
            StepBody::Read { file, .. }
            | StepBody::Replace { file, .. }
            | StepBody::Patch { file, .. }
            | StepBody::Create { file, .. }
            | StepBody::Verify { file } => file,
        }
    }

    /// Human label naming the offending step in validation messages.
    pub fn label(&self) -> String {
        match &self.id {
            Some(id) => format!("step '{id}'"),
            None => format!("step #{}", self.position),
        }
    }
}

#[derive(Debug)]
pub struct ValidatedSpec {
    pub steps: Vec<BatchStep>,
}

fn invalid(message: impl Into<String>) -> UniEditError {
    UniEditError::new("invalid_arguments", message)
}

/// Section 2 rule 2: optional id, non-empty, unique, `^[A-Za-z0-9_]{1,32}$`.
fn valid_step_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn require_string_field(object: &Map<String, Value>, key: &str, label: &str) -> UeResult<String> {
    match object.get(key) {
        None => Err(invalid(format!("{label}: the field '{key}' is required"))),
        Some(value) => match value.as_str() {
            Some(text) => Ok(text.to_string()),
            None => Err(invalid(format!(
                "{label}: the field '{key}' must be a string"
            ))),
        },
    }
}

fn optional_string_field(
    object: &Map<String, Value>,
    key: &str,
    label: &str,
) -> UeResult<Option<String>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => match value.as_str() {
            Some(text) => Ok(Some(text.to_string())),
            None => Err(invalid(format!(
                "{label}: the field '{key}' must be a string"
            ))),
        },
    }
}

fn optional_int_field(
    object: &Map<String, Value>,
    key: &str,
    label: &str,
) -> UeResult<Option<i64>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => match value.as_i64() {
            Some(number) => Ok(Some(number)),
            None => Err(invalid(format!(
                "{label}: the field '{key}' must be an integer"
            ))),
        },
    }
}

/// Section 2 rule 1: absolute paths only, resolved lexically like the typed
/// surface. Relative paths fail closed with `invalid_arguments`.
///
/// Deliberate plan-internal conflict resolution (section 2 preamble and
/// section 7 T4 both demand `invalid_arguments`; the mirrored typed tool
/// emits `relative_path_rejected`). The batch takes the preamble/T4 side:
/// every spec-shape violation is one `invalid_arguments` error naming the
/// offending step, so nothing executes and no partial state is possible.
fn absolute_file(value: &Value, label: &str) -> UeResult<PathBuf> {
    let text = value
        .as_str()
        .ok_or_else(|| invalid(format!("{label}: file must be a non-empty absolute path")))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(invalid(format!(
            "{label}: file must be a non-empty absolute path; relative paths are rejected so a host CWD cannot retarget an edit"
        )));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(invalid(format!(
            "{label}: file must be an absolute path; relative paths are rejected on the typed MCP surface so a host CWD cannot retarget the edit"
        )));
    }
    Ok(config::resolve_lexical(path))
}

fn parse_authorization(object: &Map<String, Value>, label: &str) -> UeResult<WriteAuth> {
    let revision_of = optional_string_field(object, "revision_of", label)?;
    let expect_hash = optional_string_field(object, "expect_hash", label)?;
    match (revision_of, expect_hash) {
        (Some(_), Some(_)) => Err(invalid(format!(
            "{label}: write carries both revision_of and expect_hash; exactly one authorization is required"
        ))),
        (None, None) => Err(invalid(format!(
            "{label}: write requires exactly one authorization: revision_of or expect_hash"
        ))),
        (Some(target), None) => Ok(WriteAuth::RevisionOf(target)),
        (None, Some(hash)) => {
            // Section 2 rule 3 fixes the expect_hash form as "<64 hex>".
            // Enforce that shape here, before any step executes, so a
            // malformed credential cannot become a partial-commit scenario;
            // valid_digest is the same check the token surfaces apply.
            if !read::valid_digest(&hash) {
                Err(invalid(format!(
                    "{label}: expect_hash must be a 64-character lowercase hex sha256 digest"
                )))
            } else {
                Ok(WriteAuth::ExpectHash(hash))
            }
        }
    }
}

fn parse_step_body(verb: &str, object: &Map<String, Value>, label: &str) -> UeResult<StepBody> {
    match verb {
        "read" => {
            reject_unknown_keys(
                object,
                &["file", "lines", "find", "occurrence", "context"],
                label,
            )?;
            let file = absolute_file(
                object
                    .get("file")
                    .ok_or_else(|| invalid(format!("{label}: the field 'file' is required")))?,
                label,
            )?;
            Ok(StepBody::Read {
                file,
                lines: optional_string_field(object, "lines", label)?,
                find: optional_string_field(object, "find", label)?,
                occurrence: optional_int_field(object, "occurrence", label)?,
                context: optional_int_field(object, "context", label)?,
            })
        }
        "replace" => {
            reject_unknown_keys(
                object,
                &["file", "old", "new", "revision_of", "expect_hash"],
                label,
            )?;
            let file = absolute_file(
                object
                    .get("file")
                    .ok_or_else(|| invalid(format!("{label}: the field 'file' is required")))?,
                label,
            )?;
            Ok(StepBody::Replace {
                file,
                old: require_string_field(object, "old", label)?,
                new: require_string_field(object, "new", label)?,
                auth: parse_authorization(object, label)?,
            })
        }
        "patch" => {
            reject_unknown_keys(
                object,
                &["file", "diff", "revision_of", "expect_hash"],
                label,
            )?;
            let file = absolute_file(
                object
                    .get("file")
                    .ok_or_else(|| invalid(format!("{label}: the field 'file' is required")))?,
                label,
            )?;
            Ok(StepBody::Patch {
                file,
                diff: require_string_field(object, "diff", label)?,
                auth: parse_authorization(object, label)?,
            })
        }
        "create" => {
            reject_unknown_keys(object, &["file", "content", "encoding", "newline"], label)?;
            let file = absolute_file(
                object
                    .get("file")
                    .ok_or_else(|| invalid(format!("{label}: the field 'file' is required")))?,
                label,
            )?;
            let newline = optional_string_field(object, "newline", label)?;
            // Statically reject wrong-choice newlines BEFORE any step
            // executes: the runtime path echoes the offending value in its
            // message, and a huge value must never displace the recovery
            // fields of an already-partially-committed batch (review
            // recheck issue 3). The echo stays tiny by construction.
            if let Some(value) = &newline
                && !matches!(value.as_str(), "lf" | "crlf" | "cr")
            {
                return Err(invalid(format!(
                    "{label}: create newline must be one of 'lf', 'crlf', 'cr' (got {} bytes)",
                    value.len()
                )));
            }
            Ok(StepBody::Create {
                file,
                content: require_string_field(object, "content", label)?,
                encoding: optional_string_field(object, "encoding", label)?,
                newline,
            })
        }
        "verify" => {
            reject_unknown_keys(object, &["file"], label)?;
            let file = absolute_file(
                object
                    .get("file")
                    .ok_or_else(|| invalid(format!("{label}: the field 'file' is required")))?,
                label,
            )?;
            Ok(StepBody::Verify { file })
        }
        other => Err(invalid(format!(
            "{label}: unknown step verb '{other}'; expected one of read, replace, patch, create, verify"
        ))),
    }
}

/// Section 2 rule 6: unknown keys inside a step object fail closed.
fn reject_unknown_keys(object: &Map<String, Value>, allowed: &[&str], label: &str) -> UeResult<()> {
    let unknown: Vec<&str> = object
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    Err(invalid(format!(
        "{label}: unknown field(s) in step: {}",
        unknown
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

/// Full section-2 validation as a pure function. Nothing is executed when
/// this fails; the caller surfaces one `invalid_arguments` error envelope.
pub fn validate_steps(steps: &Value) -> UeResult<ValidatedSpec> {
    let entries = steps
        .as_array()
        .ok_or_else(|| invalid("steps must be a JSON array of step objects"))?;
    if entries.is_empty() || entries.len() > MAX_BATCH_STEPS {
        return Err(invalid(format!(
            "steps must contain between 1 and {} entries; got {}",
            MAX_BATCH_STEPS,
            entries.len()
        )));
    }

    let mut parsed: Vec<BatchStep> = Vec::with_capacity(entries.len());
    for (offset, entry) in entries.iter().enumerate() {
        let position = offset + 1;
        let label = match entry.get("id").and_then(Value::as_str) {
            Some(id) => format!("step '{id}'"),
            None => format!("step #{position}"),
        };
        let object = entry
            .as_object()
            .ok_or_else(|| invalid(format!("{label}: step must be a JSON object")))?;
        let verbs: Vec<&String> = object.keys().filter(|key| *key != "id").collect();
        if verbs.len() != 1 {
            return Err(invalid(format!(
                "{label}: step must contain exactly one verb key (read, replace, patch, create, verify); found {}",
                verbs.len()
            )));
        }
        let id = match object.get("id") {
            None => None,
            Some(value) => match value.as_str() {
                Some(text) if valid_step_id(text) => Some(text.to_string()),
                Some(_) => Err(invalid(format!(
                    "{label}: id must match ^[A-Za-z0-9_]{{1,32}}$"
                )))?,
                None => Err(invalid(format!("{label}: id must be a string")))?,
            },
        };
        let label = match &id {
            Some(id) => format!("step '{id}'"),
            None => format!("step #{position}"),
        };
        let verb = verbs[0].as_str();
        let nested = object
            .get(verb)
            .and_then(Value::as_object)
            .ok_or_else(|| invalid(format!("{label}: the '{verb}' step must be a JSON object")))?;
        let body = parse_step_body(verb, nested, &label)?;
        parsed.push(BatchStep { id, position, body });
    }

    // Ids must be unique across the batch.
    let mut seen: HashSet<&str> = HashSet::new();
    for step in &parsed {
        if let Some(id) = &step.id
            && !seen.insert(id.as_str())
        {
            return Err(invalid(format!(
                "step '{id}': duplicate id; ids must be unique across the batch"
            )));
        }
    }

    // Write authorization references must name an earlier read/replace/patch/
    // create step (section 2 rule 3); verify steps authorize nothing.
    let all_ids: HashMap<&str, StepKind> = parsed
        .iter()
        .filter_map(|step| step.id.as_deref().map(|id| (id, step.kind())))
        .collect();
    let mut earlier: HashSet<&str> = HashSet::new();
    for step in &parsed {
        let auth = match &step.body {
            StepBody::Replace { auth, .. } | StepBody::Patch { auth, .. } => auth,
            _ => {
                if let Some(id) = &step.id {
                    earlier.insert(id.as_str());
                }
                continue;
            }
        };
        if let WriteAuth::RevisionOf(reference) = auth {
            match all_ids.get(reference.as_str()) {
                None => {
                    return Err(invalid(format!(
                        "{}: revision_of references unknown step '{reference}'",
                        step.label()
                    )));
                }
                Some(kind) if *kind == StepKind::Verify && earlier.contains(reference.as_str()) => {
                    return Err(invalid(format!(
                        "{}: revision_of must reference a read, replace, patch, or create step, not the verify step '{reference}'",
                        step.label()
                    )));
                }
                _ if !earlier.contains(reference.as_str()) => {
                    return Err(invalid(format!(
                        "{}: revision_of references the later step '{reference}'; references must name an earlier step",
                        step.label()
                    )));
                }
                _ => {}
            }
        }
        if let Some(id) = &step.id {
            earlier.insert(id.as_str());
        }
    }

    Ok(ValidatedSpec { steps: parsed })
}

/// One referenced step's credential tuple (section 3): the revision the step
/// observed or produced, the line span it returned or produced, and that
/// span's text. The successor proof is minted from this tuple only when a
/// later step consumes it, and the envelope never leaves the process.
struct RefMaterial {
    path: PathBuf,
    profile: FileProfile,
    observed: Option<(LineRange, String)>,
}

struct StepOutcome {
    summary: Map<String, Value>,
    material: Option<RefMaterial>,
    write_payload: Option<Map<String, Value>>,
}

fn base_summary(step: &BatchStep) -> Map<String, Value> {
    let mut summary = Map::new();
    if let Some(id) = &step.id {
        summary.insert("id".to_string(), json!(id));
    }
    summary.insert("kind".to_string(), json!(step.kind().as_str()));
    summary.insert("ok".to_string(), json!(true));
    summary
}

fn push_unique(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn record_file(
    files: &mut Vec<(String, String, bool)>,
    path: &Path,
    revision: &str,
    changed: bool,
) {
    let display = config::display_path(path);
    if let Some(entry) = files
        .iter_mut()
        .find(|(existing, _, _)| existing == &display)
    {
        entry.1 = revision.to_string();
        entry.2 = entry.2 || changed;
    } else {
        files.push((display, revision.to_string(), changed));
    }
}

/// The line span a read step returned, with that span's exact text. Mirrors
/// the typed read-token projection: the requested window for linear reads,
/// the matched span for finds, and only returned lines when truncated.
fn observed_span(payload: &Map<String, Value>) -> Option<(LineRange, String)> {
    if let Some(lines) = payload.get("lines").and_then(Value::as_array) {
        if lines.is_empty() {
            return None;
        }
        let mut start = lines
            .first()
            .and_then(|entry| entry.get("number"))
            .and_then(Value::as_i64)?;
        let mut end = lines
            .last()
            .and_then(|entry| entry.get("number"))
            .and_then(Value::as_i64)?;
        let mut text: String = lines
            .iter()
            .filter_map(|entry| entry.get("text").and_then(Value::as_str))
            .collect();
        let selected = payload.get("selected");
        let span = (
            selected.and_then(|s| s.get("line")).and_then(Value::as_i64),
            selected
                .and_then(|s| s.get("end_line"))
                .and_then(Value::as_i64),
        );
        if let (Some(line), Some(end_line)) = span {
            start = line;
            end = end_line;
            text = lines
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.get("number").and_then(Value::as_i64),
                        Some(number) if number >= line && number <= end_line
                    )
                })
                .filter_map(|entry| entry.get("text").and_then(Value::as_str))
                .collect();
        }
        if text.is_empty() {
            return None;
        }
        return LineRange::new(start, end).ok().map(|scope| (scope, text));
    }
    let text = payload.get("text").and_then(Value::as_str)?;
    // Truncated full-file observations never mint authority (ADR-0060 E4.4).
    if payload.get("truncated").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let count = read::text_line_spans(text).len() as i64;
    if count == 0 {
        return None;
    }
    LineRange::new(1, count)
        .ok()
        .map(|scope| (scope, text.to_string()))
}

fn returned_line_count(payload: &Map<String, Value>) -> i64 {
    if let Some(lines) = payload.get("lines").and_then(Value::as_array) {
        return lines.len() as i64;
    }
    payload
        .get("text")
        .and_then(Value::as_str)
        .map(|text| read::text_line_spans(text).len() as i64)
        .unwrap_or(0)
}

/// Resolve a `revision_of` reference for a replace step: mint the referenced
/// step's successor proof in process and consume it through the existing
/// validation path, then bind the anchor inside the observed span through the
/// existing containment rule. Returns the anchor and its full-file occurrence.
fn authorize_replace_within_scope(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    refs: &HashMap<String, RefMaterial>,
    step: &BatchStep,
    reference: &str,
    old: &str,
) -> UeResult<(String, i64)> {
    let material = refs
        .get(reference)
        .ok_or_else(|| stale_reference(step, reference))?;
    let Some((scope, scoped_text)) = &material.observed else {
        return Err(stale_reference(step, reference));
    };
    // Existing successor-proof construction; the envelope stays in process.
    let proof = successor_proof::mint_successor_proof(
        &material.path,
        config_path,
        *scope,
        scoped_text,
        &material.profile,
    )?;
    // Existing successor-proof consumption: current revision must equal the
    // referenced revision, bound to the same path, policy, and observed bytes.
    let validated =
        successor_proof::validate_successor_proof_against_loaded(loaded, config_path, &proof)?;
    // Existing containment rule: the anchor must lie within the observed span.
    successor_proof::locate_old_inside_scope(&loaded.text, validated.prior_scope, old, None)
}

/// Resolve a `revision_of` reference for a patch step through the same
/// in-process proof construction and consumption, returning the validated
/// byte span every hunk must lie within.
fn authorize_patch_within_scope(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    refs: &HashMap<String, RefMaterial>,
    step: &BatchStep,
    reference: &str,
) -> UeResult<(usize, usize)> {
    let material = refs
        .get(reference)
        .ok_or_else(|| stale_reference(step, reference))?;
    let Some((scope, scoped_text)) = &material.observed else {
        return Err(stale_reference(step, reference));
    };
    let proof = successor_proof::mint_successor_proof(
        &material.path,
        config_path,
        *scope,
        scoped_text,
        &material.profile,
    )?;
    let validated =
        successor_proof::validate_successor_proof_against_loaded(loaded, config_path, &proof)?;
    Ok((validated.byte_start, validated.byte_end))
}

fn stale_reference(step: &BatchStep, reference: &str) -> UniEditError {
    UniEditError::new(
        "successor_proof_stale",
        format!(
            "{}: referenced step '{reference}' produced no observable line span; re-read to continue editing",
            step.label()
        ),
    )
}

fn finish_write(
    step: &BatchStep,
    file: &Path,
    payload: &Map<String, Value>,
    config_path: Option<&PathBuf>,
    files: &mut Vec<(String, String, bool)>,
    written: &mut Vec<String>,
    any_changed: &mut bool,
) -> UeResult<StepOutcome> {
    let material = register_write(file, payload, config_path, files, written, any_changed)?;
    let mut summary = base_summary(step);
    let span = payload
        .get("changed_range")
        .and_then(Value::as_object)
        .and_then(|range| {
            Some((
                range.get("line_start").and_then(Value::as_i64)?,
                range.get("line_end").and_then(Value::as_i64)?,
            ))
        });
    if let Some((start, end)) = span {
        summary.insert(
            "changed_span".to_string(),
            json!({"start": start, "end": end}),
        );
    }
    Ok(StepOutcome {
        summary,
        material,
        write_payload: Some(payload.clone()),
    })
}

/// Record a completed write: files-map revision, recovery list, and the
/// post-write reference material derived from the published changed_range.
fn register_write(
    file: &Path,
    payload: &Map<String, Value>,
    config_path: Option<&PathBuf>,
    files: &mut Vec<(String, String, bool)>,
    written: &mut Vec<String>,
    any_changed: &mut bool,
) -> UeResult<Option<RefMaterial>> {
    let changed = payload.get("changed").and_then(Value::as_bool) == Some(true);
    let revision = payload
        .get("after_sha256")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let observed = payload
        .get("changed_range")
        .and_then(Value::as_object)
        .and_then(|range| {
            let start = range.get("line_start")?.as_i64()?;
            let end = range.get("line_end")?.as_i64()?;
            let text = range.get("text")?.as_str()?;
            Some((LineRange::new(start, end).ok()?, text.to_string()))
        });
    if changed {
        *any_changed = true;
        record_file(files, file, &revision, true);
        push_unique(written, config::display_path(file));
        // The publication pipeline already reloaded and verified these bytes;
        // reload once more for the post-write profile that proof minting binds.
        let refreshed = profile::load_file(file, config_path)?;
        Ok(Some(RefMaterial {
            path: refreshed.path,
            profile: refreshed.profile,
            observed,
        }))
    } else {
        record_file(files, file, &revision, false);
        Ok(None)
    }
}

fn execute_step(
    step: &BatchStep,
    config_path: Option<&PathBuf>,
    refs: &mut HashMap<String, RefMaterial>,
    files: &mut Vec<(String, String, bool)>,
    written: &mut Vec<String>,
    any_changed: &mut bool,
) -> UeResult<StepOutcome> {
    match &step.body {
        StepBody::Read {
            file,
            lines,
            find,
            occurrence,
            context,
        } => {
            let read_args = ReadArgs {
                file: Some(config::display_path(file)),
                config: config_path.map(|path| config::display_path(path)),
                lines: lines.clone(),
                find: find.clone(),
                continuation: None,
                context: *context,
                occurrence: *occurrence,
                max_bytes: None,
                max_tokens: None,
                narrowing: FindNarrowing::default(),
                agent: true,
                json: false,
            };
            let output = read::read_output(read_args)?;
            let profile = output.outcome.profile.clone();
            let observed = observed_span(&output.outcome.payload);
            let line_count = returned_line_count(&output.outcome.payload);
            record_file(files, file, &profile.sha256, false);
            let mut summary = base_summary(step);
            summary.insert("lines".to_string(), json!(line_count));
            Ok(StepOutcome {
                summary,
                material: Some(RefMaterial {
                    path: file.clone(),
                    profile,
                    observed,
                }),
                write_payload: None,
            })
        }
        StepBody::Replace {
            file,
            old,
            new,
            auth,
        } => {
            let loaded = profile::load_file(file, config_path)?;
            let (bound_old, bound_new, occurrence) = match auth {
                WriteAuth::ExpectHash(hash) => {
                    candidate::check_expected_hash_for(&loaded, Some(&json!(hash)), true, file)?;
                    (old.clone(), new.clone(), None)
                }
                WriteAuth::RevisionOf(reference) => {
                    let (bound, occurrence) = authorize_replace_within_scope(
                        &loaded,
                        config_path,
                        refs,
                        step,
                        reference,
                        old,
                    )?;
                    (bound, new.clone(), Some(occurrence))
                }
            };
            let mut edit = Map::new();
            edit.insert("type".to_string(), json!("replace"));
            edit.insert("old".to_string(), json!(bound_old));
            edit.insert("new".to_string(), json!(bound_new));
            if let Some(occurrence) = occurrence {
                edit.insert("occurrence".to_string(), json!(occurrence));
            }
            let transformed = structured_edit::prepare_structured_apply_text(&loaded, &[edit])?;
            let mut prepared = candidate::prepare_text_candidate(
                loaded,
                transformed.text,
                1,
                transformed.match_count,
                transformed.last_active_old,
            )?;
            if let Some(occurrence) = occurrence {
                prepared.active_occurrence = occurrence as usize;
            }
            let payload = publication::publish_prepared_optionally_budgeted(&prepared, None)?;
            finish_write(
                step,
                file,
                &payload,
                config_path,
                files,
                written,
                any_changed,
            )
        }
        StepBody::Patch { file, diff, auth } => {
            let loaded = profile::load_file(file, config_path)?;
            let scope_limit = match auth {
                WriteAuth::ExpectHash(hash) => {
                    candidate::check_expected_hash_for(&loaded, Some(&json!(hash)), true, file)?;
                    None
                }
                WriteAuth::RevisionOf(reference) => {
                    let (start, end) =
                        authorize_patch_within_scope(&loaded, config_path, refs, step, reference)?;
                    Some((start, end))
                }
            };
            candidate::ensure_write_safe(&loaded)?;
            let patch = unified_diff::parse_unified_diff(diff)?;
            let (newline_mode, target_newline) = verify::parse_newline_policy(
                &loaded.rule.newline,
                &loaded.profile.dominant_newline,
            )?;
            // Review issue 2: the hunk compiler runs for EVERY authorization
            // form. The compiled spans feed both the containment check below
            // and the candidate's edit_spans, so publication attaches
            // successor fields (changed_range plus proof material) exactly
            // the way the transactional apply path does for patch edits.
            let hunk_spans =
                unified_diff::compile_hunk_spans(&loaded.text, &patch, &target_newline)?;
            if let Some((scope_start, scope_end)) = scope_limit {
                for span in &hunk_spans {
                    if span.byte_start < scope_start || span.byte_end > scope_end {
                        return Err(UniEditError::new(
                            "successor_proof_out_of_scope",
                            format!(
                                "{}: patch hunk lies outside the referenced scope; re-read first",
                                step.label()
                            ),
                        ));
                    }
                }
            }
            // Snapshot-span evidence must be resolved before `loaded` moves
            // into the candidate; hunk spans are whole lines matched exactly,
            // mirroring the transactional patch arm. A ZERO-WIDTH pure
            // insert has no old-line observation: line_range_for_byte_span
            // would map the caret onto the ADJACENT old line and hand the
            // credential authority over bytes that were never read (review
            // recheck issue 1). Inserts carry only their produced region.
            let span_evidence: Vec<(usize, usize, usize, Option<LineRange>)> = hunk_spans
                .iter()
                .map(|span| {
                    let prior_scope: Option<LineRange> = if span.byte_start != span.byte_end {
                        successor_proof::line_range_for_byte_span(
                            &loaded.text,
                            span.byte_start,
                            span.byte_end,
                        )
                        .ok()
                    } else {
                        None
                    };
                    (
                        span.byte_start,
                        span.byte_end,
                        span.new_text.len(),
                        prior_scope,
                    )
                })
                .collect();
            let application =
                unified_diff::apply_unified_patch(&loaded.text, &patch, &target_newline)?;
            if application.text == loaded.text {
                return Err(UniEditError::new(
                    "patch_no_change",
                    "patch produces no content change",
                ));
            }
            let updated_text = if newline_mode == "migrate" {
                structured_edit::normalize_newlines(&application.text, &target_newline)?
            } else {
                application.text.clone()
            };
            let mut prepared = candidate::prepare_text_candidate(
                loaded,
                updated_text,
                1,
                application.hunk_count,
                String::new(),
            )?;
            prepared.edit_spans = span_evidence
                .into_iter()
                .map(
                    |(old_start, old_end, new_len, prior_scope)| candidate::EditSpan {
                        old_start,
                        old_end,
                        new_len,
                        // Only digest-verified old-line scopes count as
                        // observed; zero-width inserts carry None and stay
                        // unobserved (review recheck issue 1).
                        scope_observed: prior_scope.is_some(),
                        prior_scope,
                    },
                )
                .collect();
            let payload = publication::publish_prepared_optionally_budgeted(&prepared, None)?;
            finish_write(
                step,
                file,
                &payload,
                config_path,
                files,
                written,
                any_changed,
            )
        }
        StepBody::Create {
            file,
            content,
            encoding,
            newline,
        } => {
            let (loaded_config, rule) = profile::resolve_config_rule(file, config_path)?;
            creation::ensure_target_absent(file)?;
            if content.starts_with('\u{feff}') {
                return Err(UniEditError::new(
                    "input_bom_not_allowed",
                    "create content must not start with a BOM; output BOM is controlled by encoding policy",
                ));
            }
            let selected_encoding = resolve_create_encoding(&rule.encoding, encoding.as_deref())?;
            let selected_newline = resolve_create_newline(&rule.newline, newline.as_deref())?;
            let output_text = match &selected_newline {
                Some(style) => structured_edit::normalize_newlines(content, style)?,
                None => content.clone(),
            };
            let (output_encoding, output_bom) = create_encoding_parts(&selected_encoding);
            let output_bytes = verify::encode_text(&output_text, output_encoding, output_bom)?;
            let candidate_loaded =
                profile::load_raw_file(file.clone(), output_bytes.clone(), loaded_config, rule)?;
            semantic_diff::ensure_semantic_text_safe(&candidate_loaded)?;
            let mut issues = verify::verification_issues(&candidate_loaded)?;
            if candidate_loaded.text != output_text {
                issues.insert(0, "candidate encode/decode changed text".to_string());
            }
            if !issues.is_empty() {
                return Err(UniEditError::new(
                    "candidate_verification_failed",
                    format!("candidate verification failed: {}", issues.join("; ")),
                ));
            }
            let refreshed = creation::create_exclusive_verified(file, &output_bytes, |snapshot| {
                publication::assert_configuration_unchanged(&candidate_loaded)?;
                let mut reloaded = profile::load_raw_file(
                    file.clone(),
                    snapshot.raw.clone(),
                    candidate_loaded.config.clone(),
                    candidate_loaded.rule.clone(),
                )?;
                reloaded.metadata = Some(snapshot.metadata.clone());
                let verification = verify::verify_loaded(&reloaded)?;
                if verification.get("ok").and_then(Value::as_bool) != Some(true) {
                    return Err(UniEditError::new(
                        "post_write_verification_failed",
                        format!("post-create verification failed for {}", file.display()),
                    ));
                }
                Ok(reloaded)
            })?;
            let revision = refreshed.profile.sha256.clone();
            let line_count = read::text_line_spans(&refreshed.text).len() as i64;
            let observed = if line_count > 0 {
                LineRange::new(1, line_count)
                    .ok()
                    .map(|scope| (scope, refreshed.text.clone()))
            } else {
                None
            };
            *any_changed = true;
            record_file(files, file, &revision, true);
            push_unique(written, config::display_path(file));
            let mut summary = base_summary(step);
            if line_count > 0 {
                summary.insert(
                    "changed_span".to_string(),
                    json!({"start": 1, "end": line_count}),
                );
            }
            Ok(StepOutcome {
                summary,
                material: Some(RefMaterial {
                    path: file.clone(),
                    profile: refreshed.profile,
                    observed,
                }),
                write_payload: None,
            })
        }
        StepBody::Verify { file } => {
            let loaded = profile::load_file(file, config_path)?;
            let verification = verify::verify_loaded(&loaded)?;
            record_file(files, file, &loaded.profile.sha256, false);
            if verification.get("ok").and_then(Value::as_bool) != Some(true) {
                return Err(UniEditError::new(
                    "batch_verification_failed",
                    format!(
                        "post-write verification failed for {}",
                        config::display_path(file)
                    ),
                ));
            }
            Ok(StepOutcome {
                summary: base_summary(step),
                material: None,
                write_payload: None,
            })
        }
    }
}

/// Create-encoding policy glue, mirroring the create CLI's resolution on top
/// of the same core primitives (no file-byte logic).
fn resolve_create_encoding(configured_rule: &str, requested: Option<&str>) -> UeResult<String> {
    let configured = profile::normalize_encoding_name(configured_rule)?;
    let requested = requested
        .map(profile::normalize_encoding_name)
        .transpose()?;
    if requested.as_deref() == Some("auto") {
        return Err(invalid("create encoding cannot be auto"));
    }
    if configured != "auto" {
        if let Some(requested) = &requested
            && requested != &configured
        {
            return Err(UniEditError::new(
                "policy_conflict",
                format!("create encoding {requested} conflicts with configured {configured}"),
            ));
        }
        return Ok(configured);
    }
    Ok(requested.unwrap_or_else(|| "utf-8".to_string()))
}

fn resolve_create_newline(
    configured_rule: &str,
    requested: Option<&str>,
) -> UeResult<Option<String>> {
    if let Some(requested) = requested
        && !matches!(requested, "lf" | "crlf" | "cr")
    {
        return Err(invalid(format!(
            "create newline: invalid choice: '{requested}' (choose from 'lf', 'crlf', 'cr')"
        )));
    }
    if configured_rule == "preserve" {
        return Ok(requested.map(str::to_string));
    }
    let (_, configured) = verify::parse_newline_policy(configured_rule, "none")?;
    if let Some(requested) = requested
        && requested != configured
    {
        return Err(UniEditError::new(
            "policy_conflict",
            format!("create newline {requested} conflicts with configured {configured}"),
        ));
    }
    Ok(Some(configured.to_string()))
}

fn create_encoding_parts(encoding: &str) -> (&str, &str) {
    if encoding == "utf-8-sig" {
        ("utf-8", "utf-8")
    } else {
        (encoding, "none")
    }
}

/// Preflight the worst-case success envelope against the frozen typed result
/// budget BEFORE any step executes (section 4.4), the way apply preflights
/// write results: every step summary at its maximum shape, one final revision
/// per named file, and the largest possible minted proof.
/// The worst-case SUCCESS payload this executor can produce for `spec`:
/// every step summary at its maximum shape, one final revision per touched
/// file (each value echoing its resolved_path the way the typed surface
/// does), and the largest possible minted proof. The typed surface wraps
/// this template in the exact JSON-RPC envelope it returns and rejects
/// BEFORE any step executes when that final shape would exceed the budget
/// (review issue 1); the coarse payload check below stays as an inner
/// guard.
pub fn worst_case_payload(spec: &ValidatedSpec, mint_proof: bool) -> Map<String, Value> {
    let mut template = Map::new();
    template.insert("ok".to_string(), json!(true));
    template.insert("changed".to_string(), json!(true));
    let mut steps = Vec::with_capacity(spec.steps.len());
    for step in &spec.steps {
        let mut entry = Map::new();
        if let Some(id) = &step.id {
            entry.insert("id".to_string(), json!(id));
        }
        entry.insert("kind".to_string(), json!(step.kind().as_str()));
        entry.insert("ok".to_string(), json!(true));
        match step.kind() {
            StepKind::Read => {
                entry.insert("lines".to_string(), json!(999_999_999i64));
            }
            StepKind::Replace | StepKind::Patch | StepKind::Create => {
                entry.insert(
                    "changed_span".to_string(),
                    json!({"start": 999_999_999i64, "end": 999_999_999i64}),
                );
            }
            StepKind::Verify => {}
        }
        steps.push(Value::Object(entry));
    }
    template.insert("steps".to_string(), Value::Array(steps));
    let mut files = Map::new();
    let mut seen: HashSet<String> = HashSet::new();
    for step in &spec.steps {
        let display = config::display_path(step.file());
        if seen.insert(display.clone()) {
            files.insert(
                display.clone(),
                json!({"revision": "f".repeat(64), "changed": true,
                       "resolved_path": display}),
            );
        }
    }
    template.insert("files".to_string(), Value::Object(files));
    let has_write = spec
        .steps
        .iter()
        .any(|step| matches!(step.kind(), StepKind::Replace | StepKind::Patch));
    if mint_proof && has_write {
        template.insert(
            "successor_proof".to_string(),
            json!("p".repeat(successor_proof::MAX_SUCCESSOR_PROOF_BYTES)),
        );
    }
    template
}

/// Slack added to the serialized payload when budgeting: the one-line
/// content summary and the JSON-RPC wrapper around the structured payload.
const ENVELOPE_WRAPPER_SLACK: usize = 512;

/// Failure messages are clamped to this many bytes so any runtime error
/// envelope stays bounded and never displaces the recovery fields (review
/// recheck issue 3).
const MAX_FAILURE_MESSAGE_BYTES: usize = 512;

fn preflight_envelope_budget(spec: &ValidatedSpec, mint_proof: bool) -> UeResult<()> {
    let template = worst_case_payload(spec, mint_proof);
    // Serialize exactly as the response channel will instead of the legacy
    // escape-doubling estimator: the typed layer's mode-aware preflight
    // already covers the legacy full-copy shape, so this inner guard must
    // match the DEFAULT mode's single-copy response or legal long-path
    // batches get rejected here before the mode-aware check can accept
    // them (review recheck issue 2). The slack covers the one-line
    // content summary and the JSON-RPC wrapper.
    let payload_bytes =
        crate::jsonu::compact_json_line(&Value::Object(template)).len() + ENVELOPE_WRAPPER_SLACK;
    if payload_bytes > publication::TYPED_RESULT_BUDGET_BYTES {
        return Err(UniEditError::new(
            "response_too_large",
            format!(
                "batch envelope would serialize to about {payload_bytes} bytes, exceeding the frozen {}-byte typed result budget; nothing was executed. Reduce the number of steps or use shorter target paths and retry.",
                publication::TYPED_RESULT_BUDGET_BYTES
            ),
        ));
    }
    Ok(())
}

fn failure_envelope(
    error: &UniEditError,
    completed_steps: &[String],
    recovery_required: &[String],
) -> Value {
    let mut recovery: Vec<String> = recovery_required.to_vec();
    // A write that committed but could not be verified keeps its recovery
    // path visible (the existing committed_unverified detail).
    for (key, value) in &error.details {
        if key == "recovery_required"
            && let Some(paths) = value.as_array()
        {
            for path in paths {
                if let Some(text) = path.as_str() {
                    push_unique(&mut recovery, text.to_string());
                }
            }
        }
    }
    // `recovery_required` lists every path a write left on disk, so it alone
    // decides whether anything committed.
    let (status, next_action) = if recovery.is_empty() {
        ("not_committed", NOT_COMMITTED_NEXT_ACTION)
    } else {
        ("partial_commit", PARTIAL_NEXT_ACTION)
    };
    json!({
        "ok": false,
        "status": status,
        "error": error.code,
        // Runtime error messages can echo attacker-sized inputs; clamp so
        // the envelope stays bounded and the recovery fields below always
        // survive (review recheck issue 3).
        "message": clamp_message(&error.message),
        "completed_steps": completed_steps,
        "recovery_required": recovery,
        "next_action": next_action,
    })
}

/// Clamp an error message to `MAX_FAILURE_MESSAGE_BYTES` on a char boundary,
/// reporting how many bytes were elided.
fn clamp_message(message: &str) -> String {
    if message.len() <= MAX_FAILURE_MESSAGE_BYTES {
        return message.to_string();
    }
    let mut end = MAX_FAILURE_MESSAGE_BYTES;
    while end > 0 && !message.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…[{} bytes elided]", &message[..end], message.len() - end)
}

/// Execute a validated spec: strict order, first failing step aborts the
/// remainder, completed writes stay written (per-path atomicity). Returns the
/// section-5 envelope and the process exit code.
pub fn execute(
    spec: &ValidatedSpec,
    config_path: Option<&PathBuf>,
    mint_proof: bool,
) -> UeResult<(Value, u8)> {
    preflight_envelope_budget(spec, mint_proof)?;

    let mut refs: HashMap<String, RefMaterial> = HashMap::new();
    let mut completed_steps: Vec<String> = Vec::new();
    let mut files: Vec<(String, String, bool)> = Vec::new();
    let mut written: Vec<String> = Vec::new();
    let mut summaries: Vec<Value> = Vec::new();
    let mut last_write: Option<Map<String, Value>> = None;
    let mut any_changed = false;

    for step in &spec.steps {
        let outcome = match execute_step(
            step,
            config_path,
            &mut refs,
            &mut files,
            &mut written,
            &mut any_changed,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                return Ok((failure_envelope(&error, &completed_steps, &written), 1));
            }
        };
        if let Some(id) = &step.id {
            completed_steps.push(id.clone());
        }
        if let (Some(id), Some(material)) = (&step.id, outcome.material) {
            refs.insert(id.clone(), material);
        }
        summaries.push(Value::Object(outcome.summary));
        if outcome.write_payload.is_some() {
            last_write = outcome.write_payload;
        }
    }

    let mut envelope = Map::new();
    envelope.insert("ok".to_string(), json!(true));
    envelope.insert("changed".to_string(), json!(any_changed));
    envelope.insert("steps".to_string(), Value::Array(summaries));
    let mut files_map = Map::new();
    for (path, revision, changed) in &files {
        files_map.insert(
            path.clone(),
            json!({"revision": revision, "changed": changed}),
        );
    }
    envelope.insert("files".to_string(), Value::Object(files_map));
    // mint_proof surfaces the last replace/patch write's existing emission:
    // either one successor proof or its explicit omission reason.
    if mint_proof && let Some(payload) = &last_write {
        for key in ["successor_proof", "successor_proof_omitted"] {
            if let Some(value) = payload.get(key) {
                envelope.insert(key.to_string(), value.clone());
            }
        }
    }
    Ok((Value::Object(envelope), 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_workspace(label: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-batch-{label}-{serial}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        path
    }

    fn write_steps(steps: Value) -> UeResult<ValidatedSpec> {
        validate_steps(&steps)
    }

    fn invalid_code(steps: Value) -> String {
        write_steps(steps).unwrap_err().code
    }

    /// An absolute path on the host platform: a hardcoded "C:/t.txt" is a
    /// relative path on Unix, which made these rules tests fail for the
    /// wrong reason in Unix CI (whole-code review round, issue 3).
    fn platform_abs(name: &str) -> String {
        if cfg!(windows) {
            format!("C:/{name}")
        } else {
            format!("/{name}")
        }
    }

    #[test]
    fn relative_and_empty_files_are_invalid_arguments() {
        // Rule 1: file must be absolute.
        assert_eq!(
            invalid_code(json!([{"read": {"file": "relative.txt"}}])),
            "invalid_arguments"
        );
        assert_eq!(
            invalid_code(json!([{"verify": {"file": ""}}])),
            "invalid_arguments"
        );
    }

    #[test]
    fn id_rules_reject_bad_empty_long_and_duplicate_ids() {
        // Rule 2.
        for id in ["", "has-dash", "has space", &"x".repeat(33)] {
            assert_eq!(
                invalid_code(json!([{"id": id, "verify": {"file": platform_abs("t.txt")}}])),
                "invalid_arguments",
                "id {id:?} must be rejected"
            );
        }
        assert_eq!(
            invalid_code(json!([
                {"id": "a", "verify": {"file": platform_abs("t.txt")}},
                {"id": "a", "verify": {"file": platform_abs("t.txt")}},
            ])),
            "invalid_arguments"
        );
        assert_eq!(
            invalid_code(json!([{"id": 7, "verify": {"file": platform_abs("t.txt")}}])),
            "invalid_arguments"
        );
        // A valid 32-char id parses.
        let id32 = "a".repeat(32);
        let spec = write_steps(json!([
            {"id": id32, "verify": {"file": platform_abs("t.txt")}}
        ]))
        .unwrap();
        assert_eq!(spec.steps.len(), 1);
    }

    #[test]
    fn write_authorization_rules_are_enforced() {
        // Rule 3: exactly one authorization; earlier read/replace/patch/create only.
        let file = platform_abs("t.txt");
        assert_eq!(
            invalid_code(json!([
                {"read": {"file": file, "lines": "1-1"}},
                {"replace": {"file": file, "old": "a", "new": "b",
                 "revision_of": "r1", "expect_hash": "0".repeat(64)}},
            ])),
            "invalid_arguments"
        );
        assert_eq!(
            invalid_code(json!([
                {"replace": {"file": file, "old": "a", "new": "b"}},
            ])),
            "invalid_arguments"
        );
        assert_eq!(
            invalid_code(json!([
                {"replace": {"file": file, "old": "a", "new": "b", "revision_of": "ghost"}},
            ])),
            "invalid_arguments"
        );
        // Forward reference.
        assert_eq!(
            invalid_code(json!([
                {"id": "w1", "replace": {"file": file, "old": "a", "new": "b", "revision_of": "r1"}},
                {"id": "r1", "read": {"file": file, "lines": "1-1"}},
            ])),
            "invalid_arguments"
        );
        // Verify steps authorize nothing.
        assert_eq!(
            invalid_code(json!([
                {"id": "v1", "verify": {"file": file}},
                {"replace": {"file": file, "old": "a", "new": "b", "revision_of": "v1"}},
            ])),
            "invalid_arguments"
        );
        // Rule 3 fixes the expect_hash form as "<64 hex>"; a malformed
        // hash is a spec violation rejected before any step executes.
        assert_eq!(
            invalid_code(json!([
                {"replace": {"file": file, "old": "a", "new": "b", "expect_hash": "abc"}},
            ])),
            "invalid_arguments"
        );
        // A valid backward reference to a replace step parses.
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": file, "lines": "1-1"}},
            {"id": "w1", "replace": {"file": file, "old": "a", "new": "b", "revision_of": "r1"}},
            {"patch": {"file": file, "diff": "@@ -1 +1 @@\n-b\n+c\n", "revision_of": "w1"}},
        ]))
        .unwrap();
        assert_eq!(spec.steps.len(), 3);
    }

    #[test]
    fn step_cap_boundary_sixteen_ok_seventeen_rejected() {
        // Rule 5.
        let one = || json!({"verify": {"file": platform_abs("t.txt")}});
        let sixteen: Vec<Value> = (0..MAX_BATCH_STEPS).map(|_| one()).collect();
        assert!(write_steps(Value::Array(sixteen)).is_ok());
        let seventeen: Vec<Value> = (0..MAX_BATCH_STEPS + 1).map(|_| one()).collect();
        assert_eq!(invalid_code(Value::Array(seventeen)), "invalid_arguments");
        assert_eq!(invalid_code(json!([])), "invalid_arguments");
    }

    #[test]
    fn unknown_keys_and_shapes_fail_closed() {
        // Rule 6 plus the exactly-one-verb-key shape.
        assert_eq!(
            invalid_code(
                json!([{"read": {"file": platform_abs("t.txt"), "lines": "1-1", "bogus": 1}}])
            ),
            "invalid_arguments"
        );
        assert_eq!(
            invalid_code(
                json!([{"read": {"file": platform_abs("t.txt")}, "replace": {"file": platform_abs("t.txt"), "old": "a", "new": "b", "expect_hash": "0"}}])
            ),
            "invalid_arguments"
        );
        assert_eq!(invalid_code(json!([{"id": "x"}])), "invalid_arguments");
        assert_eq!(invalid_code(json!("not-an-array")), "invalid_arguments");
        assert_eq!(
            invalid_code(
                json!([{"replace": {"file": platform_abs("t.txt"), "old": "a", "new": 2, "expect_hash": "0"}}])
            ),
            "invalid_arguments"
        );
        // A minimal single-step spec parses (lower boundary).
        assert!(write_steps(json!([{"verify": {"file": platform_abs("t.txt")}}])).is_ok());
    }

    #[test]
    fn reference_tuples_bind_observed_spans_and_reject_out_of_scope_anchors() {
        let root = temp_workspace("tuples");
        let path = root.join("a.txt");
        fs::write(&path, "alpha\nbeta\ngamma\n").unwrap();

        // A replace anchored inside the referenced read span succeeds.
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": path.to_string_lossy(), "lines": "2-2"}},
            {"id": "w1", "replace": {"file": path.to_string_lossy(),
             "old": "beta\n", "new": "BETA\n", "revision_of": "r1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0);
        assert_eq!(envelope["ok"], json!(true));
        assert_eq!(envelope["changed"], json!(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nBETA\ngamma\n");

        // The same observed tuple rejects an anchor that exists outside it.
        fs::write(&path, "alpha\nbeta\ngamma\n").unwrap();
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": path.to_string_lossy(), "lines": "2-2"}},
            {"id": "w1", "replace": {"file": path.to_string_lossy(),
             "old": "gamma\n", "new": "GAMMA\n", "revision_of": "r1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 1);
        assert_eq!(envelope["ok"], json!(false));
        assert_eq!(envelope["error"], json!("successor_proof_out_of_scope"));
        assert_eq!(envelope["completed_steps"], json!(["r1"]));
        // Nothing was written before the failing step, so recovery is empty.
        assert_eq!(envelope["recovery_required"], json!([]));
        assert_eq!(envelope["status"], json!("not_committed"));
        assert!(
            envelope["next_action"]
                .as_str()
                .unwrap()
                .contains("no file was changed")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "alpha\nbeta\ngamma\n");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn chained_write_reference_binds_the_produced_span() {
        let root = temp_workspace("chain");
        let path = root.join("a.txt");
        fs::write(&path, "keep\nfirst\nlast\n").unwrap();
        let target = path.to_string_lossy().to_string();
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target, "lines": "2-3"}},
            {"id": "w1", "replace": {"file": target, "old": "first\n", "new": "1st\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target, "old": "1st\n", "new": "FIRST\n", "revision_of": "w1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        let steps = envelope["steps"].as_array().unwrap();
        assert_eq!(steps[1]["changed_span"], json!({"start": 2, "end": 2}));
        assert_eq!(steps[2]["changed_span"], json!({"start": 2, "end": 2}));
        // No revision ever appears in a step summary.
        for entry in steps {
            assert!(entry.get("revision").is_none());
            assert!(entry.get("successor_proof").is_none());
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep\nFIRST\nlast\n");
        // The files map carries the final revision only.
        let files = envelope["files"].as_object().unwrap();
        assert_eq!(files.len(), 1);
        let entry = files.values().next().unwrap();
        assert_eq!(entry["changed"], json!(true));
        let final_revision = entry["revision"].as_str().unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        assert_eq!(final_revision, loaded.profile.sha256);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_then_reference_and_mint_proof_surface() {
        let root = temp_workspace("create");
        let path = root.join("new.txt");
        let target = path.to_string_lossy().to_string();
        let spec = write_steps(json!([
            {"id": "c1", "create": {"file": target, "content": "one\ntwo\n"}},
            {"id": "w1", "replace": {"file": target, "old": "two\n", "new": "TWO\n", "revision_of": "c1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, true).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\nTWO\n");
        assert_eq!(envelope["steps"][0]["kind"], json!("create"));
        assert_eq!(
            envelope["steps"][0]["changed_span"],
            json!({"start": 1, "end": 2})
        );
        // mint_proof: the last write's line-aligned proof is surfaced.
        assert!(envelope["successor_proof"].as_str().is_some());
        // The create step itself was not the last write: no proof from it.
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn expect_hash_writes_still_work_inside_a_batch() {
        let root = temp_workspace("hash");
        let path = root.join("a.txt");
        fs::write(&path, "one\n").unwrap();
        let revision = profile::load_file(&path, None).unwrap().profile.sha256;
        let target = path.to_string_lossy().to_string();
        let spec = write_steps(json!([
            {"id": "w1", "replace": {"file": target, "old": "one\n", "new": "uno\n", "expect_hash": revision}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "uno\n");
        assert_eq!(
            envelope["steps"][0]["changed_span"],
            json!({"start": 1, "end": 1})
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_rejects_an_existing_target_with_existing_semantics() {
        // Section 2 rule 4: existing create semantics. The create step
        // refuses an existing target (`path_exists`), the batch aborts
        // with nothing completed, and the target bytes stay untouched.
        let root = temp_workspace("create-exists");
        let path = root.join("a.txt");
        fs::write(&path, "already here\n").unwrap();
        let target = path.to_string_lossy().to_string();
        let spec = write_steps(json!([
            {"id": "c1", "create": {"file": target, "content": "new bytes\n"}},
            {"id": "v1", "verify": {"file": target}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 1);
        assert_eq!(envelope["ok"], json!(false));
        assert_eq!(envelope["error"], json!("path_exists"));
        assert_eq!(envelope["completed_steps"], json!([]));
        assert_eq!(envelope["status"], json!("not_committed"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "already here\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stop_after_a_committed_write_reports_partial_commit() {
        let root = temp_workspace("partial");
        let path = root.join("a.txt");
        fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let target = path.to_string_lossy().to_string();
        // w2's anchor exists but lies outside w1's produced span.
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target, "lines": "2-3"}},
            {"id": "w1", "replace": {"file": target, "old": "two\n", "new": "TWO\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target, "old": "one\n", "new": "ONE\n", "revision_of": "w1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 1);
        assert_eq!(envelope["error"], json!("successor_proof_out_of_scope"));
        assert_eq!(envelope["status"], json!("partial_commit"));
        assert_eq!(envelope["completed_steps"], json!(["r1", "w1"]));
        assert_eq!(envelope["recovery_required"].as_array().unwrap().len(), 1);
        assert!(
            envelope["next_action"]
                .as_str()
                .unwrap()
                .contains("atomic per path")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\nTWO\nthree\n");
        let _ = fs::remove_dir_all(&root);
    }
}
