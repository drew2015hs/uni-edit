//! Transactional single-file typed apply compiler (E4.0 / ADR-0060).
//!
//! Compiles non-overlapping selection-token and unique replaces against one
//! immutable snapshot, then builds a single PreparedCandidate for preview or
//! publish. Legacy sequential apply-spec semantics stay untouched.

use crate::candidate::{self, PreparedCandidate};
use crate::profile::LoadedFile;
use crate::selection_token;
use crate::structured_edit;
use crate::successor_proof::{self, LineRange};
use crate::verify;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// One edit accepted by the E4.0 snapshot compiler.
#[derive(Clone, Debug)]
pub enum TxEdit {
    SelectionToken { token: String, text: String },
    UniqueReplace {
        old: String,
        new: String,
        occurrence: Option<i64>,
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
    edit_index: usize,
}

#[derive(Clone, Debug)]
struct TransactionalPlan {
    spans: Vec<CompiledSpan>,
    prior_scope_union: Option<LineRange>,
    match_count: usize,
    last_active_old: String,
    active_occurrence: usize,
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

/// Parse the typed E4.0 `edits` array. Rejects unknown shapes fail-closed.
pub fn parse_tx_edits(edits: &[Value]) -> UeResult<Vec<TxEdit>> {
    if edits.is_empty() {
        return Err(empty_edits());
    }
    let mut parsed = Vec::with_capacity(edits.len());
    for (offset, edit) in edits.iter().enumerate() {
        let index = offset + 1;
        let object = edit.as_object().ok_or_else(|| {
            invalid_edit(format!("edit #{index} must be a JSON object"))
        })?;
        let has_token = object.contains_key("selection_token");
        let has_old = object.contains_key("old");
        let has_new = object.contains_key("new");
        if has_token {
            if has_old || has_new {
                return Err(invalid_edit(format!(
                    "edit #{index} must not mix selection_token with old/new"
                )));
            }
            let token = require_edit_string(object, "selection_token", index)?;
            let text = require_edit_string(object, "text", index)?;
            reject_unknown_keys(object, &["selection_token", "text"], index)?;
            parsed.push(TxEdit::SelectionToken {
                token: token.to_string(),
                text: text.to_string(),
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
            "edit #{index} requires selection_token+text or old+new"
        )));
    }
    Ok(parsed)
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

fn optional_edit_occurrence(
    object: &Map<String, Value>,
    index: usize,
) -> UeResult<Option<i64>> {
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
    Err(invalid_edit(format!(
        "edit #{index} has unknown field(s): {}",
        unknown
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

fn compile_transactional_edits(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
) -> UeResult<TransactionalPlan> {
    if edits.is_empty() {
        return Err(empty_edits());
    }
    let (_, target_newline) =
        verify::parse_newline_policy(&loaded.rule.newline, &loaded.profile.dominant_newline)?;
    let mut spans = Vec::with_capacity(edits.len());
    let mut expected_revision: Option<String> = None;
    let mut match_count = 0usize;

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
                let normalized_new =
                    structured_edit::normalize_newlines(text, &target_newline)?;
                match_count += 1;
                spans.push(CompiledSpan {
                    byte_start: validated.byte_start,
                    byte_end: validated.byte_end,
                    old_text: validated.selection_text,
                    new_text: normalized_new,
                    occurrence: validated.occurrence as usize,
                    prior_scope: Some(validated.prior_scope),
                    edit_index: index,
                });
            }
            TxEdit::UniqueReplace {
                old,
                new,
                occurrence,
            } => {
                let (matches, active_old) =
                    resolve_unique_matches(&loaded.text, old, &target_newline)?;
                let selected = resolve_unique_occurrence(matches.len(), *occurrence, index)?;
                let byte_start = matches[selected];
                let byte_end = byte_start + active_old.len();
                let normalized_new =
                    structured_edit::normalize_newlines(new, &target_newline)?;
                let prior_scope = successor_proof::line_range_for_byte_span(
                    &loaded.text,
                    byte_start,
                    byte_end,
                )
                .ok();
                match_count += matches.len();
                spans.push(CompiledSpan {
                    byte_start,
                    byte_end,
                    old_text: active_old,
                    new_text: normalized_new,
                    occurrence: selected + 1,
                    prior_scope,
                    edit_index: index,
                });
            }
        }
    }

    if let Some(revision) = expected_revision.as_ref() {
        if revision != &loaded.profile.sha256 {
            return Err(mixed_revision(
                "selection token revision does not match the loaded snapshot",
            ));
        }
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

    Ok(TransactionalPlan {
        spans,
        prior_scope_union,
        match_count,
        last_active_old: envelope_old,
        active_occurrence: envelope_occurrence,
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
) -> UeResult<(Vec<usize>, String)> {
    if old_text.is_empty() {
        return Err(UniEditError::new("invalid_edit", "old text must not be empty"));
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
        return Err(UniEditError::new("target_not_found", "target text not found"));
    }
    Ok((matches, normalized))
}

fn resolve_unique_occurrence(
    match_count: usize,
    occurrence: Option<i64>,
    index: usize,
) -> UeResult<usize> {
    match occurrence {
        None if match_count == 1 => Ok(0),
        None => Err(UniEditError::new(
            "ambiguous_match",
            format!(
                "edit #{index} target text matched {match_count} times; specify occurrence"
            ),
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
    ordered.sort_by(|left, right| right.byte_start.cmp(&left.byte_start));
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

/// Compile E4.0 edits against one loaded snapshot into a verified candidate.
pub fn prepare_transactional_candidate(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
) -> UeResult<PreparedCandidate> {
    let plan = compile_transactional_edits(&loaded, config_path, edits)?;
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
    Ok(prepared)
}

/// Preview the E4.0 candidate without writing.
pub fn preview_transactional(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
    max_diff_lines: i64,
) -> UeResult<Map<String, Value>> {
    let prepared = prepare_transactional_candidate(loaded, config_path, edits)?;
    prepared.preview_payload(max_diff_lines)
}

/// Publish the E4.0 candidate once.
pub fn publish_transactional(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    edits: &[TxEdit],
) -> UeResult<Map<String, Value>> {
    let prepared = prepare_transactional_candidate(loaded, config_path, edits)?;
    crate::publication::publish_prepared(&prepared)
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
        let error = match prepare_transactional_candidate(loaded, None, &edits) {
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
        let prepared = prepare_transactional_candidate(loaded, None, &edits).unwrap();
        assert_eq!(prepared.updated_text, "ONE\nTWO\nTHREE\n");
        assert!(prepared.prior_scope.is_some());
        let scope = prepared.prior_scope.unwrap();
        assert_eq!(scope.start, 1);
        assert_eq!(scope.end, 3);
    }
}
