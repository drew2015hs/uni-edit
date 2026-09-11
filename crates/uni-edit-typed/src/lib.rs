//! Typed MCP JSON-RPC stdio transport (ADR-0056).
//!
//! The server is stateless: every tools/call resolves policy, snapshot,
//! revision, and publication through the same core and CLI presentation
//! layer as the native binary, so results and error taxonomy match the
//! CLI by construction. Framing is newline-delimited JSON-RPC 2.0.

use std::path::PathBuf;

use serde_json::{Map, Value, json};
use uni_edit_cli::apply_cli::{self, ApplyArgs};
use uni_edit_cli::create_cli;
use uni_edit_cli::diagnostic_cli;
use uni_edit_cli::diff_cli;
use uni_edit_cli::doctor_cli;
use uni_edit_cli::entry::error_next_action;
use uni_edit_cli::patch_cli::{self, PatchArgs};
use uni_edit_cli::replace_cli;
use uni_edit_rs::selection_token;
use uni_edit_rs::semantic_diff;
use uni_edit_rs::{ReadArgs, UeResult, UniEditError, config, profile, read};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SERVER_NAME: &str = "uni-edit";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Handle one incoming JSON-RPC line. Returns the JSON-RPC response line,
/// or None for notifications and unparsable noise.
pub fn handle_line(line: &str) -> Option<String> {
    let message: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => {
            let rendered =
                serde_json::to_string(&error_message(Value::Null, -32700, "Parse error"));
            return Some(rendered.unwrap());
        }
    };
    let id = message
        .get("id")
        .cloned()
        .filter(|value| !value.is_null())?;
    let method = message.get("method").and_then(Value::as_str)?;
    let response = match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": SERVER_NAME, "version": SERVER_VERSION},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => tools_call(message.get("params")),
        other => Err(error_message(
            id.clone(),
            -32601,
            &format!("Method not found: {other}"),
        )),
    };
    let message = match response {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => error,
    };
    Some(serde_json::to_string(&message).unwrap())
}

fn error_message(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tools_call(params: Option<&Value>) -> Result<Value, Value> {
    let params = params
        .and_then(Value::as_object)
        .ok_or_else(|| error_message(Value::Null, -32602, "tools/call requires params"))?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| error_message(Value::Null, -32602, "tools/call requires name"))?;
    let empty = Map::new();
    let arguments = params
        .get("arguments")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let executed = dispatch_tool(name, arguments);
    Ok(match executed {
        Ok((payload, exit)) => tool_result(payload, exit),
        Err(error) => tool_result(error_json(&error), 1),
    })
}

fn tool_result(payload: Value, exit: u8) -> Value {
    let text =
        String::from_utf8_lossy(&uni_edit_rs::jsonu::compact_json_line(&payload)).to_string();
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": payload,
        "isError": exit != 0,
    })
}

fn error_json(error: &UniEditError) -> Value {
    let code = error.code.clone();
    let message = error.message.clone();
    json!({
        "ok": false,
        "error": code,
        "message": message,
        "next_action": error_next_action(&code, false, false),
    })
}

fn string_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn int_arg(args: &Map<String, Value>, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}

fn require_string<'a>(args: &'a Map<String, Value>, key: &str) -> UeResult<&'a str> {
    string_arg(args, key).ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            format!("the following arguments are required: {key}"),
        )
    })
}

fn dispatch_tool(name: &str, args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    match name {
        "uni_edit_read" => tool_read(args),
        "uni_edit_create" => tool_create(args),
        "uni_edit_replace" => tool_replace(args),
        "uni_edit_patch" => tool_patch(args),
        "uni_edit_apply" => tool_apply(args, false),
        "uni_edit_preview" => tool_apply(args, true),
        "uni_edit_verify" => cli_tool(args, "verify", diagnostic_cli::verify_output),
        "uni_edit_explain" => cli_tool(args, "explain", diagnostic_cli::explain_output),
        "uni_edit_doctor" => cli_tool(args, "doctor", doctor_cli::doctor_output),
        "uni_edit_diff" => cli_tool(args, "diff", diff_cli::diff_output),
        other => Err(UniEditError::new(
            "invalid_arguments",
            format!("unknown tool: {other}"),
        )),
    }
}

