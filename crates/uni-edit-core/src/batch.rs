//! Declarative batch editing core (A83, ADR-0068; execution model amended
//! by A86, ADR-0072).
//!
//! `uni_edit_batch` runs an ordered step list (read / replace / patch /
//! create / verify) server-side in two phases. PLAN: every step executes in
//! order against an in-memory state of each file it touches, through the
//! existing matching, patch, candidate-preflight, and verification code.
//! COMMIT: only when the whole plan succeeded is each changed file published
//! once through the unchanged publication pipeline, so a file is never left
//! half-edited by a failing later step.
//!
//! `revision_of` threads the batch's own state of a file: it names an
//! earlier step on the same file and carries no line-range restriction.
//! `expect_hash` remains available on every write step and must equal the
//! file's current (in-memory) revision. Both forms grant the same authority;
//! exact unique anchors and zero-fuzz hunks remain the guard against editing
//! the wrong place.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::candidate::{self, PreparedCandidate};
use crate::config;
use crate::creation;
use crate::narrowing::FindNarrowing;
use crate::profile::{self, LoadedFile};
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

/// Failure wording when publication stopped between two files (ADR-0072):
/// every file is published atomically, so a listed path holds the batch's
/// complete result for that file and an unlisted path is untouched.
const PARTIAL_NEXT_ACTION: &str = "Publication stopped between files: each recovery_required path was written completely and every other file is unchanged. Re-read the listed paths, then rerun only the steps for the files that were not written; the operation is atomic per path, not across paths.";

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
        /// Explicit 1-based occurrence when the anchor repeats in the file.
        occurrence: Option<i64>,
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
                &[
                    "file",
                    "old",
                    "new",
                    "occurrence",
                    "revision_of",
                    "expect_hash",
                ],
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
                occurrence: match optional_int_field(object, "occurrence", label)? {
                    Some(value) if value < 1 => {
                        return Err(invalid(format!(
                            "{label}: occurrence must be a 1-based positive integer"
                        )));
                    }
                    other => other,
                },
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
    // A91 (ADR-0075): name the accepted fields so a wrong guess such as
    // `patch` for `diff` or `old_string` for `old` corrects itself.
    Err(invalid(format!(
        "{label}: unknown field(s) in step: {}; allowed fields: {}",
        unknown
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", "),
        allowed.join(", ")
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
            // A91 (ADR-0075): show the shape and what was found; the usual
            // mistake is a flat step with the fields beside the verb.
            let found: Vec<String> = verbs
                .iter()
                .take(8)
                .map(|key| format!("'{}'", key.chars().take(24).collect::<String>()))
                .collect();
            return Err(invalid(format!(
                "{label}: a step is exactly one verb key (read, replace, patch, create, verify) holding its fields, plus an optional id, for example {{\"id\":\"r1\",\"read\":{{\"file\":\"...\",\"lines\":\"10-40\"}}}}; found {} key(s): {}",
                verbs.len(),
                found.join(", ")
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
        let nested = object.get(verb).and_then(Value::as_object).ok_or_else(|| {
            invalid(format!(
                "{label}: the '{}' step must be a JSON object holding its fields",
                verb.chars().take(24).collect::<String>()
            ))
        })?;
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
            // ADR-0072: a reference threads one file's state, so it must
            // name a step on the same file. Paths are known statically, so
            // this fails before anything is planned or written.
            let same_file = parsed.iter().any(|candidate| {
                candidate.id.as_deref() == Some(reference.as_str())
                    && candidate.file() == step.file()
            });
            if !same_file {
                return Err(invalid(format!(
                    "{}: revision_of references step '{reference}', which targets a different file; reference a step on the same file or use expect_hash",
                    step.label()
                )));
            }
        }
        if let Some(id) = &step.id {
            earlier.insert(id.as_str());
        }
    }

    Ok(ValidatedSpec { steps: parsed })
}

/// What an earlier step established for later `revision_of` references
/// (ADR-0072): the file it touched and, for read steps, the line window it
/// selected together with the state generation that window belongs to.
/// A reference threads the batch's own in-memory state of that file; the
/// window never restricts an edit, it only disambiguates an anchor that
/// repeats elsewhere in the file.
struct StepRef {
    path: String,
    window: Option<(LineRange, u64)>,
}

/// One file's evolving state while the batch is planned. After the first
/// load nothing here touches the disk: every step reads and transforms
/// `state`, and the commit phase publishes it once (ADR-0072).
struct FilePlan {
    path: PathBuf,
    display: String,
    /// On-disk snapshot at first touch; `None` when the batch creates the file.
    base: Option<LoadedFile>,
    /// In-memory state after every planned step so far.
    state: LoadedFile,
    /// Count of content-changing steps planned against this file.
    generation: u64,
    /// Ids of the steps that targeted this file, in order.
    step_ids: Vec<String>,
}

struct Planner<'a> {
    config_path: Option<&'a PathBuf>,
    plans: Vec<FilePlan>,
    refs: HashMap<String, StepRef>,
    /// Successor fields of the last planned replace/patch step (mint_proof).
    last_write: Option<Map<String, Value>>,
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

/// The line window a read step selected: first to last returned line. A
/// find read includes its context lines; a full-file read covers every line.
fn selected_window(payload: &Map<String, Value>) -> Option<LineRange> {
    if let Some(lines) = payload.get("lines").and_then(Value::as_array) {
        let start = lines
            .first()
            .and_then(|entry| entry.get("number"))
            .and_then(Value::as_i64)?;
        let end = lines
            .last()
            .and_then(|entry| entry.get("number"))
            .and_then(Value::as_i64)?;
        return LineRange::new(start, end).ok();
    }
    let text = payload.get("text").and_then(Value::as_str)?;
    let count = read::text_line_spans(text).len() as i64;
    if count == 0 {
        return None;
    }
    LineRange::new(1, count).ok()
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

/// Byte positions of every match of `old` in `text`: the exact literal
/// first, then its newline-normalized form, mirroring the structured
/// replace matcher so both paths agree on what an anchor matches.
fn anchor_positions(text: &str, old: &str, target_newline: &str) -> UeResult<Vec<usize>> {
    if old.is_empty() {
        return Ok(Vec::new());
    }
    let exact: Vec<usize> = text.match_indices(old).map(|(index, _)| index).collect();
    if !exact.is_empty() {
        return Ok(exact);
    }
    let normalized = structured_edit::normalize_newlines(old, target_newline)?;
    Ok(text
        .match_indices(normalized.as_str())
        .map(|(index, _)| index)
        .collect())
}

impl<'a> Planner<'a> {
    fn new(config_path: Option<&'a PathBuf>) -> Self {
        Planner {
            config_path,
            plans: Vec::new(),
            refs: HashMap::new(),
            last_write: None,
        }
    }

    fn find_plan(&self, file: &Path) -> Option<usize> {
        let display = config::display_path(file);
        self.plans.iter().position(|plan| plan.display == display)
    }

    /// The plan for `file`, loading the on-disk snapshot on first touch.
    fn plan_index(&mut self, file: &Path) -> UeResult<usize> {
        if let Some(index) = self.find_plan(file) {
            return Ok(index);
        }
        let loaded = profile::load_file(file, self.config_path)?;
        self.plans.push(FilePlan {
            path: file.to_path_buf(),
            display: config::display_path(file),
            base: Some(loaded.clone()),
            state: loaded,
            generation: 0,
            step_ids: Vec::new(),
        });
        Ok(self.plans.len() - 1)
    }

    fn note_step(&mut self, index: usize, step: &BatchStep, window: Option<LineRange>) {
        if let Some(id) = &step.id {
            let plan = &mut self.plans[index];
            plan.step_ids.push(id.clone());
            self.refs.insert(
                id.clone(),
                StepRef {
                    path: plan.display.clone(),
                    window: window.map(|range| (range, plan.generation)),
                },
            );
        }
    }

    /// Authorize a write against the file's current in-memory state:
    /// `expect_hash` must equal that state's revision; `revision_of` must
    /// name an earlier step on the same file (validated statically, checked
    /// again here as a fail-closed guard).
    fn authorize(
        &self,
        step: &BatchStep,
        auth: &WriteAuth,
        loaded: &LoadedFile,
        file: &Path,
    ) -> UeResult<()> {
        match auth {
            WriteAuth::ExpectHash(hash) => {
                candidate::check_expected_hash_for(loaded, Some(&json!(hash)), true, file)
            }
            WriteAuth::RevisionOf(reference) => {
                let display = config::display_path(file);
                match self.refs.get(reference) {
                    Some(target) if target.path == display => Ok(()),
                    _ => Err(invalid(format!(
                        "{}: revision_of references step '{reference}', which did not touch this file; reference a step on the same file or use expect_hash",
                        step.label()
                    ))),
                }
            }
        }
    }

    /// When the anchor repeats in the file and the referenced read step's
    /// window (still valid for the current state) contains exactly one of
    /// the matches, select that occurrence. Never rejects: any other shape
    /// falls through to the standard matcher and its ambiguity report.
    fn window_occurrence(
        &self,
        auth: &WriteAuth,
        loaded: &LoadedFile,
        generation: u64,
        old: &str,
    ) -> UeResult<Option<i64>> {
        let WriteAuth::RevisionOf(reference) = auth else {
            return Ok(None);
        };
        let Some((window, window_generation)) =
            self.refs.get(reference).and_then(|target| target.window)
        else {
            return Ok(None);
        };
        if window_generation != generation {
            return Ok(None);
        }
        let (_, target_newline) =
            verify::parse_newline_policy(&loaded.rule.newline, &loaded.profile.dominant_newline)?;
        let positions = anchor_positions(&loaded.text, old, &target_newline)?;
        if positions.len() < 2 {
            return Ok(None);
        }
        let spans = read::text_line_spans(&loaded.text);
        if window.start < 1 || window.end as usize > spans.len() {
            return Ok(None);
        }
        let window_start = spans[(window.start - 1) as usize].0;
        let window_end = spans[(window.end - 1) as usize].1;
        let inside: Vec<usize> = positions
            .iter()
            .enumerate()
            .filter(|(_, position)| **position >= window_start && **position < window_end)
            .map(|(index, _)| index)
            .collect();
        match inside.as_slice() {
            [index] => Ok(Some(*index as i64 + 1)),
            _ => Ok(None),
        }
    }

    /// Record a planned write: derive the step summary and the successor
    /// fields from the same construction the publication path uses, then
    /// advance the file's in-memory state to the verified candidate.
    fn finish_planned_write(
        &mut self,
        step: &BatchStep,
        index: usize,
        prepared: PreparedCandidate,
    ) -> UeResult<Map<String, Value>> {
        let mut fields = Map::new();
        successor_proof::attach_successor_fields(
            &mut fields,
            &prepared,
            &prepared.candidate,
            self.config_path,
        )?;
        let mut summary = base_summary(step);
        let span = fields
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
        if prepared.changed() {
            let plan = &mut self.plans[index];
            let metadata = plan.state.metadata.clone();
            plan.state = prepared.candidate;
            plan.state.metadata = metadata;
            plan.generation += 1;
        }
        self.last_write = Some(fields);
        self.note_step(index, step, None);
        Ok(summary)
    }

    /// Plan one step against the in-memory file states. Nothing is written.
    fn plan_step(&mut self, step: &BatchStep) -> UeResult<Map<String, Value>> {
        match &step.body {
            StepBody::Read {
                file,
                lines,
                find,
                occurrence,
                context,
            } => {
                let index = self.plan_index(file)?;
                // The read returns no text to the caller, so the response
                // budget does not apply: read the selection in full.
                let read_args = ReadArgs {
                    file: Some(config::display_path(file)),
                    config: self.config_path.map(|path| config::display_path(path)),
                    lines: lines.clone(),
                    find: find.clone(),
                    continuation: None,
                    context: *context,
                    occurrence: *occurrence,
                    max_bytes: Some(i64::MAX),
                    max_tokens: Some(i64::MAX),
                    narrowing: FindNarrowing::default(),
                    agent: true,
                    json: false,
                    meter: None,
                    max_bytes_ceiling: None,
                };
                let output =
                    read::read_output_for_loaded(self.plans[index].state.clone(), read_args)?;
                let window = selected_window(&output.outcome.payload);
                let mut summary = base_summary(step);
                summary.insert(
                    "lines".to_string(),
                    json!(returned_line_count(&output.outcome.payload)),
                );
                self.note_step(index, step, window);
                Ok(summary)
            }
            StepBody::Replace {
                file,
                old,
                new,
                occurrence,
                auth,
            } => {
                let index = self.plan_index(file)?;
                let loaded = self.plans[index].state.clone();
                let generation = self.plans[index].generation;
                self.authorize(step, auth, &loaded, file)?;
                let occurrence = match occurrence {
                    Some(value) => Some(*value),
                    None => self.window_occurrence(auth, &loaded, generation, old)?,
                };
                let mut edit = Map::new();
                edit.insert("type".to_string(), json!("replace"));
                edit.insert("old".to_string(), json!(old));
                edit.insert("new".to_string(), json!(new));
                if let Some(occurrence) = occurrence {
                    edit.insert("occurrence".to_string(), json!(occurrence));
                }
                let transformed = structured_edit::prepare_structured_apply_text(&loaded, &[edit])?;
                let mut prepared = candidate::prepare_planned_text_candidate(
                    loaded,
                    transformed.text,
                    1,
                    transformed.match_count,
                    transformed.last_active_old,
                )?;
                if let Some(occurrence) = occurrence
                    && occurrence >= 1
                {
                    prepared.active_occurrence = occurrence as usize;
                }
                self.finish_planned_write(step, index, prepared)
            }
            StepBody::Patch { file, diff, auth } => {
                let index = self.plan_index(file)?;
                let loaded = self.plans[index].state.clone();
                self.authorize(step, auth, &loaded, file)?;
                candidate::ensure_planned_write_safe(&loaded)?;
                let patch = unified_diff::parse_unified_diff(diff)?;
                let (newline_mode, target_newline) = verify::parse_newline_policy(
                    &loaded.rule.newline,
                    &loaded.profile.dominant_newline,
                )?;
                let hunk_spans =
                    unified_diff::compile_hunk_spans(&loaded.text, &patch, &target_newline)?;
                // Hunk spans are whole lines matched exactly. A ZERO-WIDTH
                // pure insert has no old-line observation, so it carries only
                // its produced region into any minted successor proof.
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
                let mut prepared = candidate::prepare_planned_text_candidate(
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
                            scope_observed: prior_scope.is_some(),
                            prior_scope,
                        },
                    )
                    .collect();
                self.finish_planned_write(step, index, prepared)
            }
            StepBody::Create {
                file,
                content,
                encoding,
                newline,
            } => {
                if self.find_plan(file).is_some() {
                    return Err(UniEditError::new(
                        "path_exists",
                        format!(
                            "{}: create target already exists or was created earlier in this batch: {}",
                            step.label(),
                            config::display_path(file)
                        ),
                    ));
                }
                let (loaded_config, rule) = profile::resolve_config_rule(file, self.config_path)?;
                creation::ensure_target_absent(file)?;
                if content.starts_with('\u{feff}') {
                    return Err(UniEditError::new(
                        "input_bom_not_allowed",
                        "create content must not start with a BOM; output BOM is controlled by encoding policy",
                    ));
                }
                let selected_encoding =
                    resolve_create_encoding(&rule.encoding, encoding.as_deref())?;
                let selected_newline = resolve_create_newline(&rule.newline, newline.as_deref())?;
                let output_text = match &selected_newline {
                    Some(style) => structured_edit::normalize_newlines(content, style)?,
                    None => content.clone(),
                };
                let (output_encoding, output_bom) = create_encoding_parts(&selected_encoding);
                let output_bytes = verify::encode_text(&output_text, output_encoding, output_bom)?;
                let candidate_loaded =
                    profile::load_raw_file(file.clone(), output_bytes, loaded_config, rule)?;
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
                let line_count = read::text_line_spans(&candidate_loaded.text).len() as i64;
                self.plans.push(FilePlan {
                    path: file.clone(),
                    display: config::display_path(file),
                    base: None,
                    state: candidate_loaded,
                    generation: 1,
                    step_ids: Vec::new(),
                });
                let index = self.plans.len() - 1;
                let mut summary = base_summary(step);
                if line_count > 0 {
                    summary.insert(
                        "changed_span".to_string(),
                        json!({"start": 1, "end": line_count}),
                    );
                }
                self.note_step(index, step, None);
                Ok(summary)
            }
            StepBody::Verify { file } => {
                let index = self.plan_index(file)?;
                let verification = verify::verify_loaded(&self.plans[index].state)?;
                if verification.get("ok").and_then(Value::as_bool) != Some(true) {
                    return Err(UniEditError::new(
                        "batch_verification_failed",
                        format!("verification failed for {}", config::display_path(file)),
                    ));
                }
                self.note_step(index, step, None);
                Ok(base_summary(step))
            }
        }
    }

    /// Publish every planned file state once, in first-touch order. Each
    /// publication runs the unchanged pipeline (optimistic snapshot check,
    /// staged replace, reload, verification). `written` and `files` report
    /// what reached the disk even when a later file fails.
    fn commit(
        &self,
        written: &mut Vec<String>,
        files: &mut Vec<(String, String, bool)>,
    ) -> UeResult<()> {
        for plan in &self.plans {
            match &plan.base {
                None => {
                    let state = &plan.state;
                    let file = &plan.path;
                    let refreshed =
                        creation::create_exclusive_verified(file, &state.raw, |snapshot| {
                            publication::assert_configuration_unchanged(state)?;
                            let mut reloaded = profile::load_raw_file(
                                file.clone(),
                                snapshot.raw.clone(),
                                state.config.clone(),
                                state.rule.clone(),
                            )?;
                            reloaded.metadata = Some(snapshot.metadata.clone());
                            let verification = verify::verify_loaded(&reloaded)?;
                            if verification.get("ok").and_then(Value::as_bool) != Some(true) {
                                return Err(UniEditError::new(
                                    "post_write_verification_failed",
                                    format!(
                                        "post-create verification failed for {}",
                                        file.display()
                                    ),
                                ));
                            }
                            Ok(reloaded)
                        })?;
                    push_unique(written, plan.display.clone());
                    files.push((plan.display.clone(), refreshed.profile.sha256, true));
                }
                Some(base) if plan.state.raw != base.raw => {
                    let prepared = PreparedCandidate {
                        index: 1,
                        loaded: base.clone(),
                        updated_text: plan.state.text.clone(),
                        output_bytes: plan.state.raw.clone(),
                        candidate: plan.state.clone(),
                        match_count: 0,
                        last_active_old: String::new(),
                        active_occurrence: 1,
                        prior_scope: None,
                        edit_spans: Vec::new(),
                    };
                    let payload = publication::publish_prepared(&prepared)?;
                    let revision = payload
                        .get("after_sha256")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    push_unique(written, plan.display.clone());
                    files.push((plan.display.clone(), revision, true));
                }
                Some(base) => {
                    files.push((plan.display.clone(), base.profile.sha256.clone(), false));
                }
            }
        }
        Ok(())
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
    failed: Option<&BatchStep>,
    completed_steps: &[String],
    recovery_required: &[String],
) -> Value {
    // Name the failing step in the message itself (A90): inner errors such
    // as target_not_found carry no step label of their own.
    let message = match failed {
        Some(step) if !error.message.starts_with("step ") => {
            format!("{}: {}", step.label(), error.message)
        }
        _ => error.message.clone(),
    };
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
        "message": clamp_message(&message),
        "failed_step": failed.map(|step| match &step.id {
            Some(id) => json!(id),
            None => json!(format!("#{}", step.position)),
        }),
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

/// Execute a validated spec in two phases (ADR-0072). PLAN: every step runs
/// in order against in-memory file states; the first failing step aborts
/// with `not_committed` and nothing has been written. COMMIT: each changed
/// file is published once through the unchanged pipeline. A file is
/// therefore never left half-edited; only a failure between two different
/// files can still report `partial_commit`. Returns the section-5 envelope
/// and the process exit code.
pub fn execute(
    spec: &ValidatedSpec,
    config_path: Option<&PathBuf>,
    mint_proof: bool,
) -> UeResult<(Value, u8)> {
    preflight_envelope_budget(spec, mint_proof)?;

    let mut planner = Planner::new(config_path);
    let mut completed_steps: Vec<String> = Vec::new();
    let mut summaries: Vec<Value> = Vec::new();

    for step in &spec.steps {
        match planner.plan_step(step) {
            Ok(summary) => {
                if let Some(id) = &step.id {
                    completed_steps.push(id.clone());
                }
                summaries.push(Value::Object(summary));
            }
            Err(error) => {
                return Ok((
                    failure_envelope(&error, Some(step), &completed_steps, &[]),
                    1,
                ));
            }
        }
    }

    let mut written: Vec<String> = Vec::new();
    let mut files: Vec<(String, String, bool)> = Vec::new();
    if let Err(error) = planner.commit(&mut written, &mut files) {
        // Only the steps whose file reached the disk count as completed.
        let committed: Vec<String> = planner
            .plans
            .iter()
            .filter(|plan| written.contains(&plan.display))
            .flat_map(|plan| plan.step_ids.iter().cloned())
            .collect();
        let completed: Vec<String> = completed_steps
            .into_iter()
            .filter(|id| committed.contains(id))
            .collect();
        return Ok((failure_envelope(&error, None, &completed, &written), 1));
    }

    let any_changed = files.iter().any(|(_, _, changed)| *changed);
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
    // mint_proof surfaces the last replace/patch write's emission: either one
    // successor proof or its explicit omission reason. The proof was minted
    // against the planned state, which is byte-identical to what the commit
    // phase published for that file.
    if mint_proof && let Some(payload) = &planner.last_write {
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
    fn revision_of_threads_file_state_without_a_line_scope() {
        let root = temp_workspace("tuples");
        let path = root.join("a.txt");
        fs::write(&path, "alpha\nbeta\ngamma\n").unwrap();

        // A replace anchored inside the referenced read window succeeds.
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

        // ADR-0072: the read window is not an authority boundary. A unique
        // anchor outside it is edited too, and both writes may reference the
        // same read step even though the first one changed the file.
        fs::write(&path, "alpha\nbeta\ngamma\n").unwrap();
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": path.to_string_lossy(), "lines": "2-2"}},
            {"id": "w1", "replace": {"file": path.to_string_lossy(),
             "old": "gamma\n", "new": "GAMMA\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": path.to_string_lossy(),
             "old": "alpha\n", "new": "ALPHA\n", "revision_of": "r1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        assert_eq!(envelope["ok"], json!(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "ALPHA\nbeta\nGAMMA\n");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_window_and_occurrence_disambiguate_a_repeated_anchor() {
        let root = temp_workspace("window");
        let path = root.join("a.txt");
        fs::write(&path, "x = 1\nkeep\nx = 1\ntail\n").unwrap();
        let target = path.to_string_lossy().to_string();

        // The anchor repeats; the referenced window holds exactly one match.
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target, "lines": "3-4"}},
            {"id": "w1", "replace": {"file": target, "old": "x = 1\n", "new": "x = 2\n", "revision_of": "r1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "x = 1\nkeep\nx = 2\ntail\n"
        );
        assert_eq!(
            envelope["steps"][1]["changed_span"],
            json!({"start": 3, "end": 3})
        );

        // A window holding both matches cannot choose: the standard
        // ambiguity report applies and nothing is written.
        fs::write(&path, "x = 1\nkeep\nx = 1\ntail\n").unwrap();
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target}},
            {"id": "w1", "replace": {"file": target, "old": "x = 1\n", "new": "x = 2\n", "revision_of": "r1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 1);
        assert_eq!(envelope["error"], json!("ambiguous_match"));
        assert_eq!(envelope["status"], json!("not_committed"));

        // An explicit occurrence always decides.
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target}},
            {"id": "w1", "replace": {"file": target, "old": "x = 1\n", "new": "x = 9\n",
             "occurrence": 1, "revision_of": "r1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "x = 9\nkeep\nx = 1\ntail\n"
        );
        assert_eq!(
            invalid_code(json!([
                {"id": "w1", "replace": {"file": target, "old": "a", "new": "b",
                 "occurrence": 0, "expect_hash": "0".repeat(64)}},
            ])),
            "invalid_arguments"
        );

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
    fn a_failing_later_step_leaves_every_file_untouched() {
        let root = temp_workspace("atomic");
        let path = root.join("a.txt");
        fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let target = path.to_string_lossy().to_string();
        // w1 would succeed on its own; w2's anchor does not exist. The plan
        // fails before anything is published (ADR-0072).
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target, "lines": "2-3"}},
            {"id": "w1", "replace": {"file": target, "old": "two\n", "new": "TWO\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target, "old": "missing\n", "new": "x\n", "revision_of": "w1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 1);
        assert_eq!(envelope["error"], json!("target_not_found"));
        assert_eq!(envelope["status"], json!("not_committed"));
        assert_eq!(envelope["failed_step"], json!("w2"));
        assert_eq!(envelope["completed_steps"], json!(["r1", "w1"]));
        assert_eq!(envelope["recovery_required"], json!([]));
        assert!(
            envelope["message"]
                .as_str()
                .unwrap()
                .starts_with("step 'w2': ")
        );
        assert!(
            envelope["next_action"]
                .as_str()
                .unwrap()
                .contains("no file was changed")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\nthree\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn interleaved_reads_and_writes_publish_once_or_not_at_all() {
        let root = temp_workspace("interleave");
        let path = root.join("a.txt");
        fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let target = path.to_string_lossy().to_string();
        // The field shape [read, write, read, write, ...]: the second read
        // sees the planned state, and a failing last step leaves no trace.
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target}},
            {"id": "w1", "replace": {"file": target, "old": "one\n", "new": "1\nextra\n", "revision_of": "r1"}},
            {"id": "r2", "read": {"file": target}},
            {"id": "w2", "replace": {"file": target, "old": "three\n", "new": "3\n", "revision_of": "r2"}},
            {"id": "w3", "replace": {"file": target, "old": "absent", "new": "x", "revision_of": "r2"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 1, "envelope: {envelope}");
        assert_eq!(envelope["status"], json!("not_committed"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\nthree\n");

        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target}},
            {"id": "w1", "replace": {"file": target, "old": "one\n", "new": "1\nextra\n", "revision_of": "r1"}},
            {"id": "r2", "read": {"file": target}},
            {"id": "w2", "replace": {"file": target, "old": "three\n", "new": "3\n", "revision_of": "r2"}},
            {"id": "v1", "verify": {"file": target}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        let steps = envelope["steps"].as_array().unwrap();
        // The second read counted the planned four-line state.
        assert_eq!(steps[0]["lines"], json!(3));
        assert_eq!(steps[2]["lines"], json!(4));
        assert_eq!(steps[3]["changed_span"], json!({"start": 4, "end": 4}));
        assert_eq!(fs::read_to_string(&path).unwrap(), "1\nextra\ntwo\n3\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn full_read_step_on_a_large_file_still_authorizes_writes() {
        let root = temp_workspace("large");
        let path = root.join("big.txt");
        // Well past the 64 KiB / 8192-token agent read budget that used to
        // truncate the batch-internal read (field failure 2026-12-01).
        let mut body = String::new();
        for index in 0..6000 {
            body.push_str(&format!("line number {index:05} of the large fixture\n"));
        }
        fs::write(&path, &body).unwrap();
        assert!(body.len() > 200_000);
        let target = path.to_string_lossy().to_string();
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target}},
            {"id": "w1", "replace": {"file": target,
             "old": "line number 05990 of the large fixture\n",
             "new": "edited tail line\n", "revision_of": "r1"}},
            {"id": "r2", "read": {"file": target, "lines": "1-5999"}},
            {"id": "p1", "patch": {"file": target,
             "diff": "@@ -5999,1 +5999,1 @@\n-line number 05998 of the large fixture\n+patched near the end\n",
             "revision_of": "r2"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        let steps = envelope["steps"].as_array().unwrap();
        assert_eq!(steps[0]["lines"], json!(6000));
        assert_eq!(steps[2]["lines"], json!(5999));
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.contains("edited tail line\n"));
        assert!(after.contains("patched near the end\n"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lf_anchor_matches_a_crlf_file_inside_a_batch() {
        let root = temp_workspace("crlf");
        let path = root.join("a.txt");
        fs::write(&path, "one\r\ntwo\r\nthree\r\n").unwrap();
        let target = path.to_string_lossy().to_string();
        // The direct replace tool normalizes fragment newlines; the batch
        // path must agree (field finding J).
        let spec = write_steps(json!([
            {"id": "r1", "read": {"file": target, "lines": "1-3"}},
            {"id": "w1", "replace": {"file": target, "old": "one\ntwo\n",
             "new": "one\nTWO\n", "revision_of": "r1"}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 0, "envelope: {envelope}");
        assert_eq!(
            fs::read(&path).unwrap(),
            b"one\r\nTWO\r\nthree\r\n".to_vec()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cross_file_reference_is_rejected_before_anything_runs() {
        let root = temp_workspace("crossfile");
        let source = root.join("s.txt");
        let target = root.join("t.txt");
        fs::write(&source, "alpha\n").unwrap();
        fs::write(&target, "beta\n").unwrap();
        let error = validate_steps(&json!([
            {"id": "r1", "read": {"file": source.to_string_lossy(), "lines": "1-1"}},
            {"id": "w1", "replace": {"file": target.to_string_lossy(), "old": "beta",
             "new": "x", "revision_of": "r1"}},
        ]))
        .unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
        assert!(
            error.message.contains("different file"),
            "{}",
            error.message
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "beta\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn expect_hash_on_a_later_write_must_match_the_planned_state() {
        let root = temp_workspace("hashplan");
        let path = root.join("a.txt");
        fs::write(&path, "one\ntwo\n").unwrap();
        let target = path.to_string_lossy().to_string();
        let base = profile::load_file(&path, None).unwrap().profile.sha256;
        // The on-disk revision no longer describes the file after w1.
        let spec = write_steps(json!([
            {"id": "w1", "replace": {"file": target, "old": "one\n", "new": "1\n", "expect_hash": base}},
            {"id": "w2", "replace": {"file": target, "old": "two\n", "new": "2\n", "expect_hash": base}},
        ]))
        .unwrap();
        let (envelope, exit) = execute(&spec, None, false).unwrap();
        assert_eq!(exit, 1);
        assert_eq!(envelope["error"], json!("hash_mismatch"));
        assert_eq!(envelope["status"], json!("not_committed"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        let _ = fs::remove_dir_all(&root);
    }
}
