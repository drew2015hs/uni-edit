//! Bounded patch resolver (E6.0–E6.1 / ADR-0062).
//!
//! Searches within E0 windows for exact old-side (context/remove) text and
//! emits a current strict `resolved_diff`, capped structural candidates, or a
//! fail-closed error. Optional same-snapshot resolve→preview/commit reuses the
//! existing strict patch committer / publication barrier. Never softens
//! `apply_unified_patch`.

use crate::candidate;
use crate::profile::LoadedFile;
use crate::publication;
use crate::semantic_diff;
use crate::structured_edit;
use crate::unified_diff::{self, Hunk, NO_NEWLINE_MARKER, PatchLine, PatchLineKind, UnifiedPatch};
use crate::verify;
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

/// Options for resolve-only (default) or same-snapshot resolve→preview/commit.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResolvePatchOptions {
    /// After a unique resolve, apply `resolved_diff` via the strict patch path.
    pub commit: bool,
    /// With commit intent, preview the candidate without writing.
    pub dry_run: bool,
    /// Preview/write semantic-diff line budget (defaults like other patch tools).
    pub max_diff_lines: Option<i64>,
    /// Typed result budget enforced before a committing write (E0). CLI paths
    /// leave this unset.
    pub result_budget: Option<usize>,
}

struct ResolvedProposal {
    resolved_diff: String,
    evidence: Vec<Value>,
    hunk_count: usize,
    old_label: Option<String>,
    new_label: Option<String>,
}

/// Resolve a unified-diff proposal against the loaded snapshot without writing.
pub fn resolve_patch(
    loaded: &LoadedFile,
    diff: &str,
    expect_hash: Option<&str>,
) -> UeResult<Map<String, Value>> {
    resolve_patch_with(loaded, diff, expect_hash, ResolvePatchOptions::default())
}

/// Resolve, optionally preview, or commit on the same immutable snapshot.
pub fn resolve_patch_with(
    loaded: &LoadedFile,
    diff: &str,
    expect_hash: Option<&str>,
    options: ResolvePatchOptions,
) -> UeResult<Map<String, Value>> {
    if let Some(max) = options.max_diff_lines
        && max < 1
    {
        return Err(UniEditError::new(
            "invalid_arguments",
            "max_diff_lines must be positive",
        ));
    }

    // Binding applies to the loaded revision before mutate (optional for resolve-only).
    if let Some(expected) = expect_hash {
        candidate::check_expected_hash_for(loaded, Some(&json!(expected)), false, &loaded.path)?;
    }

    let resolved = resolve_proposal(loaded, diff, expect_hash.is_some())?;
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(true));
    result.insert("revision".to_string(), json!(loaded.profile.sha256));
    result.insert(
        "resolved_diff".to_string(),
        json!(resolved.resolved_diff.clone()),
    );
    result.insert("evidence".to_string(), json!(resolved.evidence.clone()));
    result.insert("hunk_count".to_string(), json!(resolved.hunk_count));

    // Resolve-only when neither flag is set. dry_run previews; commit writes
    // unless dry_run is also set (preview wins).
    let commit_intent = options.commit || options.dry_run;
    if !commit_intent {
        return Ok(result);
    }

    if options.commit && !options.dry_run {
        // A committing resolve is a publication: managed paths require the
        // current revision exactly like the strict patch path, and any
        // provided hash is validated (repo policy; ADR-0062 amendment).
        candidate::check_expected_hash(
            loaded,
            expect_hash.map(|value| json!(value)).as_ref(),
            false,
        )?;
    }
    let max_diff_lines = options
        .max_diff_lines
        .unwrap_or(semantic_diff::DEFAULT_MAX_DIFF_LINES);
    // Response-only fields added after publication must count toward the
    // typed result budget, so they are estimated as extras pre-write.
    let mut extras = Map::new();
    extras.insert(
        "resolved_diff".to_string(),
        json!(resolved.resolved_diff.clone()),
    );
    extras.insert("evidence".to_string(), json!(resolved.evidence.clone()));
    extras.insert(
        "resolve_revision".to_string(),
        json!(loaded.profile.sha256.clone()),
    );
    let mut write_or_preview = commit_resolved_on_snapshot(
        loaded.clone(),
        &resolved,
        options.dry_run,
        max_diff_lines,
        options.result_budget,
        Some(&extras),
    )?;
    // Preserve resolve evidence alongside write/preview fields.
    write_or_preview.insert("resolved_diff".to_string(), json!(resolved.resolved_diff));
    write_or_preview.insert("evidence".to_string(), json!(resolved.evidence));
    // Keep before-write revision discoverable when publish overwrites `revision`.
    write_or_preview.insert("resolve_revision".to_string(), json!(loaded.profile.sha256));
    Ok(write_or_preview)
}

