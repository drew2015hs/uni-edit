// CLI parsing and presentation for native safe literal replacement.

use crate::CommandOutput;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::PathBuf;
use uni_edit_rs::{UeResult, UniEditError, candidate, profile, publication, structured_edit};

#[derive(Debug, Default)]
struct ReplaceArgs {
    file: Option<String>,
    old: Option<String>,
    old_file: Option<String>,
    new: Option<String>,
    new_file: Option<String>,
    occurrence: Option<i64>,
    expect_hash: Option<String>,
    config: Option<String>,
    no_require_hash: bool,
    agent: bool,
    json: bool,
}

pub fn replace_output(rest: &[String]) -> UeResult<CommandOutput> {
    replace_output_with_budget(rest, None)
}

/// CLI replace with an optional typed result budget enforced pre-write.
pub fn replace_output_with_budget(
    rest: &[String],
    result_budget: Option<usize>,
) -> UeResult<CommandOutput> {
    let args = parse_args(rest)?;
    let file = args.file.as_deref().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file",
        )
    })?;
    let old = load_text_arg(args.old.as_deref(), args.old_file.as_deref())?;
    let new = load_text_arg(args.new.as_deref(), args.new_file.as_deref())?;
    let config_path = args.config.as_deref().map(PathBuf::from);
    let requested_path = PathBuf::from(file);
    let loaded = profile::load_file(&requested_path, config_path.as_ref())?;
    let expected = args
        .expect_hash
        .as_ref()
        .map(|value| Value::String(value.clone()));
    candidate::check_expected_hash_for(
        &loaded,
        expected.as_ref(),
        !args.no_require_hash,
        &requested_path,
    )?;

    let mut edit = Map::new();
    edit.insert("type".to_string(), json!("replace"));
    edit.insert("old".to_string(), json!(old));
    edit.insert("new".to_string(), json!(new));
    if let Some(occurrence) = args.occurrence {
        edit.insert("occurrence".to_string(), json!(occurrence));
    }
    let transformed = structured_edit::prepare_structured_apply_text(&loaded, &[edit])?;
    let mut prepared = candidate::prepare_text_candidate(
        loaded,
        transformed.text,
        1,
        transformed.match_count,
        transformed.last_active_old,
    )?;
    if let Some(occurrence) = args.occurrence {
        prepared.active_occurrence = occurrence as usize;
    }
    let payload = publication::publish_prepared_optionally_budgeted(&prepared, result_budget)?;

    let exit = write_result_exit_code(&payload);
    Ok(if args.agent {
        CommandOutput::agent(Value::Object(agent_write_result(&payload)), exit)
    } else if args.json {
        CommandOutput::json(Value::Object(payload.clone()), exit)
    } else {
        CommandOutput::plain(render_write_result(&payload), exit)
    })
}

pub fn run_replace(rest: &[String]) -> UeResult<u8> {
    let output = replace_output(rest)?;
    output.emit();
    Ok(output.exit)
}

fn parse_args(rest: &[String]) -> UeResult<ReplaceArgs> {
    let mut args = ReplaceArgs::default();
    let mut index = 0usize;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
            "--no-require-hash" if attached.is_none() => args.no_require_hash = true,
            "--old" => args.old = Some(flag_value(rest, &mut index, attached)?),
            "--old-file" => args.old_file = Some(flag_value(rest, &mut index, attached)?),
            "--new" => args.new = Some(flag_value(rest, &mut index, attached)?),
            "--new-file" => args.new_file = Some(flag_value(rest, &mut index, attached)?),
            "--expect-hash" => args.expect_hash = Some(flag_value(rest, &mut index, attached)?),
            "--config" => args.config = Some(flag_value(rest, &mut index, attached)?),
            "--occurrence" => {
                let value = flag_value(rest, &mut index, attached)?;
                args.occurrence = Some(value.parse::<i64>().map_err(|_| {
                    UniEditError::new(
                        "invalid_arguments",
                        format!("argument --occurrence: invalid int value: '{value}'"),
                    )
                })?);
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

fn load_text_arg(direct: Option<&str>, file: Option<&str>) -> UeResult<String> {
    if direct.is_some() && file.is_some() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "use either the literal value or --*-file, not both",
        ));
    }
    if let Some(file) = file {
        let raw = fs::read(file).map_err(|error| {
            UniEditError::new(
                "input_file_error",
                format!("cannot read UTF-8 text argument {file}: {error}"),
            )
        })?;
        return String::from_utf8(raw).map_err(|error| {
            UniEditError::new(
                "input_file_error",
                format!("cannot read UTF-8 text argument {file}: {error}"),
            )
        });
    }
    direct
        .map(str::to_string)
        .ok_or_else(|| UniEditError::new("invalid_arguments", "missing required text argument"))
}

