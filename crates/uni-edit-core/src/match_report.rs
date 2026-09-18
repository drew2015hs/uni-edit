//! Shared match-location reporting for find and replace surfaces (A80).
//!
//! `read --find`, the structured replace path, quick replace, and the
//! transactional apply all report literal-match ambiguity with the same
//! bounded location list, so a caller never needs a re-read to enumerate
//! candidates.

use serde_json::{Value, json};

/// Upper bound on reported match locations per ambiguous response, shared by
/// every surface (the typed result budget is frozen against it).
pub const MAX_FIND_MATCH_LOCATIONS: usize = 8;

pub fn compact_match_locations(text: &str, positions: &[usize]) -> Vec<Value> {
    let bytes = text.as_bytes();
    let mut locations = Vec::new();
    let mut scan = 0usize;
    let mut line_number = 1i64;
    let mut line_start = 0usize;
    for (offset, &position) in positions.iter().enumerate() {
        while scan < position {
            let byte = bytes[scan];
            if byte != b'\r' && byte != b'\n' {
                scan += 1;
                continue;
            }
            let next_line_start =
                if byte == b'\r' && scan + 1 < bytes.len() && bytes[scan + 1] == b'\n' {
                    scan + 2
                } else {
                    scan + 1
                };
            if next_line_start > position {
                scan = position;
                break;
            }
            line_number += 1;
            line_start = next_line_start;
            scan = next_line_start;
        }
        let column = text[line_start..position].chars().count() as i64 + 1;
        // Bounded, distinguishable context for candidate selection (E7): the
        // complete matched line without its terminator, clipped at a char
        // boundary with an explicit truncation flag. Display-only; the
        // candidate token still binds the exact match span.
        let mut content_end = position;
        while content_end < bytes.len()
            && bytes[content_end] != b'\r'
            && bytes[content_end] != b'\n'
        {
            content_end += 1;
        }
        let raw = &text[line_start..content_end];
        let (preview, preview_truncated) = crate::candidate_token::bounded_preview(raw);
        locations.push(json!({
            "occurrence": offset as i64 + 1,
            "line": line_number,
            "column": column,
            "preview": preview,
            "preview_truncated": preview_truncated,
        }));
    }
    locations
}

/// Details for an ambiguous literal match on a replace-shaped surface: the
/// total match count, the bounded location list, a truncation flag when more
/// matches exist than reported locations, and the current file revision.
pub fn ambiguity_details(text: &str, positions: &[usize], revision: &str) -> Vec<(String, Value)> {
    let mut details = vec![
        ("revision".to_string(), json!(revision)),
        ("matches".to_string(), json!(positions.len())),
    ];
    let reported = &positions[..positions.len().min(MAX_FIND_MATCH_LOCATIONS)];
    let locations = compact_match_locations(text, reported);
    let truncated = positions.len() > locations.len();
    details.push(("locations".to_string(), json!(locations)));
    if truncated {
        details.push(("locations_truncated".to_string(), json!(true)));
    }
    details
}

/// Details for a literal miss on a replace-shaped surface: the current file
/// revision, the byte count of the searched text, and a hint when the
/// supplied old text carries leading or trailing whitespace.
pub fn miss_details(old: &str, searched_bytes: usize, revision: &str) -> Vec<(String, Value)> {
    let mut details = vec![
        ("revision".to_string(), json!(revision)),
        ("searched_bytes".to_string(), json!(searched_bytes)),
    ];
    if old.starts_with(char::is_whitespace) || old.ends_with(char::is_whitespace) {
        details.push((
            "hint".to_string(),
            json!("old text has leading/trailing whitespace; check indentation"),
        ));
    }
    details
}
