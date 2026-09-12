//! Bounded patch resolver (E6.0 / ADR-0062): resolve-only, no write path.
//!
//! Searches within E0 windows for exact old-side (context/remove) text and
//! emits a current strict `resolved_diff`, capped structural candidates, or a
//! fail-closed error. Never softens `apply_unified_patch`.

use crate::candidate;
use crate::profile::LoadedFile;
use crate::unified_diff::{
    self, Hunk, PatchLine, PatchLineKind, UnifiedPatch, NO_NEWLINE_MARKER,
};
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};

pub const RESOLVER_WINDOW_LINES: usize = 10;
pub const RESOLVER_WINDOW_BYTES: usize = 8192;
pub const MAX_CANDIDATES: usize = 8;

struct SourceLine {
    text: String,
    newline: String,
}

struct HunkResolution {
    resolved_old_start: usize,
    resolved_new_start: usize,
    match_index: usize,
    window_start_line: usize,
    window_end_line: usize,
    window_lines: usize,
    window_bytes: usize,
}

/// Resolve a unified-diff proposal against the loaded snapshot without writing.
pub fn resolve_patch(
    loaded: &LoadedFile,
    diff: &str,
    expect_hash: Option<&str>,
) -> UeResult<Map<String, Value>> {
    if let Some(expected) = expect_hash {
        candidate::check_expected_hash_for(
            loaded,
            Some(&json!(expected)),
            false,
            &loaded.path,
        )?;
    }

    let patch = unified_diff::parse_unified_diff(diff)?;
    if patch.hunks.is_empty() {
        return Err(UniEditError::new(
            "invalid_patch",
            "patch contains no hunks",
        ));
    }

    let source = split_source_lines(&loaded.text);
    let mut evidence = Vec::new();
    let mut resolved_hunks = Vec::new();

    for (hunk_index, hunk) in patch.hunks.iter().enumerate() {
        let resolution = resolve_hunk(&source, hunk, hunk_index, &loaded.profile.sha256)?;
        evidence.push(json!({
            "hunk_index": hunk_index as i64 + 1,
            "proposed": {
                "old_start": hunk.old_start,
                "old_count": hunk.old_count,
                "new_start": hunk.new_start,
                "new_count": hunk.new_count,
            },
            "resolved": {
                "old_start": resolution.resolved_old_start,
                "old_count": hunk.old_count,
                "new_start": resolution.resolved_new_start,
                "new_count": hunk.new_count,
            },
            "window": {
                "start_line": resolution.window_start_line,
                "end_line": resolution.window_end_line,
                "lines": resolution.window_lines,
                "bytes": resolution.window_bytes,
            },
            "match_line": resolution.match_index as i64 + 1,
        }));
        resolved_hunks.push(Hunk {
            old_start: resolution.resolved_old_start,
            old_count: hunk.old_count,
            new_start: resolution.resolved_new_start,
            new_count: hunk.new_count,
            lines: hunk.lines.clone(),
        });
    }

    let resolved = UnifiedPatch {
        old_label: patch.old_label.clone(),
        new_label: patch.new_label.clone(),
        hunks: resolved_hunks,
    };
    let resolved_diff = format_unified_diff(&resolved);

    let mut result = Map::new();
    result.insert("ok".to_string(), json!(true));
    result.insert("revision".to_string(), json!(loaded.profile.sha256));
    result.insert("resolved_diff".to_string(), json!(resolved_diff));
    result.insert("evidence".to_string(), json!(evidence));
    result.insert("hunk_count".to_string(), json!(patch.hunks.len()));
    Ok(result)
}

