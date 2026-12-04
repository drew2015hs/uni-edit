//! Transactional single-file typed apply compiler (E4.0–E4.3 / ADR-0060).
//!
//! Compiles non-overlapping selection-token (including zero-width carets and
//! empty-text deletes), unique replaces, whole-scope successor-proof edits,
//! and strict unified-diff patch fragments against one immutable snapshot,
//! then builds a single PreparedCandidate for preview or publish. Legacy
//! sequential apply-spec semantics stay untouched.

use crate::candidate::{self, PreparedCandidate};
use crate::candidate_token;
use crate::profile::LoadedFile;
use crate::selection_token;
use crate::structured_edit;
use crate::successor_proof::{self, LineRange};
use crate::unified_diff;
use crate::verify;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// One edit accepted by the E4.0–E7.1 snapshot compiler.
#[derive(Clone, Debug)]
pub enum TxEdit {
    SelectionToken {
        token: String,
        text: String,
    },
    CandidateToken {
        token: String,
        text: String,
    },
    UniqueReplace {
        old: String,
        new: String,
        occurrence: Option<i64>,
    },
    SuccessorProof {
        proof: String,
        text: String,
    },
    Patch {
        patch: String,
    },
}

#[derive(Clone, Debug)]
struct CompiledSpan {
    byte_start: usize,
    byte_end: usize,
    old_text: String,
    new_text: String,
    #[allow(dead_code)]
    occurrence: usize,
    prior_scope: Option<LineRange>,
    /// True when `prior_scope` is digest-verified observed content (tokens,
    /// proofs, whole-line hunk context) rather than a containing-line bound.
    scope_observed: bool,
    edit_index: usize,
}

#[derive(Clone, Debug)]
struct TransactionalPlan {
    spans: Vec<CompiledSpan>,
    prior_scope_union: Option<LineRange>,
    match_count: usize,
    last_active_old: String,
    active_occurrence: usize,
    edit_spans: Vec<crate::candidate::EditSpan>,
}

fn invalid_edit(message: impl Into<String>) -> UniEditError {
    UniEditError::new("invalid_edit", message)
}

fn overlapping_edit(message: impl Into<String>) -> UniEditError {
    UniEditError::new("overlapping_edit", message)
}

fn duplicate_edit_range(message: impl Into<String>) -> UniEditError {
    UniEditError::new("duplicate_edit_range", message)
}

fn mixed_revision(message: impl Into<String>) -> UniEditError {
    UniEditError::new("mixed_revision", message)
}

fn empty_edits() -> UniEditError {
    UniEditError::new(
        "invalid_edit",
        "transactional apply requires at least one edit",
    )
}

/// Parse the typed E4.0–E7.1 `edits` array. Rejects unknown shapes fail-closed.
pub fn parse_tx_edits(edits: &[Value]) -> UeResult<Vec<TxEdit>> {
    if edits.is_empty() {
        return Err(empty_edits());
    }
    let mut parsed = Vec::with_capacity(edits.len());
    for (offset, edit) in edits.iter().enumerate() {
        let index = offset + 1;
        let object = edit
            .as_object()
            .ok_or_else(|| invalid_edit(format!("edit #{index} must be a JSON object")))?;
        let has_token = object.contains_key("selection_token");
        let has_candidate = object.contains_key("candidate_token");
        let has_proof = object.contains_key("successor_proof");
        let has_patch = object.contains_key("patch");
        let has_old = object.contains_key("old");
        let has_new = object.contains_key("new");
        let shape_count = usize::from(has_token)
            + usize::from(has_candidate)
            + usize::from(has_proof)
            + usize::from(has_patch)
            + usize::from(has_old || has_new);
        if shape_count > 1 {
            return Err(invalid_edit(format!(
                "edit #{index} must not mix selection_token, candidate_token, successor_proof, patch, and old/new"
            )));
        }
        if has_token {
            let token = require_edit_string(object, "selection_token", index)?;
            let text = require_edit_string(object, "text", index)?;
            reject_unknown_keys(object, &["selection_token", "text"], index)?;
            parsed.push(TxEdit::SelectionToken {
                token: token.to_string(),
                text: text.to_string(),
            });
            continue;
        }
        if has_candidate {
            let token = require_edit_string(object, "candidate_token", index)?;
            let text = require_edit_string(object, "text", index)?;
            reject_unknown_keys(object, &["candidate_token", "text"], index)?;
            parsed.push(TxEdit::CandidateToken {
                token: token.to_string(),
                text: text.to_string(),
            });
            continue;
        }
        if has_proof {
            let proof = require_edit_string(object, "successor_proof", index)?;
            let text = require_edit_string(object, "text", index)?;
            reject_unknown_keys(object, &["successor_proof", "text"], index)?;
            parsed.push(TxEdit::SuccessorProof {
                proof: proof.to_string(),
                text: text.to_string(),
            });
            continue;
        }
        if has_patch {
            let patch = require_edit_string(object, "patch", index)?;
            reject_unknown_keys(object, &["patch"], index)?;
            parsed.push(TxEdit::Patch {
                patch: patch.to_string(),
            });
            continue;
        }
        if has_old || has_new {
            let old = require_edit_string(object, "old", index)?;
            let new = require_edit_string(object, "new", index)?;
            let occurrence = optional_edit_occurrence(object, index)?;
            reject_unknown_keys(object, &["old", "new", "occurrence"], index)?;
            parsed.push(TxEdit::UniqueReplace {
                old: old.to_string(),
                new: new.to_string(),
                occurrence,
            });
            continue;
        }
        return Err(invalid_edit(format!(
            "edit #{index} requires selection_token+text, candidate_token+text, successor_proof+text, patch, or old+new"
        )));
    }
    Ok(parsed)
}

/// True when any edit is a patch fragment that needs top-level `expect_hash`.
pub fn edits_require_expect_hash(edits: &[TxEdit]) -> bool {
    edits
        .iter()
        .any(|edit| matches!(edit, TxEdit::Patch { .. }))
}