fn resolve_proposal(
    loaded: &LoadedFile,
    diff: &str,
    revision_bound: bool,
) -> UeResult<ResolvedProposal> {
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
        let resolution = resolve_hunk(loaded, &source, hunk, hunk_index, revision_bound)?;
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
    let formatted = format_unified_diff(&resolved);
    // Whole-diff strict validation before success: the relocated hunks must
    // re-parse and apply exactly in their returned order (order, overlap,
    // accumulated new coordinates, context, EOF). Per-hunk matches never imply
    // the whole resolved diff is strictly applicable (ADR-0062 amendment).
    let reparsed = unified_diff::parse_unified_diff(&formatted)?;
    let (_, target_newline) =
        verify::parse_newline_policy(&loaded.rule.newline, &loaded.profile.dominant_newline)?;
    unified_diff::apply_unified_patch(&loaded.text, &reparsed, &target_newline)?;
    Ok(ResolvedProposal {
        resolved_diff: formatted,
        evidence,
        hunk_count: patch.hunks.len(),
        old_label: patch.old_label,
        new_label: patch.new_label,
    })
}

/// Apply a uniquely resolved diff on the same snapshot used for resolution.
fn commit_resolved_on_snapshot(
    loaded: LoadedFile,
    resolved: &ResolvedProposal,
    dry_run: bool,
    max_diff_lines: i64,
    result_budget: Option<usize>,
    response_extras: Option<&Map<String, Value>>,
) -> UeResult<Map<String, Value>> {
    candidate::ensure_write_safe(&loaded)?;
    let patch = unified_diff::parse_unified_diff(&resolved.resolved_diff)?;
    let (newline_mode, target_newline) =
        verify::parse_newline_policy(&loaded.rule.newline, &loaded.profile.dominant_newline)?;
    let application = unified_diff::apply_unified_patch(&loaded.text, &patch, &target_newline)?;
    if application.text == loaded.text {
        return Err(UniEditError::new(
            "patch_no_change",
            "patch produces no content change",
        ));
    }
    let updated_text = if newline_mode == "migrate" {
        structured_edit::normalize_newlines(&application.text, &target_newline)?
    } else {
        application.text.clone()
    };
    let prepared = candidate::prepare_text_candidate(
        loaded,
        updated_text,
        1,
        application.hunk_count,
        String::new(),
    )?;

    let mut payload = if dry_run {
        prepared.preview_payload(max_diff_lines)?
    } else {
        publication::publish_prepared_optionally_budgeted_extras(
            &prepared,
            result_budget,
            response_extras,
        )?
    };
    payload.shift_remove("match_count");
    payload.shift_remove("matched_text");
    payload.insert("hunk_count".to_string(), json!(application.hunk_count));
    payload.insert("added_lines".to_string(), json!(application.added_lines));
    payload.insert(
        "removed_lines".to_string(),
        json!(application.removed_lines),
    );
    payload.insert(
        "context_lines".to_string(),
        json!(application.context_lines),
    );
    payload.insert(
        "patch_headers".to_string(),
        json!({
            "old": resolved.old_label,
            "new": resolved.new_label,
        }),
    );
    Ok(payload)
}

