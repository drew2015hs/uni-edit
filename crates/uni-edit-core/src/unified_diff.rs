// Strict bounded single-file unified diff parser and exact applicator.
//
// FILE routing belongs to the caller. Header labels are diagnostic only
// (ADR-0048); no offset, fuzz, or whitespace search exists here.

use crate::{UeResult, UniEditError};

pub const MAX_PATCH_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PATCH_LINES: usize = 100_000;
pub const MAX_HUNK_NUMBER_DIGITS: usize = 18;
pub const NO_NEWLINE_MARKER: &str = r"\ No newline at end of file";

const UNSUPPORTED_PREFIXES: [&str; 12] = [
    "old mode ",
    "new mode ",
    "new file mode ",
    "deleted file mode ",
    "similarity index ",
    "dissimilarity index ",
    "rename from ",
    "rename to ",
    "copy from ",
    "copy to ",
    "Binary files ",
    "GIT binary patch",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PatchLineKind {
    Context,
    Remove,
    Add,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PatchLine {
    pub kind: PatchLineKind,
    pub text: String,
    pub no_newline: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub lines: Vec<PatchLine>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnifiedPatch {
    pub old_label: Option<String>,
    pub new_label: Option<String>,
    pub hunks: Vec<Hunk>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PatchApplication {
    pub text: String,
    pub hunk_count: usize,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub context_lines: usize,
}

#[derive(Clone)]
struct SourceLine {
    text: String,
    newline: String,
}

pub fn parse_unified_diff(patch_text: &str) -> UeResult<UnifiedPatch> {
    if patch_text.len() > MAX_PATCH_BYTES {
        return Err(patch_error(
            "patch_too_large",
            format!("patch exceeds {MAX_PATCH_BYTES} UTF-8 bytes"),
        ));
    }
    let physical_lines = split_patch_lines(patch_text)?;
    if physical_lines.len() > MAX_PATCH_LINES {
        return Err(patch_error(
            "patch_too_large",
            format!("patch exceeds {MAX_PATCH_LINES} protocol lines"),
        ));
    }
    if physical_lines.is_empty() {
        return Err(invalid_patch("patch is empty"));
    }

    let has_git_prelude = physical_lines[0].starts_with("diff --git ");
    let mut index = consume_optional_git_prelude(&physical_lines)?;
    if index >= physical_lines.len() {
        return Err(invalid_patch("patch ended before file headers"));
    }

    let mut old_label = None;
    let mut new_label = None;
    if physical_lines[index].starts_with("@@ ") {
        if has_git_prelude {
            return Err(invalid_patch(
                "Git patch prelude requires '--- ' and '+++ ' file headers",
            ));
        }
    } else {
        reject_unsupported_metadata(&physical_lines[index])?;
        if !physical_lines[index].starts_with("--- ") {
            return Err(invalid_patch(
                "patch must begin with an '--- ' file header or a hunk",
            ));
        }
        if index + 1 >= physical_lines.len() || !physical_lines[index + 1].starts_with("+++ ") {
            return Err(invalid_patch(
                "patch requires a '+++ ' file header after '--- '",
            ));
        }

        let old = physical_lines[index][4..].to_string();
        let new = physical_lines[index + 1][4..].to_string();
        if old.is_empty() || new.is_empty() {
            return Err(invalid_patch("patch file headers require non-empty labels"));
        }
        if header_path(&old) == "/dev/null" || header_path(&new) == "/dev/null" {
            return Err(patch_error(
                "unsupported_patch_operation",
                "file creation and deletion patches are not supported",
            ));
        }
        old_label = Some(old);
        new_label = Some(new);
        index += 2;
    }

    let mut hunks = Vec::new();
    while index < physical_lines.len() {
        let line = &physical_lines[index];
        reject_unsupported_metadata(line)?;
        if line.starts_with("--- ") || line.starts_with("diff --git ") {
            return Err(patch_error(
                "unsupported_patch_operation",
                "multiple file sections are not supported",
            ));
        }

        let (old_start, old_count, new_start, new_count) = parse_hunk_header(line, index + 1)?;
        if old_count == 0 && new_count == 0 {
            return Err(invalid_patch(format!(
                "empty hunk at patch line {}",
                index + 1
            )));
        }

        index += 1;
        let mut body: Vec<PatchLine> = Vec::new();
        let mut old_seen = 0usize;
        let mut new_seen = 0usize;
        let mut changed = false;
        while index < physical_lines.len() {
            let body_line = &physical_lines[index];
            if body_line == NO_NEWLINE_MARKER {
                let Some(previous) = body.last_mut() else {
                    return Err(invalid_patch(format!(
                        "misplaced no-newline marker at patch line {}",
                        index + 1
                    )));
                };
                if previous.no_newline {
                    return Err(invalid_patch(format!(
                        "misplaced no-newline marker at patch line {}",
                        index + 1
                    )));
                }
                previous.no_newline = true;
                index += 1;
                continue;
            }

            if old_seen == old_count && new_seen == new_count {
                break;
            }
            if body_line.starts_with("@@ ") {
                return Err(invalid_patch(format!(
                    "hunk at patch line {} began before declared counts were satisfied",
                    index + 1
                )));
            }
            if body_line.starts_with("diff --git ") {
                return Err(patch_error(
                    "unsupported_patch_operation",
                    format!("file header at patch line {} interrupted a hunk", index + 1),
                ));
            }
            reject_unsupported_metadata(body_line)?;
            let Some(prefix) = body_line.as_bytes().first().copied() else {
                return Err(invalid_patch(format!(
                    "invalid hunk body at patch line {}",
                    index + 1
                )));
            };
            let kind = match prefix {
                b' ' => {
                    old_seen += 1;
                    new_seen += 1;
                    PatchLineKind::Context
                }
                b'-' => {
                    old_seen += 1;
                    changed = true;
                    PatchLineKind::Remove
                }
                b'+' => {
                    new_seen += 1;
                    changed = true;
                    PatchLineKind::Add
                }
                _ => {
                    return Err(invalid_patch(format!(
                        "invalid hunk body at patch line {}",
                        index + 1
                    )));
                }
            };
            if old_seen > old_count || new_seen > new_count {
                return Err(invalid_patch(format!(
                    "hunk body exceeds declared counts at patch line {}",
                    index + 1
                )));
            }
            body.push(PatchLine {
                kind,
                text: body_line[1..].to_string(),
                no_newline: false,
            });
            index += 1;
        }

        if old_seen != old_count || new_seen != new_count {
            return Err(invalid_patch(format!(
                "hunk ended before declared counts were satisfied (old {old_seen}/{old_count}, new {new_seen}/{new_count})"
            )));
        }
        if !changed {
            return Err(invalid_patch(format!(
                "hunk ending at patch line {index} contains no additions or removals"
            )));
        }
        hunks.push(Hunk {
            old_start,
            old_count,
            new_start,
            new_count,
            lines: body,
        });
    }

    if hunks.is_empty() {
        return Err(invalid_patch("patch requires at least one hunk"));
    }
    reject_overlapping_hunks(&hunks)?;
    Ok(UnifiedPatch {
        old_label,
        new_label,
        hunks,
    })
}

pub fn apply_unified_patch(
    original_text: &str,
    patch: &UnifiedPatch,
    addition_newline: &str,
) -> UeResult<PatchApplication> {
    let added_newline = match addition_newline {
        "lf" => "\n",
        "crlf" => "\r\n",
        "cr" => "\r",
        other => {
            return Err(patch_error(
                "invalid_arguments",
                format!("unsupported addition newline: {other}"),
            ));
        }
    };
    let source = split_source_lines(original_text);
    let mut output: Vec<SourceLine> = Vec::new();
    let mut source_cursor = 0usize;
    let mut added_lines = 0usize;
    let mut removed_lines = 0usize;
    let mut context_lines = 0usize;

    for (position, hunk) in patch.hunks.iter().enumerate() {
        let hunk_number = position + 1;
        let old_index = range_index(hunk.old_start, hunk.old_count);
        let new_index = range_index(hunk.new_start, hunk.new_count);
        if old_index < source_cursor {
            return Err(patch_error(
                "patch_overlap",
                format!("hunk #{hunk_number} overlaps a previous hunk"),
            ));
        }
        if old_index > source.len() {
            return Err(patch_error(
                "patch_coordinate_mismatch",
                format!("hunk #{hunk_number} old coordinate is outside the target"),
            ));
        }

        output.extend(source[source_cursor..old_index].iter().cloned());
        source_cursor = old_index;
        if new_index != output.len() {
            return Err(patch_error(
                "patch_coordinate_mismatch",
                format!("hunk #{hunk_number} new coordinate does not match prior output"),
            ));
        }

        for patch_line in &hunk.lines {
            if matches!(
                patch_line.kind,
                PatchLineKind::Context | PatchLineKind::Remove
            ) {
                let source_line =
                    match_source_line(&source, source_cursor, patch_line, hunk_number)?;
                source_cursor += 1;
                if patch_line.kind == PatchLineKind::Context {
                    output.push(source_line);
                    context_lines += 1;
                } else {
                    removed_lines += 1;
                }
                continue;
            }

            output.push(SourceLine {
                text: patch_line.text.clone(),
                newline: if patch_line.no_newline {
                    String::new()
                } else {
                    added_newline.to_string()
                },
            });
            added_lines += 1;
        }
    }

    output.extend(source[source_cursor..].iter().cloned());
    for (position, source_line) in output
        .iter()
        .take(output.len().saturating_sub(1))
        .enumerate()
    {
        if source_line.newline.is_empty() {
            return Err(patch_error(
                "patch_eof_mismatch",
                format!(
                    "no-newline marker would create a non-final line at output line {}",
                    position + 1
                ),
            ));
        }
    }

    let text = output
        .iter()
        .map(|line| format!("{}{}", line.text, line.newline))
        .collect::<String>();
    Ok(PatchApplication {
        text,
        hunk_count: patch.hunks.len(),
        added_lines,
        removed_lines,
        context_lines,
    })
}

pub fn parse_and_apply_unified_diff(
    original_text: &str,
    patch_text: &str,
    addition_newline: &str,
) -> UeResult<PatchApplication> {
    let patch = parse_unified_diff(patch_text)?;
    apply_unified_patch(original_text, &patch, addition_newline)
}

fn split_patch_lines(text: &str) -> UeResult<Vec<String>> {
    if text.starts_with('\u{feff}') {
        return Err(invalid_patch(
            "patch input must be UTF-8 text without a BOM",
        ));
    }
    if text.contains('\0') {
        return Err(patch_error(
            "unsupported_patch_operation",
            "patch input contains NUL",
        ));
    }

    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                if index + 1 >= bytes.len() || bytes[index + 1] != b'\n' {
                    return Err(invalid_patch("patch transport contains a bare CR"));
                }
                lines.push(text[start..index].to_string());
                index += 2;
                start = index;
            }
            b'\n' => {
                lines.push(text[start..index].to_string());
                index += 1;
                start = index;
            }
            _ => index += 1,
        }
    }
    if start < text.len() {
        lines.push(text[start..].to_string());
    }
    Ok(lines)
}

fn split_source_lines(text: &str) -> Vec<SourceLine> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let (content_end, end) = match bytes[index] {
            b'\r' if index + 1 < bytes.len() && bytes[index + 1] == b'\n' => (index, index + 2),
            b'\r' | b'\n' => (index, index + 1),
            _ => {
                index += 1;
                continue;
            }
        };
        lines.push(SourceLine {
            text: text[start..content_end].to_string(),
            newline: text[content_end..end].to_string(),
        });
        start = end;
        index = end;
    }
    if start < text.len() {
        lines.push(SourceLine {
            text: text[start..].to_string(),
            newline: String::new(),
        });
    }
    lines
}

