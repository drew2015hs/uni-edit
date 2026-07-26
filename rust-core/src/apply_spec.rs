// Strict JSON apply-spec parsing and all-target candidate planning.

use crate::candidate::{self, PreparedCandidate};
use crate::config;
use crate::fs_safety::{self, FileIdentity};
use crate::profile;
use crate::semantic_diff;
use crate::structured_edit;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub enum PreparedApply {
    Single(Box<PreparedCandidate>),
    Batch(PreparedBatch),
}

pub struct PreparedBatch {
    pub root: PathBuf,
    pub config_path: PathBuf,
    pub candidates: Vec<PreparedCandidate>,
}

impl PreparedBatch {
    pub fn preview_payload(&self, max_diff_lines: i64) -> UeResult<Map<String, Value>> {
        let files = self
            .candidates
            .iter()
            .map(|candidate| batch_file_preview(candidate, &self.root, max_diff_lines))
            .collect::<UeResult<Vec<_>>>()?;
        let mut result = Map::new();
        result.insert("ok".to_string(), json!(true));
        result.insert("batch".to_string(), json!(true));
        result.insert("status".to_string(), json!("preflighted"));
        result.insert("preview".to_string(), json!(true));
        result.insert("atomic_visibility".to_string(), json!("per_file_only"));
        result.insert("root".to_string(), json!(config::display_path(&self.root)));
        result.insert(
            "config_path".to_string(),
            json!(config::display_path(&self.config_path)),
        );
        result.insert("count".to_string(), json!(self.candidates.len()));
        result.insert(
            "changed_count".to_string(),
            json!(
                self.candidates
                    .iter()
                    .filter(|candidate| candidate.changed())
                    .count()
            ),
        );
        result.insert("files".to_string(), Value::Array(files));
        Ok(result)
    }
}

pub fn prepare_spec_file(
    spec_path: &Path,
    config_path: Option<&PathBuf>,
    require_hash: bool,
) -> UeResult<PreparedApply> {
    let spec_file = config::resolve_lexical(spec_path);
    let raw = fs::read(&spec_file).map_err(|error| {
        UniEditError::new(
            "invalid_spec",
            format!("cannot read apply spec {}: {error}", spec_file.display()),
        )
    })?;
    let spec_text = String::from_utf8(raw).map_err(|error| {
        UniEditError::new(
            "invalid_spec",
            format!("cannot read apply spec {}: {error}", spec_file.display()),
        )
    })?;
    prepare_spec_text(&spec_text, config_path, require_hash, spec_file.parent())
}

pub fn prepare_spec_text(
    spec_text: &str,
    config_path: Option<&PathBuf>,
    require_hash: bool,
    base_dir: Option<&Path>,
) -> UeResult<PreparedApply> {
    let spec: Value = serde_json::from_str(spec_text).map_err(|error| {
        UniEditError::new(
            "invalid_spec",
            format!("invalid JSON in apply spec: {error}"),
        )
    })?;
    let spec = spec
        .as_object()
        .ok_or_else(|| UniEditError::new("invalid_spec", "apply spec must be a JSON object"))?;
    let version = spec.get("version").map_or(Some(1), Value::as_i64);
    if !matches!(version, Some(1 | 2)) {
        return Err(UniEditError::new(
            "invalid_spec",
            "apply spec 'version' must be 1 or 2",
        ));
    }
    if version == Some(2) {
        prepare_batch(spec, config_path, base_dir)
    } else {
        prepare_single(spec, config_path, require_hash, base_dir)
    }
}

fn prepare_single(
    spec: &Map<String, Value>,
    config_path: Option<&PathBuf>,
    require_hash: bool,
    base_dir: Option<&Path>,
) -> UeResult<PreparedApply> {
    let file_spec = validate_single_schema(spec)?;
    let file_path = resolve_target(&file_spec.file, base_dir)?;
    let loaded = profile::load_file(&file_path, config_path)?;
    candidate::check_expected_hash(&loaded, file_spec.expect_hash.as_ref(), require_hash)?;
    candidate::ensure_write_safe(&loaded)?;
    let structured = structured_edit::prepare_structured_apply_text(&loaded, &file_spec.edits)?;
    let prepared = candidate::prepare_text_candidate(
        loaded,
        structured.text,
        1,
        structured.match_count,
        structured.last_active_old,
    )?;
    Ok(PreparedApply::Single(Box::new(prepared)))
}