fn tool_read(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    let read_args = ReadArgs {
        file: string_arg(args, "file").map(String::from),
        config: string_arg(args, "config").map(String::from),
        lines: string_arg(args, "lines").map(String::from),
        find: string_arg(args, "find").map(String::from),
        continuation: string_arg(args, "continuation").map(String::from),
        context: int_arg(args, "context"),
        occurrence: int_arg(args, "occurrence"),
        max_bytes: int_arg(args, "max_bytes"),
        max_tokens: int_arg(args, "max_tokens"),
        agent: true,
        json: false,
    };
    let output = read::read_output(read_args)?;
    let mut payload = read::agent_read_result(&output.outcome.payload, &output.outcome.profile);
    if let Ok(Some(token)) = mint_read_token(args, &output) {
        payload.insert("selection_token".to_string(), json!(token));
    }
    Ok((Value::Object(payload), 0))
}

/// Mint a selection token covering the complete selection the read actually
/// returned: the requested line span, the matched span of a find, the
/// returned complete lines of a truncated read, or the full file. Returns
/// None when no complete selection can be pinned (continuation reads carry
/// no path argument, so the caller re-reads by path anyway).
fn mint_read_token(
    args: &Map<String, Value>,
    output: &read::ReadOutput,
) -> UeResult<Option<String>> {
    let file = match string_arg(args, "file") {
        Some(file) => file,
        None => return Ok(None),
    };
    let payload = &output.outcome.payload;
    let (line_start, line_end, selection_text) =
        if let Some(lines) = payload.get("lines").and_then(Value::as_array) {
            if lines.is_empty() {
                return Ok(None);
            }
            let mut span_start = lines
                .first()
                .and_then(|entry| entry.get("number"))
                .and_then(Value::as_i64)
                .ok_or_else(|| {
                    UniEditError::new("invalid_arguments", "read returned no line numbers")
                })?;
            let mut span_end = lines
                .last()
                .and_then(|entry| entry.get("number"))
                .and_then(Value::as_i64)
                .ok_or_else(|| {
                    UniEditError::new("invalid_arguments", "read returned no line numbers")
                })?;
            let mut text = String::new();
            for entry in lines {
                text.push_str(entry.get("text").and_then(Value::as_str).ok_or_else(|| {
                    UniEditError::new("invalid_arguments", "read returned no line text")
                })?);
            }
            let selected = payload.get("selected");
            let span = (
                selected.and_then(|s| s.get("line")).and_then(Value::as_i64),
                selected
                    .and_then(|s| s.get("end_line"))
                    .and_then(Value::as_i64),
            );
            if let (Some(start), Some(end)) = span {
                span_start = start;
                span_end = end;
                text = lines
                    .iter()
                    .filter(|entry| {
                        matches!(
                            entry.get("number").and_then(Value::as_i64),
                            Some(number) if number >= start && number <= end
                        )
                    })
                    .filter_map(|entry| entry.get("text").and_then(Value::as_str))
                    .collect();
            }
            (span_start, span_end, text)
        } else if let Some(text) = payload.get("text").and_then(Value::as_str) {
            let count = read::text_line_spans(text).len() as i64;
            if count == 0 {
                return Ok(None);
            }
            (1, count, text.to_string())
        } else {
            return Ok(None);
        };
    let path = config::resolve_lexical(std::path::Path::new(file));
    let config_path = string_arg(args, "config").map(PathBuf::from);
    let token = selection_token::mint_selection_token(
        &path,
        config_path.as_ref(),
        line_start,
        line_end,
        &selection_text,
        &output.outcome.profile,
    )?;
    Ok(Some(token))
}

fn tool_create(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    let mut argv = build_common_argv(args, "create");
    argv.push(require_string(args, "file")?.to_string());
    argv.push("--content".to_string());
    argv.push(require_string(args, "content")?.to_string());
    if let Some(encoding) = string_arg(args, "encoding") {
        argv.push("--encoding".to_string());
        argv.push(encoding.to_string());
    }
    if let Some(newline) = string_arg(args, "newline") {
        argv.push("--newline".to_string());
        argv.push(newline.to_string());
    }
    argv.push("--agent".to_string());
    into_result(create_cli::create_output(&argv[1..]))
}