fn match_source_line(
    source: &[SourceLine],
    index: usize,
    patch_line: &PatchLine,
    hunk_number: usize,
) -> UeResult<SourceLine> {
    let Some(actual) = source.get(index) else {
        return Err(patch_error(
            "patch_context_mismatch",
            format!("hunk #{hunk_number} consumes beyond end of target"),
        ));
    };
    if actual.text != patch_line.text {
        return Err(patch_error(
            "patch_context_mismatch",
            format!(
                "hunk #{hunk_number} context/removal mismatch at target line {}",
                index + 1
            ),
        ));
    }
    if patch_line.no_newline {
        if !actual.newline.is_empty() || index != source.len() - 1 {
            return Err(patch_error(
                "patch_eof_mismatch",
                format!("hunk #{hunk_number} no-newline marker does not match target EOF"),
            ));
        }
    } else if actual.newline.is_empty() {
        return Err(patch_error(
            "patch_eof_mismatch",
            format!("hunk #{hunk_number} omitted the target's no-newline marker"),
        ));
    }
    Ok(actual.clone())
}

fn parse_hunk_header(line: &str, line_number: usize) -> UeResult<(usize, usize, usize, usize)> {
    let Some(rest) = line.strip_prefix("@@ -") else {
        return Err(invalid_patch(format!(
            "expected hunk header at patch line {line_number}"
        )));
    };
    let Some((old_range, new_and_tail)) = rest.split_once(" +") else {
        return Err(invalid_patch(format!(
            "expected hunk header at patch line {line_number}"
        )));
    };
    let Some((new_range, tail)) = new_and_tail.split_once(" @@") else {
        return Err(invalid_patch(format!(
            "expected hunk header at patch line {line_number}"
        )));
    };
    if !tail.is_empty() && !tail.starts_with(' ') {
        return Err(invalid_patch(format!(
            "expected hunk header at patch line {line_number}"
        )));
    }

    let (old_start, old_count) = parse_range(old_range, "old", line_number)?;
    let (new_start, new_count) = parse_range(new_range, "new", line_number)?;
    validate_hunk_range("old", old_start, old_count, line_number)?;
    validate_hunk_range("new", new_start, new_count, line_number)?;
    Ok((old_start, old_count, new_start, new_count))
}