fn resolve_hunk(
    source: &[SourceLine],
    hunk: &Hunk,
    hunk_index: usize,
    revision: &str,
) -> UeResult<HunkResolution> {
    let old_side = old_side_lines(hunk);
    let proposed_index = range_index(hunk.old_start, hunk.old_count);
    let (start_lo, start_hi, window_start, window_end, window_bytes) =
        search_bounds(source, proposed_index, old_side.len())?;

    if window_bytes > RESOLVER_WINDOW_BYTES {
        return Err(UniEditError::with_details(
            "patch_resolve_window_exceeded",
            format!(
                "resolver search window is {window_bytes} UTF-8 bytes of line text; limit is {RESOLVER_WINDOW_BYTES}"
            ),
            vec![
                ("revision".to_string(), json!(revision)),
                ("hunk_index".to_string(), json!(hunk_index as i64 + 1)),
                ("window_bytes".to_string(), json!(window_bytes)),
                ("window_lines".to_string(), json!(window_end.saturating_sub(window_start))),
            ],
        ));
    }

    let mut matches: Vec<usize> = Vec::new();
    if old_side.is_empty() {
        // Pure insert: no old-side text to search; accept only the proposed index.
        if proposed_index <= source.len()
            && proposed_index >= start_lo
            && proposed_index <= start_hi
        {
            matches.push(proposed_index);
        }
    } else {
        let mut start = start_lo;
        while start <= start_hi {
            if old_side_matches(source, start, &old_side) {
                matches.push(start);
            }
            start += 1;
        }
    }

    if matches.is_empty() {
        return Err(UniEditError::with_details(
            "target_not_found",
            format!(
                "hunk #{} old-side context/remove text was not found within the resolver window",
                hunk_index + 1
            ),
            vec![
                ("revision".to_string(), json!(revision)),
                ("hunk_index".to_string(), json!(hunk_index as i64 + 1)),
                ("matches".to_string(), json!(0)),
            ],
        ));
    }

    if matches.len() > 1 {
        let preview = matches.len().min(MAX_CANDIDATES);
        let mut locations = Vec::new();
        for (offset, &index) in matches.iter().take(preview).enumerate() {
            locations.push(json!({
                "occurrence": offset as i64 + 1,
                "line": index as i64 + 1,
                "column": 1,
                "hunk_index": hunk_index as i64 + 1,
            }));
        }
        let mut details = vec![
            ("revision".to_string(), json!(revision)),
            ("matches".to_string(), json!(matches.len())),
            ("hunk_index".to_string(), json!(hunk_index as i64 + 1)),
            ("locations".to_string(), json!(locations)),
        ];
        if matches.len() > preview {
            details.push(("locations_truncated".to_string(), json!(true)));
        }
        return Err(UniEditError::with_details(
            "ambiguous_match",
            format!(
                "hunk #{} old-side matched {} times within the resolver window",
                hunk_index + 1,
                matches.len()
            ),
            details,
        ));
    }

    let match_index = matches[0];
    let resolved_old_start = if hunk.old_count == 0 {
        match_index
    } else {
        match_index + 1
    };
    let delta = resolved_old_start as isize - hunk.old_start as isize;
    let resolved_new_start = (hunk.new_start as isize + delta) as usize;
    if hunk.new_count != 0 && resolved_new_start == 0 {
        return Err(UniEditError::new(
            "patch_resolve_failed",
            format!(
                "hunk #{} resolved new_start would be invalid",
                hunk_index + 1
            ),
        ));
    }

    Ok(HunkResolution {
        resolved_old_start,
        resolved_new_start,
        match_index,
        window_start_line: if window_start < source.len() {
            window_start + 1
        } else if source.is_empty() {
            1
        } else {
            source.len()
        },
        window_end_line: if window_end == 0 {
            0
        } else {
            window_end
        },
        window_lines: window_end.saturating_sub(window_start),
        window_bytes,
    })
}