fn prepare_batch(
    spec: &Map<String, Value>,
    config_path: Option<&PathBuf>,
    base_dir: Option<&Path>,
) -> UeResult<PreparedApply> {
    let file_specs = validate_batch_schema(spec)?;
    let resolved_base = config::resolve_lexical(base_dir.unwrap_or(&current_dir()?));
    let mut canonical_targets = HashSet::new();
    let mut identities: HashSet<FileIdentity> = HashSet::new();
    let mut candidates = Vec::with_capacity(file_specs.len());
    let mut batch_root: Option<PathBuf> = None;
    let mut batch_config: Option<PathBuf> = None;

    for (offset, file_spec) in file_specs.into_iter().enumerate() {
        let index = offset + 1;
        let file_path = resolve_target(&file_spec.file, Some(&resolved_base))?;
        if !canonical_targets.insert(file_path.clone()) {
            return Err(UniEditError::new(
                "duplicate_batch_target",
                format!("duplicate canonical batch target: {}", file_path.display()),
            ));
        }

        let loaded = profile::load_file(&file_path, config_path)?;
        let configured_path = loaded.config.config_path.as_ref().ok_or_else(|| {
            UniEditError::new(
                "batch_config_required",
                format!(
                    "batch apply requires a discovered or explicit config for {}",
                    file_path.display()
                ),
            )
        })?;
        let resolved_config = config::resolve_lexical(configured_path);
        let resolved_root = config::resolve_lexical(&loaded.config.root_dir);
        if loaded.path == resolved_config {
            return Err(UniEditError::new(
                "batch_config_target",
                format!(
                    "batch apply cannot target its config file: {}",
                    loaded.path.display()
                ),
            ));
        }
        match (&batch_config, &batch_root) {
            (None, None) => {
                batch_config = Some(resolved_config.clone());
                batch_root = Some(resolved_root.clone());
            }
            (Some(existing_config), Some(existing_root))
                if existing_config == &resolved_config && existing_root == &resolved_root => {}
            _ => {
                return Err(UniEditError::new(
                    "batch_cross_root",
                    format!(
                        "batch targets must share one config root: {}",
                        loaded.path.display()
                    ),
                ));
            }
        }

        let metadata = loaded.metadata.as_ref().ok_or_else(|| {
            UniEditError::new(
                "concurrent_modification",
                format!("missing file snapshot for {}", loaded.path.display()),
            )
        })?;
        if let Some(identity) = metadata.version.identity.clone()
            && !identities.insert(identity)
        {
            let alias = candidates
                .iter()
                .find(|candidate: &&PreparedCandidate| {
                    candidate
                        .loaded
                        .metadata
                        .as_ref()
                        .is_some_and(|other| fs_safety::same_identity(other, metadata))
                })
                .map(|candidate| candidate.loaded.path.display().to_string())
                .unwrap_or_else(|| "<unknown>".to_string());
            return Err(UniEditError::new(
                "duplicate_batch_target",
                format!(
                    "duplicate inode batch targets: {alias} and {}",
                    loaded.path.display()
                ),
            ));
        }

        let expected = Value::String(file_spec.expect_hash);
        candidate::check_expected_hash(&loaded, Some(&expected), true)?;
        candidate::ensure_write_safe(&loaded)?;
        let structured = structured_edit::prepare_structured_apply_text(&loaded, &file_spec.edits)?;
        candidates.push(candidate::prepare_text_candidate(
            loaded,
            structured.text,
            index,
            structured.match_count,
            structured.last_active_old,
        )?);
    }

    Ok(PreparedApply::Batch(PreparedBatch {
        root: batch_root.ok_or_else(empty_batch_error)?,
        config_path: batch_config.ok_or_else(empty_batch_error)?,
        candidates,
    }))
}

struct SingleFileSpec {
    file: String,
    expect_hash: Option<Value>,
    edits: Vec<Map<String, Value>>,
}

struct BatchFileSpec {
    file: String,
    expect_hash: String,
    edits: Vec<Map<String, Value>>,
}

fn validate_single_schema(spec: &Map<String, Value>) -> UeResult<SingleFileSpec> {
    structured_edit::reject_unknown(
        spec,
        &["version", "file", "expect_hash", "edits"],
        "apply spec",
    )?;
    if spec.get("version").map_or(Some(1), Value::as_i64) != Some(1) {
        return Err(UniEditError::new(
            "invalid_spec",
            "apply spec 'version' must be 1",
        ));
    }
    let file = nonempty_string(
        spec.get("file"),
        "apply spec requires a non-empty 'file' field",
    )?;
    let expect_hash = match spec.get("expect_hash") {
        Some(Value::String(value)) if !value.trim().is_empty() => {
            Some(Value::String(value.clone()))
        }
        Some(_) => {
            return Err(UniEditError::new(
                "invalid_spec",
                "apply spec 'expect_hash' must be a non-empty string",
            ));
        }
        None => None,
    };
    let edits = edit_array(
        spec.get("edits"),
        "apply spec requires a non-empty 'edits' array",
        None,
    )?;
    Ok(SingleFileSpec {
        file,
        expect_hash,
        edits,
    })
}