fn tool_replace(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    if let Some(token) = string_arg(args, "selection_token") {
        let path = require_string(args, "file")?;
        let new_text = require_string(args, "text")?;
        let config_path = string_arg(args, "config").map(PathBuf::from);
        let loaded = profile::load_file(std::path::Path::new(path), config_path.as_ref())?;
        let payload = selection_token::replace_with_selection_token(
            loaded,
            config_path.as_ref(),
            token,
            new_text,
        )?;
        let projected = Value::Object(replace_cli::agent_write_result(
            payload.as_object().expect("publication payload object"),
        ));
        return Ok((
            projected,
            replace_cli::write_result_exit_code(
                payload.as_object().expect("publication payload object"),
            ),
        ));
    }
    let mut argv = build_common_argv(args, "replace");
    argv.push(require_string(args, "file")?.to_string());
    argv.push("--old".to_string());
    argv.push(require_string(args, "old")?.to_string());
    argv.push("--new".to_string());
    argv.push(require_string(args, "new")?.to_string());
    argv.push("--expect-hash".to_string());
    argv.push(require_string(args, "expect_hash")?.to_string());
    if let Some(occurrence) = int_arg(args, "occurrence") {
        argv.push("--occurrence".to_string());
        argv.push(occurrence.to_string());
    }
    argv.push("--agent".to_string());
    into_result(replace_cli::replace_output(&argv[1..]))
}

fn tool_patch(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    let patch_args = PatchArgs {
        file: Some(require_string(args, "file")?.to_string()),
        source: None,
        expect_hash: Some(require_string(args, "expect_hash")?.to_string()),
        dry_run: args
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        max_diff_lines: int_arg(args, "max_diff_lines")
            .unwrap_or(semantic_diff::DEFAULT_MAX_DIFF_LINES),
        config: string_arg(args, "config").map(String::from),
        agent: true,
        json: false,
    };
    into_result(patch_cli::patch_output_loaded(
        patch_args,
        require_string(args, "diff")?.to_string(),
    ))
}

fn tool_apply(args: &Map<String, Value>, preview_command: bool) -> UeResult<(Value, u8)> {
    let apply_args = ApplyArgs {
        spec: Some("-".to_string()),
        require_hash: true,
        dry_run: args
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        max_diff_lines: int_arg(args, "max_diff_lines")
            .unwrap_or(semantic_diff::DEFAULT_MAX_DIFF_LINES),
        config: string_arg(args, "config").map(String::from),
        agent: true,
        json: false,
    };
    let config_path = apply_args.config.as_deref().map(PathBuf::from);
    let spec_text = require_string(args, "spec")?.to_string();
    let prepared = uni_edit_rs::apply_spec::prepare_spec_text(
        &spec_text,
        config_path.as_ref(),
        apply_args.require_hash,
        None,
    )?;
    into_result(apply_cli::apply_output_prepared(
        apply_args,
        preview_command,
        prepared,
    ))
}

fn cli_tool(
    args: &Map<String, Value>,
    command: &str,
    run: fn(&[String]) -> UeResult<uni_edit_cli::CommandOutput>,
) -> UeResult<(Value, u8)> {
    let mut argv = build_common_argv(args, command);
    if let Some(file) = string_arg(args, "file") {
        argv.push(file.to_string());
    }
    argv.push("--agent".to_string());
    into_result(run(&argv[1..]))
}

fn build_common_argv(args: &Map<String, Value>, command: &str) -> Vec<String> {
    let mut argv = vec![command.to_string()];
    if let Some(config) = string_arg(args, "config") {
        argv.push("--config".to_string());
        argv.push(config.to_string());
    }
    argv
}

fn into_result(output: UeResult<uni_edit_cli::CommandOutput>) -> UeResult<(Value, u8)> {
    let output = output?;
    let payload = if let Some(agent) = output.agent {
        agent
    } else if let Some(json) = output.json {
        json
    } else {
        json!({"ok": true})
    };
    Ok((payload, output.exit))
}