pub fn agent_write_result(payload: &Map<String, Value>) -> Map<String, Value> {
    let verified = payload.get("verified").and_then(Value::as_object);
    let ok = verified
        .and_then(|value| value.get("ok"))
        .and_then(Value::as_bool)
        == Some(true);
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(ok));
    copy_field(&mut result, payload, "changed", "changed");
    copy_field(&mut result, payload, "after_sha256", "revision");
    copy_field(&mut result, payload, "match_count", "matches");
    copy_field(&mut result, payload, "changed_range", "changed_range");
    // Present only when a large produced span was not echoed (ADR-0073).
    if let Some(ranges) = payload.get("changed_ranges") {
        result.insert("changed_ranges".to_string(), ranges.clone());
    }
    copy_field(&mut result, payload, "successor_proof", "successor_proof");
    // Degraded-proof reason must survive the projection exactly as the
    // budget-estimation view does (R05).
    copy_field(
        &mut result,
        payload,
        "successor_proof_omitted",
        "successor_proof_omitted",
    );
    if let Some(issues) = verified
        .and_then(|value| value.get("issues"))
        .and_then(Value::as_array)
        && !issues.is_empty()
    {
        result.insert("issues".to_string(), Value::Array(issues.clone()));
    }
    result
}

fn render_write_result(payload: &Map<String, Value>) -> String {
    let profile = payload.get("profile").and_then(Value::as_object).unwrap();
    let verified = payload.get("verified").and_then(Value::as_object);
    let mut lines = vec![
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
        format!("match_count: {}", payload["match_count"]),
        format!("path: {}", profile["path"].as_str().unwrap()),
        format!("encoding: {}", profile["encoding"].as_str().unwrap()),
        format!("bom: {}", profile["bom"].as_str().unwrap()),
        format!("newline: {}", profile["newline"].as_str().unwrap()),
    ];
    if let Some(verified) = verified {
        lines.push(format!(
            "verified.ok: {}",
            python_bool(verified["ok"].as_bool().unwrap_or(false))
        ));
        if let Some(issues) = verified.get("issues").and_then(Value::as_array) {
            for issue in issues {
                lines.push(format!(
                    "verified.issue: {}",
                    issue.as_str().unwrap_or_default()
                ));
            }
        }
    }
    lines.join("\n")
}

fn python_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

pub fn write_result_exit_code(payload: &Map<String, Value>) -> u8 {
    if payload
        .get("verified")
        .and_then(Value::as_object)
        .and_then(|verified| verified.get("ok"))
        .and_then(Value::as_bool)
        == Some(true)
    {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_accepts_file_backed_and_attached_values() {
        let args = parse_args(&[
            "a.txt".to_string(),
            "--old-file=old.txt".to_string(),
            "--new".to_string(),
            "new".to_string(),
            "--occurrence=2".to_string(),
            "--expect-hash=abc".to_string(),
            "--agent".to_string(),
        ])
        .unwrap();
        assert_eq!(args.file.as_deref(), Some("a.txt"));
        assert_eq!(args.old_file.as_deref(), Some("old.txt"));
        assert_eq!(args.new.as_deref(), Some("new"));
        assert_eq!(args.occurrence, Some(2));
        assert_eq!(args.expect_hash.as_deref(), Some("abc"));
        assert!(args.agent);
    }

    #[test]
    fn parser_rejects_output_conflicts_and_boolean_values() {
        let error = parse_args(&[
            "a.txt".to_string(),
            "--agent".to_string(),
            "--json".to_string(),
        ])
        .unwrap_err();
        assert_eq!(error.code, "invalid_arguments");

        let error = parse_args(&["--no-require-hash=true".to_string()]).unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
    }
}
