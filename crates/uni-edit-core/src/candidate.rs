// Immutable, verified byte candidates shared by preview and publication.

use crate::fs_safety;
use crate::profile::{self, LoadedFile};
use crate::semantic_diff;
use crate::verify;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::path::Path;

pub struct PreparedCandidate {
    pub index: usize,
    pub loaded: LoadedFile,
    pub updated_text: String,
    pub output_bytes: Vec<u8>,
    pub candidate: LoadedFile,
    pub match_count: usize,
    pub last_active_old: String,
    /// 1-based occurrence of `last_active_old` that this write replaced (E3).
    pub active_occurrence: usize,
    /// Optional prior selection/read span that authored this write (E3).
    pub prior_scope: Option<crate::successor_proof::LineRange>,
    /// Exact snapshot spans this candidate replaces, compiled directly against
    /// the immutable snapshot (E3-E7 flows). When non-empty, successor-field
    /// derivation maps these spans instead of re-locating `last_active_old`
    /// by full-text search, which cannot represent overlapping repeated
    /// selections.
    pub edit_spans: Vec<EditSpan>,
}

/// One exact snapshot replacement compiled against the loaded snapshot.
#[derive(Clone, Debug)]
pub struct EditSpan {
    /// Replaced byte span in the loaded snapshot text.
    pub old_start: usize,
    pub old_end: usize,
    /// Produced byte length that replaces the span (pre newline write policy).
    pub new_len: usize,
    /// Authoring observation scope (snapshot line range) when one exists.
    pub prior_scope: Option<crate::successor_proof::LineRange>,
    /// True when `prior_scope` is digest-verified observed content (whole-line
    /// selection, successor scope, or exact hunk lines) that may be mapped onto
    /// the post-write revision for successor-scope derivation. Containing-line
    /// scopes derived only from a match are not observed content.
    pub scope_observed: bool,
}

impl PreparedCandidate {
    pub fn changed(&self) -> bool {
        self.output_bytes != self.loaded.raw
    }
    pub fn preview_payload(&self, max_diff_lines: i64) -> UeResult<Map<String, Value>> {
        let mut result = Map::new();
        result.insert("ok".to_string(), json!(true));
        result.insert("preview".to_string(), json!(true));
        result.insert("changed".to_string(), json!(self.changed()));
        result.insert(
            "before_sha256".to_string(),
            json!(self.loaded.profile.sha256),
        );
        result.insert(
            "after_sha256".to_string(),
            json!(self.candidate.profile.sha256),
        );
        result.insert("match_count".to_string(), json!(self.match_count));
        result.insert(
            "before_profile".to_string(),
            Value::Object(self.loaded.profile.to_map()),
        );
        result.insert(
            "profile".to_string(),
            Value::Object(self.candidate.profile.to_map()),
        );
        result.insert(
            "profile_changes".to_string(),
            Value::Array(semantic_diff::profile_change_details(
                &self.loaded.profile,
                &self.candidate.profile,
            )),
        );
        let diff = semantic_diff::decoded_diff(
            &self.loaded.text,
            &self.candidate.text,
            &format!("a/{}", crate::config::display_path(&self.loaded.path)),
            &format!("b/{}", crate::config::display_path(&self.loaded.path)),
            max_diff_lines,
        )?;
        result.extend(diff);
        Ok(result)
    }
}

pub fn prepare_text_candidate(
    loaded: LoadedFile,
    updated_text: String,
    index: usize,
    match_count: usize,
    last_active_old: String,
) -> UeResult<PreparedCandidate> {
    prepare_candidate_after_safety(
        loaded,
        updated_text,
        index,
        match_count,
        last_active_old,
        ensure_write_safe,
    )
}

