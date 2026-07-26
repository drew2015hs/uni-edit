// Decoded semantic diffs against Git worktree baselines.

use crate::git;
use crate::process::ProcessRunner;
use crate::profile::{self, FileProfile, LoadedFile};
use crate::verify;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::cmp::{max, min};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_MAX_DIFF_LINES: i64 = 120;
const DIFF_CONTEXT_LINES: usize = 3;

pub fn semantic_diff(
    file_path: &Path,
    config_path: Option<&PathBuf>,
    max_diff_lines: i64,
    runner: &dyn ProcessRunner,
) -> UeResult<Map<String, Value>> {
    let path = crate::config::resolve_lexical(file_path);
    let loaded = profile::load_file(&path, config_path)?;
    ensure_semantic_text_safe(&loaded)?;

    let root = git::find_root(runner, &path)?;
    let relative = path
        .strip_prefix(&root)
        .map(Path::to_path_buf)
        .map_err(|_| {
            UniEditError::new(
                "path_outside_root",
                format!(
                    "path is outside Git root {}: {}",
                    crate::config::display_path(&root),
                    crate::config::display_path(&path)
                ),
            )
        })?;
    let changed_paths = git::collect_changed_files(runner, &root)?;
    let head_relative = changed_paths
        .iter()
        .find(|item| item.relative == relative)
        .and_then(|item| item.head_relative.as_deref());
    let baseline = git::read_baseline(runner, &root, &relative, head_relative)?;

    let (
        baseline_source,
        baseline_path,
        baseline_revision,
        before_text,
        before_profile,
        profile_changes,
        changed,
        from_label,
    ) = if let Some(baseline) = baseline {
        let before = profile::load_raw_file(
            path.clone(),
            baseline.raw.clone(),
            loaded.config.clone(),
            loaded.rule.clone(),
        )?;
        ensure_semantic_text_safe(&before)?;
        let changes = profile_change_details(&before.profile, &loaded.profile);
        (
            baseline.source.to_string(),
            Some(git::path_display(&baseline.object_path)),
            Some(before.profile.sha256.clone()),
            before.text,
            Some(Value::Object(before.profile.to_map())),
            changes,
            baseline.raw != loaded.raw,
            format!("a/{}", git::path_display(&baseline.object_path)),
        )
    } else {
        (
            "untracked".to_string(),
            None,
            None,
            String::new(),
            None,
            vec![json!({
                "field": "existence",
                "before": "missing",
                "after": "file",
            })],
            true,
            "/dev/null".to_string(),
        )
    };

    let diff_result = decoded_diff(
        &before_text,
        &loaded.text,
        &from_label,
        &format!("b/{}", git::path_display(&relative)),
        max_diff_lines,
    )?;

    let mut result = Map::new();
    result.insert("ok".to_string(), json!(true));
    result.insert(
        "path".to_string(),
        json!(crate::config::display_path(&path)),
    );
    result.insert(
        "relative_path".to_string(),
        json!(git::path_display(&relative)),
    );
    result.insert("changed".to_string(), json!(changed));
    result.insert("baseline_source".to_string(), json!(baseline_source));
    result.insert("baseline_path".to_string(), json!(baseline_path));
    result.insert("baseline_revision".to_string(), json!(baseline_revision));
    result.insert("revision".to_string(), json!(loaded.profile.sha256));
    result.insert(
        "before_profile".to_string(),
        before_profile.unwrap_or(Value::Null),
    );
    result.insert(
        "profile".to_string(),
        Value::Object(loaded.profile.to_map()),
    );
    result.insert("profile_changes".to_string(), Value::Array(profile_changes));
    for (key, value) in diff_result {
        result.insert(key, value);
    }
    Ok(result)
}