fn require_edit_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    index: usize,
) -> UeResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_edit(format!("edit #{index} requires string field '{key}'")))
}

fn optional_edit_occurrence(object: &Map<String, Value>, index: usize) -> UeResult<Option<i64>> {
    let Some(value) = object.get("occurrence") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    match value.as_i64() {
        Some(occurrence) if occurrence >= 1 => Ok(Some(occurrence)),
        _ => Err(invalid_edit(format!(
            "edit #{index} occurrence must be a positive integer"
        ))),
    }
}

fn reject_unknown_keys(
    object: &Map<String, Value>,
    allowed: &[&str],
    index: usize,
) -> UeResult<()> {
    let unknown: Vec<&str> = object
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    // A91 (ADR-0075): name the accepted fields so a wrong guess such as
    // `old_string` for `old` corrects itself.
    Err(invalid_edit(format!(
        "edit #{index} has unknown field(s): {}; allowed fields: {}",
        unknown
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", "),
        allowed.join(", ")
    )))
}

fn compile_transactional_edits(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
    expect_hash: Option<&str>,
) -> UeResult<TransactionalPlan> {
    if edits.is_empty() {
        return Err(empty_edits());
    }
    let (_, target_newline) =
        verify::parse_newline_policy(&loaded.rule.newline, &loaded.profile.dominant_newline)?;
    let mut spans = Vec::with_capacity(edits.len());
    let mut expected_revision: Option<String> = None;
    let mut match_count = 0usize;
    let mut saw_patch = false;

    for (offset, edit) in edits.iter().enumerate() {
        let index = offset + 1;
        match edit {
            TxEdit::SelectionToken { token, text } => {
                let validated = selection_token::validate_selection_token_against_loaded(
                    loaded,
                    config_path,
                    token,
                )?;
                match &expected_revision {
                    None => expected_revision = Some(validated.token.revision.clone()),
                    Some(revision) if revision == &validated.token.revision => {}
                    Some(_) => {
                        return Err(mixed_revision(format!(
                            "edit #{index} selection token revision differs from earlier edits"
                        )));
                    }
                }
                if validated.token.revision != loaded.profile.sha256 {
                    return Err(mixed_revision(format!(
                        "edit #{index} selection token revision does not match the loaded snapshot"
                    )));
                }
                let normalized_new = structured_edit::normalize_newlines(text, &target_newline)?;
                match_count += 1;
                // A zero-width caret proves only the insertion offset: the
                // neighboring line is not observed content (R01).
                let observed_scope = if validated.selection_text.is_empty() {
                    None
                } else {
                    Some(validated.prior_scope)
                };
                spans.push(CompiledSpan {
                    byte_start: validated.byte_start,
                    byte_end: validated.byte_end,
                    old_text: validated.selection_text,
                    new_text: normalized_new,
                    occurrence: validated.occurrence as usize,
                    scope_observed: observed_scope.is_some(),
                    prior_scope: observed_scope,
                    edit_index: index,
                });
            }
            TxEdit::CandidateToken { token, text } => {
                let validated = candidate_token::validate_candidate_token_against_loaded(
                    loaded,
                    config_path,
                    token,
                )?;
                match &expected_revision {
                    None => expected_revision = Some(validated.token.revision.clone()),
                    Some(revision) if revision == &validated.token.revision => {}
                    Some(_) => {
                        return Err(mixed_revision(format!(
                            "edit #{index} candidate token revision differs from earlier edits"
                        )));
                    }
                }
                if validated.token.revision != loaded.profile.sha256 {
                    return Err(mixed_revision(format!(
                        "edit #{index} candidate token revision does not match the loaded snapshot"
                    )));
                }
                let normalized_new = structured_edit::normalize_newlines(text, &target_newline)?;
                match_count += 1;
                spans.push(CompiledSpan {
                    byte_start: validated.byte_start,
                    byte_end: validated.byte_end,
                    old_text: validated.candidate_text,
                    new_text: normalized_new,
                    occurrence: validated.occurrence as usize,
                    prior_scope: Some(validated.prior_scope),
                    // The candidate digest binds only the exact match span.
                    scope_observed: false,
                    edit_index: index,
                });
            }
            TxEdit::UniqueReplace {
                old,
                new,
                occurrence,
            } => {
                let (matches, active_old) = resolve_unique_matches(
                    &loaded.text,
                    old,
                    &target_newline,
                    &loaded.profile.sha256,
                )?;
                let selected = resolve_unique_occurrence(
                    &loaded.text,
                    &matches,
                    *occurrence,
                    index,
                    &loaded.profile.sha256,
                )?;
                let byte_start = matches[selected];
                let byte_end = byte_start + active_old.len();
                let normalized_new = structured_edit::normalize_newlines(new, &target_newline)?;
                let prior_scope =
                    successor_proof::line_range_for_byte_span(&loaded.text, byte_start, byte_end)
                        .ok();
                match_count += matches.len();
                spans.push(CompiledSpan {
                    byte_start,
                    byte_end,
                    old_text: active_old,
                    new_text: normalized_new,
                    occurrence: selected + 1,
                    prior_scope,
                    // A unique old/new match proves only the matched bytes; the
                    // containing lines are not observed content.
                    scope_observed: false,
                    edit_index: index,
                });
            }
            TxEdit::SuccessorProof { proof, text } => {
                let validated = successor_proof::validate_successor_proof_against_loaded(
                    loaded,
                    config_path,
                    proof,
                )?;
                // Proof revision is b64url(sha256); normalize tracking to hex like tokens.
                match &expected_revision {
                    None => expected_revision = Some(loaded.profile.sha256.clone()),
                    Some(revision) if revision == &loaded.profile.sha256 => {}
                    Some(_) => {
                        return Err(mixed_revision(format!(
                            "edit #{index} successor proof revision differs from earlier edits"
                        )));
                    }
                }
                let normalized_new = structured_edit::normalize_newlines(text, &target_newline)?;
                match_count += 1;
                spans.push(CompiledSpan {
                    byte_start: validated.byte_start,
                    byte_end: validated.byte_end,
                    old_text: validated.scoped_text,
                    new_text: normalized_new,
                    occurrence: validated.occurrence as usize,
                    prior_scope: Some(validated.prior_scope),
                    scope_observed: true,
                    edit_index: index,
                });
            }
            TxEdit::Patch { patch } => {
                saw_patch = true;
                match &expected_revision {
                    None => expected_revision = Some(loaded.profile.sha256.clone()),
                    Some(revision) if revision == &loaded.profile.sha256 => {}
                    Some(_) => {
                        return Err(mixed_revision(format!(
                            "edit #{index} patch revision differs from earlier edits"
                        )));
                    }
                }
                let parsed = unified_diff::parse_unified_diff(patch)?;
                let hunk_spans = unified_diff::compile_hunk_spans(
                    &loaded.text,
                    &parsed,
                    &loaded.profile.dominant_newline,
                )?;
                if hunk_spans.is_empty() {
                    return Err(invalid_edit(format!(
                        "edit #{index} patch produced no hunk spans"
                    )));
                }
                for hunk_span in hunk_spans {
                    let prior_scope = successor_proof::line_range_for_byte_span(
                        &loaded.text,
                        hunk_span.byte_start,
                        hunk_span.byte_end,
                    )
                    .ok();
                    match_count += 1;
                    spans.push(CompiledSpan {
                        byte_start: hunk_span.byte_start,
                        byte_end: hunk_span.byte_end,
                        old_text: hunk_span.old_text,
                        new_text: hunk_span.new_text,
                        occurrence: 1,
                        prior_scope,
                        // Hunk spans are whole lines matched exactly.
                        scope_observed: true,
                        edit_index: index,
                    });
                }
            }
        }
    }

    // Revision binding: patch and old/new edits carry no embedded evidence, so
    // they require the top-level expect_hash from the establishing read. Any
    // explicitly provided hash is validated even for token/proof-only edits;
    // agreement with bound token/proof revisions is enforced below by the
    // mixed_revision and snapshot-match checks (ADR-0060 amendment).
    let saw_unique_replace = edits
        .iter()
        .any(|edit| matches!(edit, TxEdit::UniqueReplace { .. }));
    if saw_patch || saw_unique_replace {
        candidate::check_expected_hash(
            loaded,
            expect_hash
                .map(|value| Value::String(value.to_string()))
                .as_ref(),
            true,
        )?;
    } else if expect_hash.is_some() {
        candidate::check_expected_hash(
            loaded,
            expect_hash
                .map(|value| Value::String(value.to_string()))
                .as_ref(),
            false,
        )?;
    }

    if let Some(revision) = expected_revision.as_ref()
        && revision != &loaded.profile.sha256
    {
        return Err(mixed_revision(
            "bound edit revision does not match the loaded snapshot",
        ));
    }

    spans.sort_by(|left, right| {
        left.byte_start
            .cmp(&right.byte_start)
            .then(left.byte_end.cmp(&right.byte_end))
            .then(left.edit_index.cmp(&right.edit_index))
    });
    for window in spans.windows(2) {
        let left = &window[0];
        let right = &window[1];
        if left.byte_start == right.byte_start && left.byte_end == right.byte_end {
            return Err(duplicate_edit_range(format!(
                "edits #{} and #{} target the same byte range",
                left.edit_index, right.edit_index
            )));
        }
        if left.byte_end > right.byte_start {
            return Err(overlapping_edit(format!(
                "edits #{} and #{} overlap on the snapshot",
                left.edit_index, right.edit_index
            )));
        }
    }

    let mut prior_scope_union: Option<LineRange> = None;
    for span in &spans {
        if let Some(scope) = span.prior_scope {
            prior_scope_union = Some(match prior_scope_union {
                Some(existing) => existing.union(scope),
                None => scope,
            });
        }
    }

    let envelope_start = spans.first().map(|span| span.byte_start).unwrap_or(0);
    let envelope_end = spans.last().map(|span| span.byte_end).unwrap_or(0);
    let envelope_old = loaded.text[envelope_start..envelope_end].to_string();
    let envelope_occurrence = occurrence_of(&loaded.text, &envelope_old, envelope_start);

    let edit_spans = spans
        .iter()
        .map(|span| crate::candidate::EditSpan {
            old_start: span.byte_start,
            old_end: span.byte_end,
            new_len: span.new_text.len(),
            prior_scope: span.prior_scope,
            scope_observed: span.scope_observed,
        })
        .collect();
    Ok(TransactionalPlan {
        spans,
        prior_scope_union,
        match_count,
        last_active_old: envelope_old,
        active_occurrence: envelope_occurrence,
        edit_spans,
    })
}