fn parse_range(value: &str, side: &str, line_number: usize) -> UeResult<(usize, usize)> {
    let (start, count) = match value.split_once(',') {
        Some((start, count)) if !count.contains(',') => (
            parse_hunk_number(start, &format!("{side} start"), line_number)?,
            parse_hunk_number(count, &format!("{side} count"), line_number)?,
        ),
        Some(_) => {
            return Err(invalid_patch(format!(
                "expected hunk header at patch line {line_number}"
            )));
        }
        None => (
            parse_hunk_number(value, &format!("{side} start"), line_number)?,
            1,
        ),
    };
    Ok((start, count))
}

fn parse_hunk_number(value: &str, field: &str, line_number: usize) -> UeResult<usize> {
    if value.len() > MAX_HUNK_NUMBER_DIGITS {
        return Err(invalid_patch(format!(
            "{field} exceeds {MAX_HUNK_NUMBER_DIGITS} digits at patch line {line_number}"
        )));
    }
    let canonical = value == "0"
        || (value
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_digit() && *byte != b'0')
            && value.as_bytes().iter().all(u8::is_ascii_digit));
    if !canonical {
        return Err(invalid_patch(format!(
            "invalid {field} at patch line {line_number}"
        )));
    }
    value
        .parse::<usize>()
        .map_err(|_| invalid_patch(format!("invalid {field} at patch line {line_number}")))
}

