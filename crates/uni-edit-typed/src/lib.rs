//! Typed MCP JSON-RPC stdio transport (ADR-0056 / ADR-0058).
//!
//! The server is stateless: every tools/call resolves policy, snapshot,
//! revision, and publication through the same core and CLI presentation
//! layer as the native binary, so results and error taxonomy match the
//! CLI by construction. Framing is newline-delimited JSON-RPC 2.0.
//!
//! Path contract (ADR-0058): typed tool `file` / `config` arguments and
//! apply-spec targets must be absolute. Relative paths fail closed so a
//! host CWD or jumping agent working directory cannot silently retarget
//! an edit. Successful path-bearing results echo `resolved_path`.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use uni_edit_cli::apply_cli::{self, ApplyArgs};
use uni_edit_cli::create_cli;
use uni_edit_cli::diagnostic_cli;
use uni_edit_cli::diff_cli;
use uni_edit_cli::doctor_cli;
use uni_edit_cli::entry::{NextActionContext, Surface, error_next_action};
use uni_edit_cli::patch_cli::{self, PatchArgs};
use uni_edit_cli::replace_cli;
use uni_edit_rs::candidate_token;
use uni_edit_rs::patch_resolver;
use uni_edit_rs::selection_token;
use uni_edit_rs::semantic_diff;
use uni_edit_rs::successor_proof;
use uni_edit_rs::{ReadArgs, UeResult, UniEditError, config, profile, read};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SERVER_NAME: &str = "uni-edit";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// How tool results are carried to the host (ADR-0074).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentMode {
    /// `content[0].text` is the single complete channel and no
    /// `structuredContent` is sent: a read is one JSON metadata line
    /// followed by numbered lines, every other result is the compact JSON
    /// payload. Works on hosts that forward only `content` and on hosts
    /// that prefer `structuredContent` when it is present.
    Text,
    /// The complete payload in `structuredContent` and again as compact
    /// JSON in `content[0].text` (the former `UNI_EDIT_TYPED_LEGACY_TEXT=1`).
    Json,
    /// The complete payload in `structuredContent` plus a one-line summary
    /// in `content[0].text` (the A80 default), for hosts known to forward
    /// `structuredContent` to the model.
    Summary,
}

/// Smallest accepted host result cap: room for the metadata line, a
/// continuation token, and at least one ordinary line.
pub const MIN_CONTENT_CAP_BYTES: usize = 2048;

/// Result-channel settings of one server process (ADR-0074).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub content: ContentMode,
    /// Upper bound in bytes for one serialized `uni_edit_read` result. A
    /// read returns fewer lines plus a continuation instead of exceeding it.
    pub max_content_bytes: Option<usize>,
}

impl Settings {
    /// `UNI_EDIT_TYPED_CONTENT` selects `text` (default), `json`, or
    /// `summary`; the older `UNI_EDIT_TYPED_LEGACY_TEXT=1` still selects
    /// `json`. `UNI_EDIT_TYPED_MAX_CONTENT_BYTES` sets the host result cap.
    pub fn from_env() -> Self {
        let legacy =
            std::env::var_os("UNI_EDIT_TYPED_LEGACY_TEXT").is_some_and(|value| value == "1");
        let content = match std::env::var("UNI_EDIT_TYPED_CONTENT").ok().as_deref() {
            Some("text") => ContentMode::Text,
            Some("json") => ContentMode::Json,
            Some("summary") => ContentMode::Summary,
            _ if legacy => ContentMode::Json,
            _ => ContentMode::Text,
        };
        let max_content_bytes = std::env::var("UNI_EDIT_TYPED_MAX_CONTENT_BYTES")
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .map(|value| value.max(MIN_CONTENT_CAP_BYTES));
        Settings {
            content,
            max_content_bytes,
        }
    }
}

/// Handle one incoming JSON-RPC line with the process environment's
/// result-channel settings. Returns the JSON-RPC response line, or None for
/// notifications and unparsable noise.
pub fn handle_line(line: &str) -> Option<String> {
    handle_line_with(line, &Settings::from_env())
}

/// `handle_line` with explicit result-channel settings.
pub fn handle_line_with(line: &str, settings: &Settings) -> Option<String> {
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
        "initialize" => {
            record_session_start(message.get("params"));
            Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": SERVER_NAME, "version": SERVER_VERSION},
                "instructions": SERVER_INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions(settings)})),
        "tools/call" => tools_call(message.get("params"), settings),
        other => Err(error_message(
            id.clone(),
            -32601,
            &format!("Method not found: {other}"),
        )),
    };
    let message = match response {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        // JSON-RPC error responses must echo the request id even when an
        // inner helper built the error with a placeholder id (R10).
        Err(mut error) => {
            if let Some(error_object) = error.as_object_mut() {
                error_object.insert("id".to_string(), id);
            }
            error
        }
    };
    Some(serde_json::to_string(&message).unwrap())
}

/// A94 (ADR-0077): when a file does not decode, say where. For UTF-8 and
/// GBK the error gains `undecodable_lines` - how many lines fail and the
/// first one - and a `hint` naming the encoding the file mostly is. A GBK
/// file with UTF-8 text written into it then reads "decodes as gbk except 1
/// line (first: line 4012)" instead of a bare failure.
fn describe_undecodable_file(payload: &mut Value, arguments: &Map<String, Value>) {
    let Some(object) = payload.as_object_mut() else {
        return;
    };
    let code = object.get("error").and_then(Value::as_str);
    if !matches!(code, Some("decode_failed" | "encoding_detection_failed")) {
        return;
    }
    let Some(path) = arguments
        .get("file")
        .and_then(Value::as_str)
        .map(Path::new)
        .filter(|path| path.is_absolute())
    else {
        return;
    };
    let Ok(raw) = profile::read_snapshot(path) else {
        return;
    };
    let total = raw.split(|byte| *byte == b'\n').count();
    let mut lines = Map::new();
    let mut best: Option<(&str, usize, usize)> = None;
    for encoding in ["utf-8", "gbk"] {
        let Some((first, count)) = profile::undecodable_lines(&raw, encoding) else {
            continue;
        };
        lines.insert(
            encoding.to_string(),
            json!({"first": first, "count": count}),
        );
        if count > 0 && best.is_none_or(|(_, _, fewest)| count < fewest) {
            best = Some((encoding, first, count));
        }
    }
    object.insert("undecodable_lines".to_string(), Value::Object(lines));
    // Name an encoding only when the file is overwhelmingly that encoding.
    if let Some((encoding, first, count)) = best.filter(|(_, _, count)| count * 10 <= total) {
        object.insert(
            "hint".to_string(),
            json!(format!(
                "The file decodes as {encoding} except {count} line(s) (first: line {first}). Those lines were probably written in another encoding."
            )),
        );
    }
}