fn occurrence_of(haystack: &str, needle: &str, target_start: usize) -> usize {
    if needle.is_empty() {
        return 1;
    }
    let mut occurrence = 1usize;
    let mut from = 0usize;
    while let Some(position) = haystack[from..].find(needle) {
        let absolute = from + position;
        if absolute >= target_start {
            break;
        }
        occurrence += 1;
        from = absolute + needle.len();
    }
    occurrence
}

fn resolve_unique_matches(
    haystack: &str,
    old_text: &str,
    target_newline: &str,
    revision: &str,
) -> UeResult<(Vec<usize>, String)> {
    if old_text.is_empty() {
        return Err(UniEditError::new(
            "invalid_edit",
            "old text must not be empty",
        ));
    }
    let exact: Vec<usize> = haystack.match_indices(old_text).map(|(i, _)| i).collect();
    if !exact.is_empty() {
        return Ok((exact, old_text.to_string()));
    }
    let normalized = structured_edit::normalize_newlines(old_text, target_newline)?;
    let matches: Vec<usize> = haystack
        .match_indices(&normalized)
        .map(|(i, _)| i)
        .collect();
    if matches.is_empty() {
        return Err(UniEditError::with_details(
            "target_not_found",
            "target text not found",
            crate::match_report::miss_details(old_text, haystack.len(), revision),
        ));
    }
    Ok((matches, normalized))
}

