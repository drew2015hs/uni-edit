// CLI parsing and presentation for semantic Git diffs.

use crate::CommandOutput;
use serde_json::{Map, Value};
use std::path::PathBuf;
use uni_edit_rs::process::RealProcessRunner;
use uni_edit_rs::{UeResult, UniEditError, semantic_diff};

#[derive(Debug)]
struct DiffArgs {
    file: Option<String>,
    config: Option<String>,
    max_diff_lines: i64,
    agent: bool,
    json: bool,
}

impl Default for DiffArgs {
    fn default() -> Self {
        Self {
            file: None,
            config: None,
            max_diff_lines: semantic_diff::DEFAULT_MAX_DIFF_LINES,
            agent: false,
            json: false,
        }
    }
}

pub fn diff_output(rest: &[String]) -> UeResult<CommandOutput> {
    let args = parse_args(rest)?;
    let file = args.file.ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file",
        )
    })?;
    let config_path = args.config.as_deref().map(PathBuf::from);
    let payload = semantic_diff::semantic_diff(
        &PathBuf::from(file),
        config_path.as_ref(),
        args.max_diff_lines,
        &RealProcessRunner,
    )?;
    Ok(if args.agent {
        CommandOutput::agent(Value::Object(agent_diff_result(&payload)), 0)
    } else if args.json {
        CommandOutput::json(Value::Object(payload), 0)
    } else {
        CommandOutput::plain(render_diff_result(&payload), 0)
    })
}

pub fn run_diff(rest: &[String]) -> UeResult<u8> {
    let output = diff_output(rest)?;
    output.emit();
    Ok(output.exit)
}

fn parse_args(rest: &[String]) -> UeResult<DiffArgs> {
    let mut args = DiffArgs::default();
    let mut index = 0usize;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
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
            _ if raw.starts_with('-') => {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!("unrecognized arguments: {raw}"),
                ));
            }
            _ => {
                if args.file.is_some() {
                    return Err(UniEditError::new(
                        "invalid_arguments",
                        format!("unrecognized arguments: {raw}"),
                    ));
                }
                args.file = Some(raw.clone());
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

fn agent_diff_result(payload: &Map<String, Value>) -> Map<String, Value> {
    let mut result = Map::new();
    copy_field(&mut result, payload, "ok", "ok");
    copy_field(&mut result, payload, "changed", "changed");
    copy_field(&mut result, payload, "semantic_changed", "semantic_changed");
    copy_field(&mut result, payload, "baseline_source", "baseline");
    copy_field(
        &mut result,
        payload,
        "baseline_revision",
        "baseline_revision",
    );
    copy_field(&mut result, payload, "revision", "revision");
    copy_field(&mut result, payload, "profile_changes", "profile_changes");
    copy_field(&mut result, payload, "diff", "diff");
    copy_field(&mut result, payload, "diff_line_count", "diff_lines");
    copy_field(&mut result, payload, "truncated", "truncated");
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

fn render_diff_result(payload: &Map<String, Value>) -> String {
    let mut lines = vec![
        format!(
            "baseline: {}",
            payload
                .get("baseline_source")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string())
        ),
        format!(
            "changed: {}",
            payload
                .get("changed")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string())
        ),
        format!(
            "revision: {}",
            payload
                .get("revision")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string())
        ),
    ];
    if let Some(changes) = payload.get("profile_changes").and_then(Value::as_array) {
        for change in changes {
            let Some(change) = change.as_object() else {
                continue;
            };
            let field = change
                .get("field")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string());
            let before = change
                .get("before")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string());
            let after = change
                .get("after")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string());
            lines.push(format!("profile[{field}]: {before} -> {after}"));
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
        let shown = payload
            .get("shown_diff_lines")
            .map(crate::python_display)
            .unwrap_or_else(|| "None".to_string());
        let total = payload
            .get("diff_line_count")
            .map(crate::python_display)
            .unwrap_or_else(|| "None".to_string());
        lines.push(format!(
            "diff truncated: showing {shown} of {total} lines; raise --max-diff-lines to inspect more"
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_attached_limit_and_rejects_output_conflict() {
        let parsed =
            parse_args(&["file.txt".to_string(), "--max-diff-lines=7".to_string()]).unwrap();
        assert_eq!(parsed.max_diff_lines, 7);

        let error = parse_args(&["--agent".to_string(), "--json".to_string()]).unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
    }

    #[test]
    fn plain_render_includes_profile_only_change() {
        let payload = json!({
            "baseline_source": "HEAD",
            "changed": true,
            "revision": "abc",
            "profile_changes": [{"field": "newline", "before": "crlf", "after": "lf"}],
            "diff": "",
            "semantic_changed": false,
            "truncated": false,
        });
        let rendered = render_diff_result(payload.as_object().unwrap());
        assert!(rendered.contains("profile[newline]: crlf -> lf"));
        assert!(rendered.ends_with("semantic text unchanged"));
    }
}
