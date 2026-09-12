//! Exact text-structural candidate narrowing for find (E7.1 / ADR-0063).
//!
//! Constraints never normalize whitespace, Unicode, or newlines. They filter
//! exact literal matches after discovery and never auto-pick among survivors.

use crate::read::parse_line_range;
use crate::{UeResult, UniEditError};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindNarrowing {
    pub within_lines: Option<(i64, i64)>,
    pub after_anchor: Option<String>,
    pub before_anchor: Option<String>,
    pub enclosing: Option<String>,
    pub context_before: Option<String>,
    pub context_after: Option<String>,
}

impl FindNarrowing {
    pub fn is_empty(&self) -> bool {
        self.within_lines.is_none()
            && self.after_anchor.is_none()
            && self.before_anchor.is_none()
            && self.enclosing.is_none()
            && self.context_before.is_none()
            && self.context_after.is_none()
    }

    pub fn has_any(&self) -> bool {
        !self.is_empty()
    }
}

fn invalid_arguments(message: impl Into<String>) -> UniEditError {
    UniEditError::new("invalid_arguments", message)
}

fn require_non_empty_literal(name: &str, value: &str) -> UeResult<()> {
    if value.is_empty() {
        return Err(invalid_arguments(format!(
            "{name} must not be empty when provided"
        )));
    }
    if value.contains('\0') {
        return Err(invalid_arguments(format!("{name} must not contain NUL")));
    }
    Ok(())
}

/// Parse within_lines from a START-END or N string.
pub fn parse_within_lines_spec(spec: &str) -> UeResult<(i64, i64)> {
    parse_line_range(spec)
}

pub fn validate_find_narrowing(narrowing: &FindNarrowing) -> UeResult<()> {
    if let Some((start, end)) = narrowing.within_lines {
        if start < 1 || end < start {
            return Err(invalid_arguments(format!(
                "within_lines must be a valid 1-based range; got {start}-{end}"
            )));
        }
    }
    if let Some(anchor) = &narrowing.after_anchor {
        require_non_empty_literal("after_anchor", anchor)?;
    }
    if let Some(anchor) = &narrowing.before_anchor {
        require_non_empty_literal("before_anchor", anchor)?;
    }
    if let Some(enclosing) = &narrowing.enclosing {
        require_non_empty_literal("enclosing", enclosing)?;
    }
    if let Some(before) = &narrowing.context_before {
        require_non_empty_literal("context_before", before)?;
    }
    if let Some(after) = &narrowing.context_after {
        require_non_empty_literal("context_after", after)?;
    }
    Ok(())
}
fn line_bounds(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut bounds = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            bounds.push((start, i + 1));
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() || bytes.is_empty() {
        bounds.push((start, bytes.len()));
    }
    if bounds.is_empty() {
        bounds.push((0, 0));
    }
    bounds
}

fn line_number_at(bounds: &[(usize, usize)], offset: usize) -> i64 {
    for (idx, (start, end)) in bounds.iter().enumerate() {
        if offset >= *start && offset < *end {
            return (idx as i64) + 1;
        }
        if offset == *end && idx + 1 == bounds.len() {
            return (idx as i64) + 1;
        }
    }
    bounds.len() as i64
}

fn find_last_before(haystack: &str, needle: &str, before: usize) -> Option<usize> {
    if needle.is_empty() || before == 0 {
        return None;
    }
    let prefix = &haystack[..before];
    prefix.rfind(needle)
}

fn find_first_after(haystack: &str, needle: &str, after: usize) -> Option<usize> {
    if needle.is_empty() || after > haystack.len() {
        return None;
    }
    haystack[after..].find(needle).map(|rel| after + rel)
}

fn match_passes(
    text: &str,
    match_start: usize,
    match_len: usize,
    bounds: &[(usize, usize)],
    narrowing: &FindNarrowing,
) -> bool {
    let match_end = match_start + match_len;
    if let Some((start_line, end_line)) = narrowing.within_lines {
        let line = line_number_at(bounds, match_start);
        if line < start_line || line > end_line {
            return false;
        }
    }
    if let Some(anchor) = &narrowing.after_anchor {
        if find_last_before(text, anchor, match_start).is_none() {
            return false;
        }
    }
    if let Some(anchor) = &narrowing.before_anchor {
        if find_first_after(text, anchor, match_end).is_none() {
            return false;
        }
    }
    if let Some(enclosing) = &narrowing.enclosing {
        let mut search = 0usize;
        let mut contained = false;
        while let Some(rel) = text[search..].find(enclosing.as_str()) {
            let enc_start = search + rel;
            let enc_end = enc_start + enclosing.len();
            if match_start >= enc_start && match_end <= enc_end {
                contained = true;
                break;
            }
            search = enc_start + enclosing.len().max(1);
            if search >= text.len() {
                break;
            }
        }
        if !contained {
            return false;
        }
    }
    if let Some(before) = &narrowing.context_before {
        if match_start < before.len()
            || &text[match_start - before.len()..match_start] != before.as_str()
        {
            return false;
        }
    }
    if let Some(after) = &narrowing.context_after {
        if match_end + after.len() > text.len()
            || &text[match_end..match_end + after.len()] != after.as_str()
        {
            return false;
        }
    }
    true
}

