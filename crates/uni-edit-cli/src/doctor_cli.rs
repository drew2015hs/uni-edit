// Command-line parsing and presentation for native doctor.

use crate::CommandOutput;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use uni_edit_rs::{UeResult, UniEditError, doctor, process::RealProcessRunner};

#[derive(Default)]
struct DoctorArgs {
    path: Option<String>,
    config: Option<String>,
    adapter: Option<String>,
    agent: bool,
    json: bool,
}

pub fn doctor_output(rest: &[String]) -> UeResult<CommandOutput> {
    let args = parse_args(rest)?;
    let host = doctor::HostEvidence::capture();
    let mut payload = doctor::doctor(
        &PathBuf::from(args.path.as_deref().unwrap_or(".")),
        args.config.as_deref().map(PathBuf::from).as_ref(),
        args.adapter.as_deref().unwrap_or("auto"),
        &RealProcessRunner,
        &host,
    )?;
    let ok = payload.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if !ok {
        payload.insert(
            "next_action".to_string(),
            json!("Resolve failed checks, then run doctor again."),
        );
    }

    let exit = if ok { 0 } else { 1 };
    Ok(if args.agent {
        CommandOutput::agent(Value::Object(agent_doctor_result(&payload)), exit)
    } else if args.json {
        CommandOutput::json(Value::Object(payload), exit)
    } else {
        CommandOutput::plain(render_doctor_result(&payload), exit)
    })
}

pub fn run_doctor(rest: &[String]) -> UeResult<u8> {
    let output = doctor_output(rest)?;
    output.emit();
    Ok(output.exit)
}

fn parse_args(rest: &[String]) -> UeResult<DoctorArgs> {
    let mut args = DoctorArgs::default();
    let mut index = 0;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
            "--config" => args.config = Some(flag_value(rest, &mut index, attached)?),
            "--adapter" => args.adapter = Some(flag_value(rest, &mut index, attached)?),
            _ if raw.starts_with("--") => {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!("unrecognized arguments: {raw}"),
                ));
            }
            _ => {
                if args.path.is_some() {
                    return Err(UniEditError::new(
                        "invalid_arguments",
                        format!("unrecognized arguments: {raw}"),
                    ));
                }
                args.path = Some(raw.clone());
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

fn agent_doctor_result(payload: &Map<String, Value>) -> Map<String, Value> {
    let adapter_summary = payload
        .get("adapter")
        .and_then(Value::as_object)
        .map(|adapter| {
            let mut summary = Map::new();
            for field in [
                "name",
                "enforcement",
                "bootstrap_available",
                "skill_available",
                "hooks_available",
                "write_guard_available",
                "post_write_verify_available",
                "runtime",
                "runtime_available",
            ] {
                summary.insert(
                    field.to_string(),
                    adapter.get(field).cloned().unwrap_or(Value::Null),
                );
            }
            if let Some(issues) = adapter
                .get("artifact_issues")
                .and_then(Value::as_array)
                .filter(|issues| !issues.is_empty())
            {
                summary.insert("artifact_issues".to_string(), json!(issues));
            }
            if let Some(action) = adapter.get("action").and_then(Value::as_str) {
                summary.insert("action".to_string(), json!(action));
            }
            Value::Object(summary)
        })
        .unwrap_or(Value::Null);

    let mut result = Map::new();
    result.insert(
        "ok".to_string(),
        payload.get("ok").cloned().unwrap_or(Value::Null),
    );
    result.insert(
        "root".to_string(),
        payload.get("root").cloned().unwrap_or(Value::Null),
    );
    result.insert("adapter".to_string(), adapter_summary);
    result.insert(
        "failures".to_string(),
        payload
            .get("failures")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    result.insert(
        "warnings".to_string(),
        payload
            .get("warnings")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    result.insert(
        "findings".to_string(),
        Value::Array(doctor_findings(payload)),
    );
    if let Some(next_action) = payload.get("next_action") {
        result.insert("next_action".to_string(), next_action.clone());
    }
    // Telemetry status travels through the agent projection too; being
    // off is a normal state, never a failure (ADR-0067).
    if let Some(telemetry) = payload.get("telemetry").filter(|value| !value.is_null()) {
        result.insert("telemetry".to_string(), telemetry.clone());
    }
    result
}

/// Every non-pass check with its reason and remedy, so the compact
/// projection explains its verdict without the full check list.
fn doctor_findings(payload: &Map<String, Value>) -> Vec<Value> {
    payload
        .get("checks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .filter(|check| check.get("status").and_then(Value::as_str) != Some("pass"))
        .map(|check| {
            let mut finding = Map::new();
            for field in ["name", "status", "message", "action"] {
                if let Some(value) = check.get(field) {
                    finding.insert(field.to_string(), value.clone());
                }
            }
            Value::Object(finding)
        })
        .collect()
}

fn render_doctor_result(payload: &Map<String, Value>) -> String {
    let mut lines = vec![
        format!(
            "ok: {}",
            payload
                .get("ok")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string())
        ),
        format!(
            "root: {}",
            payload
                .get("root")
                .map(crate::python_display)
                .unwrap_or_else(|| "None".to_string())
        ),
    ];
    if let Some(checks) = payload.get("checks").and_then(Value::as_array) {
        for check in checks.iter().filter_map(Value::as_object) {
            let name = display_string(check, "name");
            lines.push(format!(
                "check[{name}]: {} - {}",
                display_string(check, "status"),
                display_string(check, "message")
            ));
            if let Some(action) = check.get("action").and_then(Value::as_str) {
                lines.push(format!("action[{name}]: {action}"));
            }
        }
    }
    if let Some(next_action) = payload.get("next_action").and_then(Value::as_str) {
        lines.push(format!("next_action: {next_action}"));
    }
    lines.join("\n")
}

fn display_string<'a>(payload: &'a Map<String, Value>, field: &str) -> &'a str {
    payload.get(field).and_then(Value::as_str).unwrap_or("None")
}