pub fn ensure_semantic_text_safe(loaded: &LoadedFile) -> UeResult<()> {
    if !loaded.profile.text_like || verify::has_unsafe_control_characters(&loaded.text) {
        return Err(UniEditError::new(
            "unsafe_content",
            "refusing decoded text operation on binary or unsafe control content",
        ));
    }
    if loaded.profile.encoding_requires_rule && loaded.rule.encoding == "auto" {
        let code = if loaded.profile.ambiguous_encoding {
            "ambiguous_encoding"
        } else {
            "uncertain_encoding"
        };
        return Err(UniEditError::new(
            code,
            verify::encoding_rule_required_message(&loaded.profile, true),
        ));
    }
    Ok(())
}

pub fn profile_change_details(before: &FileProfile, after: &FileProfile) -> Vec<Value> {
    let fields = [
        ("encoding", json!(before.encoding), json!(after.encoding)),
        ("bom", json!(before.bom), json!(after.bom)),
        ("newline", json!(before.newline), json!(after.newline)),
        (
            "dominant_newline",
            json!(before.dominant_newline),
            json!(after.dominant_newline),
        ),
        (
            "trailing_newline",
            json!(before.trailing_newline),
            json!(after.trailing_newline),
        ),
        ("text_like", json!(before.text_like), json!(after.text_like)),
    ];
    fields
        .into_iter()
        .filter_map(|(field, before, after)| {
            (before != after).then(|| {
                json!({
                    "field": field,
                    "before": before,
                    "after": after,
                })
            })
        })
        .collect()
}

pub fn decoded_diff(
    before_text: &str,
    after_text: &str,
    from_label: &str,
    to_label: &str,
    max_lines: i64,
) -> UeResult<Map<String, Value>> {
    if max_lines < 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--max-diff-lines must be positive",
        ));
    }
    let before_lines = normalized_splitlines(before_text);
    let after_lines = normalized_splitlines(after_text);
    let all_lines = unified_diff(&before_lines, &after_lines, from_label, to_label);
    let shown_count = min(all_lines.len(), max_lines as usize);
    let shown_lines = &all_lines[..shown_count];

    let mut result = Map::new();
    result.insert(
        "semantic_changed".to_string(),
        json!(before_lines != after_lines),
    );
    result.insert("diff".to_string(), json!(shown_lines.join("\n")));
    result.insert("diff_line_count".to_string(), json!(all_lines.len()));
    result.insert("shown_diff_lines".to_string(), json!(shown_count));
    result.insert(
        "truncated".to_string(),
        json!(shown_count < all_lines.len()),
    );
    Ok(result)
}