/// Filter discovered match byte offsets with exact structural constraints.
pub fn filter_match_positions(
    text: &str,
    find: &str,
    positions: &[usize],
    narrowing: &FindNarrowing,
) -> UeResult<Vec<usize>> {
    validate_find_narrowing(narrowing)?;
    if narrowing.is_empty() {
        return Ok(positions.to_vec());
    }
    let bounds = line_bounds(text);
    let match_len = find.len();
    Ok(positions
        .iter()
        .copied()
        .filter(|&pos| match_passes(text, pos, match_len, &bounds, narrowing))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_positions(text: &str, find: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let mut search = 0usize;
        while let Some(rel) = text[search..].find(find) {
            let pos = search + rel;
            out.push(pos);
            search = pos + find.len().max(1);
            if search > text.len() {
                break;
            }
        }
        out
    }

    #[test]
    fn within_lines_keeps_only_in_range() {
        let text = "a target\nb target\nc target\n";
        let positions = collect_positions(text, "target");
        assert_eq!(positions.len(), 3);
        let narrowing = FindNarrowing {
            within_lines: Some((2, 2)),
            ..Default::default()
        };
        let filtered = filter_match_positions(text, "target", &positions, &narrowing).unwrap();
        assert_eq!(filtered, vec![positions[1]]);
    }

    #[test]
    fn after_and_before_anchors_exact() {
        let text = "alpha\ntarget\nmid\ntarget\nomega\n";
        let positions = collect_positions(text, "target");
        let narrowing = FindNarrowing {
            after_anchor: Some("mid".into()),
            before_anchor: Some("omega".into()),
            ..Default::default()
        };
        let filtered = filter_match_positions(text, "target", &positions, &narrowing).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0], positions[1]);
    }

    #[test]
    fn enclosing_requires_containment() {
        let text = "outer target; [inner target]; other target";
        let positions = collect_positions(text, "target");
        let narrowing = FindNarrowing {
            enclosing: Some("[inner target]".into()),
            ..Default::default()
        };
        let filtered = filter_match_positions(text, "target", &positions, &narrowing).unwrap();
        assert_eq!(filtered.len(), 1);
        assert!(filtered[0] > text.find('[').unwrap());
    }

    #[test]
    fn adjacent_context_exact_bytes() {
        let text = "xxTARGET_yy TARGET_zz";
        let positions = collect_positions(text, "TARGET");
        assert_eq!(positions.len(), 2);
        let narrowing = FindNarrowing {
            context_before: Some("xx".into()),
            context_after: Some("_yy".into()),
            ..Default::default()
        };
        let filtered = filter_match_positions(text, "TARGET", &positions, &narrowing).unwrap();
        assert_eq!(filtered, vec![positions[0]]);
    }

    #[test]
    fn empty_anchor_rejected() {
        let narrowing = FindNarrowing {
            after_anchor: Some(String::new()),
            ..Default::default()
        };
        let err = validate_find_narrowing(&narrowing).unwrap_err();
        assert_eq!(err.code, "invalid_arguments");
    }

    #[test]
    fn none_remaining_returns_empty_vec() {
        let text = "target one\ntarget two\n";
        let positions = collect_positions(text, "target");
        let narrowing = FindNarrowing {
            within_lines: Some((5, 6)),
            ..Default::default()
        };
        let filtered = filter_match_positions(text, "target", &positions, &narrowing).unwrap();
        assert!(filtered.is_empty());
    }

    #[test]
    fn empty_narrowing_preserves_order() {
        let text = "t t t";
        let positions = collect_positions(text, "t");
        let narrowing = FindNarrowing::default();
        let filtered = filter_match_positions(text, "t", &positions, &narrowing).unwrap();
        assert_eq!(filtered, positions);
    }
}