fn validate_hunk_range(side: &str, start: usize, count: usize, line_number: usize) -> UeResult<()> {
    if count != 0 && start == 0 {
        return Err(invalid_patch(format!(
            "{side} hunk start 0 requires count 0 at patch line {line_number}"
        )));
    }
    Ok(())
}

fn range_index(start: usize, count: usize) -> usize {
    if count == 0 { start } else { start - 1 }
}

fn reject_overlapping_hunks(hunks: &[Hunk]) -> UeResult<()> {
    let mut previous_old_start = None;
    let mut previous_old_end = 0usize;
    let mut previous_old_count = 0usize;
    let mut previous_new_start = None;
    let mut previous_new_end = 0usize;
    let mut previous_new_count = 0usize;

    for hunk in hunks {
        let old_start = range_index(hunk.old_start, hunk.old_count);
        let new_start = range_index(hunk.new_start, hunk.new_count);
        let old_overlap = old_start < previous_old_end
            || (previous_old_start == Some(old_start) && previous_old_count == 0);
        let new_overlap = new_start < previous_new_end
            || (previous_new_start == Some(new_start) && previous_new_count == 0);
        if previous_old_start.is_some() && (old_overlap || new_overlap) {
            return Err(patch_error(
                "patch_overlap",
                "patch hunks overlap or are out of order",
            ));
        }
        previous_old_start = Some(old_start);
        previous_old_end = old_start
            .checked_add(hunk.old_count)
            .ok_or_else(|| invalid_patch("old hunk range exceeds platform limits"))?;
        previous_old_count = hunk.old_count;
        previous_new_start = Some(new_start);
        previous_new_end = new_start
            .checked_add(hunk.new_count)
            .ok_or_else(|| invalid_patch("new hunk range exceeds platform limits"))?;
        previous_new_count = hunk.new_count;
    }
    Ok(())
}

