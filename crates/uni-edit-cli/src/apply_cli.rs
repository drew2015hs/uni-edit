// CLI parsing and presentation for native preview and structured apply.

use crate::CommandOutput;
use serde_json::{Map, Value, json};
use std::io::Read;
use std::path::PathBuf;
use uni_edit_rs::apply_spec::{self, PreparedApply};
use uni_edit_rs::{UeResult, UniEditError, batch_publication, publication, semantic_diff};

#[derive(Debug)]
pub struct ApplyArgs {
    pub spec: Option<String>,
    pub config: Option<String>,
    pub require_hash: bool,
    pub dry_run: bool,
    pub max_diff_lines: i64,
    pub agent: bool,
    pub json: bool,
}

impl Default for ApplyArgs {
    fn default() -> Self {
        Self {
            spec: None,
            config: None,
            require_hash: true,
            dry_run: false,
            max_diff_lines: semantic_diff::DEFAULT_MAX_DIFF_LINES,
            agent: false,
            json: false,
        }
    }
}

pub fn apply_output(rest: &[String], preview_command: bool) -> UeResult<CommandOutput> {
    let args = parse_args(rest, !preview_command)?;
    if args.max_diff_lines < 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--max-diff-lines must be positive",
        ));
    }
    let spec = args.spec.as_deref().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: spec",
        )
    })?;
    let config_path = args.config.as_deref().map(PathBuf::from);
    let prepared = if spec == "-" {
        let text = read_stdin_spec()?;
        apply_spec::prepare_spec_text(&text, config_path.as_ref(), args.require_hash, None)?
    } else {
        apply_spec::prepare_spec_file(
            &PathBuf::from(spec),
            config_path.as_ref(),
            args.require_hash,
        )?
    };
    apply_output_prepared(args, preview_command, prepared)
}

pub fn apply_output_prepared(
    args: ApplyArgs,
    preview_command: bool,
    prepared: PreparedApply,
) -> UeResult<CommandOutput> {
    apply_output_prepared_with_budget(args, preview_command, prepared, None)
}

/// Same pipeline with an optional pre-write typed response budget. Typed
/// callers pass `TYPED_RESULT_BUDGET_BYTES` so single and batch writes are
/// planned against the budget before the first publication step; a response
/// that cannot fit can then never turn a committed operation into an
/// ordinary failure.
pub fn apply_output_prepared_with_budget(
    args: ApplyArgs,
    preview_command: bool,
    prepared: PreparedApply,
    budget: Option<usize>,
) -> UeResult<CommandOutput> {
    if args.max_diff_lines < 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--max-diff-lines must be positive",
        ));
    }
    let preview = preview_command || args.dry_run;
    let payload = match prepared {
        PreparedApply::Single(candidate) if preview => {
            candidate.preview_payload(args.max_diff_lines)?
        }
        PreparedApply::Single(candidate) => {
            publication::publish_prepared_optionally_budgeted(&candidate, budget)?
        }
        PreparedApply::Batch(batch) if preview => batch.preview_payload(args.max_diff_lines)?,
        PreparedApply::Batch(batch) => {
            batch_publication::publish_batch_optionally_budgeted(&batch, budget)?
        }
    };
    let batch = payload.get("batch").and_then(Value::as_bool) == Some(true);
    let exit = if preview {
        0
    } else {
        write_result_exit_code(&payload)
    };
    Ok(if args.agent {
        let projected = if batch {
            agent_batch_result(&payload, preview)
        } else if preview {
            agent_preview(&payload)
        } else {
            agent_write_result(&payload)
        };
        CommandOutput::agent(Value::Object(projected), exit)
    } else if args.json {
        CommandOutput::json(Value::Object(payload.clone()), exit)
    } else if batch {
        CommandOutput::plain(render_batch_result(&payload), exit)
    } else if preview {
        CommandOutput::plain(render_preview(&payload), exit)
    } else {
        CommandOutput::plain(render_write_result(&payload), exit)
    })
}

pub fn run_apply(rest: &[String], preview_command: bool) -> UeResult<u8> {
    let output = apply_output(rest, preview_command)?;
    output.emit();
    Ok(output.exit)
}