fn error_message(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tools_call(params: Option<&Value>, settings: &Settings) -> Result<Value, Value> {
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
    let started = std::time::Instant::now();
    let (mut payload, mut exit) = match dispatch_tool(name, arguments, settings) {
        Ok(executed) => executed,
        Err(error) => {
            let mut payload = error_json(&error);
            describe_undecodable_file(&mut payload, arguments);
            (payload, 1)
        }
    };
    let mut result = render_result(name, &payload, exit, settings.content);
    // Backstop for preview/diagnostic results: the frozen E0 typed result
    // budget applies to every response. Reads page to fit and write paths
    // enforce the budget before publication, so nothing can have been
    // written when a result is rejected here.
    if let Err(error) = enforce_result_budget(&result) {
        payload = error_json(&error);
        exit = 1;
        result = render_result(name, &payload, exit, settings.content);
    }
    record_call(
        name,
        arguments,
        &payload,
        exit,
        started.elapsed().as_millis(),
        &result,
        settings,
    );
    Ok(result)
}

/// Boundary-tap telemetry (ADR-0067): the MCP handshake identity, read
/// from the `clientInfo` the host already sends; never part of any
/// response.
fn record_session_start(params: Option<&Value>) {
    if !uni_edit_rs::telemetry::enabled() {
        return;
    }
    let client = params
        .and_then(|params| params.get("clientInfo"))
        .and_then(Value::as_object)
        .and_then(|info| {
            let name = info.get("name")?.as_str()?;
            let version = info.get("version").and_then(Value::as_str).unwrap_or("");
            Some((name, version))
        });
    uni_edit_rs::telemetry::session_start("mcp", client);
}

/// Boundary-tap telemetry (ADR-0067): one content-free event per tool
/// call, extracted from the final result envelope after dispatch. The
/// whitelist keeps file text, anchors, raw token envelopes, and error
/// message strings out of the log.
fn record_call(
    name: &str,
    arguments: &Map<String, Value>,
    payload: &Value,
    exit: u8,
    duration_ms: u128,
    result: &Value,
    settings: &Settings,
) {
    if !uni_edit_rs::telemetry::enabled() {
        return;
    }
    // A failed call has no resolved_path in its payload; resolve the file
    // argument the same way so one file has one spelling in the log (A95).
    let argument_path = arguments
        .get("file")
        .and_then(Value::as_str)
        .and_then(|file| require_absolute_path("file", file).ok())
        .map(|path| display_resolved(&path));
    let empty = Map::new();
    let payload = payload.as_object().unwrap_or(&empty);
    let credential = if arguments.contains_key("successor_proof") {
        uni_edit_rs::telemetry::Credential::SuccessorProof
    } else if arguments.contains_key("candidate_token") {
        uni_edit_rs::telemetry::Credential::CandidateToken
    } else if arguments.contains_key("selection_token") {
        uni_edit_rs::telemetry::Credential::SelectionToken
    } else if arguments.contains_key("expect_hash") {
        uni_edit_rs::telemetry::Credential::Hash
    } else {
        uni_edit_rs::telemetry::Credential::None
    };
    let proof_consumed = ["successor_proof", "candidate_token", "selection_token"]
        .into_iter()
        .find_map(|key| arguments.get(key).and_then(Value::as_str));
    // Review issue 4: a single response can emit MANY credentials - the
    // successor or selection token plus one candidate token per reported
    // match. Collect them all; the telemetry layer digests and sums.
    let mut emitted_proofs: Vec<String> = Vec::new();
    for key in ["successor_proof", "selection_token"] {
        if let Some(token) = payload.get(key).and_then(Value::as_str) {
            emitted_proofs.push(token.to_string());
        }
    }
    if let Some(candidates) = payload.get("candidates").and_then(Value::as_array) {
        for candidate in candidates {
            if let Some(token) = candidate.get("candidate_token").and_then(Value::as_str) {
                emitted_proofs.push(token.to_string());
            }
        }
    }
    let changed_span = payload
        .get("changed_range")
        .and_then(Value::as_object)
        .and_then(|range| {
            let start = range.get("line_start")?.as_u64()?;
            let end = range.get("line_end")?.as_u64()?;
            Some((start as u32, end as u32))
        });
    let risks: Vec<String> = payload
        .get("risks")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let response_bytes =
        uni_edit_rs::jsonu::compact_json_line(&Value::Object(payload.clone())).len();
    // A83: a batch call records its additive step count; everything else in
    // the event stays content-free as before.
    let step_count = arguments
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| steps.len());
    let write_steps = arguments
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .filter(|step| {
                    step.as_object().is_some_and(|object| {
                        object
                            .keys()
                            .any(|key| key == "replace" || key == "patch" || key == "create")
                    })
                })
                .count()
        });
    uni_edit_rs::telemetry::tool_call(uni_edit_rs::telemetry::ToolCallEvent {
        tool: name,
        // The exit code behind the envelope's isError flag is authoritative:
        // success payloads like reads carry no `ok` field at all.
        ok: exit == 0,
        error_code: payload.get("error").and_then(Value::as_str),
        duration_ms,
        path: payload
            .get("resolved_path")
            .and_then(Value::as_str)
            .or(argument_path.as_deref()),
        revision: payload.get("revision").and_then(Value::as_str),
        credential,
        proof_consumed,
        emitted_proofs: &emitted_proofs,
        proof_omitted_reason: payload
            .get("successor_proof_omitted")
            .and_then(Value::as_object)
            .and_then(|omission| omission.get("reason"))
            .and_then(Value::as_str),
        changed_span,
        truncated: payload.get("truncated").and_then(Value::as_bool) == Some(true),
        continuation: payload
            .get("continuation")
            .is_some_and(|value| !value.is_null()),
        response_bytes,
        risks: &risks,
        step_count,
        write_steps,
        wire_bytes: Some(uni_edit_rs::jsonu::compact_json_line(result).len()),
        content_mode: Some(match settings.content {
            ContentMode::Text => "text",
            ContentMode::Json => "json",
            ContentMode::Summary => "summary",
        }),
        batch_status: payload.get("status").and_then(Value::as_str),
    });
}

/// Hard cap for the one-line content summary (A80/P4); the summary is
/// display text for legacy clients, never a data channel.
const MAX_CONTENT_SUMMARY_BYTES: usize = 195;

/// Build the MCP tool result for `payload` in the given content mode
/// (ADR-0074).
fn render_result(name: &str, payload: &Value, exit: u8, mode: ContentMode) -> Value {
    match mode {
        ContentMode::Text => json!({
            "content": [{"type": "text", "text": model_text(name, payload, exit)}],
            "isError": exit != 0,
        }),
        ContentMode::Json => json!({
            "content": [{"type": "text", "text": compact_text(payload)}],
            "structuredContent": payload,
            "isError": exit != 0,
        }),
        ContentMode::Summary => json!({
            "content": [{"type": "text", "text": content_summary(payload)}],
            "structuredContent": payload,
            "isError": exit != 0,
        }),
    }
}

fn compact_text(payload: &Value) -> String {
    String::from_utf8_lossy(&uni_edit_rs::jsonu::compact_json_line(payload)).to_string()
}

/// The complete model-oriented text of a result: a successful read as a
/// metadata line plus numbered lines when that loses nothing, otherwise the
/// compact JSON payload.
fn model_text(name: &str, payload: &Value, exit: u8) -> String {
    if name == "uni_edit_read"
        && exit == 0
        && let Some(object) = payload.as_object()
        && let Some(text) = read_text_projection(object)
    {
        return text;
    }
    compact_text(payload).trim_end().to_string()
}

fn split_terminator(line: &str) -> (&str, &str) {
    if let Some(body) = line.strip_suffix("\r\n") {
        (body, "\r\n")
    } else if let Some(body) = line.strip_suffix('\n') {
        (body, "\n")
    } else if let Some(body) = line.strip_suffix('\r') {
        (body, "\r")
    } else {
        (line, "")
    }
}

/// True when showing the line as plain text loses nothing: no control
/// character except TAB, no Unicode line or paragraph separator, no BOM.
fn is_plain_line(body: &str) -> bool {
    body.chars().all(|character| {
        character == '\t'
            || !(character.is_control()
                || matches!(character, '\u{2028}' | '\u{2029}' | '\u{feff}'))
    })
}

/// Render a successful read as one JSON metadata line followed by
/// `NUMBER|text` lines (ADR-0074). The metadata line carries every field of
/// the payload except the line text, plus the shown line range and the
/// shared line terminator. Returns None when plain text would lose
/// information - control characters, Unicode line separators, or line
/// terminators that differ within the returned range - so the caller falls
/// back to the exact JSON payload.
fn read_text_projection(payload: &Map<String, Value>) -> Option<String> {
    let mut entries: Vec<(i64, &str)> = Vec::new();
    if let Some(lines) = payload.get("lines").and_then(Value::as_array) {
        for entry in lines {
            entries.push((entry.get("number")?.as_i64()?, entry.get("text")?.as_str()?));
        }
    } else {
        let text = payload.get("text")?.as_str()?;
        for (index, (start, end)) in read::text_line_spans(text).into_iter().enumerate() {
            entries.push((index as i64 + 1, &text[start..end]));
        }
    }
    let mut newline: Option<&str> = None;
    let mut final_newline = true;
    let mut bodies: Vec<(i64, &str)> = Vec::with_capacity(entries.len());
    for (index, (number, line)) in entries.iter().enumerate() {
        let (body, terminator) = split_terminator(line);
        if !is_plain_line(body) {
            return None;
        }
        if terminator.is_empty() {
            if index + 1 != entries.len() {
                return None;
            }
            final_newline = false;
        } else {
            match newline {
                None => newline = Some(terminator),
                Some(seen) if seen != terminator => return None,
                Some(_) => {}
            }
        }
        bodies.push((*number, body));
    }

    let mut header = Map::new();
    header.insert(
        "revision".to_string(),
        payload.get("revision").cloned().unwrap_or(Value::Null),
    );
    let shown = match (bodies.first(), bodies.last()) {
        (Some((first, _)), Some((last, _))) => format!("{first}-{last}"),
        _ => String::new(),
    };
    header.insert("lines".to_string(), json!(shown));
    if let Some(terminator) = newline {
        let name = match terminator {
            "\r\n" => "crlf",
            "\r" => "cr",
            _ => "lf",
        };
        header.insert("newline".to_string(), json!(name));
    }
    if !final_newline {
        header.insert("final_newline".to_string(), json!(false));
    }
    for (key, value) in payload {
        if !matches!(key.as_str(), "revision" | "lines" | "text") {
            header.insert(key.clone(), value.clone());
        }
    }
    let mut rendered = compact_text(&Value::Object(header)).trim_end().to_string();
    for (number, body) in bodies {
        rendered.push('\n');
        rendered.push_str(&number.to_string());
        rendered.push('|');
        rendered.push_str(body);
    }
    Some(rendered)
}