fn header_path(label: &str) -> &str {
    label.split_once('\t').map_or(label, |(path, _)| path)
}

fn consume_optional_git_prelude(lines: &[String]) -> UeResult<usize> {
    if !lines[0].starts_with("diff --git ") {
        if lines[0].starts_with("index ") {
            return Err(invalid_patch(
                "an index line requires a preceding diff --git line",
            ));
        }
        return Ok(0);
    }

    let tokens = split_git_prelude_tokens(&lines[0])?;
    if tokens.len() != 4
        || tokens[0] != "diff"
        || tokens[1] != "--git"
        || tokens[2].is_empty()
        || tokens[3].is_empty()
    {
        return Err(invalid_patch("malformed diff --git prelude"));
    }
    let mut index = 1usize;
    if index < lines.len() && lines[index].starts_with("index ") {
        if !valid_git_index_line(&lines[index]) {
            return Err(invalid_patch("malformed Git index line"));
        }
        index += 1;
    }
    Ok(index)
}

fn split_git_prelude_tokens(line: &str) -> UeResult<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut token_started = false;

    for character in line.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            token_started = true;
            continue;
        }
        if character == '\\' && quote != Some('\'') {
            escaped = true;
            token_started = true;
            continue;
        }
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }
        if matches!(character, '\'' | '"') {
            quote = Some(character);
            token_started = true;
            continue;
        }
        if character.is_whitespace() {
            if token_started {
                tokens.push(std::mem::take(&mut current));
                if tokens.len() > 4 {
                    return Ok(tokens);
                }
                token_started = false;
            }
            continue;
        }
        current.push(character);
        token_started = true;
    }

    if escaped || quote.is_some() {
        return Err(invalid_patch("malformed diff --git prelude"));
    }
    if token_started {
        tokens.push(current);
    }
    Ok(tokens)
}

fn valid_git_index_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("index ") else {
        return false;
    };
    let parts = rest.split(' ').collect::<Vec<_>>();
    if parts.is_empty() || parts.len() > 2 || parts.iter().any(|part| part.is_empty()) {
        return false;
    }
    let Some((before, after)) = parts[0].split_once("..") else {
        return false;
    };
    if before.is_empty()
        || after.is_empty()
        || !before.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !after.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return false;
    }
    parts.len() == 1
        || (parts[1].len() == 6 && parts[1].bytes().all(|byte| matches!(byte, b'0'..=b'7')))
}

fn reject_unsupported_metadata(line: &str) -> UeResult<()> {
    if UNSUPPORTED_PREFIXES
        .iter()
        .any(|prefix| line.starts_with(prefix))
    {
        return Err(patch_error(
            "unsupported_patch_operation",
            "unsupported unified-diff metadata or binary operation",
        ));
    }
    Ok(())
}

fn invalid_patch(message: impl Into<String>) -> UniEditError {
    UniEditError::new("invalid_patch", message)
}

fn patch_error(code: &str, message: impl Into<String>) -> UniEditError {
    UniEditError::new(code, message)
}

/// One hunk compiled to an immutable-snapshot byte span for transactional apply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompiledHunkSpan {
    pub byte_start: usize,
    pub byte_end: usize,
    pub old_text: String,
    pub new_text: String,
}