fn parse_args(rest: &[String], allow_dry_run: bool) -> UeResult<ApplyArgs> {
    let mut args = ApplyArgs::default();
    let mut index = 0usize;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
            "--no-require-hash" if attached.is_none() => args.require_hash = false,
            "--dry-run" if allow_dry_run && attached.is_none() => args.dry_run = true,
            "--config" => args.config = Some(flag_value(rest, &mut index, attached)?),
            "--max-diff-lines" => {
                let value = flag_value(rest, &mut index, attached)?;
                args.max_diff_lines = value.parse::<i64>().map_err(|_| {
                    UniEditError::new(
                        "invalid_arguments",
                        format!("argument --max-diff-lines: invalid int value: '{value}'"),
                    )
                })?;
            }
            _ if raw.starts_with('-') && raw != "-" => {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!("unrecognized arguments: {raw}"),
                ));
            }
            _ => {
                if args.spec.is_some() {
                    return Err(UniEditError::new(
                        "invalid_arguments",
                        format!("unrecognized arguments: {raw}"),
                    ));
                }
                args.spec = Some(raw.clone());
            }
        }
        index += 1;
    }
    if args.agent && args.json {
        return Err(UniEditError::new(
            "invalid_arguments",
            "argument --agent: not allowed with argument --json",
        ));
    }
    Ok(args)
}

fn split_flag(raw: &str) -> (&str, Option<&str>) {
    if let Some(position) = raw.find('=')
        && raw.starts_with("--")
    {
        return (&raw[..position], Some(&raw[position + 1..]));
    }
    (raw, None)
}

fn flag_value(rest: &[String], index: &mut usize, attached: Option<&str>) -> UeResult<String> {
    if let Some(value) = attached {
        return Ok(value.to_string());
    }
    *index += 1;
    rest.get(*index).cloned().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            format!("argument {}: expected one argument", rest[*index - 1]),
        )
    })
}

fn read_stdin_spec() -> UeResult<String> {
    let mut raw = Vec::new();
    std::io::stdin().read_to_end(&mut raw).map_err(|error| {
        UniEditError::new(
            "invalid_spec",
            format!("cannot read apply spec from stdin: {error}"),
        )
    })?;
    String::from_utf8(raw).map_err(|error| {
        UniEditError::new(
            "invalid_spec",
            format!("cannot read UTF-8 apply spec from stdin: {error}"),
        )
    })
}

fn agent_preview(payload: &Map<String, Value>) -> Map<String, Value> {
    let mut result = Map::new();
    copy_field(&mut result, payload, "ok", "ok");
    result.insert("preview".to_string(), json!(true));
    copy_field(&mut result, payload, "changed", "changed");
    copy_field(&mut result, payload, "before_sha256", "revision");
    copy_field(&mut result, payload, "after_sha256", "candidate_revision");
    copy_field(&mut result, payload, "match_count", "matches");
    copy_field(&mut result, payload, "semantic_changed", "semantic_changed");
    copy_field(&mut result, payload, "profile_changes", "profile_changes");
    copy_field(&mut result, payload, "diff", "diff");
    copy_field(&mut result, payload, "diff_line_count", "diff_lines");
    copy_field(&mut result, payload, "truncated", "truncated");
    result
}

fn agent_write_result(payload: &Map<String, Value>) -> Map<String, Value> {
    let verified = payload.get("verified").and_then(Value::as_object);
    let mut result = Map::new();
    result.insert(
        "ok".to_string(),
        json!(
            verified
                .and_then(|value| value.get("ok"))
                .and_then(Value::as_bool)
                == Some(true)
        ),
    );
    copy_field(&mut result, payload, "changed", "changed");
    copy_field(&mut result, payload, "after_sha256", "revision");
    copy_field(&mut result, payload, "match_count", "matches");
    copy_field(&mut result, payload, "changed_range", "changed_range");
    // Present only when a large produced span was not echoed (ADR-0073).
    if let Some(ranges) = payload.get("changed_ranges") {
        result.insert("changed_ranges".to_string(), ranges.clone());
    }
    copy_field(&mut result, payload, "successor_proof", "successor_proof");
    if let Some(issues) = verified
        .and_then(|value| value.get("issues"))
        .and_then(Value::as_array)
        && !issues.is_empty()
    {
        result.insert("issues".to_string(), Value::Array(issues.clone()));
    }
    result
}

