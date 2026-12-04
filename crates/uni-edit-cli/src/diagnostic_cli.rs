// CLI parsing, projections, and plain rendering for diagnostic commands.

use crate::CommandOutput;
use serde_json::{Map, Value};
use std::path::PathBuf;
use uni_edit_rs::{
    UeResult, UniEditError, explain, process::RealProcessRunner, verify, verify_changed,
};

#[derive(Default)]
struct DiagnosticArgs {
    file: Option<String>,
    config: Option<String>,
    changed: bool,
    all_files: bool,
    agent: bool,
    json: bool,
}

pub fn explain_output(rest: &[String]) -> UeResult<CommandOutput> {
    let args = parse_args(rest, false)?;
    let file = args.file.ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file",
        )
    })?;
    let payload = explain::explain_file(
        &PathBuf::from(file),
        args.config.as_deref().map(PathBuf::from).as_ref(),
    )?;
    Ok(if args.agent {
        CommandOutput::agent(Value::Object(agent_explain_result(&payload)), 0)
    } else if args.json {
        CommandOutput::json(Value::Object(payload), 0)
    } else {
        CommandOutput::plain(render_explain_result(&payload), 0)
    })
}

pub fn run_explain(rest: &[String]) -> UeResult<u8> {
    let output = explain_output(rest)?;
    output.emit();
    Ok(output.exit)
}

pub fn verify_output(rest: &[String]) -> UeResult<CommandOutput> {
    let args = parse_args(rest, true)?;
    if !args.changed && args.all_files {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--all-files requires --changed",
        ));
    }
    let config_path = args.config.as_deref().map(PathBuf::from);
    let payload = if args.changed {
        let start = match args.file.as_deref() {
            Some(file) => PathBuf::from(file),
            None => std::env::current_dir().map_err(|error| {
                UniEditError::new(
                    "filesystem_error",
                    format!("filesystem operation failed: {error}"),
                )
            })?,
        };
        verify_changed::verify_changed(
            &start,
            config_path.as_ref(),
            args.all_files,
            &RealProcessRunner,
        )?
    } else {
        let file = args.file.as_deref().ok_or_else(|| {
            UniEditError::new(
                "invalid_arguments",
                "verify requires FILE unless --changed is used",
            )
        })?;
        verify::verify_file(&PathBuf::from(file), config_path.as_ref())?
    };
    let ok = payload.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let exit = if ok { 0 } else { 1 };
    Ok(if args.agent {
        CommandOutput::agent(Value::Object(agent_verify_result(&payload)), exit)
    } else if args.json {
        CommandOutput::json(Value::Object(payload), exit)
    } else {
        CommandOutput::plain(render_verify_result(&payload), exit)
    })
}

pub fn run_verify(rest: &[String]) -> UeResult<u8> {
    let output = verify_output(rest)?;
    output.emit();
    Ok(output.exit)
}