/// Compile a parsed unified patch into non-overlapping snapshot spans.
///
/// Context lines are included in both `old_text` and `new_text` so materialize
/// replaces the whole hunk window exactly. Pure inserts use a zero-width old
/// span at the insertion caret.
///
/// This compiler carries the full `apply_unified_patch` strictness (ADR-0048):
/// it simulates the accumulated output to prove new-side coordinates, hunk
/// order, overlap, insertion, deletion, context, and no-newline-at-EOF rules,
/// so a patch accepted here applies identically through the strict patch path.
pub fn compile_hunk_spans(
    original_text: &str,
    patch: &UnifiedPatch,
    addition_newline: &str,
) -> UeResult<Vec<CompiledHunkSpan>> {
    let added_newline = match addition_newline {
        "lf" => "\n",
        "crlf" => "\r\n",
        "cr" => "\r",
        other => {
            return Err(patch_error(
                "invalid_arguments",
                format!("unsupported addition newline: {other}"),
            ));
        }
    };
    let source = split_source_lines(original_text);
    let mut spans = Vec::with_capacity(patch.hunks.len());
    let mut previous_old_end = 0usize;
    let mut output: Vec<SourceLine> = Vec::new();
    let mut source_cursor = 0usize;

    for (position, hunk) in patch.hunks.iter().enumerate() {
        let hunk_number = position + 1;
        let old_index = range_index(hunk.old_start, hunk.old_count);
        let new_index = range_index(hunk.new_start, hunk.new_count);
        if old_index < previous_old_end || old_index < source_cursor {
            return Err(patch_error(
                "patch_overlap",
                format!("hunk #{hunk_number} overlaps a previous hunk"),
            ));
        }
        if old_index > source.len() {
            return Err(patch_error(
                "patch_coordinate_mismatch",
                format!("hunk #{hunk_number} old coordinate is outside the target"),
            ));
        }

        output.extend(source[source_cursor..old_index].iter().cloned());
        if new_index != output.len() {
            return Err(patch_error(
                "patch_coordinate_mismatch",
                format!("hunk #{hunk_number} new coordinate does not match prior output"),
            ));
        }

        let byte_start = source_line_byte_offset(&source, old_index);
        let mut cursor = old_index;
        let mut old_text = String::new();
        let mut new_text = String::new();

        for patch_line in &hunk.lines {
            match patch_line.kind {
                PatchLineKind::Context | PatchLineKind::Remove => {
                    let source_line = match_source_line(&source, cursor, patch_line, hunk_number)?;
                    let rendered = format!("{}{}", source_line.text, source_line.newline);
                    old_text.push_str(&rendered);
                    if patch_line.kind == PatchLineKind::Context {
                        new_text.push_str(&rendered);
                        output.push(source_line);
                    }
                    cursor += 1;
                }
                PatchLineKind::Add => {
                    let newline = if patch_line.no_newline {
                        ""
                    } else {
                        added_newline
                    };
                    new_text.push_str(&patch_line.text);
                    new_text.push_str(newline);
                    output.push(SourceLine {
                        text: patch_line.text.clone(),
                        newline: newline.to_string(),
                    });
                }
            }
        }

        if hunk.old_count != 0 && cursor != old_index + hunk.old_count {
            return Err(patch_error(
                "invalid_patch",
                format!("hunk #{hunk_number} did not consume declared old_count"),
            ));
        }

        let byte_end = if hunk.old_count == 0 {
            byte_start
        } else {
            source_line_byte_offset(&source, cursor)
        };
        if original_text
            .get(byte_start..byte_end)
            .map(|slice| slice != old_text)
            .unwrap_or(true)
        {
            return Err(patch_error(
                "patch_context_mismatch",
                format!("hunk #{hunk_number} old text does not match snapshot bytes"),
            ));
        }

        previous_old_end = old_index
            .checked_add(hunk.old_count)
            .ok_or_else(|| invalid_patch("old hunk range exceeds platform limits"))?;
        source_cursor = previous_old_end;
        spans.push(CompiledHunkSpan {
            byte_start,
            byte_end,
            old_text,
            new_text,
        });
    }

    output.extend(source[source_cursor..].iter().cloned());
    // No-newline markers are legal only at EOF: a non-final output line must
    // carry a terminator, exactly like apply_unified_patch requires.
    for (position, output_line) in output
        .iter()
        .take(output.len().saturating_sub(1))
        .enumerate()
    {
        if output_line.newline.is_empty() {
            return Err(patch_error(
                "patch_eof_mismatch",
                format!(
                    "no-newline marker would create a non-final line at output line {}",
                    position + 1
                ),
            ));
        }
    }

    Ok(spans)
}