/// One-line summary derived from the payload: modern clients read
/// `structuredContent`, so `content[0].text` carries only the fields needed
/// to chain calls. Missing fields are omitted; the line never contains
/// newlines, braces, or more than `MAX_CONTENT_SUMMARY_BYTES` bytes. A
/// failing verdict without an error code (doctor, verify) opens with
/// `ok=false`, never a bare `ok`.
fn content_summary(payload: &Value) -> String {
    let Some(object) = payload.as_object() else {
        return "ok".to_string();
    };
    let ok = object.get("ok").and_then(Value::as_bool) != Some(false);
    if !ok && let Some(code) = object.get("error").and_then(Value::as_str) {
        let message = object
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // The status precedes the message so truncation cannot drop it.
        let status = object
            .get("status")
            .and_then(Value::as_str)
            .map(|status| format!(" status={status}"))
            .unwrap_or_default();
        return truncate_summary(&format!("error={code}{status} {message}"));
    }
    let mut parts = vec![if ok { "ok" } else { "ok=false" }.to_string()];
    for key in ["failures", "warnings"] {
        let items = object.get(key).and_then(Value::as_array);
        if let Some(items) = items.filter(|items| !items.is_empty()) {
            let names: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            let value = if names.len() == items.len() {
                names.join(",")
            } else {
                items.len().to_string()
            };
            parts.push(format!("{key}={value}"));
        }
    }
    if let Some(revision) = object.get("revision").and_then(Value::as_str) {
        parts.push(format!("revision={}", &revision[..revision.len().min(12)]));
    }
    if let Some(changed) = object.get("changed").and_then(Value::as_bool) {
        parts.push(format!("changed={changed}"));
    }
    if let Some(path) = object.get("resolved_path").and_then(Value::as_str) {
        parts.push(format!("path={}", strip_verbatim_prefix(path)));
    }
    if let Some(lines) = object.get("lines").and_then(Value::as_array) {
        parts.push(format!("lines={}", lines.len()));
    }
    if let Some(candidate) = object.get("candidate_revision").and_then(Value::as_str) {
        parts.push(format!(
            "candidate_revision={}",
            &candidate[..candidate.len().min(12)]
        ));
    }
    if object.contains_key("successor_proof_omitted") {
        parts.push("successor_proof=omitted".to_string());
    } else if object
        .get("successor_proof")
        .and_then(Value::as_str)
        .is_some()
    {
        parts.push("successor_proof=present".to_string());
    }
    truncate_summary(&parts.join(" "))
}

