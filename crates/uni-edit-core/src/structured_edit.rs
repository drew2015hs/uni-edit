// Pure structured text transformations shared by preview and writes (ADR-0044).

use crate::profile::LoadedFile;
use crate::verify;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const REPLACE_OLD: [&str; 3] = ["old", "target", "anchor"];
const REPLACE_NEW: [&str; 3] = ["new", "replacement", "text"];
const INSERT_ANCHOR: [&str; 3] = ["anchor", "target", "old"];
const INSERT_TEXT: [&str; 3] = ["text", "new", "insert"];
const SPAN_START: [&str; 3] = ["start", "start_char", "start_offset"];
const SPAN_END: [&str; 3] = ["end", "end_char", "end_offset"];
const BYTE_START: [&str; 3] = ["start_byte", "byte_start", "start"];
const BYTE_END: [&str; 3] = ["end_byte", "byte_end", "end"];
const EXPECTED_OLD: [&str; 2] = ["old", "expected_old"];
const EXPECTED_OLD_HEX: [&str; 2] = ["old_hex", "expected_old_hex"];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditOutcome {
    pub text: String,
    pub match_count: usize,
    pub active_old: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StructuredText {
    pub text: String,
    pub match_count: usize,
    pub last_active_old: String,
}

pub fn prepare_structured_apply_text(
    loaded: &LoadedFile,
    edits: &[Map<String, Value>],
) -> UeResult<StructuredText> {
    let (_, target_newline) =
        verify::parse_newline_policy(&loaded.rule.newline, &loaded.profile.dominant_newline)?;
    let write_bom = verify::resolve_write_bom(&loaded.rule.encoding, &loaded.profile.bom)?;
    let mut text = loaded.text.clone();
    let mut total_matches = 0;
    let mut last_active_old = String::new();
    for (offset, edit) in edits.iter().enumerate() {
        let outcome = apply_structured_edit(
            &text,
            edit,
            offset + 1,
            &target_newline,
            &loaded.profile.encoding,
            write_bom,
            &loaded.profile.sha256,
        )?;
        text = outcome.text;
        total_matches += outcome.match_count;
        last_active_old = outcome.active_old;
    }
    text = apply_newline_write_policy(&loaded.rule.newline, &text)?;
    Ok(StructuredText {
        text,
        match_count: total_matches,
        last_active_old,
    })
}

pub fn apply_structured_edit(
    haystack: &str,
    edit: &Map<String, Value>,
    index: usize,
    target_newline: &str,
    encoding: &str,
    bom: &str,
    revision: &str,
) -> UeResult<EditOutcome> {
    validate_edit_schema(edit, index)?;
    let edit_type = edit_type(edit, index)?;
    let occurrence = optional_occurrence(edit, index)?;

    match edit_type.as_str() {
        "replace" => apply_replace(
            haystack,
            required_string_any(edit, &REPLACE_OLD, index)?,
            required_string_any(edit, &REPLACE_NEW, index)?,
            target_newline,
            occurrence,
            revision,
        ),
        "insert_before" | "insert_after" => apply_insert(
            haystack,
            required_string_any(edit, &INSERT_ANCHOR, index)?,
            required_string_any(edit, &INSERT_TEXT, index)?,
            edit_type == "insert_before",
            target_newline,
            occurrence,
            revision,
        ),
        "replace_span" => apply_replace_span(
            haystack,
            required_integer_any(edit, &SPAN_START, index)?,
            required_integer_any(edit, &SPAN_END, index)?,
            required_string_any(edit, &REPLACE_NEW, index)?,
            optional_string_any(edit, &EXPECTED_OLD, index)?,
            target_newline,
        ),
        "replace_bytes" | "replace_byte_span" => apply_replace_bytes(
            haystack,
            required_integer_any(edit, &BYTE_START, index)?,
            required_integer_any(edit, &BYTE_END, index)?,
            required_string_any(edit, &REPLACE_NEW, index)?,
            optional_string_any(edit, &EXPECTED_OLD, index)?,
            optional_string_any(edit, &EXPECTED_OLD_HEX, index)?,
            target_newline,
            encoding,
            bom,
        ),
        _ => Err(UniEditError::new(
            "unsupported_edit",
            format!("unsupported edit type: {edit_type}"),
        )),
    }
}

pub fn validate_edit_schema(edit: &Map<String, Value>, index: usize) -> UeResult<()> {
    let edit_type = edit_type(edit, index)?;
    match edit_type.as_str() {
        "replace" => {
            reject_unknown(
                edit,
                &[
                    "type",
                    "occurrence",
                    "old",
                    "target",
                    "anchor",
                    "new",
                    "replacement",
                    "text",
                ],
                &format!("edit #{index}"),
            )?;
            validate_alias_group(edit, &REPLACE_OLD, index, true)?;
            validate_alias_group(edit, &REPLACE_NEW, index, true)?;
            required_string_any(edit, &REPLACE_OLD, index)?;
            required_string_any(edit, &REPLACE_NEW, index)?;
            optional_occurrence(edit, index)?;
        }
        "insert_before" | "insert_after" => {
            reject_unknown(
                edit,
                &[
                    "type",
                    "occurrence",
                    "anchor",
                    "target",
                    "old",
                    "text",
                    "new",
                    "insert",
                ],
                &format!("edit #{index}"),
            )?;
            validate_alias_group(edit, &INSERT_ANCHOR, index, true)?;
            validate_alias_group(edit, &INSERT_TEXT, index, true)?;
            required_string_any(edit, &INSERT_ANCHOR, index)?;
            required_string_any(edit, &INSERT_TEXT, index)?;
            optional_occurrence(edit, index)?;
        }
        "replace_span" => {
            reject_unknown(
                edit,
                &[
                    "type",
                    "start",
                    "start_char",
                    "start_offset",
                    "end",
                    "end_char",
                    "end_offset",
                    "new",
                    "replacement",
                    "text",
                    "old",
                    "expected_old",
                ],
                &format!("edit #{index}"),
            )?;
            validate_alias_group(edit, &SPAN_START, index, true)?;
            validate_alias_group(edit, &SPAN_END, index, true)?;
            validate_alias_group(edit, &REPLACE_NEW, index, true)?;
            validate_alias_group(edit, &EXPECTED_OLD, index, false)?;
            required_integer_any(edit, &SPAN_START, index)?;
            required_integer_any(edit, &SPAN_END, index)?;
            required_string_any(edit, &REPLACE_NEW, index)?;
            optional_string_any(edit, &EXPECTED_OLD, index)?;
        }
        "replace_bytes" | "replace_byte_span" => {
            reject_unknown(
                edit,
                &[
                    "type",
                    "start_byte",
                    "byte_start",
                    "start",
                    "end_byte",
                    "byte_end",
                    "end",
                    "new",
                    "replacement",
                    "text",
                    "old",
                    "expected_old",
                    "old_hex",
                    "expected_old_hex",
                ],
                &format!("edit #{index}"),
            )?;
            validate_alias_group(edit, &BYTE_START, index, true)?;
            validate_alias_group(edit, &BYTE_END, index, true)?;
            validate_alias_group(edit, &REPLACE_NEW, index, true)?;
            validate_alias_group(edit, &EXPECTED_OLD, index, false)?;
            validate_alias_group(edit, &EXPECTED_OLD_HEX, index, false)?;
            required_integer_any(edit, &BYTE_START, index)?;
            required_integer_any(edit, &BYTE_END, index)?;
            required_string_any(edit, &REPLACE_NEW, index)?;
            optional_string_any(edit, &EXPECTED_OLD, index)?;
            optional_string_any(edit, &EXPECTED_OLD_HEX, index)?;
        }
        _ => {
            return Err(UniEditError::new(
                "unsupported_edit",
                format!("unsupported edit type: {edit_type}"),
            ));
        }
    }
    Ok(())
}

pub fn reject_unknown(
    payload: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
) -> UeResult<()> {
    let allowed: BTreeSet<&str> = allowed.iter().copied().collect();
    let unknown: Vec<&str> = payload
        .keys()
        .map(String::as_str)
        .filter(|key| !allowed.contains(key))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let keys = unknown
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(UniEditError::new(
        "invalid_spec",
        format!("unknown field(s) in {context}: {keys}"),
    ))
}

pub fn normalize_newlines(text: &str, newline_style: &str) -> UeResult<String> {
    let canonical = text.replace("\r\n", "\n").replace('\r', "\n");
    match newline_style {
        "lf" => Ok(canonical),
        "crlf" => Ok(canonical.replace('\n', "\r\n")),
        "cr" => Ok(canonical.replace('\n', "\r")),
        _ => Err(UniEditError::new(
            "invalid_config",
            format!("unsupported newline style: {newline_style}"),
        )),
    }
}

pub fn apply_newline_write_policy(rule_newline: &str, text: &str) -> UeResult<String> {
    let (mode, newline_style) = verify::parse_newline_policy(rule_newline, "none")?;
    if mode == "migrate" {
        normalize_newlines(text, &newline_style)
    } else {
        Ok(text.to_string())
    }
}

fn apply_replace(
    haystack: &str,
    old_text: &str,
    new_text: &str,
    target_newline: &str,
    occurrence: Option<i128>,
    revision: &str,
) -> UeResult<EditOutcome> {
    let (matches, active_old) =
        find_matching_text(haystack, old_text, target_newline, "old text", revision)?;
    let selected = resolve_occurrence(haystack, &matches, occurrence, revision)?;
    let position = matches[selected];
    let normalized_new = normalize_newlines(new_text, target_newline)?;
    let mut updated =
        String::with_capacity(haystack.len() - active_old.len() + normalized_new.len());
    updated.push_str(&haystack[..position]);
    updated.push_str(&normalized_new);
    updated.push_str(&haystack[position + active_old.len()..]);
    Ok(EditOutcome {
        text: updated,
        match_count: matches.len(),
        active_old,
    })
}

fn apply_insert(
    haystack: &str,
    anchor_text: &str,
    insert_text: &str,
    before: bool,
    target_newline: &str,
    occurrence: Option<i128>,
    revision: &str,
) -> UeResult<EditOutcome> {
    let (matches, active_anchor) = find_matching_text(
        haystack,
        anchor_text,
        target_newline,
        "anchor text",
        revision,
    )?;
    let selected = resolve_occurrence(haystack, &matches, occurrence, revision)?;
    let anchor_position = matches[selected];
    let position = if before {
        anchor_position
    } else {
        anchor_position + active_anchor.len()
    };
    let normalized_insert = normalize_newlines(insert_text, target_newline)?;
    let mut updated = String::with_capacity(haystack.len() + normalized_insert.len());
    updated.push_str(&haystack[..position]);
    updated.push_str(&normalized_insert);
    updated.push_str(&haystack[position..]);
    Ok(EditOutcome {
        text: updated,
        match_count: matches.len(),
        active_old: active_anchor,
    })
}

fn apply_replace_span(
    haystack: &str,
    start: i128,
    end: i128,
    new_text: &str,
    expected_old: Option<&str>,
    target_newline: &str,
) -> UeResult<EditOutcome> {
    let limit = haystack.chars().count();
    let (start, end) = validated_span(start, end, limit, "character")?;
    let start_byte = char_byte_index(haystack, start);
    let end_byte = char_byte_index(haystack, end);
    let actual_old = &haystack[start_byte..end_byte];
    if let Some(expected_old) = expected_old {
        let normalized_expected = normalize_newlines(expected_old, target_newline)?;
        if actual_old != expected_old && actual_old != normalized_expected {
            return Err(UniEditError::new(
                "span_mismatch",
                "replace_span expected old text did not match",
            ));
        }
    }
    let normalized_new = normalize_newlines(new_text, target_newline)?;
    let mut updated =
        String::with_capacity(haystack.len() - actual_old.len() + normalized_new.len());
    updated.push_str(&haystack[..start_byte]);
    updated.push_str(&normalized_new);
    updated.push_str(&haystack[end_byte..]);
    Ok(EditOutcome {
        text: updated,
        match_count: 1,
        active_old: actual_old.to_string(),
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_replace_bytes(
    haystack: &str,
    start: i128,
    end: i128,
    new_text: &str,
    expected_old: Option<&str>,
    expected_old_hex: Option<&str>,
    target_newline: &str,
    encoding: &str,
    bom: &str,
) -> UeResult<EditOutcome> {
    let current_raw = verify::encode_text(haystack, encoding, bom)?;
    let (start, end) = validated_span(start, end, current_raw.len(), "byte")?;
    let actual_old = &current_raw[start..end];
    if let Some(expected_old) = expected_old {
        let normalized_expected = normalize_newlines(expected_old, target_newline)?;
        let expected_bytes = verify::encode_text(&normalized_expected, encoding, "none")?;
        if actual_old != expected_bytes {
            return Err(UniEditError::new(
                "span_mismatch",
                "replace_bytes expected old text did not match",
            ));
        }
    }
    if let Some(expected_old_hex) = expected_old_hex {
        let expected_bytes = parse_python_hex(expected_old_hex)?;
        if actual_old != expected_bytes {
            return Err(UniEditError::new(
                "span_mismatch",
                "replace_bytes expected old bytes did not match",
            ));
        }
    }
    let normalized_new = normalize_newlines(new_text, target_newline)?;
    let replacement = verify::encode_text(&normalized_new, encoding, "none")?;
    let mut updated_raw =
        Vec::with_capacity(current_raw.len() - actual_old.len() + replacement.len());
    updated_raw.extend_from_slice(&current_raw[..start]);
    updated_raw.extend_from_slice(&replacement);
    updated_raw.extend_from_slice(&current_raw[end..]);
    let updated_text = crate::profile::decode_text(&updated_raw, encoding, bom)?;
    Ok(EditOutcome {
        text: updated_text,
        match_count: 1,
        active_old: hex(actual_old),
    })
}

fn find_matching_text(
    haystack: &str,
    text: &str,
    target_newline: &str,
    label: &str,
    revision: &str,
) -> UeResult<(Vec<usize>, String)> {
    if text.is_empty() {
        return Err(UniEditError::new(
            "invalid_edit",
            format!("{label} must not be empty"),
        ));
    }
    let exact_matches = find_occurrences(haystack, text);
    if !exact_matches.is_empty() {
        return Ok((exact_matches, text.to_string()));
    }
    let normalized = normalize_newlines(text, target_newline)?;
    let matches = find_occurrences(haystack, &normalized);
    if !matches.is_empty() {
        return Ok((matches, normalized));
    }
    Err(UniEditError::with_details(
        "target_not_found",
        "target text not found",
        crate::match_report::miss_details(text, haystack.len(), revision),
    ))
}

fn find_occurrences(haystack: &str, needle: &str) -> Vec<usize> {
    haystack
        .match_indices(needle)
        .map(|(index, _)| index)
        .collect()
}

fn resolve_occurrence(
    haystack: &str,
    matches: &[usize],
    occurrence: Option<i128>,
    revision: &str,
) -> UeResult<usize> {
    let match_count = matches.len();
    match occurrence {
        None if match_count == 1 => Ok(0),
        None => Err(UniEditError::with_details(
            "ambiguous_match",
            format!("target text matched {match_count} times; specify occurrence"),
            crate::match_report::ambiguity_details(haystack, matches, revision),
        )),
        Some(value) if value >= 1 && value <= match_count as i128 => Ok(value as usize - 1),
        Some(value) => Err(UniEditError::new(
            "occurrence_out_of_range",
            format!("occurrence {value} out of range; only {match_count} matches found"),
        )),
    }
}

fn validated_span(start: i128, end: i128, limit: usize, label: &str) -> UeResult<(usize, usize)> {
    if start < 0 || end < start || end > limit as i128 {
        return Err(UniEditError::new(
            "span_out_of_range",
            format!("invalid {label} span {start}:{end}; valid range is 0:{limit}"),
        ));
    }
    Ok((start as usize, end as usize))
}

fn char_byte_index(text: &str, character_index: usize) -> usize {
    if character_index == text.chars().count() {
        return text.len();
    }
    text.char_indices()
        .nth(character_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

fn edit_type(edit: &Map<String, Value>, index: usize) -> UeResult<String> {
    match edit.get("type") {
        None => Ok("replace".to_string()),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.trim().to_string()),
        _ => Err(UniEditError::new(
            "invalid_spec",
            format!("edit #{index} type must be a non-empty string"),
        )),
    }
}

fn validate_alias_group(
    payload: &Map<String, Value>,
    keys: &[&str],
    index: usize,
    required: bool,
) -> UeResult<()> {
    let present: Vec<&str> = keys
        .iter()
        .copied()
        .filter(|key| payload.contains_key(*key))
        .collect();
    if present.len() > 1 {
        let aliases = present
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(UniEditError::new(
            "invalid_spec",
            format!("edit #{index} contains conflicting aliases: {aliases}"),
        ));
    }
    if required && present.is_empty() {
        let expected = keys
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(" or ");
        return Err(UniEditError::new(
            "invalid_spec",
            format!("edit #{index} requires exactly one field from {expected}"),
        ));
    }
    Ok(())
}

fn required_string_any<'a>(
    payload: &'a Map<String, Value>,
    keys: &[&str],
    index: usize,
) -> UeResult<&'a str> {
    for key in keys {
        if let Some(value) = payload.get(*key) {
            return value.as_str().ok_or_else(|| {
                UniEditError::new(
                    "invalid_spec",
                    format!("edit #{index} requires string field '{key}'"),
                )
            });
        }
    }
    let expected = keys
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(" or ");
    Err(UniEditError::new(
        "invalid_spec",
        format!("edit #{index} requires string field {expected}"),
    ))
}

fn optional_string_any<'a>(
    payload: &'a Map<String, Value>,
    keys: &[&str],
    index: usize,
) -> UeResult<Option<&'a str>> {
    for key in keys {
        if payload.contains_key(*key) {
            return required_string_any(payload, &[*key], index).map(Some);
        }
    }
    Ok(None)
}

fn required_integer_any(
    payload: &Map<String, Value>,
    keys: &[&str],
    index: usize,
) -> UeResult<i128> {
    for key in keys {
        if let Some(value) = payload.get(*key) {
            let integer = value
                .as_i64()
                .map(i128::from)
                .or_else(|| value.as_u64().map(i128::from));
            return integer.ok_or_else(|| {
                UniEditError::new(
                    "invalid_spec",
                    format!("edit #{index} field '{key}' must be an integer"),
                )
            });
        }
    }
    let expected = keys
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(" or ");
    Err(UniEditError::new(
        "invalid_spec",
        format!("edit #{index} requires integer field {expected}"),
    ))
}

fn optional_occurrence(payload: &Map<String, Value>, index: usize) -> UeResult<Option<i128>> {
    let Some(value) = payload.get("occurrence") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let occurrence = value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from));
    match occurrence {
        Some(occurrence) if occurrence >= 1 => Ok(Some(occurrence)),
        _ => Err(UniEditError::new(
            "invalid_spec",
            format!("edit #{index} occurrence must be a positive integer"),
        )),
    }
}

