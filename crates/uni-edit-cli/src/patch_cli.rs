// CLI integration for strict revision-bound unified patches.

use crate::CommandOutput;
use serde_json::{Map, Value, json};
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use uni_edit_rs::{
    UeResult, UniEditError, candidate, profile, publication, semantic_diff, unified_diff, verify,
};

#[derive(Debug)]
pub struct PatchArgs {
    pub file: Option<String>,
    pub source: Option<String>,
    pub expect_hash: Option<String>,
    pub dry_run: bool,
    pub max_diff_lines: i64,
    pub config: Option<String>,
    pub agent: bool,
    pub json: bool,
}

impl Default for PatchArgs {
    fn default() -> Self {
        Self {
            file: None,
            source: None,
            expect_hash: None,
            dry_run: false,
            max_diff_lines: semantic_diff::DEFAULT_MAX_DIFF_LINES,
            config: None,
            agent: false,
            json: false,
        }
    }
}

pub fn patch_output(rest: &[String]) -> UeResult<CommandOutput> {
    let args = parse_args(rest)?;
    args.file.as_deref().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file, patch_source",
        )
    })?;
    let source = args.source.as_deref().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: patch_source",
        )
    })?;
    args.expect_hash.as_deref().ok_or_else(|| {
        UniEditError::new(
            "hash_required",
            "patch requires --expect-hash from the establishing read",
        )
    })?;
    if args.max_diff_lines < 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--max-diff-lines must be positive",
        ));
    }

    let patch_text = load_patch_content(source)?;
    patch_output_loaded(args, patch_text)
}

pub fn patch_output_loaded(args: PatchArgs, patch_text: String) -> UeResult<CommandOutput> {
    patch_output_loaded_with_budget(args, patch_text, None)
}

/// CLI patch with an optional typed result budget enforced pre-write.
pub fn patch_output_loaded_with_budget(
    args: PatchArgs,
    patch_text: String,
    result_budget: Option<usize>,
) -> UeResult<CommandOutput> {
    let file = args.file.as_deref().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file, patch_source",
        )
    })?;
    let expect_hash = args.expect_hash.as_deref().ok_or_else(|| {
        UniEditError::new(
            "hash_required",
            "patch requires --expect-hash from the establishing read",
        )
    })?;
    if args.max_diff_lines < 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--max-diff-lines must be positive",
        ));
    }
    let requested_path = PathBuf::from(file);
    let config_path = args.config.as_deref().map(PathBuf::from);
    let loaded = profile::load_file(&requested_path, config_path.as_ref())?;
    candidate::check_expected_hash_for(
        &loaded,
        Some(&Value::String(expect_hash.to_string())),
        true,
        &requested_path,
    )?;
    candidate::ensure_write_safe(&loaded)?;

    let patch = unified_diff::parse_unified_diff(&patch_text)?;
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
        normalize_newlines(&application.text, &target_newline)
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

    let mut payload = if args.dry_run {
        prepared.preview_payload(args.max_diff_lines)?
    } else {
        publication::publish_prepared_optionally_budgeted(&prepared, result_budget)?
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
            "old": patch.old_label,
            "new": patch.new_label,
        }),
    );

    let exit = if args.dry_run {
        0
    } else {
        write_result_exit_code(&payload)
    };
    Ok(if args.agent {
        let compact = if args.dry_run {
            agent_patch_preview(&payload)
        } else {
            agent_patch_write(&payload)
        };
        CommandOutput::agent(Value::Object(compact), exit)
    } else if args.json {
        CommandOutput::json(Value::Object(payload.clone()), exit)
    } else if args.dry_run {
        CommandOutput::plain(render_patch_preview(&payload), exit)
    } else {
        CommandOutput::plain(render_patch_write(&payload), exit)
    })
}

pub fn run_patch(rest: &[String]) -> UeResult<u8> {
    let output = patch_output(rest)?;
    output.emit();
    Ok(output.exit)
}