fn truncate_summary(text: &str) -> String {
    if text.len() <= MAX_CONTENT_SUMMARY_BYTES {
        return text.to_string();
    }
    let mut end = MAX_CONTENT_SUMMARY_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Windows lexical resolution can yield `\\?\`-prefixed verbatim paths; the
/// summary is display text and shows the plain form.
fn strip_verbatim_prefix(path: &str) -> &str {
    path.strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\?\"))
        .unwrap_or(path)
}

fn error_json(error: &UniEditError) -> Value {
    let mut payload = Map::new();
    payload.insert("ok".to_string(), json!(false));
    payload.insert("error".to_string(), json!(error.code.clone()));
    payload.insert("message".to_string(), json!(error.message.clone()));
    payload.insert(
        "next_action".to_string(),
        json!(error_next_action(
            &error.code,
            NextActionContext {
                surface: Surface::Typed,
                find_read: false,
                continuation_read: false,
            }
        )),
    );
    for (key, value) in &error.details {
        if !payload.contains_key(key) {
            payload.insert(key.clone(), value.clone());
        }
    }
    Value::Object(payload)
}

/// Bytes kept free for the `{"jsonrpc":"2.0","id":...,"result":...}` wrapper
/// around a tool result.
const JSON_RPC_WRAPPER_RESERVE: usize = 64;

/// Largest serialized `uni_edit_read` result this server returns: the
/// frozen typed result budget less the JSON-RPC wrapper, lowered to the
/// host result cap when one is configured (ADR-0074).
fn read_result_ceiling(settings: &Settings) -> i64 {
    let wire = MAX_TYPED_RESULT_BYTES - JSON_RPC_WRAPPER_RESERVE;
    settings.max_content_bytes.map_or(wire, |cap| cap.min(wire)) as i64
}

/// Typed wording for continuing a truncated linear read; the core wording
/// names CLI flags.
fn typed_read_next_action(payload: &Map<String, Value>, ceiling: i64) -> Option<String> {
    if payload.get("truncated") != Some(&json!(true)) || payload.contains_key("selected") {
        return None;
    }
    let next_line = payload.get("next_line")?.as_i64()?;
    let returned = payload.get("returned")?.get("lines")?.as_i64()?;
    if returned == 0 {
        return Some(format!(
            "No complete line fits at line {next_line}. Call uni_edit_read with lines \"{next_line}-{next_line}\" and a higher max_bytes or max_tokens; this server returns at most {ceiling} bytes per read."
        ));
    }
    if payload
        .get("continuation")
        .is_some_and(|value| !value.is_null())
    {
        return Some(
            "More lines follow. Call uni_edit_read with only the continuation value: {\"continuation\": \"...\"}."
                .to_string(),
        );
    }
    let total = payload.get("total")?.get("lines")?.as_i64()?;
    let last = next_line + total - returned - 1;
    Some(format!(
        "More lines follow. Call uni_edit_read with lines \"{next_line}-{last}\", or with find when the exact target literal is known."
    ))
}

/// Typed presentation of a read payload (ADR-0074): typed continuation
/// wording, the resolved path, and the bulky `lines` / `text` field moved
/// last so truncation metadata survives a host that cuts the result.
fn shape_read_payload(
    mut payload: Map<String, Value>,
    resolved: Option<&Path>,
    ceiling: i64,
) -> Map<String, Value> {
    if let Some(action) = typed_read_next_action(&payload, ceiling) {
        payload.insert("next_action".to_string(), json!(action));
    }
    if let Some(path) = resolved {
        payload.insert("resolved_path".to_string(), json!(display_resolved(path)));
    }
    for key in ["lines", "text"] {
        if let Some(value) = payload.shift_remove(key) {
            payload.insert(key.to_string(), value);
        }
    }
    payload
}

/// What one `uni_edit_read` call needs to turn a core read payload into
/// the payload this surface returns.
#[derive(Clone)]
struct ReadContext {
    file: Option<PathBuf>,
    config_path: Option<PathBuf>,
    continuation: Option<String>,
    mint_token: bool,
    ceiling: i64,
}

/// The typed read payload for a core read payload: agent projection, the
/// selection token when one was requested, then the typed presentation.
/// The meter and the final result both go through this function, so the
/// budgeted shape is exactly the returned shape.
fn typed_read_payload(
    raw: &Map<String, Value>,
    file_profile: &profile::FileProfile,
    context: &ReadContext,
) -> Map<String, Value> {
    let mut payload = read::agent_read_result(raw, file_profile);
    // ADR-0073: a selection token is minted only on request. Field telemetry
    // showed 230 emitted and none consumed, at about 640 bytes per read; the
    // returned revision already authorizes the next write via expect_hash.
    if context.mint_token
        && let Ok(Some(token)) = mint_read_token(
            context.file.as_deref(),
            context.config_path.as_ref(),
            context.continuation.as_deref(),
            raw,
            file_profile,
        )
    {
        payload.insert("selection_token".to_string(), json!(token));
    }
    shape_read_payload(payload, context.file.as_deref(), context.ceiling)
}

/// Meter a candidate read by what this surface actually returns for it:
/// the serialized tool result in bytes and the model-facing text in
/// estimated tokens (ADR-0074).
fn typed_read_meter(context: ReadContext, mode: ContentMode) -> uni_edit_rs::ReadMeter {
    std::sync::Arc::new(
        move |candidate: &Map<String, Value>, file_profile: &profile::FileProfile| {
            let payload = Value::Object(typed_read_payload(candidate, file_profile, &context));
            let result = render_result("uni_edit_read", &payload, 0, mode);
            let wire = uni_edit_rs::jsonu::compact_json_line(&result).len();
            let tokens = match mode {
                ContentMode::Summary => uni_edit_rs::jsonu::compact_json_line_metrics(&payload).1,
                ContentMode::Text | ContentMode::Json => {
                    let text = result["content"][0]["text"].as_str().unwrap_or_default();
                    uni_edit_rs::jsonu::estimate_read_tokens_from_counts(
                        text.len(),
                        text.chars().count(),
                    )
                }
            };
            (wire, tokens)
        },
    )
}

/// Frozen E0 typed result budget: the full JSON-RPC response line
/// (corpus/typed_contract.json). The line carries the payload once in the
/// `text` and `summary` content modes and twice in `json` mode (ADR-0074).
pub const MAX_TYPED_RESULT_BYTES: usize = 65_536;

fn enforce_result_budget(result: &Value) -> UeResult<()> {
    let envelope = json!({"jsonrpc": "2.0", "id": 1, "result": result});
    let size = uni_edit_rs::jsonu::compact_json_line(&envelope).len();
    if size > MAX_TYPED_RESULT_BYTES {
        return Err(UniEditError::new(
            "response_too_large",
            format!(
                "typed result serializes to {size} bytes, exceeding the frozen {MAX_TYPED_RESULT_BYTES}-byte typed result budget; narrow the request (bounded reads, smaller replacements) and retry"
            ),
        ));
    }
    Ok(())
}

fn string_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

/// Strict boolean argument: non-boolean values fail closed instead of falling
/// back to a default that could silently select the write path.
fn bool_arg(args: &Map<String, Value>, key: &str) -> UeResult<Option<bool>> {
    match args.get(key) {
        None => Ok(None),
        Some(value) => value.as_bool().map(Some).ok_or_else(|| {
            UniEditError::new("invalid_arguments", format!("{key} must be a boolean"))
        }),
    }
}

/// Integer arguments must be JSON integers when present; wrong types fail
/// closed rather than reading as absent.
fn require_int_arg_if_present(args: &Map<String, Value>, key: &str) -> UeResult<()> {
    if let Some(value) = args.get(key)
        && value.as_i64().is_none()
    {
        return Err(UniEditError::new(
            "invalid_arguments",
            format!("{key} must be an integer"),
        ));
    }
    Ok(())
}

/// Reject unknown argument keys per tool so typos and schema drift fail
/// closed instead of being silently ignored.
fn reject_unknown_args(args: &Map<String, Value>, allowed: &[&str]) -> UeResult<()> {
    let unknown: Vec<&str> = args
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    // A91 (ADR-0075): name the accepted arguments so a wrong guess such as
    // `path` for `file` corrects itself.
    Err(UniEditError::new(
        "invalid_arguments",
        format!(
            "unknown argument(s): {}; allowed arguments: {}",
            unknown
                .iter()
                .map(|key| format!("'{key}'"))
                .collect::<Vec<_>>()
                .join(", "),
            allowed.join(", ")
        ),
    ))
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

/// Reject relative MCP path arguments. Absolute paths are returned after
/// lexical resolution so callers always operate on a concrete identity.
fn require_absolute_path(label: &str, value: &str) -> UeResult<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(UniEditError::new(
            "invalid_arguments",
            format!("{label} must be a non-empty absolute path"),
        ));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(UniEditError::new(
            "relative_path_rejected",
            format!(
                "{label} must be an absolute path; relative paths are rejected on the typed MCP surface so a host CWD cannot retarget the edit"
            ),
        ));
    }
    Ok(config::resolve_lexical(path))
}

/// Strict optional path argument: a non-string value fails closed instead of
/// silently reading as absent, so a mistyped `config` or `file` can never be
/// ignored on the typed surface.
fn optional_absolute_path(label: &str, value: Option<&Value>) -> UeResult<Option<PathBuf>> {
    match value {
        None => Ok(None),
        Some(value) => {
            let text = value.as_str().ok_or_else(|| {
                UniEditError::new(
                    "invalid_arguments",
                    format!("{label} must be a non-empty absolute path"),
                )
            })?;
            Ok(Some(require_absolute_path(label, text)?))
        }
    }
}

fn display_resolved(path: &Path) -> String {
    config::display_path(path)
}

fn with_resolved_path(mut payload: Value, path: &Path) -> Value {
    if let Some(object) = payload.as_object_mut() {
        object.insert("resolved_path".to_string(), json!(display_resolved(path)));
    }
    payload
}

fn reject_relative_spec_targets(spec_text: &str) -> UeResult<()> {
    let value: Value = serde_json::from_str(spec_text).map_err(|error| {
        UniEditError::new(
            "invalid_spec",
            format!("apply spec is not valid JSON: {error}"),
        )
    })?;
    let object = value
        .as_object()
        .ok_or_else(|| UniEditError::new("invalid_spec", "apply spec must be a JSON object"))?;
    if let Some(file) = object.get("file").and_then(Value::as_str) {
        require_absolute_path("apply spec file", file)?;
    }
    if let Some(files) = object.get("files").and_then(Value::as_array) {
        for (offset, entry) in files.iter().enumerate() {
            let index = offset + 1;
            let file = entry
                .as_object()
                .and_then(|item| item.get("file"))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    UniEditError::new(
                        "invalid_spec",
                        format!("batch file #{index} requires a non-empty 'file' field"),
                    )
                })?;
            require_absolute_path(&format!("batch file #{index} file"), file)?;
        }
    }
    Ok(())
}

fn dispatch_tool(
    name: &str,
    args: &Map<String, Value>,
    settings: &Settings,
) -> UeResult<(Value, u8)> {
    let allowed: &[&str] = match name {
        "uni_edit_read" => &[
            "file",
            "lines",
            "find",
            "occurrence",
            "context",
            "within_lines",
            "after_anchor",
            "before_anchor",
            "enclosing",
            "context_before",
            "context_after",
            "max_bytes",
            "max_tokens",
            "continuation",
            "insert_before",
            "mint_token",
            "config",
        ],
        "uni_edit_create" => &["file", "content", "encoding", "newline", "config"],
        "uni_edit_replace" => &[
            "file",
            "old",
            "new",
            "expect_hash",
            "selection_token",
            "candidate_token",
            "successor_proof",
            "text",
            "occurrence",
            "config",
        ],
        "uni_edit_patch" => &[
            "file",
            "diff",
            "expect_hash",
            "dry_run",
            "max_diff_lines",
            "config",
        ],
        "uni_edit_resolve_patch" => &[
            "file",
            "diff",
            "expect_hash",
            "commit",
            "dry_run",
            "max_diff_lines",
            "config",
        ],
        "uni_edit_apply" | "uni_edit_preview" => &[
            "spec",
            "file",
            "edits",
            "expect_hash",
            "dry_run",
            "max_diff_lines",
            "config",
        ],
        "uni_edit_batch" => &["steps", "mint_proof", "config"],
        "uni_edit_verify" | "uni_edit_diff" => &["file", "config"],
        "uni_edit_explain" => &["file", "config"],
        "uni_edit_doctor" => &["file", "adapter", "config"],
        other => {
            return Err(UniEditError::new(
                "invalid_arguments",
                format!("unknown tool: {other}"),
            ));
        }
    };
    reject_unknown_args(args, allowed)?;
    match name {
        "uni_edit_read" => tool_read(args, settings),
        "uni_edit_create" => tool_create(args),
        "uni_edit_replace" => tool_replace(args),
        "uni_edit_patch" => tool_patch(args),
        "uni_edit_resolve_patch" => tool_resolve_patch(args),
        "uni_edit_apply" => tool_apply(args, false),
        "uni_edit_preview" => tool_apply(args, true),
        "uni_edit_batch" => tool_batch(args, settings),
        "uni_edit_verify" => cli_tool(args, "verify", diagnostic_cli::verify_output),
        "uni_edit_explain" => cli_tool(args, "explain", diagnostic_cli::explain_output),
        // A doctor verdict is a finding, not a transport failure: the typed
        // surface always exits 0 and lets the payload carry `ok` (whole-code
        // audit round 1; the CLI keeps its nonzero exit for scripts).
        "uni_edit_doctor" => cli_tool(args, "doctor", |rest| {
            let mut output = doctor_cli::doctor_output(rest)?;
            output.exit = 0;
            Ok(output)
        })
        .map(|(mut payload, exit)| {
            // ADR-0074: echo how this server process returns results, so a
            // setup check can confirm the host configuration took effect.
            if let Some(object) = payload.as_object_mut() {
                object.insert(
                    "result_channel".to_string(),
                    json!({
                        "content": match settings.content {
                            ContentMode::Text => "text",
                            ContentMode::Json => "json",
                            ContentMode::Summary => "summary",
                        },
                        "max_content_bytes": settings.max_content_bytes,
                    }),
                );
            }
            (payload, exit)
        }),
        "uni_edit_diff" => cli_tool(args, "diff", diff_cli::diff_output),
        _ => Err(UniEditError::new(
            "invalid_arguments",
            format!("unknown tool: {name}"),
        )),
    }
}

fn find_narrowing_from_args(
    args: &Map<String, Value>,
) -> UeResult<uni_edit_rs::narrowing::FindNarrowing> {
    let mut narrowing = uni_edit_rs::narrowing::FindNarrowing::default();
    if let Some(spec) = string_arg(args, "within_lines") {
        narrowing.within_lines = Some(uni_edit_rs::narrowing::parse_within_lines_spec(spec)?);
    }
    if let Some(value) = string_arg(args, "after_anchor") {
        narrowing.after_anchor = Some(value.to_string());
    }
    if let Some(value) = string_arg(args, "before_anchor") {
        narrowing.before_anchor = Some(value.to_string());
    }
    if let Some(value) = string_arg(args, "enclosing") {
        narrowing.enclosing = Some(value.to_string());
    }
    if let Some(value) = string_arg(args, "context_before") {
        narrowing.context_before = Some(value.to_string());
    }
    if let Some(value) = string_arg(args, "context_after") {
        narrowing.context_after = Some(value.to_string());
    }
    uni_edit_rs::narrowing::validate_find_narrowing(&narrowing)?;
    Ok(narrowing)
}

fn tool_read(args: &Map<String, Value>, settings: &Settings) -> UeResult<(Value, u8)> {
    for key in [
        "occurrence",
        "context",
        "max_bytes",
        "max_tokens",
        "insert_before",
    ] {
        require_int_arg_if_present(args, key)?;
    }
    let file = optional_absolute_path("file", args.get("file"))?;
    let config_path = optional_absolute_path("config", args.get("config"))?;
    let mint_token = bool_arg(args, "mint_token")?.unwrap_or(false);
    let ceiling = read_result_ceiling(settings);
    let insert_before = int_arg(args, "insert_before");
    if let Some(caret_line) = insert_before {
        if caret_line < 1 {
            return Err(UniEditError::new(
                "invalid_arguments",
                "insert_before must be a 1-based line number (or line_count+1 for EOF)",
            ));
        }
        if string_arg(args, "find").is_some()
            || string_arg(args, "continuation").is_some()
            || string_arg(args, "lines").is_some()
            || find_narrowing_from_args(args)?.has_any()
        {
            return Err(UniEditError::new(
                "invalid_arguments",
                "insert_before is mutually exclusive with lines, find, continuation, and narrowing",
            ));
        }
        let file = file.ok_or_else(|| {
            UniEditError::new(
                "invalid_arguments",
                "insert_before requires an absolute file path",
            )
        })?;
        // Establish revision/policy via a minimal read of the first line when
        // present; empty files still load through the same profile path.
        let read_args = ReadArgs {
            file: Some(display_resolved(&file)),
            config: config_path.as_ref().map(|path| display_resolved(path)),
            lines: Some("1-1".to_string()),
            find: None,
            continuation: None,
            context: None,
            occurrence: None,
            max_bytes: int_arg(args, "max_bytes"),
            max_tokens: int_arg(args, "max_tokens"),
            narrowing: Default::default(),
            agent: true,
            json: false,
            meter: None,
            max_bytes_ceiling: None,
        };
        let output = match read::read_output(read_args) {
            Ok(output) => output,
            Err(error) if error.code == "invalid_arguments" || error.code == "target_not_found" => {
                // Empty or line-less files: fall back to a full agent read for profile.
                let fallback = ReadArgs {
                    file: Some(display_resolved(&file)),
                    config: config_path.as_ref().map(|path| display_resolved(path)),
                    lines: None,
                    find: None,
                    continuation: None,
                    context: None,
                    occurrence: None,
                    max_bytes: int_arg(args, "max_bytes"),
                    max_tokens: int_arg(args, "max_tokens"),
                    narrowing: Default::default(),
                    agent: true,
                    json: false,
                    meter: None,
                    max_bytes_ceiling: None,
                };
                read::read_output(fallback)?
            }
            Err(error) => return Err(error),
        };
        let mut payload = read::agent_read_result(&output.outcome.payload, &output.outcome.profile);
        let token = selection_token::mint_selection_token(
            &file,
            config_path.as_ref(),
            caret_line,
            caret_line,
            "",
            &output.outcome.profile,
        )?;
        // Fail closed on out-of-range carets before returning a token.
        let loaded = uni_edit_rs::profile::load_file(&file, config_path.as_ref())?;
        selection_token::validate_selection_token_against_loaded(
            &loaded,
            config_path.as_ref(),
            &token,
        )?;
        payload.insert("selection_token".to_string(), json!(token));
        payload.insert("insert_before".to_string(), json!(caret_line));
        let value = with_resolved_path(Value::Object(payload), &file);
        return Ok((value, 0));
    }

    let context = ReadContext {
        file: file.clone(),
        config_path: config_path.clone(),
        continuation: string_arg(args, "continuation").map(String::from),
        mint_token,
        ceiling,
    };
    let read_args = ReadArgs {
        file: file.as_ref().map(|path| display_resolved(path)),
        config: config_path.as_ref().map(|path| display_resolved(path)),
        lines: string_arg(args, "lines").map(String::from),
        find: string_arg(args, "find").map(String::from),
        continuation: string_arg(args, "continuation").map(String::from),
        context: int_arg(args, "context"),
        occurrence: int_arg(args, "occurrence"),
        max_bytes: int_arg(args, "max_bytes"),
        max_tokens: int_arg(args, "max_tokens"),
        narrowing: find_narrowing_from_args(args)?,
        agent: true,
        json: false,
        // ADR-0074: the limits bound what this surface returns - the
        // serialized result and its model-facing text - and never exceed
        // the frozen result budget or the configured host cap, so a read
        // pages instead of failing with response_too_large.
        meter: Some(typed_read_meter(context.clone(), settings.content)),
        max_bytes_ceiling: Some(ceiling),
    };
    let output = read::read_output(read_args)?;
    let payload = typed_read_payload(&output.outcome.payload, &output.outcome.profile, &context);
    Ok((Value::Object(payload), 0))
}

/// Mint a selection token covering the complete selection the read actually
/// returned: the requested line span, the matched span of a find, the
/// returned complete lines of a truncated read, the full file, or the full
/// returned range of a continuation read. Continuation reads recover their
/// bound path and config from the continuation token itself (ADR-0030
/// amendment); only the returned complete lines are ever mintable — truncated
/// or unreturned content gains no token, and zero-width carets are minted
/// only via explicit `insert_before`. E4.4: truncated observations never mint
/// full-file authority from the raw `text` path.
fn mint_read_token(
    file: Option<&Path>,
    config_path: Option<&PathBuf>,
    continuation: Option<&str>,
    payload: &Map<String, Value>,
    file_profile: &profile::FileProfile,
) -> UeResult<Option<String>> {
    let continuation_target = match (file, continuation) {
        (Some(_), _) => None,
        (None, Some(token)) => Some(read::continuation_source(token)?),
        (None, None) => return Ok(None),
    };
    let (file, config_path): (&Path, Option<&Path>) = match &continuation_target {
        Some((path, bound_config)) => (path.as_path(), bound_config.as_deref()),
        None => (
            file.expect("file present when no continuation target"),
            config_path.map(|value| value.as_path()),
        ),
    };
    let truncated = payload.get("truncated").and_then(Value::as_bool) == Some(true);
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
            if text.is_empty() {
                return Ok(None);
            }
            (span_start, span_end, text)
        } else if let Some(text) = payload.get("text").and_then(Value::as_str) {
            // Full-file mint requires a complete observation (ADR-0060 E4.4).
            if truncated {
                return Ok(None);
            }
            let count = read::text_line_spans(text).len() as i64;
            if count == 0 || text.is_empty() {
                return Ok(None);
            }
            (1, count, text.to_string())
        } else {
            return Ok(None);
        };
    let config_path_buf = config_path.map(PathBuf::from);
    let token = selection_token::mint_selection_token(
        file,
        config_path_buf.as_ref(),
        line_start,
        line_end,
        &selection_text,
        file_profile,
    )?;
    Ok(Some(token))
}

fn tool_create(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    let file = require_absolute_path("file", require_string(args, "file")?)?;
    let config_path = optional_absolute_path("config", args.get("config"))?;
    let mut argv = vec!["create".to_string()];
    if let Some(config) = config_path.as_ref() {
        argv.push("--config".to_string());
        argv.push(display_resolved(config));
    }
    argv.push(display_resolved(&file));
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
    let (payload, exit) = into_result(create_cli::create_output(&argv[1..]))?;
    Ok((with_resolved_path(payload, &file), exit))
}

fn tool_replace(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    let file = require_absolute_path("file", require_string(args, "file")?)?;
    let config_path = optional_absolute_path("config", args.get("config"))?;
    // Mode dispatch needs typed arguments: a mistyped token, hash, payload,
    // or occurrence must fail closed before any edit mode is chosen instead
    // of silently reading as absent and selecting a different mode.
    for key in [
        "old",
        "new",
        "text",
        "expect_hash",
        "selection_token",
        "candidate_token",
        "successor_proof",
    ] {
        if args.contains_key(key) && string_arg(args, key).is_none() {
            return Err(UniEditError::new(
                "invalid_arguments",
                format!("{key} must be a string"),
            ));
        }
    }
    if args.contains_key("occurrence") && int_arg(args, "occurrence").is_none() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "occurrence must be an integer",
        ));
    }
    if let Some(token) = string_arg(args, "candidate_token") {
        // Exclusive mode: file + candidate_token + text only.
        for key in [
            "selection_token",
            "successor_proof",
            "expect_hash",
            "old",
            "new",
            "occurrence",
        ] {
            if args.contains_key(key) {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!(
                        "candidate_token replace is exclusive and cannot be combined with {key}"
                    ),
                ));
            }
        }
        let new_text = require_string(args, "text")?;
        let loaded = profile::load_file(&file, config_path.as_ref())?;
        let payload = candidate_token::replace_with_candidate_token(
            loaded,
            config_path.as_ref(),
            token,
            new_text,
            Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
        )?;
        let projected = Value::Object(replace_cli::agent_write_result(
            payload.as_object().expect("publication payload object"),
        ));
        return Ok((
            with_resolved_path(projected, &file),
            replace_cli::write_result_exit_code(
                payload.as_object().expect("publication payload object"),
            ),
        ));
    }
    if let Some(token) = string_arg(args, "selection_token") {
        for key in [
            "candidate_token",
            "successor_proof",
            "expect_hash",
            "old",
            "new",
            "occurrence",
        ] {
            if args.contains_key(key) {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!(
                        "selection_token replace is exclusive and cannot be combined with {key}"
                    ),
                ));
            }
        }
        let new_text = require_string(args, "text")?;
        let loaded = profile::load_file(&file, config_path.as_ref())?;
        let payload = selection_token::replace_with_selection_token(
            loaded,
            config_path.as_ref(),
            token,
            new_text,
            Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
        )?;
        let projected = Value::Object(replace_cli::agent_write_result(
            payload.as_object().expect("publication payload object"),
        ));
        return Ok((
            with_resolved_path(projected, &file),
            replace_cli::write_result_exit_code(
                payload.as_object().expect("publication payload object"),
            ),
        ));
    }
    if let Some(proof) = string_arg(args, "successor_proof") {
        for key in [
            "candidate_token",
            "selection_token",
            "expect_hash",
            "old",
            "new",
            "occurrence",
        ] {
            if args.contains_key(key) {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!(
                        "successor_proof replace is exclusive and cannot be combined with {key}"
                    ),
                ));
            }
        }
        let new_text = require_string(args, "text")?;
        let loaded = profile::load_file(&file, config_path.as_ref())?;
        let payload = successor_proof::replace_with_successor_proof(
            loaded,
            config_path.as_ref(),
            proof,
            new_text,
            Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
        )?;
        let projected = Value::Object(replace_cli::agent_write_result(
            payload.as_object().expect("publication payload object"),
        ));
        return Ok((
            with_resolved_path(projected, &file),
            replace_cli::write_result_exit_code(
                payload.as_object().expect("publication payload object"),
            ),
        ));
    }
    // text is the token/proof payload; the old/new modes must not mix it in.
    if args.contains_key("text") {
        return Err(UniEditError::new(
            "invalid_arguments",
            "text is only valid with selection_token, candidate_token, or successor_proof",
        ));
    }
    let expect_hash = string_arg(args, "expect_hash");
    if expect_hash.is_none() {
        // E5 fourth mode: file+old+new without expect_hash/tokens/occurrence.
        if int_arg(args, "occurrence").is_some() {
            return Err(UniEditError::new(
                "invalid_arguments",
                "occurrence requires expect_hash; quick replace allows only a unique exact match",
            ));
        }
        let old = require_string(args, "old")?;
        let new = require_string(args, "new")?;
        let loaded = profile::load_file(&file, config_path.as_ref())?;
        let payload = uni_edit_rs::quick_replace::publish_quick_replace(
            loaded,
            old,
            new,
            Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
        )?;
        let projected = Value::Object(replace_cli::agent_write_result(&payload));
        return Ok((
            with_resolved_path(projected, &file),
            replace_cli::write_result_exit_code(&payload),
        ));
    }
    let mut argv = vec!["replace".to_string()];
    if let Some(config) = config_path.as_ref() {
        argv.push("--config".to_string());
        argv.push(display_resolved(config));
    }
    argv.push(display_resolved(&file));
    argv.push("--old".to_string());
    argv.push(require_string(args, "old")?.to_string());
    argv.push("--new".to_string());
    argv.push(require_string(args, "new")?.to_string());
    argv.push("--expect-hash".to_string());
    argv.push(expect_hash.expect("checked above").to_string());
    if let Some(occurrence) = int_arg(args, "occurrence") {
        argv.push("--occurrence".to_string());
        argv.push(occurrence.to_string());
    }
    argv.push("--agent".to_string());
    let (payload, exit) = into_result(replace_cli::replace_output_with_budget(
        &argv[1..],
        Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
    ))?;
    Ok((with_resolved_path(payload, &file), exit))
}

fn tool_patch(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    let file = require_absolute_path("file", require_string(args, "file")?)?;
    let config_path = optional_absolute_path("config", args.get("config"))?;
    if args.contains_key("max_diff_lines") && int_arg(args, "max_diff_lines").is_none() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "max_diff_lines must be an integer",
        ));
    }
    let patch_args = PatchArgs {
        file: Some(display_resolved(&file)),
        source: None,
        expect_hash: Some(require_string(args, "expect_hash")?.to_string()),
        dry_run: bool_arg(args, "dry_run")?.unwrap_or(false),
        max_diff_lines: int_arg(args, "max_diff_lines")
            .unwrap_or(semantic_diff::DEFAULT_MAX_DIFF_LINES),
        config: config_path.as_ref().map(|path| display_resolved(path)),
        agent: true,
        json: false,
    };
    let (payload, exit) = into_result(patch_cli::patch_output_loaded_with_budget(
        patch_args,
        require_string(args, "diff")?.to_string(),
        Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
    ))?;
    Ok((with_resolved_path(payload, &file), exit))
}

fn tool_resolve_patch(args: &Map<String, Value>) -> UeResult<(Value, u8)> {
    let file = require_absolute_path("file", require_string(args, "file")?)?;
    let config_path = optional_absolute_path("config", args.get("config"))?;
    let diff = require_string(args, "diff")?;
    let expect_hash = string_arg(args, "expect_hash");
    if args.contains_key("max_diff_lines") && int_arg(args, "max_diff_lines").is_none() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "max_diff_lines must be an integer",
        ));
    }
    let options = patch_resolver::ResolvePatchOptions {
        commit: bool_arg(args, "commit")?.unwrap_or(false),
        dry_run: bool_arg(args, "dry_run")?.unwrap_or(false),
        max_diff_lines: int_arg(args, "max_diff_lines"),
        result_budget: Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
    };
    let loaded = profile::load_file(&file, config_path.as_ref())?;
    let payload = patch_resolver::resolve_patch_with(&loaded, diff, expect_hash, options)?;
    let commit_write = options.commit && !options.dry_run;
    let exit = if commit_write {
        replace_cli::write_result_exit_code(&payload)
    } else {
        0
    };
    let projected = if commit_write {
        let mut projected = replace_cli::agent_write_result(&payload);
        for key in [
            "resolved_diff",
            "evidence",
            "resolve_revision",
            "hunk_count",
            "added_lines",
            "removed_lines",
            "context_lines",
            "patch_headers",
        ] {
            if let Some(value) = payload.get(key) {
                projected.insert(key.to_string(), value.clone());
            }
        }
        projected
    } else if options.dry_run {
        // Dry-run previews use the same lean agent projection as patch
        // --dry-run: profile_changes and the diff, never the full
        // before/after profile maps (A80/P5).
        let mut projected = patch_cli::agent_patch_preview(&payload);
        for key in [
            "resolved_diff",
            "evidence",
            "resolve_revision",
            "hunk_count",
            "added_lines",
            "removed_lines",
            "context_lines",
            "patch_headers",
        ] {
            if let Some(value) = payload.get(key) {
                projected.insert(key.to_string(), value.clone());
            }
        }
        projected
    } else {
        payload
    };
    Ok((with_resolved_path(Value::Object(projected), &file), exit))
}

fn tool_apply(args: &Map<String, Value>, preview_command: bool) -> UeResult<(Value, u8)> {
    let config_path = optional_absolute_path("config", args.get("config"))?;
    let has_spec = string_arg(args, "spec").is_some();
    let has_file = string_arg(args, "file").is_some();
    let has_edits = args.get("edits").is_some();
    if has_spec && (has_file || has_edits) {
        return Err(UniEditError::new(
            "invalid_arguments",
            "specify either spec or file+edits, not both",
        ));
    }
    if has_file || has_edits {
        return tool_apply_transactional(args, preview_command, config_path);
    }
    let spec_text = require_string(args, "spec")?.to_string();
    reject_relative_spec_targets(&spec_text)?;
    if args.contains_key("max_diff_lines") && int_arg(args, "max_diff_lines").is_none() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "max_diff_lines must be an integer",
        ));
    }
    let apply_args = ApplyArgs {
        spec: Some("-".to_string()),
        require_hash: true,
        dry_run: bool_arg(args, "dry_run")?.unwrap_or(false),
        max_diff_lines: int_arg(args, "max_diff_lines")
            .unwrap_or(semantic_diff::DEFAULT_MAX_DIFF_LINES),
        config: config_path.as_ref().map(|path| display_resolved(path)),
        agent: true,
        json: false,
    };
    let prepared = uni_edit_rs::apply_spec::prepare_spec_text(
        &spec_text,
        config_path.as_ref(),
        apply_args.require_hash,
        None,
    )?;
    let resolved = match &prepared {
        uni_edit_rs::apply_spec::PreparedApply::Single(candidate) => {
            Some(candidate.loaded.path.clone())
        }
        uni_edit_rs::apply_spec::PreparedApply::Batch(batch) => batch
            .candidates
            .first()
            .map(|candidate| candidate.loaded.path.clone()),
    };
    let (payload, exit) = into_result(apply_cli::apply_output_prepared_with_budget(
        apply_args,
        preview_command,
        prepared,
        Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
    ))?;
    if let Some(path) = resolved.as_ref() {
        Ok((with_resolved_path(payload, path), exit))
    } else {
        Ok((payload, exit))
    }
}

fn tool_apply_transactional(
    args: &Map<String, Value>,
    preview_command: bool,
    config_path: Option<PathBuf>,
) -> UeResult<(Value, u8)> {
    let file = require_absolute_path("file", require_string(args, "file")?)?;
    let edits_value = args.get("edits").ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: edits",
        )
    })?;
    let edits_array = edits_value
        .as_array()
        .ok_or_else(|| UniEditError::new("invalid_arguments", "edits must be a JSON array"))?;
    let edits = uni_edit_rs::transactional_apply::parse_tx_edits(edits_array)?;
    // A non-string expect_hash must fail closed instead of reading as absent.
    if args.contains_key("expect_hash") && string_arg(args, "expect_hash").is_none() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "expect_hash must be a non-empty string",
        ));
    }
    if args.contains_key("max_diff_lines") && int_arg(args, "max_diff_lines").is_none() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "max_diff_lines must be an integer",
        ));
    }
    let expect_hash = string_arg(args, "expect_hash");
    let loaded = profile::load_file(&file, config_path.as_ref())?;
    let dry_run = preview_command || bool_arg(args, "dry_run")?.unwrap_or(false);
    let max_diff_lines =
        int_arg(args, "max_diff_lines").unwrap_or(semantic_diff::DEFAULT_MAX_DIFF_LINES);
    if dry_run {
        let payload = uni_edit_rs::transactional_apply::preview_transactional(
            loaded,
            config_path.as_ref(),
            &edits,
            expect_hash,
            max_diff_lines,
        )?;
        let mut projected = Map::new();
        projected.insert("ok".to_string(), json!(true));
        projected.insert("preview".to_string(), json!(true));
        for (key, dest) in [
            ("changed", "changed"),
            ("before_sha256", "revision"),
            ("after_sha256", "candidate_revision"),
            ("match_count", "matches"),
            ("semantic_changed", "semantic_changed"),
            ("profile_changes", "profile_changes"),
            ("diff", "diff"),
            ("diff_line_count", "diff_lines"),
            ("truncated", "truncated"),
        ] {
            if let Some(value) = payload.get(key) {
                projected.insert(dest.to_string(), value.clone());
            }
        }
        return Ok((with_resolved_path(Value::Object(projected), &file), 0));
    }
    let payload = uni_edit_rs::transactional_apply::publish_transactional(
        loaded,
        config_path.as_ref(),
        &edits,
        expect_hash,
        Some(uni_edit_rs::publication::TYPED_RESULT_BUDGET_BYTES),
    )?;
    let projected = Value::Object(replace_cli::agent_write_result(&payload));
    Ok((
        with_resolved_path(projected, &file),
        replace_cli::write_result_exit_code(&payload),
    ))
}

/// Review issue 1: reject BEFORE any step executes when the worst-case
/// FINAL typed result - the full JSON-RPC envelope this surface returns,
/// including per-file resolved_path echoes and the legacy full-copy content
/// channel - would exceed the frozen budget. Built from the same
/// worst-case payload and serialized through the same envelope
/// construction `enforce_result_budget` uses, so the post-write check can
/// never replace a batch success with a failure.
fn preflight_final_batch_envelope(
    spec: &uni_edit_rs::batch::ValidatedSpec,
    mint_proof: bool,
    mode: ContentMode,
) -> UeResult<()> {
    let payload = Value::Object(uni_edit_rs::batch::worst_case_payload(spec, mint_proof));
    let result = render_result("uni_edit_batch", &payload, 0, mode);
    let envelope = json!({"jsonrpc": "2.0", "id": 1, "result": result});
    let size = uni_edit_rs::jsonu::compact_json_line(&envelope).len();
    if size > MAX_TYPED_RESULT_BYTES {
        return Err(UniEditError::new(
            "response_too_large",
            format!(
                "batch result would serialize to about {size} bytes (including resolved_path echoes and the content channel), exceeding the frozen {MAX_TYPED_RESULT_BYTES}-byte typed result budget; nothing was executed. Reduce the number of steps or use shorter target paths and retry."
            ),
        ));
    }
    Ok(())
}

/// A83/ADR-0068: server-side batch execution. The whole spec is validated
/// before anything executes; the core executor threads revision credentials
/// between steps in process and returns one curated section-5 envelope.
fn tool_batch(args: &Map<String, Value>, settings: &Settings) -> UeResult<(Value, u8)> {
    let config_path = optional_absolute_path("config", args.get("config"))?;
    let mint_proof = bool_arg(args, "mint_proof")?.unwrap_or(false);
    let steps = args.get("steps").ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: steps",
        )
    })?;
    let spec = uni_edit_rs::batch::validate_steps(steps)?;
    preflight_final_batch_envelope(&spec, mint_proof, settings.content)?;
    let (mut envelope, exit) =
        uni_edit_rs::batch::execute(&spec, config_path.as_ref(), mint_proof)?;
    // Section 6.3: with_resolved_path per file entry. The files keys stay
    // the resolved absolute paths; each value additionally echoes the
    // resolved path it reports (ADR-0058 path-bearing results).
    if let Some(files) = envelope.get_mut("files").and_then(Value::as_object_mut) {
        for (path, entry) in files.iter_mut() {
            *entry = with_resolved_path(entry.take(), Path::new(path));
        }
    }
    Ok((envelope, exit))
}

fn cli_tool(
    args: &Map<String, Value>,
    command: &str,
    run: fn(&[String]) -> UeResult<uni_edit_cli::CommandOutput>,
) -> UeResult<(Value, u8)> {
    let file = optional_absolute_path("file", args.get("file"))?;
    let config_path = optional_absolute_path("config", args.get("config"))?;
    let mut argv = vec![command.to_string()];
    if let Some(config) = config_path.as_ref() {
        argv.push("--config".to_string());
        argv.push(display_resolved(config));
    }
    if let Some(path) = file.as_ref() {
        argv.push(display_resolved(path));
    }
    if command == "doctor"
        && let Some(adapter) = string_arg(args, "adapter")
    {
        argv.push("--adapter".to_string());
        argv.push(adapter.to_string());
    }
    argv.push("--agent".to_string());
    let (payload, exit) = into_result(run(&argv[1..]))?;
    if let Some(path) = file.as_ref() {
        Ok((with_resolved_path(payload, path), exit))
    } else {
        Ok((payload, exit))
    }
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

/// The server instructions returned by `initialize` (A90, ADR-0075). Hosts
/// that surface them put this text in front of the model in every session,
/// so it carries the whole workflow even where no skill is loaded and the
/// tool listing is cut.
const SERVER_INSTRUCTIONS: &str = "uni-edit reads and edits text files without changing their encoding (GBK, UTF-8, BOM) or line endings. Use it for every write to such files: native edit tools and shell redirection can corrupt them. All paths are absolute. Workflow: uni_edit_read (lines or find) returns a revision; pass it as expect_hash to uni_edit_replace (one exact old/new), uni_edit_patch (unified diff hunks) or uni_edit_apply (several old/new edits to one file, all or nothing). Every write returns the next revision; on hash_mismatch read again. uni_edit_create makes a new file. uni_edit_batch runs read and write steps in one call. A truncated read returns a continuation: call uni_edit_read with only that value.";

/// The tool listing (A90, ADR-0075). The six tools of the normal edit path
/// come first so a host that cuts the listing still shows them; internal
/// work-item labels are kept out of the text; every parameter an agent
/// needs is explained by its own description or by the tool description.
fn tool_definitions(settings: &Settings) -> Value {
    let file = || json!({"type": "string", "description": "Absolute path"});
    let text = |description: &str| json!({"type": "string", "description": description});
    let integer = |description: &str| json!({"type": "integer", "description": description});
    let flag = |description: &str| json!({"type": "boolean", "description": description});
    let bare = |kind: &str| json!({"type": kind});
    let revision = || text("Revision from the last read or write");
    let read_output = match settings.content {
        ContentMode::Text => "The result is one JSON metadata line, then NUMBER|text lines.",
        ContentMode::Json | ContentMode::Summary => {
            "The result is a JSON object with revision and lines."
        }
    };
    let tools: Vec<(&str, String, Value)> = vec![
        (
            "uni_edit_read",
            format!(
                "Read lines of a text file as UTF-8, whatever its encoding. Give lines, or find for an exact literal. {read_output} Pass the returned revision as expect_hash to the write tools. If truncated, call again with only continuation. Narrow a repeated find with occurrence, within_lines, after_anchor, before_anchor, enclosing, context_before or context_after."
            ),
            json!({
                "type": "object",
                "properties": {
                    "file": file(),
                    "lines": text("START-END, 1-based, inclusive, e.g. 120-180"),
                    "find": text("Exact, case-sensitive literal"),
                    "context": integer("Lines around a find match (default 4)"),
                    "occurrence": integer("Which find match to use"),
                    "continuation": text("Token from a truncated read; pass it alone"),
                    "max_bytes": integer("Largest result in bytes"),
                    "max_tokens": bare("integer"),
                    "within_lines": bare("string"),
                    "after_anchor": bare("string"),
                    "before_anchor": bare("string"),
                    "enclosing": bare("string"),
                    "context_before": bare("string"),
                    "context_after": bare("string"),
                    "insert_before": integer("Return a selection_token for inserting before this line"),
                    "mint_token": flag("Also return a selection_token"),
                    "config": bare("string")
                }
            }),
        ),
        (
            "uni_edit_replace",
            "Replace one exact occurrence of old with new. old must match exactly once, or give occurrence; a multi-line old may use \\n for any line ending. Returns the new revision. A selection_token, candidate_token or successor_proof with text may stand in for old and new.".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "file": file(),
                    "old": text("Exact text to replace"),
                    "new": text("Replacement text"),
                    "expect_hash": revision(),
                    "occurrence": integer("Which match to replace"),
                    "selection_token": bare("string"),
                    "candidate_token": bare("string"),
                    "successor_proof": bare("string"),
                    "text": bare("string"),
                    "config": bare("string")
                },
                "required": ["file"]
            }),
        ),
        (
            "uni_edit_patch",
            "Apply a unified diff to one file, all hunks or none. Context and removed lines must match the file exactly. Hunk headers are enough; file headers are ignored.".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "file": file(),
                    "diff": text("Hunks: @@ -START,COUNT +START,COUNT @@ then context, - and + lines"),
                    "expect_hash": revision(),
                    "dry_run": flag("Show the result without writing"),
                    "max_diff_lines": bare("integer"),
                    "config": bare("string")
                },
                "required": ["file", "diff", "expect_hash"]
            }),
        ),
        (
            "uni_edit_apply",
            "Several edits to one file in one call, all or none. Give file, expect_hash and edits: each {\"old\": ..., \"new\": ...} with an optional occurrence, not overlapping. An edit may also be {\"patch\": diff} or a token with text. The older form passes one JSON spec string instead.".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "file": file(),
                    "expect_hash": revision(),
                    "edits": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old": bare("string"),
                                "new": bare("string"),
                                "occurrence": bare("integer")
                            }
                        }
                    },
                    "dry_run": flag("Show the result without writing"),
                    "max_diff_lines": bare("integer"),
                    "spec": bare("string"),
                    "config": bare("string")
                }
            }),
        ),
        (
            "uni_edit_batch",
            "Run read and write steps in order in one call, all or nothing per file: every step is checked first and each changed file is written once. A read step returns only a line count; use uni_edit_read to see text.".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "items": {"type": "object"},
                        "description": "1-16 steps, each one verb plus an optional id: {\"id\":\"r1\",\"read\":{\"file\":F,\"lines\":\"10-40\"}} (or find), {\"replace\":{\"file\":F,\"old\":A,\"new\":B,\"revision_of\":\"r1\"}}, {\"patch\":{\"file\":F,\"diff\":D,\"revision_of\":\"r1\"}}, {\"create\":{\"file\":F,\"content\":C}}, {\"verify\":{\"file\":F}}. replace and patch need revision_of (id of an earlier step on the same file) or expect_hash."
                    },
                    "mint_proof": flag("Also return a successor_proof for the last write"),
                    "config": bare("string")
                },
                "required": ["steps"]
            }),
        ),
        (
            "uni_edit_create",
            "Create a new file from UTF-8 content; fails if the path exists. The file is written in the encoding and line endings of the workspace policy, or in encoding and newline when given.".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "file": file(),
                    "content": bare("string"),
                    "encoding": text("utf-8 (default), utf-8-sig, gbk, utf-16-le, utf-16-be or ascii"),
                    "newline": text("lf, crlf or cr"),
                    "config": bare("string")
                },
                "required": ["file", "content"]
            }),
        ),
        (
            "uni_edit_preview",
            "Show the diff uni_edit_apply would make, without writing. Same arguments.".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "file": file(),
                    "expect_hash": revision(),
                    "edits": {"type": "array", "items": {"type": "object"}},
                    "max_diff_lines": bare("integer"),
                    "spec": bare("string"),
                    "config": bare("string")
                }
            }),
        ),
        (
            "uni_edit_resolve_patch",
            "Re-locate a unified diff whose line numbers are stale: find where its exact context and removed lines now sit and return a corrected diff, or the candidates when that is ambiguous. Never applies a hunk that does not match exactly.".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "file": file(),
                    "diff": bare("string"),
                    "expect_hash": revision(),
                    "commit": flag("Apply the corrected diff when it resolves uniquely"),
                    "dry_run": flag("With commit, show the result without writing"),
                    "max_diff_lines": bare("integer"),
                    "config": bare("string")
                },
                "required": ["file", "diff"]
            }),
        ),
        (
            "uni_edit_diff",
            "Diff a file against its Git checkout baseline; encoding, BOM and line-ending changes are reported separately from text changes.".to_string(),
            json!({
                "type": "object",
                "properties": {"file": file(), "config": bare("string")},
                "required": ["file"]
            }),
        ),
        (
            "uni_edit_verify",
            "Check that a file, or every changed file when file is omitted, still decodes and matches its encoding and line-ending policy.".to_string(),
            json!({
                "type": "object",
                "properties": {"file": file(), "config": bare("string")}
            }),
        ),
        (
            "uni_edit_explain",
            "Show the policy for a path: whether it is managed, its encoding and line endings, and the rule that decides.".to_string(),
            json!({
                "type": "object",
                "properties": {"file": file(), "config": bare("string")},
                "required": ["file"]
            }),
        ),
        (
            "uni_edit_doctor",
            "Health report for a directory: configuration, adapters, telemetry, and how this server returns results.".to_string(),
            json!({
                "type": "object",
                "properties": {"file": file(), "adapter": bare("string"), "config": bare("string")}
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