fn agent_batch_result(payload: &Map<String, Value>, preview: bool) -> Map<String, Value> {
    let files = payload
        .get("files")
        .and_then(Value::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(Value::as_object)
                .map(|item| {
                    let mut compact = Map::new();
                    compact.insert(
                        "path".to_string(),
                        item.get("relative_path")
                            .or_else(|| item.get("path"))
                            .cloned()
                            .unwrap_or(Value::Null),
                    );
                    copy_field(&mut compact, item, "status", "status");
                    copy_field(&mut compact, item, "changed", "changed");
                    copy_field(&mut compact, item, "after_sha256", "revision");
                    copy_field(&mut compact, item, "candidate_sha256", "candidate_revision");
                    copy_field(&mut compact, item, "match_count", "matches");
                    if preview {
                        copy_field(&mut compact, item, "diff", "diff");
                        copy_field(&mut compact, item, "diff_line_count", "diff_lines");
                        copy_field(&mut compact, item, "truncated", "truncated");
                    }
                    copy_optional(&mut compact, item, "error");
                    Value::Object(compact)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut result = Map::new();
    copy_field(&mut result, payload, "ok", "ok");
    result.insert("batch".to_string(), json!(true));
    copy_field(&mut result, payload, "status", "status");
    result.insert("preview".to_string(), json!(preview));
    copy_field(
        &mut result,
        payload,
        "atomic_visibility",
        "atomic_visibility",
    );
    copy_field(&mut result, payload, "count", "count");
    copy_field(&mut result, payload, "changed_count", "changed");
    result.insert("files".to_string(), Value::Array(files));
    for field in ["error", "message", "recovery_required"] {
        copy_optional(&mut result, payload, field);
    }
    result
}

fn copy_field(
    target: &mut Map<String, Value>,
    source: &Map<String, Value>,
    source_name: &str,
    target_name: &str,
) {
    target.insert(
        target_name.to_string(),
        source.get(source_name).cloned().unwrap_or(Value::Null),
    );
}

fn copy_optional(target: &mut Map<String, Value>, source: &Map<String, Value>, field: &str) {
    if let Some(value) = source.get(field) {
        target.insert(field.to_string(), value.clone());
    }
}

fn render_preview(payload: &Map<String, Value>) -> String {
    let mut lines = vec![
        "preview: true (no bytes written)".to_string(),
        display_line(payload, "changed"),
        display_line(payload, "before_sha256"),
        format!("candidate_sha256: {}", display(payload.get("after_sha256"))),
        display_line(payload, "match_count"),
    ];
    lines.extend(render_diff_body(payload));
    lines.join("\n")
}

fn render_write_result(payload: &Map<String, Value>) -> String {
    let profile = payload.get("profile").and_then(Value::as_object).unwrap();
    let verified = payload.get("verified").and_then(Value::as_object);
    let mut lines = vec![
        display_line(payload, "changed"),
        display_line(payload, "before_sha256"),
        display_line(payload, "after_sha256"),
        display_line(payload, "match_count"),
        format!("path: {}", display(profile.get("path"))),
        format!("encoding: {}", display(profile.get("encoding"))),
        format!("bom: {}", display(profile.get("bom"))),
        format!("newline: {}", display(profile.get("newline"))),
    ];
    if let Some(verified) = verified {
        lines.push(format!("verified.ok: {}", display(verified.get("ok"))));
        if let Some(issues) = verified.get("issues").and_then(Value::as_array) {
            for issue in issues {
                lines.push(format!("verified.issue: {}", display(Some(issue))));
            }
        }
    }
    lines.join("\n")
}

fn render_batch_result(payload: &Map<String, Value>) -> String {
    let mut lines = vec![
        display_line(payload, "ok"),
        display_line(payload, "status"),
        display_line(payload, "atomic_visibility"),
        display_line(payload, "root"),
        display_line(payload, "config_path"),
        display_line(payload, "count"),
        display_line(payload, "changed_count"),
    ];
    if payload.get("error").is_some() {
        lines.push(display_line(payload, "error"));
    }
    if payload.get("message").is_some() {
        lines.push(display_line(payload, "message"));
    }
    if let Some(files) = payload.get("files").and_then(Value::as_array) {
        for item in files.iter().filter_map(Value::as_object) {
            let label = item.get("relative_path").or_else(|| item.get("path"));
            lines.push(format!(
                "file: {} status={} changed={} revision={}",
                display(label),
                display(item.get("status")),
                display(item.get("changed")),
                display(item.get("after_sha256"))
            ));
            if let Some(error) = item.get("error") {
                lines.push(format!(
                    "file_error[{}]: {}",
                    display(label),
                    display(Some(error))
                ));
            }
            if let Some(diff) = item.get("diff").and_then(Value::as_str)
                && !diff.is_empty()
            {
                lines.push(format!("diff[{}]:", display(label)));
                lines.push(diff.to_string());
            }
        }
    }
    if let Some(paths) = payload.get("recovery_required").and_then(Value::as_array) {
        for path in paths {
            lines.push(format!("recovery_required: {}", display(Some(path))));
        }
    }
    lines.join("\n")
}

fn write_result_exit_code(payload: &Map<String, Value>) -> u8 {
    if payload.get("ok").and_then(Value::as_bool) == Some(false) {
        return 1;
    }
    if payload
        .get("verified")
        .and_then(Value::as_object)
        .and_then(|verified| verified.get("ok"))
        .and_then(Value::as_bool)
        == Some(false)
    {
        1
    } else {
        0
    }
}

fn render_diff_body(payload: &Map<String, Value>) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(changes) = payload.get("profile_changes").and_then(Value::as_array) {
        for change in changes.iter().filter_map(Value::as_object) {
            lines.push(format!(
                "profile[{}]: {} -> {}",
                display(change.get("field")),
                display(change.get("before")),
                display(change.get("after"))
            ));
        }
    }
    if let Some(diff) = payload.get("diff").and_then(Value::as_str)
        && !diff.is_empty()
    {
        lines.push(diff.to_string());
    } else if payload.get("semantic_changed").and_then(Value::as_bool) == Some(false) {
        lines.push("semantic text unchanged".to_string());
    }
    if payload.get("truncated").and_then(Value::as_bool) == Some(true) {
        lines.push(format!(
            "diff truncated: showing {} of {} lines; raise --max-diff-lines to inspect more",
            display(payload.get("shown_diff_lines")),
            display(payload.get("diff_line_count"))
        ));
    }
    lines
}

fn display_line(payload: &Map<String, Value>, field: &str) -> String {
    format!("{field}: {}", display(payload.get(field)))
}

fn display(value: Option<&Value>) -> String {
    value
        .map(crate::python_display)
        .unwrap_or_else(|| "None".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_keeps_preview_and_apply_dry_run_surfaces_distinct() {
        let preview = parse_args(&["spec.json".into(), "--no-require-hash".into()], false).unwrap();
        assert!(!preview.require_hash);
        assert!(!preview.dry_run);

        let apply = parse_args(
            &["-".into(), "--dry-run".into(), "--max-diff-lines=9".into()],
            true,
        )
        .unwrap();
        assert_eq!(apply.spec.as_deref(), Some("-"));
        assert!(apply.dry_run);
        assert_eq!(apply.max_diff_lines, 9);

        let error = parse_args(&["spec.json".into(), "--dry-run".into()], false).unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
    }

    #[test]
    fn compact_single_projection_uses_public_agent_names() {
        let payload = json!({
            "ok": true,
            "changed": true,
            "before_sha256": "before",
            "after_sha256": "after",
            "match_count": 2,
            "semantic_changed": true,
            "profile_changes": [],
            "diff": "diff",
            "diff_line_count": 4,
            "truncated": false
        });
        let projected = agent_preview(payload.as_object().unwrap());
        assert_eq!(projected["revision"], "before");
        assert_eq!(projected["candidate_revision"], "after");
        assert_eq!(projected["matches"], 2);
        assert!(!projected.contains_key("before_profile"));
    }
}