fn parse_args(rest: &[String]) -> UeResult<PatchArgs> {
    let mut args = PatchArgs::default();
    let mut index = 0usize;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
            "--dry-run" if attached.is_none() => args.dry_run = true,
            "--expect-hash" => {
                args.expect_hash = Some(flag_value(rest, &mut index, attached)?);
            }
            "--max-diff-lines" => {
                let value = flag_value(rest, &mut index, attached)?;
                args.max_diff_lines = value.parse::<i64>().map_err(|_| {
                    UniEditError::new(
                        "invalid_arguments",
                        format!("argument --max-diff-lines: invalid int value: '{value}'"),
                    )
                })?;
            }
            "--config" => args.config = Some(flag_value(rest, &mut index, attached)?),
            _ if raw.starts_with('-') && raw != "-" => {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!("unrecognized arguments: {raw}"),
                ));
            }
            _ => {
                if args.file.is_none() {
                    args.file = Some(raw.clone());
                } else if args.source.is_none() {
                    args.source = Some(raw.clone());
                } else {
                    return Err(UniEditError::new(
                        "invalid_arguments",
                        format!("unrecognized arguments: {raw}"),
                    ));
                }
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

fn load_patch_content(source: &str) -> UeResult<String> {
    let mut raw = Vec::new();
    let limit = (unified_diff::MAX_PATCH_BYTES + 1) as u64;
    if source == "-" {
        std::io::stdin()
            .take(limit)
            .read_to_end(&mut raw)
            .map_err(|error| patch_read_error("stdin", error))?;
    } else {
        File::open(source)
            .map_err(|error| patch_read_error(source, error))?
            .take(limit)
            .read_to_end(&mut raw)
            .map_err(|error| patch_read_error(source, error))?;
    }
    if raw.len() > unified_diff::MAX_PATCH_BYTES {
        return Err(UniEditError::new(
            "patch_too_large",
            format!(
                "patch exceeds {} UTF-8 bytes",
                unified_diff::MAX_PATCH_BYTES
            ),
        ));
    }
    strict_utf8(raw).map_err(|message| {
        UniEditError::new(
            "patch_read_failed",
            format!(
                "cannot read UTF-8 patch from {}: {message}",
                if source == "-" { "stdin" } else { source }
            ),
        )
    })
}

fn patch_read_error(source: &str, error: std::io::Error) -> UniEditError {
    UniEditError::new(
        "patch_read_failed",
        format!("cannot read UTF-8 patch from {source}: {error}"),
    )
}

fn strict_utf8(raw: Vec<u8>) -> Result<String, String> {
    match String::from_utf8(raw) {
        Ok(text) => Ok(text),
        Err(error) => {
            let bytes = error.as_bytes();
            let failure = error.utf8_error();
            let position = failure.valid_up_to();
            let byte = bytes.get(position).copied().unwrap_or_default();
            let reason = if failure.error_len().is_none() {
                "unexpected end of data"
            } else if (0xc2..=0xf4).contains(&byte) {
                "invalid continuation byte"
            } else {
                "invalid start byte"
            };
            Err(format!(
                "'utf-8' codec can't decode byte 0x{byte:02x} in position {position}: {reason}"
            ))
        }
    }
}

fn normalize_newlines(text: &str, style: &str) -> String {
    let canonical = text.replace("\r\n", "\n").replace('\r', "\n");
    match style {
        "lf" => canonical,
        "crlf" => canonical.replace('\n', "\r\n"),
        "cr" => canonical.replace('\n', "\r"),
        _ => unreachable!("configured newline was validated"),
    }
}

fn agent_patch_write(payload: &Map<String, Value>) -> Map<String, Value> {
    let mut result = Map::new();
    let verified = payload["verified"].as_object().unwrap();
    result.insert(
        "ok".to_string(),
        json!(verified["ok"].as_bool() == Some(true)),
    );
    copy_field(&mut result, payload, "changed", "changed");
    copy_field(&mut result, payload, "after_sha256", "revision");
    copy_field(&mut result, payload, "hunk_count", "hunks");
    result
}

pub fn agent_patch_preview(payload: &Map<String, Value>) -> Map<String, Value> {
    let mut result = Map::new();
    copy_field(&mut result, payload, "ok", "ok");
    result.insert("preview".to_string(), json!(true));
    copy_field(&mut result, payload, "changed", "changed");
    copy_field(&mut result, payload, "before_sha256", "revision");
    copy_field(&mut result, payload, "after_sha256", "candidate_revision");
    copy_field(&mut result, payload, "semantic_changed", "semantic_changed");
    copy_field(&mut result, payload, "profile_changes", "profile_changes");
    copy_field(&mut result, payload, "diff", "diff");
    copy_field(&mut result, payload, "diff_line_count", "diff_lines");
    copy_field(&mut result, payload, "truncated", "truncated");
    copy_field(&mut result, payload, "hunk_count", "hunks");
    result
}

fn render_patch_write(payload: &Map<String, Value>) -> String {
    let profile = payload["profile"].as_object().unwrap();
    let verified = payload["verified"].as_object().unwrap();
    [
        format!(
            "changed: {}",
            python_bool(payload["changed"].as_bool().unwrap())
        ),
        format!(
            "before_sha256: {}",
            payload["before_sha256"].as_str().unwrap()
        ),
        format!(
            "after_sha256: {}",
            payload["after_sha256"].as_str().unwrap()
        ),
        format!("hunk_count: {}", payload["hunk_count"]),
        format!("path: {}", profile["path"].as_str().unwrap()),
        format!("encoding: {}", profile["encoding"].as_str().unwrap()),
        format!("bom: {}", profile["bom"].as_str().unwrap()),
        format!("newline: {}", profile["newline"].as_str().unwrap()),
        format!(
            "verified.ok: {}",
            python_bool(verified["ok"].as_bool().unwrap_or(false))
        ),
    ]
    .join("\n")
}

fn render_patch_preview(payload: &Map<String, Value>) -> String {
    let mut lines = vec![
        "preview: true (no bytes written)".to_string(),
        format!(
            "changed: {}",
            python_bool(payload["changed"].as_bool().unwrap())
        ),
        format!(
            "before_sha256: {}",
            payload["before_sha256"].as_str().unwrap()
        ),
        format!(
            "candidate_sha256: {}",
            payload["after_sha256"].as_str().unwrap()
        ),
        format!("hunk_count: {}", payload["hunk_count"]),
    ];
    if let Some(changes) = payload["profile_changes"].as_array() {
        for change in changes {
            let change = change.as_object().unwrap();
            lines.push(format!(
                "profile_change[{}]: {} -> {}",
                change["field"].as_str().unwrap(),
                python_display(&change["before"]),
                python_display(&change["after"])
            ));
        }
    }
    lines.push(format!(
        "semantic_changed: {}",
        python_bool(payload["semantic_changed"].as_bool().unwrap())
    ));
    lines.push(format!(
        "diff_lines: {} (shown {}, truncated {})",
        payload["diff_line_count"],
        payload["shown_diff_lines"],
        python_bool(payload["truncated"].as_bool().unwrap())
    ));
    if let Some(diff) = payload["diff"].as_str()
        && !diff.is_empty()
    {
        lines.push(diff.to_string());
    }
    lines.join("\n")
}

fn python_display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(value) => python_bool(*value).to_string(),
        _ => value.to_string(),
    }
}

fn write_result_exit_code(payload: &Map<String, Value>) -> u8 {
    if payload["verified"]["ok"].as_bool() == Some(true) {
        0
    } else {
        1
    }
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

fn python_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_accepts_stdin_and_attached_flags() {
        let args = parse_args(&[
            "a.txt".to_string(),
            "-".to_string(),
            "--expect-hash=abc".to_string(),
            "--max-diff-lines=7".to_string(),
            "--dry-run".to_string(),
            "--agent".to_string(),
        ])
        .unwrap();
        assert_eq!(args.file.as_deref(), Some("a.txt"));
        assert_eq!(args.source.as_deref(), Some("-"));
        assert_eq!(args.expect_hash.as_deref(), Some("abc"));
        assert_eq!(args.max_diff_lines, 7);
        assert!(args.dry_run);
        assert!(args.agent);
    }

    #[test]
    fn parser_rejects_output_conflicts_and_boolean_values() {
        assert_eq!(
            parse_args(&["--agent".to_string(), "--json".to_string()])
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert_eq!(
            parse_args(&["--dry-run=true".to_string()])
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
    }
}