fn resolve_unique_occurrence(
    haystack: &str,
    matches: &[usize],
    occurrence: Option<i64>,
    index: usize,
    revision: &str,
) -> UeResult<usize> {
    let match_count = matches.len();
    match occurrence {
        None if match_count == 1 => Ok(0),
        None => Err(UniEditError::with_details(
            "ambiguous_match",
            format!("edit #{index} target text matched {match_count} times; specify occurrence"),
            crate::match_report::ambiguity_details(haystack, matches, revision),
        )),
        Some(value) if value >= 1 && (value as usize) <= match_count => Ok((value as usize) - 1),
        Some(value) => Err(UniEditError::new(
            "occurrence_out_of_range",
            format!(
                "edit #{index} occurrence {value} out of range; only {match_count} matches found"
            ),
        )),
    }
}

fn materialize_updated_text(snapshot_text: &str, plan: &TransactionalPlan) -> UeResult<String> {
    let mut text = snapshot_text.to_string();
    let mut ordered = plan.spans.clone();
    // Right-to-left materialization; at an identical start the wider span is
    // applied first so a zero-width caret before that start composes after
    // the replacement deterministically (snapshot-faithful ordering).
    ordered.sort_by(|left, right| {
        right
            .byte_start
            .cmp(&left.byte_start)
            .then(right.byte_end.cmp(&left.byte_end))
    });
    for span in ordered {
        if span.byte_end > text.len() || span.byte_start > span.byte_end {
            return Err(UniEditError::new(
                "invalid_edit",
                format!("edit #{} compiled span is out of range", span.edit_index),
            ));
        }
        if text[span.byte_start..span.byte_end] != span.old_text {
            return Err(UniEditError::new(
                "invalid_edit",
                format!(
                    "edit #{} snapshot text drifted during materialize",
                    span.edit_index
                ),
            ));
        }
        let mut next =
            String::with_capacity(text.len() - span.old_text.len() + span.new_text.len());
        next.push_str(&text[..span.byte_start]);
        next.push_str(&span.new_text);
        next.push_str(&text[span.byte_end..]);
        text = next;
    }
    Ok(text)
}

/// Compile E4.0–E7.1 edits against one loaded snapshot into a verified candidate.
pub fn prepare_transactional_candidate(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
    expect_hash: Option<&str>,
) -> UeResult<PreparedCandidate> {
    let plan = compile_transactional_edits(&loaded, config_path, edits, expect_hash)?;
    let updated = materialize_updated_text(&loaded.text, &plan)?;
    let updated = structured_edit::apply_newline_write_policy(&loaded.rule.newline, &updated)?;
    let mut prepared = candidate::prepare_text_candidate(
        loaded,
        updated,
        1,
        plan.match_count,
        plan.last_active_old,
    )?;
    prepared.active_occurrence = plan.active_occurrence;
    prepared.prior_scope = plan.prior_scope_union;
    prepared.edit_spans = plan.edit_spans;
    Ok(prepared)
}

/// Preview the E4.0–E7.1 candidate without writing. Never mints successor proofs.
pub fn preview_transactional(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
    expect_hash: Option<&str>,
    max_diff_lines: i64,
) -> UeResult<Map<String, Value>> {
    let prepared = prepare_transactional_candidate(loaded, config_path, edits, expect_hash)?;
    prepared.preview_payload(max_diff_lines)
}