fn tool_definitions() -> Value {
    let tools = [
        (
            "uni_edit_read",
            "Bounded read of a managed file by lines or exact find, returning the revision, risks, visible text, and continuation metadata.",
            json!({
                "type": "object",
                "properties": {
                    "file": {"type": "string"},
                    "lines": {"type": "string"},
                    "find": {"type": "string"},
                    "occurrence": {"type": "integer"},
                    "context": {"type": "integer"},
                    "max_bytes": {"type": "integer"},
                    "max_tokens": {"type": "integer"},
                    "continuation": {"type": "string"},
                    "config": {"type": "string"}
                }
            }),
        ),
        (
            "uni_edit_create",
            "Exclusively create a new managed file from in-band UTF-8 content and verify the published bytes.",
            json!({
                "type": "object",
                "properties": {
                    "file": {"type": "string"},
                    "content": {"type": "string"},
                    "encoding": {"type": "string"},
                    "newline": {"type": "string"},
                    "config": {"type": "string"}
                },
                "required": ["file", "content"]
            }),
        ),
        (
            "uni_edit_replace",
            "Strict exact unique literal replacement bound to the revision from the establishing read.",
            json!({
                "type": "object",
                "properties": {
                    "file": {"type": "string"},
                    "old": {"type": "string"},
                    "new": {"type": "string"},
                    "expect_hash": {"type": "string"},
                    "selection_token": {"type": "string"},
                    "text": {"type": "string"},
                    "occurrence": {"type": "integer"},
                    "config": {"type": "string"}
                },
                "required": ["file"]
            }),
        ),
        (
            "uni_edit_patch",
            "Zero-fuzz strict unified diff applied in-band, bound to the read revision.",
            json!({
                "type": "object",
                "properties": {
                    "file": {"type": "string"},
                    "diff": {"type": "string"},
                    "expect_hash": {"type": "string"},
                    "dry_run": {"type": "boolean"},
                    "max_diff_lines": {"type": "integer"},
                    "config": {"type": "string"}
                },
                "required": ["file", "diff", "expect_hash"]
            }),
        ),
        (
            "uni_edit_apply",
            "Structured edit spec (single or version 2 batch) applied in-band with all-target preflight.",
            json!({
                "type": "object",
                "properties": {
                    "spec": {"type": "string"},
                    "dry_run": {"type": "boolean"},
                    "max_diff_lines": {"type": "integer"},
                    "config": {"type": "string"}
                },
                "required": ["spec"]
            }),
        ),
        (
            "uni_edit_preview",
            "Dry-run the structured edit spec and render the candidate without writing.",
            json!({
                "type": "object",
                "properties": {
                    "spec": {"type": "string"},
                    "max_diff_lines": {"type": "integer"},
                    "config": {"type": "string"}
                },
                "required": ["spec"]
            }),
        ),
        (
            "uni_edit_verify",
            "Verify a file or all changed files against the checkout baseline.",
            json!({
                "type": "object",
                "properties": {"file": {"type": "string"}, "config": {"type": "string"}}
            }),
        ),
        (
            "uni_edit_explain",
            "Explain the effective policy for a path.",
            json!({
                "type": "object",
                "properties": {"file": {"type": "string"}, "config": {"type": "string"}},
                "required": ["file"]
            }),
        ),
        (
            "uni_edit_doctor",
            "Report repository, adapter, and runtime health.",
            json!({
                "type": "object",
                "properties": {"file": {"type": "string"}, "adapter": {"type": "string"}, "config": {"type": "string"}}
            }),
        ),
        (
            "uni_edit_diff",
            "Semantic diff between the Git checkout baseline and current bytes.",
            json!({
                "type": "object",
                "properties": {"file": {"type": "string"}, "config": {"type": "string"}},
                "required": ["file"]
            }),
        ),
    ];
    Value::Array(
        tools
            .into_iter()
            .map(|(name, description, input_schema)| {
                json!({"name": name, "description": description, "inputSchema": input_schema})
            })
            .collect(),
    )
}