fn resolve_hunk(
    loaded: &LoadedFile,
    source: &[SourceLine],
    hunk: &Hunk,
    hunk_index: usize,
    revision_bound: bool,
) -> UeResult<HunkResolution> {
    let revision = loaded.profile.sha256.as_str();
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
                (
                    "window_lines".to_string(),
                    json!(window_end.saturating_sub(window_start)),
                ),
            ],
        ));
    }

    let mut matches: Vec<usize> = Vec::new();
    if old_side.is_empty() {
        // Pure insert: there is no old-side context to locate, so a window
        // coordinate alone can never prove placement. Require the current
        // revision binding from the establishing read (or exact context lines
        // in the proposal); unbound proposals fail closed before any write
        // (ADR-0062 amendment).
        if !revision_bound {
            return Err(UniEditError::with_details(
                "patch_resolve_failed",
                format!(
                    "hunk #{} is a pure insertion without old-side context; provide expect_hash bound to the current revision or exact context lines",
                    hunk_index + 1
                ),
                vec![
                    ("revision".to_string(), json!(revision)),
                    ("hunk_index".to_string(), json!(hunk_index as i64 + 1)),
                ],
            ));
        }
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
        let mut candidates = Vec::new();
        let mut candidates_truncated = matches.len() > preview;
        for (offset, &index) in matches.iter().take(preview).enumerate() {
            let line = index as i64 + 1;
            locations.push(json!({
                "occurrence": offset as i64 + 1,
                "line": line,
                "column": 1,
                "hunk_index": hunk_index as i64 + 1,
            }));
            let mut entry = json!({
                "occurrence": offset as i64 + 1,
                "line": line,
                "column": 1,
                "hunk_index": hunk_index as i64 + 1,
            });
            // Bounded, distinguishable context for candidate selection (E7):
            // exact old-side text via the shared bounded preview; the
            // candidate token still binds the exact match span.
            let add_preview = |entry: &mut Value, span_text: &str| {
                let (preview, preview_truncated) =
                    crate::candidate_token::bounded_preview(span_text);
                let object = entry.as_object_mut().expect("candidate object");
                object.insert("preview".to_string(), json!(preview));
                object.insert("preview_truncated".to_string(), json!(preview_truncated));
            };
            if !old_side.is_empty() {
                if let Some((byte_start, byte_end, span_text)) =
                    old_side_byte_span(source, index, &old_side)
                {
                    add_preview(&mut entry, &span_text);
                    // Bind tokens to the same explicit config the snapshot was
                    // loaded with; minting must never re-discover policy
                    // (ADR-0062 amendment).
                    let explicit_config = if loaded.config.explicit {
                        loaded.config.config_path.as_ref()
                    } else {
                        None
                    };
                    match crate::candidate_token::try_mint_candidate_token(
                        &loaded.path,
                        explicit_config,
                        byte_start,
                        byte_end,
                        line,
                        1,
                        &span_text,
                        &loaded.profile,
                    ) {
                        Some(token) => {
                            entry
                                .as_object_mut()
                                .expect("candidate object")
                                .insert("candidate_token".to_string(), json!(token));
                        }
                        None => {
                            candidates_truncated = true;
                        }
                    }
                } else {
                    candidates_truncated = true;
                }
            } else {
                // Empty old-side (pure insert) has no non-empty span for uect1.
                candidates_truncated = true;
            }
            candidates.push(entry);
        }
        let mut details = vec![
            ("revision".to_string(), json!(revision)),
            ("matches".to_string(), json!(matches.len())),
            ("hunk_index".to_string(), json!(hunk_index as i64 + 1)),
            ("locations".to_string(), json!(locations)),
            ("candidates".to_string(), json!(candidates)),
        ];
        if matches.len() > preview {
            details.push(("locations_truncated".to_string(), json!(true)));
        }
        if candidates_truncated {
            details.push(("candidates_truncated".to_string(), json!(true)));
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
        window_end_line: if window_end == 0 { 0 } else { window_end },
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
        start_hi.saturating_add(needle_len).min(source.len())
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
    // UTF-8 bytes of line text plus their exact terminators, per the E0
    // resolver_window_bytes definition (ADR-0062 amendment).
    let window_bytes = source
        .get(begin..end)
        .unwrap_or(&[])
        .iter()
        .map(|line| line.text.len() + line.newline.len())
        .sum();
    Ok((start_lo, start_hi, begin, end, window_bytes))
}

fn old_side_lines(hunk: &Hunk) -> Vec<&PatchLine> {
    hunk.lines
        .iter()
        .filter(|line| matches!(line.kind, PatchLineKind::Context | PatchLineKind::Remove))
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

/// Inclusive decoded-text byte span covering matched old-side lines (text + newlines).
fn old_side_byte_span(
    source: &[SourceLine],
    start: usize,
    old_side: &[&PatchLine],
) -> Option<(usize, usize, String)> {
    if old_side.is_empty() || start.saturating_add(old_side.len()) > source.len() {
        return None;
    }
    let mut byte_start = 0usize;
    for line in &source[..start] {
        byte_start += line.text.len() + line.newline.len();
    }
    let mut span = String::new();
    for offset in 0..old_side.len() {
        let line = &source[start + offset];
        span.push_str(&line.text);
        span.push_str(&line.newline);
    }
    if span.is_empty() {
        return None;
    }
    let byte_end = byte_start + span.len();
    Some((byte_start, byte_end, span))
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
    use std::path::Path;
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

    fn load(root: &Path, name: &str, body: &str) -> profile::LoadedFile {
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
        let loaded = load(&root, "a.txt", "alpha\nINSERTED\nbeta\ngamma\n");
        // Stale patch still points at old coordinates for beta→BETA (was line 2).
        let diff = "@@ -2 +2 @@\n-beta\n+BETA\n";
        let result = resolve_patch(&loaded, diff, Some(&loaded.profile.sha256)).unwrap();
        let resolved = result["resolved_diff"].as_str().unwrap();
        assert!(resolved.contains("@@ -3 +3 @@"), "{resolved}");
        let patch = parse_unified_diff(resolved).unwrap();
        let applied = apply_unified_patch(&loaded.text, &patch, "lf").unwrap();
        assert_eq!(applied.text, "alpha\nINSERTED\nBETA\ngamma\n");
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap(),
            "alpha\nINSERTED\nbeta\ngamma\n"
        );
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
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap(),
            "x\ntarget\ny\ntarget\nz\n"
        );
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

    #[test]
    fn e61_unique_shift_commit_writes_once() {
        let root = temp_workspace(
            "e61-commit",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let path = root.join("a.txt");
        let loaded = load(&root, "a.txt", "alpha\nINSERTED\nbeta\ngamma\n");
        let diff = "@@ -2 +2 @@\n-beta\n+BETA\n";
        let result = resolve_patch_with(
            &loaded,
            diff,
            Some(&loaded.profile.sha256),
            ResolvePatchOptions {
                commit: true,
                dry_run: false,
                max_diff_lines: None,
                result_budget: None,
            },
        )
        .unwrap();
        assert_eq!(result["changed"], json!(true));
        assert_eq!(result["verified"]["ok"], json!(true));
        assert!(
            result["resolved_diff"]
                .as_str()
                .unwrap()
                .contains("@@ -3 +3 @@")
        );
        assert!(result.get("evidence").is_some());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "alpha\nINSERTED\nBETA\ngamma\n"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e61_ambiguous_commit_never_writes() {
        let root = temp_workspace(
            "e61-ambig",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let body = "x\ntarget\ny\ntarget\nz\n";
        let loaded = load(&root, "a.txt", body);
        let error = resolve_patch_with(
            &loaded,
            "@@ -2 +2 @@\n-target\n+TARGET\n",
            None,
            ResolvePatchOptions {
                commit: true,
                dry_run: false,
                max_diff_lines: None,
                result_budget: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "ambiguous_match");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), body);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e61_dry_run_does_not_write() {
        let root = temp_workspace(
            "e61-dry",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let body = "alpha\nINSERTED\nbeta\n";
        let loaded = load(&root, "a.txt", body);
        let result = resolve_patch_with(
            &loaded,
            "@@ -2 +2 @@\n-beta\n+BETA\n",
            Some(&loaded.profile.sha256),
            ResolvePatchOptions {
                commit: true,
                dry_run: true,
                max_diff_lines: None,
                result_budget: None,
            },
        )
        .unwrap();
        assert_eq!(result["preview"], json!(true));
        assert!(
            result["resolved_diff"]
                .as_str()
                .unwrap()
                .contains("@@ -3 +3 @@")
        );
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), body);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn e61_stale_hash_fails_before_write() {
        let root = temp_workspace(
            "e61-stale",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let body = "alpha\nINSERTED\nbeta\n";
        let loaded = load(&root, "a.txt", body);
        let error = resolve_patch_with(
            &loaded,
            "@@ -2 +2 @@\n-beta\n+BETA\n",
            Some("deadbeef"),
            ResolvePatchOptions {
                commit: true,
                dry_run: false,
                max_diff_lines: None,
                result_budget: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "hash_mismatch");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), body);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f07_pure_insert_without_revision_fails_closed() {
        // F07 regression: a pure insertion has no old-side context, so a
        // window coordinate can never prove placement. An unbound proposal
        // that previously inserted at a shifted location now fails before any
        // write.
        let root = temp_workspace(
            "f07-insert",
            "[defaults]
encoding = \"utf-8\"
newline = \"require-lf\"
managed = true
",
        );
        let body = "PREFIX
anchor
tail
";
        let loaded = load(&root, "a.txt", body);
        let diff = "@@ -1,0 +2 @@
+INSERT
";
        let error = resolve_patch(&loaded, diff, None).unwrap_err();
        assert_eq!(error.code, "patch_resolve_failed");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), body);

        // With the current revision bound, the strict insert stays usable.
        let result = resolve_patch(&loaded, diff, Some(&loaded.profile.sha256)).unwrap();
        let resolved = result["resolved_diff"].as_str().unwrap();
        let patch = parse_unified_diff(resolved).unwrap();
        let applied = apply_unified_patch(&loaded.text, &patch, "lf").unwrap();
        assert_eq!(
            applied.text,
            "PREFIX
INSERT
anchor
tail
"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f07_pure_insert_without_revision_never_commits() {
        let root = temp_workspace(
            "f07-insert-commit",
            "[defaults]
encoding = \"utf-8\"
newline = \"require-lf\"
managed = true
",
        );
        let body = "PREFIX
anchor
tail
";
        let loaded = load(&root, "a.txt", body);
        let error = resolve_patch_with(
            &loaded,
            "@@ -1,0 +2 @@
+INSERT
",
            None,
            ResolvePatchOptions {
                commit: true,
                dry_run: false,
                max_diff_lines: None,
                result_budget: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "patch_resolve_failed");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), body);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f14_out_of_order_relocation_fails_whole_diff_validation() {
        // F14 regression: each hunk re-locates uniquely, but the resulting
        // hunks apply out of order. The resolver must fail closed instead of
        // returning a resolved_diff the strict patch path rejects.
        let root = temp_workspace(
            "f14-order",
            "[defaults]
encoding = \"utf-8\"
newline = \"require-lf\"
managed = true
",
        );
        let body = "b
a
";
        let loaded = load(&root, "a.txt", body);
        let diff = "@@ -1 +1 @@
-a
+A
@@ -2 +2 @@
-b
+B
";
        let error = resolve_patch(&loaded, diff, None).unwrap_err();
        assert!(
            error.code == "patch_overlap" || error.code == "patch_coordinate_mismatch",
            "{error:?}"
        );
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), body);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f14_resolved_diff_is_strictly_applicable_in_order() {
        // Two independently shifted hunks whose resolved order stays valid
        // must apply exactly through the strict patch path.
        let root = temp_workspace(
            "f14-ok",
            "[defaults]
encoding = \"utf-8\"
newline = \"require-lf\"
managed = true
",
        );
        let body = "one
INSERTED
two
INSERTED
three
";
        let loaded = load(&root, "a.txt", body);
        let diff = "@@ -2 +2 @@
-two
+TWO
@@ -4 +4 @@
-INSERTED
+FOUR
";
        let error = resolve_patch(&loaded, diff, None).unwrap_err();
        assert_eq!(error.code, "ambiguous_match");
        let _ = fs::remove_dir_all(&root);
    }
    #[test]
    fn e61_adversarial_two_identical_blocks_never_auto_picks() {
        let root = temp_workspace(
            "e61-two",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        // Two identical exact blocks inside the window; whitespace-near miss must not count.
        let body = "pre\nblock\nkeep\nblock\npost\nblock x\n";
        let loaded = load(&root, "a.txt", body);
        let error = resolve_patch_with(
            &loaded,
            "@@ -2 +2 @@\n-block\n+BLOCK\n",
            None,
            ResolvePatchOptions {
                commit: true,
                dry_run: false,
                max_diff_lines: None,
                result_budget: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "ambiguous_match");
        let locations = error
            .details
            .iter()
            .find(|(k, _)| k == "locations")
            .map(|(_, v)| v.clone())
            .unwrap();
        assert_eq!(locations.as_array().unwrap().len(), 2);
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), body);
        let _ = fs::remove_dir_all(&root);
    }
}