fn prepare_candidate_after_safety(
    loaded: LoadedFile,
    updated_text: String,
    index: usize,
    match_count: usize,
    last_active_old: String,
    safety: fn(&LoadedFile) -> UeResult<()>,
) -> UeResult<PreparedCandidate> {
    safety(&loaded)?;
    let write_bom = verify::resolve_write_bom(&loaded.rule.encoding, &loaded.profile.bom)?;
    let output_bytes = verify::encode_text(&updated_text, &loaded.profile.encoding, write_bom)?;
    let candidate = profile::load_raw_file(
        loaded.path.clone(),
        output_bytes.clone(),
        loaded.config.clone(),
        loaded.rule.clone(),
    )?;
    let mut issues = verify::verification_issues(&candidate)?;
    if candidate.text != updated_text {
        issues.insert(0, "candidate encode/decode changed text".to_string());
    }
    if !issues.is_empty() {
        return Err(UniEditError::new(
            "candidate_verification_failed",
            format!("candidate verification failed: {}", issues.join("; ")),
        ));
    }
    Ok(PreparedCandidate {
        index,
        loaded,
        updated_text,
        output_bytes,
        candidate,
        match_count,
        last_active_old,
        active_occurrence: 1,
        prior_scope: None,
        edit_spans: Vec::new(),
    })
}

pub fn ensure_write_safe(loaded: &LoadedFile) -> UeResult<()> {
    semantic_diff::ensure_semantic_text_safe(loaded)?;
    fs_safety::ensure_supported_metadata(&loaded.path, loaded.metadata.as_ref())
}

/// `ensure_write_safe` for a batch plan state (ADR-0072). A state derived
/// from an on-disk file carries that file's metadata snapshot and gets the
/// full check; a file the batch itself is about to create has no metadata
/// yet, so only the text-safety half applies until it is published.
pub fn ensure_planned_write_safe(loaded: &LoadedFile) -> UeResult<()> {
    if loaded.metadata.is_some() {
        return ensure_write_safe(loaded);
    }
    semantic_diff::ensure_semantic_text_safe(loaded)
}

/// `prepare_text_candidate` for a batch plan state (ADR-0072): identical
/// encoding, candidate profiling, and verification, with the metadata check
/// relaxed only for a file that does not exist on disk yet.
pub fn prepare_planned_text_candidate(
    loaded: LoadedFile,
    updated_text: String,
    index: usize,
    match_count: usize,
    last_active_old: String,
) -> UeResult<PreparedCandidate> {
    if loaded.metadata.is_some() {
        return prepare_text_candidate(loaded, updated_text, index, match_count, last_active_old);
    }
    prepare_candidate_after_safety(
        loaded,
        updated_text,
        index,
        match_count,
        last_active_old,
        ensure_planned_write_safe,
    )
}
pub fn check_expected_hash(
    loaded: &LoadedFile,
    expect_hash: Option<&Value>,
    require_hash: bool,
) -> UeResult<()> {
    check_expected_hash_for(loaded, expect_hash, require_hash, &loaded.path)
}

pub fn check_expected_hash_for(
    loaded: &LoadedFile,
    expect_hash: Option<&Value>,
    require_hash: bool,
    display_path: &Path,
) -> UeResult<()> {
    let managed_requires_hash = loaded.config.config_path.is_some() && loaded.rule.managed;
    let Some(expect_hash) = expect_hash else {
        if require_hash || managed_requires_hash {
            let policy_note = if managed_requires_hash {
                " by managed path policy; this requirement cannot be disabled"
            } else {
                ""
            };
            return Err(UniEditError::new(
                "hash_required",
                format!(
                    "expect_hash is required{policy_note} for {}",
                    display_path.display()
                ),
            ));
        }
        return Ok(());
    };
    let expected = expect_hash
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            UniEditError::new(
                "invalid_arguments",
                "expect_hash must be a non-empty string",
            )
        })?;
    if loaded.profile.sha256 != expected {
        return Err(UniEditError::new(
            "hash_mismatch",
            format!(
                "hash mismatch for {}: expected {expected}, got {}",
                display_path.display(),
                loaded.profile.sha256
            ),
        ));
    }
    Ok(())
}