fn validate_batch_schema(spec: &Map<String, Value>) -> UeResult<Vec<BatchFileSpec>> {
    structured_edit::reject_unknown(spec, &["version", "files"], "batch apply spec")?;
    if spec.get("version").and_then(Value::as_i64) != Some(2) {
        return Err(UniEditError::new(
            "invalid_spec",
            "batch apply spec 'version' must be 2",
        ));
    }
    let files = spec
        .get("files")
        .and_then(Value::as_array)
        .filter(|files| !files.is_empty())
        .ok_or_else(|| {
            UniEditError::new(
                "invalid_spec",
                "batch apply spec requires a non-empty 'files' array",
            )
        })?;
    let mut validated = Vec::with_capacity(files.len());
    for (offset, value) in files.iter().enumerate() {
        let index = offset + 1;
        let file_spec = value.as_object().ok_or_else(|| {
            UniEditError::new(
                "invalid_spec",
                format!("batch file #{index} must be an object"),
            )
        })?;
        structured_edit::reject_unknown(
            file_spec,
            &["file", "expect_hash", "edits"],
            &format!("batch file #{index}"),
        )?;
        let file = nonempty_string(
            file_spec.get("file"),
            &format!("batch file #{index} requires a non-empty 'file' field"),
        )?;
        let expect_hash = file_spec
            .get("expect_hash")
            .and_then(Value::as_str)
            .filter(|value| valid_digest(value))
            .ok_or_else(|| {
                UniEditError::new(
                    "invalid_spec",
                    format!("batch file #{index} requires a lowercase SHA-256 'expect_hash'"),
                )
            })?
            .to_string();
        let edits = edit_array(
            file_spec.get("edits"),
            &format!("batch file #{index} requires a non-empty 'edits' array"),
            Some(index),
        )?;
        validated.push(BatchFileSpec {
            file,
            expect_hash,
            edits,
        });
    }
    Ok(validated)
}

fn edit_array(
    value: Option<&Value>,
    missing_message: &str,
    batch_index: Option<usize>,
) -> UeResult<Vec<Map<String, Value>>> {
    let edits = value
        .and_then(Value::as_array)
        .filter(|edits| !edits.is_empty())
        .ok_or_else(|| UniEditError::new("invalid_spec", missing_message))?;
    let mut validated = Vec::with_capacity(edits.len());
    for (offset, value) in edits.iter().enumerate() {
        let edit_index = offset + 1;
        let edit = value.as_object().ok_or_else(|| {
            let message = match batch_index {
                Some(file_index) => {
                    format!("batch file #{file_index} edit #{edit_index} must be an object")
                }
                None => format!("edit #{edit_index} must be an object"),
            };
            UniEditError::new("invalid_spec", message)
        })?;
        if let Err(error) = structured_edit::validate_edit_schema(edit, edit_index) {
            if let Some(file_index) = batch_index {
                return Err(UniEditError {
                    code: error.code,
                    message: format!("batch file #{file_index}: {}", error.message),
                    details: error.details,
                });
            }
            return Err(error);
        }
        validated.push(edit.clone());
    }
    Ok(validated)
}

fn nonempty_string(value: Option<&Value>, message: &str) -> UeResult<String> {
    value
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| UniEditError::new("invalid_spec", message))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn resolve_target(file: &str, base_dir: Option<&Path>) -> UeResult<PathBuf> {
    let path = PathBuf::from(file);
    if path.is_absolute() {
        return Ok(config::resolve_lexical(&path));
    }
    let base = match base_dir {
        Some(base) => base.to_path_buf(),
        None => current_dir()?,
    };
    Ok(config::resolve_lexical(&base.join(path)))
}

fn current_dir() -> UeResult<PathBuf> {
    std::env::current_dir().map_err(|error| {
        UniEditError::new(
            "read_failed",
            format!("cannot resolve current directory: {error}"),
        )
    })
}

fn empty_batch_error() -> UniEditError {
    UniEditError::new("invalid_spec", "batch apply has no targets")
}

fn batch_file_preview(
    prepared: &PreparedCandidate,
    root: &Path,
    max_diff_lines: i64,
) -> UeResult<Value> {
    let relative = prepared
        .loaded
        .path
        .strip_prefix(root)
        .unwrap_or(&prepared.loaded.path);
    let relative_path = config::display_path(relative);
    let mut result = Map::new();
    result.insert("index".to_string(), json!(prepared.index));
    result.insert(
        "path".to_string(),
        json!(config::display_path(&prepared.loaded.path)),
    );
    result.insert("relative_path".to_string(), json!(relative_path));
    result.insert("status".to_string(), json!("preflighted"));
    result.insert("changed".to_string(), json!(prepared.changed()));
    result.insert(
        "before_sha256".to_string(),
        json!(prepared.loaded.profile.sha256),
    );
    result.insert(
        "candidate_sha256".to_string(),
        json!(prepared.candidate.profile.sha256),
    );
    result.insert(
        "after_sha256".to_string(),
        json!(prepared.loaded.profile.sha256),
    );
    result.insert("match_count".to_string(), json!(prepared.match_count));
    result.insert(
        "profile".to_string(),
        Value::Object(prepared.candidate.profile.to_map()),
    );
    result.insert(
        "profile_changes".to_string(),
        Value::Array(semantic_diff::profile_change_details(
            &prepared.loaded.profile,
            &prepared.candidate.profile,
        )),
    );
    let diff = semantic_diff::decoded_diff(
        &prepared.loaded.text,
        &prepared.candidate.text,
        &format!("a/{relative_path}"),
        &format!("b/{relative_path}"),
        max_diff_lines,
    )?;
    result.extend(diff);
    Ok(Value::Object(result))
}