fn search_bounds(
    source: &[SourceLine],
    proposed_index: usize,
    needle_len: usize,
) -> UeResult<(usize, usize, usize, usize, usize)> {
    let start_lo = proposed_index.saturating_sub(RESOLVER_WINDOW_LINES);
    let max_start = if needle_len == 0 {
        source.len()
    } else {
        source.len().saturating_sub(needle_len)
    };
    let start_hi = (proposed_index.saturating_add(RESOLVER_WINDOW_LINES)).min(max_start);
    let window_start = start_lo;
    let window_end = if needle_len == 0 {
        start_hi.min(source.len())
    } else {
        start_hi
            .saturating_add(needle_len)
            .min(source.len())
    };
    // When start_lo > start_hi the searchable start range is empty; still
    // measure the surrounding window for the byte budget.
    let measure_end = (proposed_index
        .saturating_add(RESOLVER_WINDOW_LINES)
        .saturating_add(needle_len))
    .min(source.len());
    let measure_start = proposed_index.saturating_sub(RESOLVER_WINDOW_LINES);
    let end = measure_end.max(window_end);
    let begin = measure_start.min(window_start);
    let window_bytes = source
        .get(begin..end)
        .unwrap_or(&[])
        .iter()
        .map(|line| line.text.len())
        .sum();
    Ok((start_lo, start_hi, begin, end, window_bytes))
}

fn old_side_lines(hunk: &Hunk) -> Vec<&PatchLine> {
    hunk.lines
        .iter()
        .filter(|line| {
            matches!(line.kind, PatchLineKind::Context | PatchLineKind::Remove)
        })
        .collect()
}

fn old_side_matches(source: &[SourceLine], start: usize, old_side: &[&PatchLine]) -> bool {
    if start.saturating_add(old_side.len()) > source.len() {
        return false;
    }
    for (offset, patch_line) in old_side.iter().enumerate() {
        let actual = &source[start + offset];
        if actual.text != patch_line.text {
            return false;
        }
        if patch_line.no_newline {
            if !actual.newline.is_empty() || start + offset != source.len() - 1 {
                return false;
            }
        } else if actual.newline.is_empty() {
            return false;
        }
    }
    true
}