fn parse_python_hex(value: &str) -> UeResult<Vec<u8>> {
    let mut output = Vec::new();
    let mut high = None;
    for character in value.chars() {
        if character.is_ascii_whitespace() {
            if high.is_some() {
                return Err(invalid_hex());
            }
            continue;
        }
        let Some(nibble) = character.to_digit(16).map(|value| value as u8) else {
            return Err(invalid_hex());
        };
        if let Some(high) = high.take() {
            output.push((high << 4) | nibble);
        } else {
            high = Some(nibble);
        }
    }
    if high.is_some() {
        return Err(invalid_hex());
    }
    Ok(output)
}

fn invalid_hex() -> UniEditError {
    UniEditError::new("invalid_spec", "replace_bytes expected hex is invalid")
}

fn hex(raw: &[u8]) -> String {
    raw.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn edit(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn schema_rejects_unknown_and_conflicting_aliases_before_execution() {
        let unknown = edit(json!({"old": "a", "new": "b", "extra": true}));
        let error = validate_edit_schema(&unknown, 1).unwrap_err();
        assert_eq!(error.code, "invalid_spec");
        assert_eq!(error.message, "unknown field(s) in edit #1: 'extra'");

        let aliases = edit(json!({"old": "a", "target": "a", "new": "b"}));
        let error = validate_edit_schema(&aliases, 2).unwrap_err();
        assert_eq!(error.code, "invalid_spec");
        assert_eq!(
            error.message,
            "edit #2 contains conflicting aliases: 'old', 'target'"
        );
    }

    #[test]
    fn non_overlapping_occurrences_and_unicode_scalar_spans_match_python() {
        let replace = edit(json!({"old": "aa", "new": "X", "occurrence": 2}));
        let result =
            apply_structured_edit("aaaaa", &replace, 1, "lf", "utf-8", "none", "").unwrap();
        assert_eq!(result.text, "aaXa");
        assert_eq!(result.match_count, 2);

        let span = edit(json!({
            "type": "replace_span",
            "start": 1,
            "end": 2,
            "old": "😀",
            "new": "X"
        }));
        let result = apply_structured_edit("a😀b", &span, 1, "lf", "utf-8", "none", "").unwrap();
        assert_eq!(result.text, "aXb");
    }

    #[test]
    fn byte_span_hex_and_encoding_failures_are_explicit() {
        let invalid_hex = edit(json!({
            "type": "replace_bytes",
            "start": 0,
            "end": 1,
            "old_hex": "f",
            "new": "x"
        }));
        let error =
            apply_structured_edit("a", &invalid_hex, 1, "lf", "utf-8", "none", "").unwrap_err();
        assert_eq!(error.code, "invalid_spec");

        let unencodable = edit(json!({"old": "a", "new": "😀"}));
        let outcome = apply_structured_edit("a", &unencodable, 1, "lf", "gbk", "none", "").unwrap();
        let error = verify::encode_text(&outcome.text, "gbk", "none").unwrap_err();
        assert_eq!(error.code, "encode_failed");
    }
}