/// Publish the E4.0–E4.3 candidate once.
pub fn publish_transactional(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
    expect_hash: Option<&str>,
    result_budget: Option<usize>,
) -> UeResult<Map<String, Value>> {
    let prepared = prepare_transactional_candidate(loaded, config_path, edits, expect_hash)?;
    crate::publication::publish_prepared_optionally_budgeted(&prepared, result_budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-e40-{label}-{serial}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        path
    }

    #[test]
    fn rejects_overlapping_token_edits_before_write() {
        let root = temp_dir("overlap");
        let file = root.join("a.txt");
        fs::write(&file, "line1\nline2\nline3\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let t1 = selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            2,
            "line1\nline2\n",
            &loaded.profile,
        )
        .unwrap();
        let t2 = selection_token::mint_selection_token(
            &loaded.path,
            None,
            2,
            3,
            "line2\nline3\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![
            TxEdit::SelectionToken {
                token: t1,
                text: "A\nB\n".into(),
            },
            TxEdit::SelectionToken {
                token: t2,
                text: "B\nC\n".into(),
            },
        ];
        let error = match prepare_transactional_candidate(loaded, None, &edits, None) {
            Ok(_) => panic!("expected overlapping_edit"),
            Err(error) => error,
        };
        assert_eq!(error.code, "overlapping_edit");
        assert_eq!(fs::read_to_string(&file).unwrap(), "line1\nline2\nline3\n");
    }

    #[test]
    fn compiles_three_non_overlapping_token_edits() {
        let root = temp_dir("ok");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let tokens: Vec<String> = [(1, "one\n"), (2, "two\n"), (3, "three\n")]
            .into_iter()
            .map(|(line, text)| {
                selection_token::mint_selection_token(
                    &loaded.path,
                    None,
                    line,
                    line,
                    text,
                    &loaded.profile,
                )
                .unwrap()
            })
            .collect();
        let edits = vec![
            TxEdit::SelectionToken {
                token: tokens[0].clone(),
                text: "ONE\n".into(),
            },
            TxEdit::SelectionToken {
                token: tokens[1].clone(),
                text: "TWO\n".into(),
            },
            TxEdit::SelectionToken {
                token: tokens[2].clone(),
                text: "THREE\n".into(),
            },
        ];
        let prepared = prepare_transactional_candidate(loaded, None, &edits, None).unwrap();
        assert_eq!(prepared.updated_text, "ONE\nTWO\nTHREE\n");
        assert!(prepared.prior_scope.is_some());
        let scope = prepared.prior_scope.unwrap();
        assert_eq!(scope.start, 1);
        assert_eq!(scope.end, 3);
    }

    #[test]
    fn compiles_successor_proof_whole_scope_edit() {
        let root = temp_dir("proof-ok");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let proof = successor_proof::mint_successor_proof(
            &loaded.path,
            None,
            successor_proof::LineRange::new(2, 2).unwrap(),
            "two\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![TxEdit::SuccessorProof {
            proof,
            text: "TWO\n".into(),
        }];
        let prepared = prepare_transactional_candidate(loaded, None, &edits, None).unwrap();
        assert_eq!(prepared.updated_text, "one\nTWO\nthree\n");
        let scope = prepared.prior_scope.unwrap();
        assert_eq!(scope.start, 2);
        assert_eq!(scope.end, 2);
    }

    #[test]
    fn rejects_mixed_proof_and_token_in_one_edit_object() {
        let error = match parse_tx_edits(&[serde_json::json!({
            "successor_proof": "uesp1.x.y",
            "selection_token": "uest1.x.y",
            "text": "nope\n"
        })]) {
            Ok(_) => panic!("expected invalid_edit"),
            Err(error) => error,
        };
        assert_eq!(error.code, "invalid_edit");
        assert!(error.message.contains("must not mix"));
    }

    #[test]
    fn rejects_stale_successor_proof_before_write() {
        let root = temp_dir("proof-stale");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let proof = successor_proof::mint_successor_proof(
            &loaded.path,
            None,
            successor_proof::LineRange::new(1, 1).unwrap(),
            "one\n",
            &loaded.profile,
        )
        .unwrap();
        fs::write(&file, "changed\ntwo\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let edits = vec![TxEdit::SuccessorProof {
            proof,
            text: "ONE\n".into(),
        }];
        let error = match prepare_transactional_candidate(loaded, None, &edits, None) {
            Ok(_) => panic!("expected successor_proof_replay"),
            Err(error) => error,
        };
        assert_eq!(error.code, "successor_proof_replay");
        assert_eq!(fs::read_to_string(&file).unwrap(), "changed\ntwo\n");
    }

    #[test]
    fn rejects_overlapping_proof_and_token_before_write() {
        let root = temp_dir("proof-overlap");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let proof = successor_proof::mint_successor_proof(
            &loaded.path,
            None,
            successor_proof::LineRange::new(1, 2).unwrap(),
            "one\ntwo\n",
            &loaded.profile,
        )
        .unwrap();
        let token = selection_token::mint_selection_token(
            &loaded.path,
            None,
            2,
            3,
            "two\nthree\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![
            TxEdit::SuccessorProof {
                proof,
                text: "A\nB\n".into(),
            },
            TxEdit::SelectionToken {
                token,
                text: "B\nC\n".into(),
            },
        ];
        let error = match prepare_transactional_candidate(loaded, None, &edits, None) {
            Ok(_) => panic!("expected overlapping_edit"),
            Err(error) => error,
        };
        assert_eq!(error.code, "overlapping_edit");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\nthree\n");
    }

    #[test]
    fn compiles_multi_hunk_patch_with_expect_hash() {
        let root = temp_dir("patch-ok");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\nfour\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let expect_hash = loaded.profile.sha256.clone();
        let edits = vec![TxEdit::Patch {
            patch: "@@ -1 +1 @@\n-one\n+ONE\n@@ -3 +3 @@\n-three\n+THREE\n".into(),
        }];
        let prepared =
            prepare_transactional_candidate(loaded, None, &edits, Some(&expect_hash)).unwrap();
        assert_eq!(prepared.updated_text, "ONE\ntwo\nTHREE\nfour\n");
        let scope = prepared.prior_scope.unwrap();
        assert_eq!(scope.start, 1);
        assert_eq!(scope.end, 3);
    }

    #[test]
    fn compiles_patch_mixed_with_selection_token() {
        let root = temp_dir("patch-mix");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let expect_hash = loaded.profile.sha256.clone();
        let token = selection_token::mint_selection_token(
            &loaded.path,
            None,
            3,
            3,
            "three\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![
            TxEdit::Patch {
                patch: "@@ -1 +1 @@\n-one\n+ONE\n".into(),
            },
            TxEdit::SelectionToken {
                token,
                text: "THREE\n".into(),
            },
        ];
        let prepared =
            prepare_transactional_candidate(loaded, None, &edits, Some(&expect_hash)).unwrap();
        assert_eq!(prepared.updated_text, "ONE\ntwo\nTHREE\n");
    }

    #[test]
    fn rejects_patch_without_expect_hash() {
        let root = temp_dir("patch-hash-required");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let edits = vec![TxEdit::Patch {
            patch: "@@ -1 +1 @@\n-one\n+ONE\n".into(),
        }];
        let error = match prepare_transactional_candidate(loaded, None, &edits, None) {
            Ok(_) => panic!("expected hash_required"),
            Err(error) => error,
        };
        assert_eq!(error.code, "hash_required");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\n");
    }

    #[test]
    fn rejects_stale_patch_expect_hash() {
        let root = temp_dir("patch-stale");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let stale = loaded.profile.sha256.clone();
        fs::write(&file, "changed\ntwo\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let edits = vec![TxEdit::Patch {
            patch: "@@ -1 +1 @@\n-changed\n+CHANGED\n".into(),
        }];
        let error = match prepare_transactional_candidate(loaded, None, &edits, Some(&stale)) {
            Ok(_) => panic!("expected hash_mismatch"),
            Err(error) => error,
        };
        assert_eq!(error.code, "hash_mismatch");
        assert_eq!(fs::read_to_string(&file).unwrap(), "changed\ntwo\n");
    }

    #[test]
    fn rejects_overlapping_patch_and_token_before_write() {
        let root = temp_dir("patch-overlap");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let expect_hash = loaded.profile.sha256.clone();
        let token = selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            2,
            "one\ntwo\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![
            TxEdit::Patch {
                patch: "@@ -1 +1 @@\n-one\n+ONE\n".into(),
            },
            TxEdit::SelectionToken {
                token,
                text: "A\nB\n".into(),
            },
        ];
        let error = match prepare_transactional_candidate(loaded, None, &edits, Some(&expect_hash))
        {
            Ok(_) => panic!("expected overlapping_edit"),
            Err(error) => error,
        };
        assert_eq!(error.code, "overlapping_edit");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\nthree\n");
    }

    #[test]
    fn rejects_mixed_patch_and_token_in_one_edit_object() {
        let error = match parse_tx_edits(&[serde_json::json!({
            "patch": "@@ -1 +1 @@\n-a\n+b\n",
            "selection_token": "uest1.x.y",
            "text": "nope\n"
        })]) {
            Ok(_) => panic!("expected invalid_edit"),
            Err(error) => error,
        };
        assert_eq!(error.code, "invalid_edit");
        assert!(error.message.contains("must not mix"));
    }

    #[test]
    fn compiles_caret_insert_and_empty_text_delete() {
        let root = temp_dir("e43-caret-delete");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let caret =
            selection_token::mint_selection_token(&loaded.path, None, 2, 2, "", &loaded.profile)
                .unwrap();
        let delete_token = selection_token::mint_selection_token(
            &loaded.path,
            None,
            3,
            3,
            "three\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![
            TxEdit::SelectionToken {
                token: caret,
                text: "IN\n".into(),
            },
            TxEdit::SelectionToken {
                token: delete_token,
                text: String::new(),
            },
        ];
        let prepared = prepare_transactional_candidate(loaded, None, &edits, None).unwrap();
        assert_eq!(prepared.updated_text, "one\nIN\ntwo\n");
        // The caret contributes no observed scope (R01): only the non-empty
        // delete selection's line is prior observed content.
        let scope = prepared.prior_scope.unwrap();
        assert_eq!(scope.start, 3);
        assert_eq!(scope.end, 3);
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\nthree\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_empty_unique_old_and_bogus_empty_non_caret_token() {
        let root = temp_dir("e43-bogus-empty");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();

        let empty_old = vec![TxEdit::UniqueReplace {
            old: String::new(),
            new: "x\n".into(),
            occurrence: None,
        }];
        let error = match prepare_transactional_candidate(
            crate::profile::load_file(&file, None).unwrap(),
            None,
            &empty_old,
            None,
        ) {
            Ok(_) => panic!("expected invalid_edit for empty old"),
            Err(error) => error,
        };
        assert_eq!(error.code, "invalid_edit");

        let mint_err =
            selection_token::mint_selection_token(&loaded.path, None, 1, 2, "", &loaded.profile)
                .unwrap_err();
        assert_eq!(mint_err.code, "selection_token_stale");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\n");
        let _ = fs::remove_dir_all(&root);
    }
    #[test]
    fn e71_compiles_candidate_token_edit() {
        let root = temp_dir("e71-candidate-ok");
        let file = root.join("a.txt");
        fs::write(&file, "one target two target three\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let first = loaded.text.find("target").unwrap();
        let (line, column) = candidate_token::line_column_at(&loaded.text, first);
        let token = candidate_token::mint_candidate_token(
            &loaded.path,
            None,
            first,
            first + "target".len(),
            line,
            column,
            "target",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![TxEdit::CandidateToken {
            token,
            text: "TARGET".into(),
        }];
        let prepared = prepare_transactional_candidate(loaded, None, &edits, None).unwrap();
        assert_eq!(prepared.updated_text, "one TARGET two target three\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e71_rejects_stale_candidate_token_edit() {
        let root = temp_dir("e71-candidate-stale");
        let file = root.join("a.txt");
        fs::write(&file, "alpha target\nbeta target\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let first = loaded.text.find("target").unwrap();
        let (line, column) = candidate_token::line_column_at(&loaded.text, first);
        let token = candidate_token::mint_candidate_token(
            &loaded.path,
            None,
            first,
            first + "target".len(),
            line,
            column,
            "target",
            &loaded.profile,
        )
        .unwrap();
        fs::write(&file, "alpha changed\nbeta target\n").unwrap();
        let reloaded = crate::profile::load_file(&file, None).unwrap();
        let edits = vec![TxEdit::CandidateToken {
            token,
            text: "TARGET".into(),
        }];
        let error = match prepare_transactional_candidate(reloaded, None, &edits, None) {
            Ok(_) => panic!("expected candidate_token_stale"),
            Err(error) => error,
        };
        assert_eq!(error.code, "candidate_token_stale");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "alpha changed\nbeta target\n"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e71_rejects_overlapping_candidate_token_edits() {
        let root = temp_dir("e71-candidate-overlap");
        let file = root.join("a.txt");
        fs::write(&file, "xxTARGETyy\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let start = loaded.text.find("TARGET").unwrap();
        let (line, column) = candidate_token::line_column_at(&loaded.text, start);
        let t1 = candidate_token::mint_candidate_token(
            &loaded.path,
            None,
            start,
            start + "TARGET".len(),
            line,
            column,
            "TARGET",
            &loaded.profile,
        )
        .unwrap();
        let t2 = t1.clone();
        let edits = vec![
            TxEdit::CandidateToken {
                token: t1,
                text: "AAAAAA".into(),
            },
            TxEdit::CandidateToken {
                token: t2,
                text: "BBBBBB".into(),
            },
        ];
        let error = match prepare_transactional_candidate(loaded, None, &edits, None) {
            Ok(_) => panic!("expected overlapping_edit or duplicate_edit_range"),
            Err(error) => error,
        };
        assert!(
            error.code == "overlapping_edit" || error.code == "duplicate_edit_range",
            "{}",
            error.code
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f02_unique_replace_requires_and_validates_expect_hash() {
        let root = temp_dir("f02-hash");
        let file = root.join("a.txt");
        fs::write(&file, "old\n").unwrap();
        let edits = vec![TxEdit::UniqueReplace {
            old: "old".into(),
            new: "new".into(),
            occurrence: None,
        }];

        // Missing hash: rejected before any write.
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let error = match prepare_transactional_candidate(loaded, None, &edits, None) {
            Ok(_) => panic!("expected hash_required"),
            Err(error) => error,
        };
        assert_eq!(error.code, "hash_required");
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");

        // Wrong (all-zero) hash: rejected before any write.
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let zero = "0".repeat(64);
        let error = match prepare_transactional_candidate(loaded, None, &edits, Some(&zero)) {
            Ok(_) => panic!("expected hash_mismatch"),
            Err(error) => error,
        };
        assert_eq!(error.code, "hash_mismatch");
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");

        // Stale hash after an external modification: rejected.
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let stale = loaded.profile.sha256.clone();
        fs::write(&file, "old\nplus\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let error = match prepare_transactional_candidate(loaded, None, &edits, Some(&stale)) {
            Ok(_) => panic!("expected hash_mismatch for stale revision"),
            Err(error) => error,
        };
        assert_eq!(error.code, "hash_mismatch");
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\nplus\n");

        // Valid hash from the establishing read: succeeds.
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let fresh = loaded.profile.sha256.clone();
        let prepared = prepare_transactional_candidate(loaded, None, &edits, Some(&fresh)).unwrap();
        assert_eq!(prepared.updated_text, "new\nplus\n");

        // Explicitly provided hashes are never silently ignored for
        // token-only edits either.
        fs::write(&file, "one\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let token = selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            1,
            "one\n",
            &loaded.profile,
        )
        .unwrap();
        let token_edits = vec![TxEdit::SelectionToken {
            token,
            text: "ONE\n".into(),
        }];
        let error = match prepare_transactional_candidate(
            loaded,
            None,
            &token_edits,
            Some(&"f".repeat(64)),
        ) {
            Ok(_) => panic!("expected hash_mismatch for explicit wrong hash"),
            Err(error) => error,
        };
        assert_eq!(error.code, "hash_mismatch");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f02_mixed_token_and_unique_replace_edits_commit() {
        let root = temp_dir("f02-mixed");
        let file = root.join("a.txt");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let revision = loaded.profile.sha256.clone();
        let token = selection_token::mint_selection_token(
            &loaded.path,
            None,
            3,
            3,
            "three\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![
            TxEdit::UniqueReplace {
                old: "one".into(),
                new: "ONE".into(),
                occurrence: None,
            },
            TxEdit::SelectionToken {
                token,
                text: "THREE\n".into(),
            },
        ];
        let prepared =
            prepare_transactional_candidate(loaded, None, &edits, Some(&revision)).unwrap();
        assert_eq!(prepared.updated_text, "ONE\ntwo\nTHREE\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f05_transactional_patch_rejects_bad_new_coordinates_like_strict_patch() {
        let root = temp_dir("f05-coords");
        let file = root.join("a.txt");
        fs::write(&file, "a\nb\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let revision = loaded.profile.sha256.clone();
        let edits = vec![TxEdit::Patch {
            patch: "@@ -1 +9 @@\n-a\n+X\n".into(),
        }];
        let error = match prepare_transactional_candidate(loaded, None, &edits, Some(&revision)) {
            Ok(_) => panic!("expected patch_coordinate_mismatch"),
            Err(error) => error,
        };
        assert_eq!(error.code, "patch_coordinate_mismatch");
        assert_eq!(fs::read_to_string(&file).unwrap(), "a\nb\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f05_transactional_patch_rejects_eof_no_newline_misuse_like_strict_patch() {
        let root = temp_dir("f05-eof");
        let file = root.join("a.txt");
        fs::write(&file, "a\nb\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let revision = loaded.profile.sha256.clone();
        let edits = vec![TxEdit::Patch {
            patch: "@@ -1 +1 @@\n-a\n+X\n\\ No newline at end of file\n".into(),
        }];
        let error = match prepare_transactional_candidate(loaded, None, &edits, Some(&revision)) {
            Ok(_) => panic!("expected patch_eof_mismatch"),
            Err(error) => error,
        };
        assert_eq!(error.code, "patch_eof_mismatch");
        assert_eq!(fs::read_to_string(&file).unwrap(), "a\nb\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e43_caret_and_selection_at_same_start_materialize_deterministically() {
        // A zero-width caret before line 1 composes before the replacement of
        // line 1: snapshot-faithful ordering yields X\nZ\nB\n, never a drift
        // error or an ordering-dependent result.
        let root = temp_dir("e43-caret-same-start");
        let file = root.join("a.txt");
        fs::write(&file, "A\nB\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let caret =
            selection_token::mint_selection_token(&loaded.path, None, 1, 1, "", &loaded.profile)
                .unwrap();
        let selection =
            selection_token::mint_selection_token(&loaded.path, None, 1, 1, "A\n", &loaded.profile)
                .unwrap();
        let edits = vec![
            TxEdit::SelectionToken {
                token: caret,
                text: "X\n".into(),
            },
            TxEdit::SelectionToken {
                token: selection,
                text: "Z\n".into(),
            },
        ];
        let prepared = prepare_transactional_candidate(loaded, None, &edits, None).unwrap();
        assert_eq!(prepared.updated_text, "X\nZ\nB\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f05_same_patch_semantics_across_strict_transactional_and_resolver() {
        // One accepted patch must yield the same bytes through every entry;
        // one miscompiled new coordinate must be rejected everywhere.
        let good = "@@ -1 +1 @@\n-a\n+X\n";
        let bad = "@@ -1 +9 @@\n-a\n+X\n";

        // Strict patch path.
        let strict =
            crate::unified_diff::parse_and_apply_unified_diff("a\nb\n", good, "lf").unwrap();
        assert_eq!(strict.text, "X\nb\n");
        let error =
            crate::unified_diff::parse_and_apply_unified_diff("a\nb\n", bad, "lf").unwrap_err();
        assert_eq!(error.code, "patch_coordinate_mismatch");

        // Transactional patch edit: the preview matches the strict result and
        // the bad coordinate is refused before any write.
        let root = temp_dir("f05-cross");
        let file = root.join("a.txt");
        fs::write(&file, "a\nb\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let revision = loaded.profile.sha256.clone();
        let prepared = prepare_transactional_candidate(
            crate::profile::load_file(&file, None).unwrap(),
            None,
            &[TxEdit::Patch { patch: good.into() }],
            Some(&revision),
        )
        .unwrap();
        assert_eq!(prepared.updated_text, "X\nb\n");
        let error = match prepare_transactional_candidate(
            crate::profile::load_file(&file, None).unwrap(),
            None,
            &[TxEdit::Patch { patch: bad.into() }],
            Some(&revision),
        ) {
            Ok(_) => panic!("bad new coordinate must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code, "patch_coordinate_mismatch");
        assert_eq!(fs::read_to_string(&file).unwrap(), "a\nb\n");

        // A resolver commit on the same snapshot writes what strict computed.
        fs::write(&file, "a\nb\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let revision = loaded.profile.sha256.clone();
        let result = crate::patch_resolver::resolve_patch_with(
            &loaded,
            good,
            Some(&revision),
            crate::patch_resolver::ResolvePatchOptions {
                commit: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result["verified"]["ok"], serde_json::Value::Bool(true));
        assert_eq!(fs::read_to_string(&file).unwrap(), "X\nb\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e43_caret_frontiers_materialize_deterministically() {
        // Zero-width insertions at file frontiers compose deterministically
        // from the immutable snapshot instead of reporting external drift.
        let root = temp_dir("e43-caret-frontiers");
        // Empty file: the line-1 caret is insertable.
        let file = root.join("empty.txt");
        fs::write(&file, "").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let caret =
            selection_token::mint_selection_token(&loaded.path, None, 1, 1, "", &loaded.profile)
                .unwrap();
        let prepared = prepare_transactional_candidate(
            crate::profile::load_file(&file, None).unwrap(),
            None,
            &[TxEdit::SelectionToken {
                token: caret,
                text: "X\n".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(prepared.updated_text, "X\n");
        // End of file: a caret one line past the final terminator inserts
        // at the EOF boundary.
        let file = root.join("eof.txt");
        fs::write(&file, "A\nB\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let caret =
            selection_token::mint_selection_token(&loaded.path, None, 3, 3, "", &loaded.profile)
                .unwrap();
        let prepared = prepare_transactional_candidate(
            crate::profile::load_file(&file, None).unwrap(),
            None,
            &[TxEdit::SelectionToken {
                token: caret,
                text: "X\n".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(prepared.updated_text, "A\nB\nX\n");
        // Two zero-width carets at the identical offset are refused by the
        // preflight with an accurate conflict, before any candidate exists.
        let file = root.join("two.txt");
        fs::write(&file, "A\nB\n").unwrap();
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let first =
            selection_token::mint_selection_token(&loaded.path, None, 1, 1, "", &loaded.profile)
                .unwrap();
        let second =
            selection_token::mint_selection_token(&loaded.path, None, 1, 1, "", &loaded.profile)
                .unwrap();
        let error = match prepare_transactional_candidate(
            crate::profile::load_file(&file, None).unwrap(),
            None,
            &[
                TxEdit::SelectionToken {
                    token: first,
                    text: "X\n".into(),
                },
                TxEdit::SelectionToken {
                    token: second,
                    text: "Y\n".into(),
                },
            ],
            None,
        ) {
            Ok(_) => panic!("identical zero-width ranges must be refused in preflight"),
            Err(error) => error,
        };
        assert_eq!(error.code, "duplicate_edit_range");
        assert_eq!(fs::read_to_string(&file).unwrap(), "A\nB\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f02_legacy_encoding_unique_replace_requires_revision() {
        // Old/new edits on a legacy (GBK) profile enforce the same revision
        // contract as UTF-8 files; a valid revision commits the decoded view.
        let root = temp_dir("f02-gbk");
        fs::write(
            root.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"gbk\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        let file = root.join("legacy.txt");
        // "旧\n" encoded as GBK.
        fs::write(&file, [0xBE_u8, 0xC9, 0x0A]).unwrap();
        let edits = vec![TxEdit::UniqueReplace {
            old: "旧".into(),
            new: "新".into(),
            occurrence: None,
        }];
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let error = match prepare_transactional_candidate(loaded, None, &edits, None) {
            Ok(_) => panic!("expected hash_required for legacy encoding"),
            Err(error) => error,
        };
        assert_eq!(error.code, "hash_required");
        assert_eq!(fs::read(&file).unwrap(), vec![0xBE_u8, 0xC9, 0x0A]);
        let loaded = crate::profile::load_file(&file, None).unwrap();
        let revision = loaded.profile.sha256.clone();
        let prepared =
            prepare_transactional_candidate(loaded, None, &edits, Some(&revision)).unwrap();
        assert_eq!(prepared.updated_text, "新\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e71_rejects_mixed_candidate_and_selection_in_one_edit_object() {
        let error = match parse_tx_edits(&[serde_json::json!({
            "candidate_token": "uect1.x.y",
            "selection_token": "uest1.x.y",
            "text": "nope\n"
        })]) {
            Ok(_) => panic!("expected invalid_edit"),
            Err(error) => error,
        };
        assert_eq!(error.code, "invalid_edit");
        assert!(error.message.contains("must not mix"));
    }
}