fn range_index(start: usize, count: usize) -> usize {
    if count == 0 { start } else { start - 1 }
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

fn format_unified_diff(patch: &UnifiedPatch) -> String {
    let mut out = String::new();
    if let (Some(old), Some(new)) = (&patch.old_label, &patch.new_label) {
        out.push_str("--- ");
        out.push_str(old);
        out.push('\n');
        out.push_str("+++ ");
        out.push_str(new);
        out.push('\n');
    }
    for hunk in &patch.hunks {
        out.push_str(&format!(
            "@@ -{} +{} @@\n",
            format_range(hunk.old_start, hunk.old_count),
            format_range(hunk.new_start, hunk.new_count),
        ));
        for line in &hunk.lines {
            let prefix = match line.kind {
                PatchLineKind::Context => ' ',
                PatchLineKind::Remove => '-',
                PatchLineKind::Add => '+',
            };
            out.push(prefix);
            out.push_str(&line.text);
            out.push('\n');
            if line.no_newline {
                out.push_str(NO_NEWLINE_MARKER);
                out.push('\n');
            }
        }
    }
    out
}

fn format_range(start: usize, count: usize) -> String {
    if count == 1 {
        format!("{start}")
    } else {
        format!("{start},{count}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile;
    use crate::unified_diff::{apply_unified_patch, parse_unified_diff};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_workspace(label: &str, config: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("uni-edit-resolver-{label}-{serial}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(".uni-edit.toml"), config).unwrap();
        root
    }

    fn load(root: &PathBuf, name: &str, body: &str) -> profile::LoadedFile {
        let path = root.join(name);
        fs::write(&path, body).unwrap();
        profile::load_file(&path, None).unwrap()
    }

    #[test]
    fn unique_shift_by_insert_resolves() {
        let root = temp_workspace(
            "shift",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let loaded = load(
            &root,
            "a.txt",
            "alpha\nINSERTED\nbeta\ngamma\n",
        );
        // Stale patch still points at old coordinates for beta→BETA (was line 2).
        let diff = "@@ -2 +2 @@\n-beta\n+BETA\n";
        let result = resolve_patch(&loaded, diff, Some(&loaded.profile.sha256)).unwrap();
        let resolved = result["resolved_diff"].as_str().unwrap();
        assert!(resolved.contains("@@ -3 +3 @@"), "{resolved}");
        let patch = parse_unified_diff(resolved).unwrap();
        let applied = apply_unified_patch(&loaded.text, &patch, "lf").unwrap();
        assert_eq!(applied.text, "alpha\nINSERTED\nBETA\ngamma\n");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "alpha\nINSERTED\nbeta\ngamma\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ambiguous_match_returns_locations() {
        let root = temp_workspace(
            "ambig",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let loaded = load(&root, "a.txt", "x\ntarget\ny\ntarget\nz\n");
        let diff = "@@ -2 +2 @@\n-target\n+TARGET\n";
        let error = resolve_patch(&loaded, diff, None).unwrap_err();
        assert_eq!(error.code, "ambiguous_match");
        let locations = error
            .details
            .iter()
            .find(|(k, _)| k == "locations")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(locations.as_array().unwrap().len(), 2);
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "x\ntarget\ny\ntarget\nz\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn whitespace_mismatch_fails() {
        let root = temp_workspace(
            "ws",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let loaded = load(&root, "a.txt", "foo bar\n");
        let diff = "@@ -1 +1 @@\n-foo  bar\n+foo baz\n";
        let error = resolve_patch(&loaded, diff, None).unwrap_err();
        assert_eq!(error.code, "target_not_found");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn newline_mismatch_fails() {
        let root = temp_workspace(
            "nl",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        );
        // File ends without newline; patch claims a trailing newline on the removal.
        let loaded = load(&root, "a.txt", "solo");
        let diff = "@@ -1 +1 @@\n-solo\n+pair\n";
        let error = resolve_patch(&loaded, diff, None).unwrap_err();
        assert_eq!(error.code, "target_not_found");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn oversized_window_fails() {
        let root = temp_workspace(
            "big",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let line = "x".repeat(2000);
        let mut body = String::new();
        for i in 0..12 {
            body.push_str(&format!("{line}{i}\n"));
        }
        body.push_str("target\n");
        for i in 0..12 {
            body.push_str(&format!("{line}b{i}\n"));
        }
        let loaded = load(&root, "a.txt", &body);
        // Proposed near the target with a window that pulls in huge lines.
        let old_start = 13usize;
        let diff = format!("@@ -{old_start} +{old_start} @@\n-target\n+TARGET\n");
        let error = resolve_patch(&loaded, &diff, None).unwrap_err();
        assert_eq!(error.code, "patch_resolve_window_exceeded");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_expect_hash_fails() {
        let root = temp_workspace(
            "hash",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let loaded = load(&root, "a.txt", "alpha\nbeta\n");
        let diff = "@@ -2 +2 @@\n-beta\n+BETA\n";
        let error = resolve_patch(&loaded, diff, Some("deadbeef")).unwrap_err();
        assert_eq!(error.code, "hash_mismatch");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zero_fuzz_patch_still_rejects_stale_coords() {
        let root = temp_workspace(
            "zerofuzz",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let loaded = load(&root, "a.txt", "alpha\nINSERTED\nbeta\n");
        let stale = "@@ -2 +2 @@\n-beta\n+BETA\n";
        let patch = parse_unified_diff(stale).unwrap();
        let err = apply_unified_patch(&loaded.text, &patch, "lf").unwrap_err();
        assert_eq!(err.code, "patch_context_mismatch");
        let resolved = resolve_patch(&loaded, stale, None).unwrap();
        let current = parse_unified_diff(resolved["resolved_diff"].as_str().unwrap()).unwrap();
        let applied = apply_unified_patch(&loaded.text, &current, "lf").unwrap();
        assert_eq!(applied.text, "alpha\nINSERTED\nBETA\n");
        let _ = fs::remove_dir_all(&root);
    }
}