fn parse_args(rest: &[String], allow_verify_flags: bool) -> UeResult<DiagnosticArgs> {
    let mut args = DiagnosticArgs::default();
    let mut index = 0;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
            "--changed" if allow_verify_flags && attached.is_none() => args.changed = true,
            "--all-files" if allow_verify_flags && attached.is_none() => args.all_files = true,
            "--config" => args.config = Some(flag_value(rest, &mut index, attached)?),
            _ if raw.starts_with("--") => {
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

fn agent_explain_result(payload: &Map<String, Value>) -> Map<String, Value> {
    let profile_summary = payload
        .get("profile")
        .and_then(Value::as_object)
        .map(|profile| {
            let mut summary = Map::new();
            for field in [
                "encoding",
                "encoding_source",
                "encoding_confidence",
                "encoding_requires_rule",
                "encoding_evidence",
                "bom",
                "newline",
                "trailing_newline",
            ] {
                summary.insert(
                    field.to_string(),
                    profile.get(field).cloned().unwrap_or(Value::Null),
                );
            }
            Value::Object(summary)
        })
        .unwrap_or(Value::Null);

    let mut result = Map::new();
    copy_field(&mut result, payload, "ok", "ok");
    copy_field(&mut result, payload, "state", "state");
    copy_field(&mut result, payload, "relative_path", "relative_path");
    copy_field(&mut result, payload, "matched_rule", "rule");
    copy_field(&mut result, payload, "effective", "effective");
    result.insert("profile".to_string(), profile_summary);
    copy_field(&mut result, payload, "risks", "risks");
    copy_field(&mut result, payload, "verification_ok", "verification_ok");
    copy_field(&mut result, payload, "recommendations", "recommendations");
    result
}

fn agent_verify_result(payload: &Map<String, Value>) -> Map<String, Value> {
    if let Some(files) = payload.get("files").and_then(Value::as_array) {
        let mut failures = Vec::new();
        for item in files {
            let Some(item) = item.as_object() else {
                continue;
            };
            if item.get("ok").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let mut failure = Map::new();
            failure.insert(
                "path".to_string(),
                item.get("relative_path")
                    .or_else(|| item.get("path"))
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            failure.insert(
                "issues".to_string(),
                item.get("issues")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new())),
            );
            if let Some(error) = item.get("error").filter(|value| !value.is_null()) {
                failure.insert("error".to_string(), error.clone());
            }
            failures.push(Value::Object(failure));
        }
        let mut summary = Map::new();
        copy_field(&mut summary, payload, "changed_count", "changed");
        copy_field(&mut summary, payload, "count", "checked");
        copy_field(&mut summary, payload, "skipped_unmanaged", "skipped");
        copy_field(&mut summary, payload, "baseline_count", "baselines");
        let mut result = Map::new();
        copy_field(&mut result, payload, "ok", "ok");
        result.insert("summary".to_string(), Value::Object(summary));
        result.insert("failures".to_string(), Value::Array(failures));
        // A94: present only when nothing was managed, so nothing was
        // verified against policy.
        if let Some(note) = payload.get("note") {
            result.insert("note".to_string(), note.clone());
        }
        return result;
    }

    let revision = payload
        .get("profile")
        .and_then(Value::as_object)
        .and_then(|profile| profile.get("sha256"))
        .cloned()
        .unwrap_or(Value::Null);
    let mut result = Map::new();
    copy_field(&mut result, payload, "ok", "ok");
    result.insert("revision".to_string(), revision);
    copy_field(&mut result, payload, "issues", "issues");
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

fn render_explain_result(payload: &Map<String, Value>) -> String {
    let mut lines = vec![
        display_line(payload, "ok"),
        display_line(payload, "path"),
        display_line(payload, "state"),
        display_line(payload, "config_path"),
        display_line(payload, "root_dir"),
        display_line(payload, "relative_path"),
        display_line(payload, "matched_rule"),
        display_line(payload, "effective"),
        display_line(payload, "risks"),
        display_line(payload, "verification_ok"),
    ];
    if let Some(recommendations) = payload.get("recommendations").and_then(Value::as_array) {
        for recommendation in recommendations {
            if let Some(recommendation) = recommendation.as_object() {
                lines.push(format!(
                    "recommendation[{}]: {}",
                    recommendation
                        .get("code")
                        .map(crate::python_display)
                        .unwrap_or_else(|| "None".to_string()),
                    recommendation
                        .get("action")
                        .map(crate::python_display)
                        .unwrap_or_else(|| "None".to_string())
                ));
            }
        }
    }
    lines.join("\n")
}

fn render_verify_result(payload: &Map<String, Value>) -> String {
    let mut lines = vec![display_line(payload, "ok")];
    if let Some(files) = payload.get("files").and_then(Value::as_array) {
        for field in [
            "root",
            "changed_count",
            "count",
            "skipped_unmanaged",
            "baseline_count",
            "all_files",
        ] {
            lines.push(display_line(payload, field));
        }
        for item in files {
            let Some(item) = item.as_object() else {
                continue;
            };
            let label = item
                .get("relative_path")
                .or_else(|| item.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            let ok = item.get("ok").cloned().unwrap_or(Value::Null);
            lines.push(format!("file: {label} ok={}", crate::python_display(&ok)));
            if let Some(issues) = item.get("issues").and_then(Value::as_array) {
                for issue in issues {
                    lines.push(format!("issue[{label}]: {}", crate::python_display(issue)));
                }
            }
        }
        return lines.join("\n");
    }

    if let Some(issues) = payload.get("issues").and_then(Value::as_array) {
        for issue in issues {
            lines.push(format!("issue: {}", crate::python_display(issue)));
        }
    }
    let path = payload
        .get("profile")
        .and_then(Value::as_object)
        .and_then(|profile| profile.get("path"))
        .cloned()
        .unwrap_or(Value::Null);
    lines.push(format!("path: {}", crate::python_display(&path)));
    lines.join("\n")
}

fn display_line(payload: &Map<String, Value>, field: &str) -> String {
    format!(
        "{field}: {}",
        payload
            .get(field)
            .map(crate::python_display)
            .unwrap_or_else(|| crate::python_display(&Value::Null))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_flags_are_explicit_and_mutually_exclusive_outputs_are_rejected() {
        let parsed =
            parse_args(&["--changed".to_string(), "--all-files".to_string()], true).unwrap();
        assert!(parsed.changed);
        assert!(parsed.all_files);

        let error = parse_args(&["--agent".to_string(), "--json".to_string()], true)
            .err()
            .unwrap();
        assert_eq!(error.code, "invalid_arguments");
    }

    #[test]
    fn boolean_flags_reject_attached_values() {
        let error = parse_args(&["--changed=true".to_string()], true)
            .err()
            .unwrap();
        assert_eq!(error.code, "invalid_arguments");
    }
}