fn source_line_byte_offset(source: &[SourceLine], line_index: usize) -> usize {
    source
        .iter()
        .take(line_index)
        .map(|line| line.text.len() + line.newline.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_safe_git_prelude_without_routing_authority() {
        let patch = parse_unified_diff(
            "diff --git \"a/not target\" \"b/not target\"\nindex 1234..abcd 100644\n--- wrong\n+++ also-wrong\n@@ -1 +1 @@\n-old\n+new\n",
        )
        .unwrap();
        assert_eq!(patch.old_label.as_deref(), Some("wrong"));
        assert_eq!(
            apply_unified_patch("old\n", &patch, "lf").unwrap().text,
            "new\n"
        );
    }

    #[test]
    fn rejects_bom_nul_bare_cr_and_unsupported_metadata() {
        for (text, code) in [
            ("\u{feff}@@ -1 +1 @@\n-a\n+b\n", "invalid_patch"),
            ("@@ -1 +1 @@\n-a\0\n+b\n", "unsupported_patch_operation"),
            ("--- a\r+++ b\r", "invalid_patch"),
            (
                "old mode 100644\n--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b\n",
                "unsupported_patch_operation",
            ),
        ] {
            assert_eq!(parse_unified_diff(text).unwrap_err().code, code);
        }
    }

    #[test]
    fn exact_application_preserves_context_endings_and_requires_eof_markers() {
        let patch = parse_unified_diff(
            "@@ -2,2 +2,2 @@\n b\n-c\n\\ No newline at end of file\n+C\n\\ No newline at end of file\n",
        )
        .unwrap();
        let result = apply_unified_patch("a\r\nb\nc", &patch, "crlf").unwrap();
        assert_eq!(result.text, "a\r\nb\nC");

        let patch = parse_unified_diff("@@ -1 +1 @@\n-old\n+new\n").unwrap();
        assert_eq!(
            apply_unified_patch("old", &patch, "lf").unwrap_err().code,
            "patch_eof_mismatch"
        );
    }

    #[test]
    fn rejects_overlap_multiple_sections_and_context_only_hunks() {
        let overlap = "@@ -1 +1 @@\n-a\n+A\n@@ -1 +1 @@\n-a\n+B\n";
        assert_eq!(
            parse_unified_diff(overlap).unwrap_err().code,
            "patch_overlap"
        );
        let multiple = "--- a\n+++ a\n@@ -1 +1 @@\n-a\n+A\n--- b\n+++ b\n@@ -1 +1 @@\n-b\n+B\n";
        assert_eq!(
            parse_unified_diff(multiple).unwrap_err().code,
            "unsupported_patch_operation"
        );
        assert_eq!(
            parse_unified_diff("@@ -1 +1 @@\n a\n").unwrap_err().code,
            "invalid_patch"
        );
    }

    #[test]
    fn compile_hunk_spans_maps_multi_hunk_and_pure_insert() {
        // Pure insert `@@ -2,0` uses range_index(start, 0) == start, i.e. a
        // zero-width caret before 0-based line index 2 (after "one\ntwo\n").
        let patch =
            parse_unified_diff("@@ -1 +1 @@\n-one\n+ONE\n@@ -2,0 +3 @@\n+INSERTED\n").unwrap();
        let spans = compile_hunk_spans("one\ntwo\nthree\n", &patch, "lf").unwrap();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].old_text, "one\n");
        assert_eq!(spans[0].new_text, "ONE\n");
        assert_eq!(spans[0].byte_start, 0);
        assert_eq!(spans[0].byte_end, 4);
        assert_eq!(spans[1].old_text, "");
        assert_eq!(spans[1].new_text, "INSERTED\n");
        assert_eq!(spans[1].byte_start, spans[1].byte_end);
        assert_eq!(spans[1].byte_start, "one\ntwo\n".len());
    }
}