fn normalized_splitlines(text: &str) -> Vec<String> {
    let canonical = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = Vec::new();
    let mut current = String::new();
    for character in canonical.chars() {
        if matches!(
            character,
            '\n' | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            lines.push(std::mem::take(&mut current));
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MatchingBlock {
    before: usize,
    after: usize,
    size: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct OpCode {
    tag: &'static str,
    before_start: usize,
    before_end: usize,
    after_start: usize,
    after_end: usize,
}

fn unified_diff(
    before: &[String],
    after: &[String],
    from_label: &str,
    to_label: &str,
) -> Vec<String> {
    let opcodes = sequence_opcodes(before, after);
    let groups = grouped_opcodes(opcodes, DIFF_CONTEXT_LINES);
    if groups.is_empty() {
        return Vec::new();
    }

    let mut output = vec![format!("--- {from_label}"), format!("+++ {to_label}")];
    for group in groups {
        let first = group.first().unwrap();
        let last = group.last().unwrap();
        output.push(format!(
            "@@ -{} +{} @@",
            format_unified_range(first.before_start, last.before_end),
            format_unified_range(first.after_start, last.after_end),
        ));
        for opcode in group {
            if opcode.tag == "equal" {
                output.extend(
                    before[opcode.before_start..opcode.before_end]
                        .iter()
                        .map(|line| format!(" {line}")),
                );
                continue;
            }
            if matches!(opcode.tag, "replace" | "delete") {
                output.extend(
                    before[opcode.before_start..opcode.before_end]
                        .iter()
                        .map(|line| format!("-{line}")),
                );
            }
            if matches!(opcode.tag, "replace" | "insert") {
                output.extend(
                    after[opcode.after_start..opcode.after_end]
                        .iter()
                        .map(|line| format!("+{line}")),
                );
            }
        }
    }
    output
}

fn sequence_opcodes(before: &[String], after: &[String]) -> Vec<OpCode> {
    let blocks = matching_blocks(before, after);
    let mut before_cursor = 0usize;
    let mut after_cursor = 0usize;
    let mut opcodes = Vec::new();
    for block in blocks {
        let tag = if before_cursor < block.before && after_cursor < block.after {
            Some("replace")
        } else if before_cursor < block.before {
            Some("delete")
        } else if after_cursor < block.after {
            Some("insert")
        } else {
            None
        };
        if let Some(tag) = tag {
            opcodes.push(OpCode {
                tag,
                before_start: before_cursor,
                before_end: block.before,
                after_start: after_cursor,
                after_end: block.after,
            });
        }
        if block.size > 0 {
            opcodes.push(OpCode {
                tag: "equal",
                before_start: block.before,
                before_end: block.before + block.size,
                after_start: block.after,
                after_end: block.after + block.size,
            });
        }
        before_cursor = block.before + block.size;
        after_cursor = block.after + block.size;
    }
    opcodes
}

fn matching_blocks(before: &[String], after: &[String]) -> Vec<MatchingBlock> {
    let matcher = SequenceMatcher::new(before, after);
    let mut queue = vec![(0usize, before.len(), 0usize, after.len())];
    let mut blocks = Vec::new();
    while let Some((before_start, before_end, after_start, after_end)) = queue.pop() {
        let block = matcher.find_longest_match(before_start, before_end, after_start, after_end);
        if block.size == 0 {
            continue;
        }
        blocks.push(block);
        if before_start < block.before && after_start < block.after {
            queue.push((before_start, block.before, after_start, block.after));
        }
        if block.before + block.size < before_end && block.after + block.size < after_end {
            queue.push((
                block.before + block.size,
                before_end,
                block.after + block.size,
                after_end,
            ));
        }
    }
    blocks.sort_by_key(|block| (block.before, block.after));

    let mut collapsed: Vec<MatchingBlock> = Vec::new();
    for block in blocks {
        if let Some(previous) = collapsed.last_mut()
            && previous.before + previous.size == block.before
            && previous.after + previous.size == block.after
        {
            previous.size += block.size;
            continue;
        }
        collapsed.push(block);
    }
    collapsed.push(MatchingBlock {
        before: before.len(),
        after: after.len(),
        size: 0,
    });
    collapsed
}

struct SequenceMatcher<'a> {
    before: &'a [String],
    after: &'a [String],
    after_positions: HashMap<&'a str, Vec<usize>>,
}

impl<'a> SequenceMatcher<'a> {
    fn new(before: &'a [String], after: &'a [String]) -> Self {
        let mut after_positions: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, line) in after.iter().enumerate() {
            after_positions
                .entry(line.as_str())
                .or_default()
                .push(index);
        }
        if after.len() >= 200 {
            let popularity_limit = after.len() / 100 + 1;
            after_positions.retain(|_, positions| positions.len() <= popularity_limit);
        }
        Self {
            before,
            after,
            after_positions,
        }
    }

    fn find_longest_match(
        &self,
        before_start: usize,
        before_end: usize,
        after_start: usize,
        after_end: usize,
    ) -> MatchingBlock {
        let mut best = MatchingBlock {
            before: before_start,
            after: after_start,
            size: 0,
        };
        let mut previous_lengths: HashMap<usize, usize> = HashMap::new();
        for before_index in before_start..before_end {
            let mut current_lengths = HashMap::new();
            if let Some(positions) = self.after_positions.get(self.before[before_index].as_str()) {
                for &after_index in positions {
                    if after_index < after_start {
                        continue;
                    }
                    if after_index >= after_end {
                        break;
                    }
                    let size = previous_lengths
                        .get(&after_index.wrapping_sub(1))
                        .unwrap_or(&0)
                        + 1;
                    current_lengths.insert(after_index, size);
                    if size > best.size {
                        best = MatchingBlock {
                            before: before_index + 1 - size,
                            after: after_index + 1 - size,
                            size,
                        };
                    }
                }
            }
            previous_lengths = current_lengths;
        }

        while best.before > before_start
            && best.after > after_start
            && self.before[best.before - 1] == self.after[best.after - 1]
        {
            best.before -= 1;
            best.after -= 1;
            best.size += 1;
        }
        while best.before + best.size < before_end
            && best.after + best.size < after_end
            && self.before[best.before + best.size] == self.after[best.after + best.size]
        {
            best.size += 1;
        }
        best
    }
}

fn grouped_opcodes(mut opcodes: Vec<OpCode>, context: usize) -> Vec<Vec<OpCode>> {
    if opcodes.is_empty() {
        opcodes.push(OpCode {
            tag: "equal",
            before_start: 0,
            before_end: 1,
            after_start: 0,
            after_end: 1,
        });
    }
    if let Some(first) = opcodes.first_mut()
        && first.tag == "equal"
    {
        first.before_start = max(first.before_start, first.before_end.saturating_sub(context));
        first.after_start = max(first.after_start, first.after_end.saturating_sub(context));
    }
    if let Some(last) = opcodes.last_mut()
        && last.tag == "equal"
    {
        last.before_end = min(last.before_end, last.before_start + context);
        last.after_end = min(last.after_end, last.after_start + context);
    }

    let mut groups = Vec::new();
    let mut group = Vec::new();
    let double_context = context * 2;
    for mut opcode in opcodes {
        if opcode.tag == "equal" && opcode.before_end - opcode.before_start > double_context {
            group.push(OpCode {
                before_end: opcode.before_start + context,
                after_end: opcode.after_start + context,
                ..opcode
            });
            groups.push(std::mem::take(&mut group));
            opcode.before_start = opcode.before_end - context;
            opcode.after_start = opcode.after_end - context;
        }
        group.push(opcode);
    }
    if !(group.len() == 1 && group[0].tag == "equal") {
        groups.push(group);
    }
    groups
}

fn format_unified_range(start: usize, stop: usize) -> String {
    let length = stop - start;
    let mut beginning = start + 1;
    if length == 1 {
        return beginning.to_string();
    }
    if length == 0 {
        beginning -= 1;
    }
    format!("{beginning},{length}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(before: &str, after: &str, limit: i64) -> Map<String, Value> {
        decoded_diff(before, after, "a/file.txt", "b/file.txt", limit).unwrap()
    }

    #[test]
    fn renders_python_compatible_unified_diff() {
        let result = diff("one\ntwo\nthree\n", "one\nTWO\nthree\n", 120);
        assert_eq!(
            result["diff"],
            "--- a/file.txt\n+++ b/file.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three"
        );
        assert_eq!(result["diff_line_count"], 7);
        assert_eq!(result["shown_diff_lines"], 7);
        assert_eq!(result["truncated"], false);
    }

    #[test]
    fn newline_only_byte_changes_are_not_semantic_changes() {
        let result = diff("one\r\ntwo\r\n", "one\ntwo\n", 120);
        assert_eq!(result["semantic_changed"], false);
        assert_eq!(result["diff"], "");
        assert_eq!(result["diff_line_count"], 0);
    }

    #[test]
    fn uses_python_splitlines_and_exact_truncation() {
        let result = diff("one\u{c}two\n", "one\u{c}TWO\n", 4);
        assert_eq!(result["semantic_changed"], true);
        assert_eq!(result["diff_line_count"], 6);
        assert_eq!(result["shown_diff_lines"], 4);
        assert_eq!(result["truncated"], true);
        assert_eq!(
            result["diff"],
            "--- a/file.txt\n+++ b/file.txt\n@@ -1,2 +1,2 @@\n one"
        );
    }

    #[test]
    fn rejects_non_positive_diff_limit() {
        let error = decoded_diff("a", "b", "a/x", "b/x", 0).unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
    }
}
