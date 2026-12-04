// Native adapter-hook decision engine.
//
// The public CLI remains the stable product API. This module implements the
// hidden JSON transport used by enforcing host adapters so those adapters do
// not need a Python runtime.

use crate::config;
use crate::process::RealProcessRunner;
use crate::{UeResult, UniEditError, profile, verify, verify_changed};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DENY_WORKFLOW_MESSAGE: &str = "Managed file: native Edit/Write is disabled. next_action: for an absent path use uni-edit create FILE --content-file - --agent; otherwise use uni-edit read FILE --agent, then replace/patch/apply --agent with revision as expect_hash.";
pub const BASH_DENY_MESSAGE: &str = "Managed file: direct shell writes are disabled. next_action: use uni-edit create FILE --content-file - --agent for an absent path; otherwise read FILE --agent, then replace/patch/apply --agent with revision as expect_hash.";

const UNI_EDIT_SUBCOMMANDS: [&str; 14] = [
    "policy", "inspect", "read", "create", "patch", "replace", "apply", "preview", "diff", "init",
    "config", "explain", "doctor", "verify",
];

const WRITE_UTILITIES: [&str; 16] = [
    "cp", "mv", "install", "truncate", "touch", "rm", "unlink", "ln", "chmod", "chown", "chgrp",
    "tee", "sponge", "rsync", "dd", "sed",
];

#[derive(Clone, Debug, Eq, PartialEq)]
struct HeredocSpec {
    delimiter: String,
    strip_tabs: bool,
    quoted: bool,
}

pub fn run_hook(kind: &str, raw: &[u8]) -> UeResult<Value> {
    let payload = serde_json::from_slice::<Value>(raw)
        .ok()
        .and_then(|value| value.as_object().cloned());
    match kind {
        "pre-tool-guard" => Ok(pre_tool_guard_decision(payload.as_ref())),
        "pre-tool-bash-guard" => Ok(pre_tool_bash_guard_decision(payload.as_ref())),
        "post-tool-verify" => Ok(post_tool_verify_decision(payload.as_ref())),
        _ => Err(UniEditError::new(
            "invalid_arguments",
            format!("unsupported native hook kind: {kind}"),
        )),
    }
}

fn hook_tool_input(payload: &Map<String, Value>) -> Option<&Map<String, Value>> {
    payload.get("tool_input").and_then(Value::as_object)
}

fn empty_hook_result() -> Value {
    Value::Object(Map::new())
}

fn pre_tool_deny(reason: &str) -> Value {
    // `hookSpecificOutput.permissionDecision` is the Claude Code form. The
    // top-level `decision` / `reason` pair is the form Devin documents for
    // blocking a tool call; Claude Code accepts it as the older spelling of
    // the same verdict (A94, ADR-0077). The top-level reason is short so
    // the whole output stays inside its 500-byte budget.
    json!({
        "decision": "block",
        "reason": "Managed file: write it with uni-edit, not a native tool or the shell.",
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    })
}

fn post_tool_context(context: &str) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "additionalContext": context,
        }
    })
}

fn pre_tool_guard_decision(payload: Option<&Map<String, Value>>) -> Value {
    let Some(payload) = payload else {
        return pre_tool_deny(
            "uni-edit hook could not parse tool input. next_action: retry the operation or run uni-edit doctor.",
        );
    };
    let file_path = hook_tool_input(payload)
        .and_then(|input| input.get("file_path"))
        .and_then(Value::as_str);
    match file_path {
        Some(path) if !path.is_empty() && is_managed_file(path) => {
            pre_tool_deny(DENY_WORKFLOW_MESSAGE)
        }
        _ => empty_hook_result(),
    }
}

fn pre_tool_bash_guard_decision(payload: Option<&Map<String, Value>>) -> Value {
    let Some(payload) = payload else {
        return pre_tool_deny(
            "uni-edit hook could not parse Bash input. next_action: retry the operation or run uni-edit doctor.",
        );
    };
    let command = hook_tool_input(payload)
        .and_then(|input| input.get("command"))
        .and_then(Value::as_str);
    let Some(command) = command.filter(|value| !value.is_empty()) else {
        return empty_hook_result();
    };

    if contains_uni_edit_invocation(command) {
        if !allows_compound_uni_edit(command) {
            return pre_tool_deny(
                "Unsafe mixed Bash command. next_action: run one uni-edit command, or chain only uni-edit subcommands without output redirects or substitutions.",
            );
        }
        return empty_hook_result();
    }
    if has_write_pattern(command, 0) && command_targets_managed_file(command) {
        return pre_tool_deny(BASH_DENY_MESSAGE);
    }
    empty_hook_result()
}

fn post_tool_verify_decision(payload: Option<&Map<String, Value>>) -> Value {
    let Some(payload) = payload else {
        return post_tool_context(
            "uni-edit could not parse PostToolUse input. next_action: run uni-edit verify --changed --agent.",
        );
    };
    let tool_name = payload.get("tool_name").and_then(Value::as_str);
    let tool_input = hook_tool_input(payload);

    // Claude Code names its tools Edit / Write / Bash; Devin names the same
    // tools edit / write / exec with the same input fields (A94).
    if matches!(tool_name, Some("Edit" | "Write" | "edit" | "write")) {
        let file_path = tool_input
            .and_then(|input| input.get("file_path"))
            .and_then(Value::as_str);
        let Some(file_path) = file_path.filter(|value| !value.is_empty()) else {
            return empty_hook_result();
        };
        if !is_managed_file(file_path) {
            return empty_hook_result();
        }
        let result = verify_file_result(file_path);
        if result.get("ok").and_then(Value::as_bool) != Some(true) {
            let report = format_verify_issues(&result);
            return post_tool_context(&format!(
                "uni-edit verify failed after {}: {}. next_action: re-read the file with --agent and repair through uni-edit.",
                tool_name.unwrap_or("write"),
                report
            ));
        }
        return empty_hook_result();
    }

    if matches!(tool_name, Some("Bash" | "exec")) {
        let command = tool_input
            .and_then(|input| input.get("command"))
            .and_then(Value::as_str);
        let Some(_) = command.filter(|value| bash_should_verify_changed(value)) else {
            return empty_hook_result();
        };
        let result = verify_changed_result();
        let mut messages = scoped_managed_issues(&result);
        if result.get("ok").and_then(Value::as_bool) == Some(false) && messages.is_empty() {
            let fallback = format_verify_issues(&result);
            if !fallback.is_empty() {
                messages.push(fallback);
            }
        }
        let messages = filter_new_messages(messages);
        if !messages.is_empty() {
            return post_tool_context(&format!(
                "uni-edit verify found managed-file issues: {}. next_action: re-read affected files with --agent and repair through uni-edit.",
                messages.join(" | ")
            ));
        }
    }

    empty_hook_result()
}

fn verify_file_result(file_path: &str) -> Map<String, Value> {
    match verify::verify_file(Path::new(file_path), None) {
        Ok(result) => result,
        Err(error) => {
            let mut result = Map::new();
            result.insert("ok".to_string(), json!(false));
            result.insert("error".to_string(), json!(error.code));
            result.insert("message".to_string(), json!(error.message));
            result.insert("path".to_string(), json!(file_path));
            result
        }
    }
}

fn verify_changed_result() -> Map<String, Value> {
    let start = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match verify_changed::verify_changed(&start, None, false, &RealProcessRunner) {
        Ok(result) => result,
        Err(error) => {
            let mut result = Map::new();
            result.insert("ok".to_string(), json!(false));
            result.insert("error".to_string(), json!(error.code));
            result.insert("message".to_string(), json!(error.message));
            result.insert("files".to_string(), Value::Array(Vec::new()));
            result
        }
    }
}

fn is_managed_file(file_path: &str) -> bool {
    match profile::path_policy(Path::new(file_path), None) {
        Ok(policy) => policy.get("state").and_then(Value::as_str) != Some("unmanaged"),
        Err(_) => true,
    }
}

fn format_verify_issues(result: &Map<String, Value>) -> String {
    let path = result
        .get("path")
        .and_then(Value::as_str)
        .or_else(|| {
            result
                .get("profile")
                .and_then(Value::as_object)
                .and_then(|profile| profile.get("path"))
                .and_then(Value::as_str)
        })
        .unwrap_or("unknown");
    let mut issues = result
        .get("issues")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(value_text)
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if issues.is_empty()
        && let Some(message) = result.get("message").and_then(Value::as_str)
    {
        issues.push(message.to_string());
    }
    if issues.is_empty() {
        String::new()
    } else {
        format!("{path}: {}", issues.join("; "))
    }
}

fn value_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
}

fn scoped_managed_issues(result: &Map<String, Value>) -> Vec<String> {
    let mut messages = Vec::new();
    let Some(files) = result.get("files").and_then(Value::as_array) else {
        return messages;
    };
    for item in files {
        let Some(item) = item.as_object() else {
            continue;
        };
        if item.get("ok").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(path) = item.get("path").and_then(Value::as_str) else {
            continue;
        };
        if is_managed_file(path) {
            let message = format_verify_issues(item);
            if !message.is_empty() {
                messages.push(message);
            }
        }
    }
    messages
}

fn session_dedup_key() -> String {
    for name in [
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_SESSION_ID",
        "CLAUDE_PROJECT_DIR",
    ] {
        if let Ok(value) = env::var(name)
            && !value.trim().is_empty()
        {
            return value.trim().to_string();
        }
    }
    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .to_string_lossy()
        .to_string()
}

fn dedup_state_path() -> PathBuf {
    let digest = Sha256::digest(session_dedup_key().as_bytes());
    let short = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    env::temp_dir().join(format!("uni-edit-verify-dedup-{short}.txt"))
}

fn filter_new_messages(messages: Vec<String>) -> Vec<String> {
    if messages.is_empty() {
        return Vec::new();
    }
    let state_path = dedup_state_path();
    let mut seen = fs::read_to_string(&state_path)
        .ok()
        .map(|text| {
            text.lines()
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect::<HashSet<_>>()
        })
        .unwrap_or_default();
    let mut new_messages = Vec::new();
    for message in messages {
        if seen.insert(message.clone()) {
            new_messages.push(message);
        }
    }
    if !new_messages.is_empty()
        && let Ok(mut stream) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&state_path)
    {
        for message in &new_messages {
            let _ = writeln!(stream, "{message}");
        }
    }
    new_messages
}

fn shell_tokens(command: &str) -> Vec<String> {
    let chars = command.chars().collect::<Vec<_>>();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote = None;
    let mut index = 0;

    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if ch == active {
                quote = None;
                started = true;
                index += 1;
                continue;
            }
            if ch == '\\' && active == '"' && index + 1 < chars.len() {
                current.push(chars[index + 1]);
                started = true;
                index += 2;
                continue;
            }
            current.push(ch);
            started = true;
            index += 1;
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            started = true;
            index += 1;
            continue;
        }
        if ch == '\\' && index + 1 < chars.len() {
            current.push(chars[index + 1]);
            started = true;
            index += 2;
            continue;
        }
        if ch.is_whitespace() {
            if started {
                tokens.push(std::mem::take(&mut current));
                started = false;
            }
            index += 1;
            continue;
        }
        if "|&;<>".contains(ch) {
            if started {
                tokens.push(std::mem::take(&mut current));
                started = false;
            }
            let mut punctuation = String::new();
            while index < chars.len() && "|&;<>".contains(chars[index]) {
                punctuation.push(chars[index]);
                index += 1;
            }
            tokens.push(punctuation);
            continue;
        }
        current.push(ch);
        started = true;
        index += 1;
    }

    if quote.is_some() {
        return Vec::new();
    }
    if started {
        tokens.push(current);
    }
    tokens
}

fn heredoc_specs(line: &str) -> Vec<HeredocSpec> {
    let chars = line.chars().collect::<Vec<_>>();
    let mut specs = Vec::new();
    let mut quote = None;
    let mut index = 0;

    while index + 1 < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            } else if ch == '\\' && active == '"' {
                index += 1;
            }
            index += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            index += 1;
            continue;
        }
        if ch != '<' || chars[index + 1] != '<' || chars.get(index + 2) == Some(&'<') {
            index += 1;
            continue;
        }

        index += 2;
        let strip_tabs = chars.get(index) == Some(&'-');
        if strip_tabs {
            index += 1;
        }
        while chars.get(index).is_some_and(|value| value.is_whitespace()) {
            index += 1;
        }
        let delimiter_quote = chars
            .get(index)
            .copied()
            .filter(|value| *value == '\'' || *value == '"');
        if delimiter_quote.is_some() {
            index += 1;
        }
        let start = index;
        while index < chars.len() {
            let value = chars[index];
            if delimiter_quote == Some(value)
                || (delimiter_quote.is_none() && (value.is_whitespace() || ";&|<>".contains(value)))
            {
                break;
            }
            index += 1;
        }
        let delimiter = chars[start..index].iter().collect::<String>();
        if delimiter_quote.is_some() && index < chars.len() {
            index += 1;
        }
        if !delimiter.is_empty() {
            specs.push(HeredocSpec {
                delimiter,
                strip_tabs,
                quoted: delimiter_quote.is_some(),
            });
        }
    }
    specs
}

fn strip_heredoc_bodies(command: &str) -> String {
    let lines = command.lines().collect::<Vec<_>>();
    let mut retained = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        retained.push(line);
        let specs = heredoc_specs(line);
        index += 1;
        for spec in specs {
            if !spec.quoted {
                return command.to_string();
            }
            let mut found = false;
            while index < lines.len() {
                let candidate = if spec.strip_tabs {
                    lines[index].trim_start_matches('\t')
                } else {
                    lines[index]
                };
                index += 1;
                if candidate == spec.delimiter {
                    found = true;
                    break;
                }
            }
            if !found {
                return command.to_string();
            }
        }
    }
    retained.join("\n")
}

fn split_compound_segments(command: &str) -> Vec<String> {
    let stripped = strip_heredoc_bodies(command);
    let chars = stripped.chars().collect::<Vec<_>>();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut index = 0;

    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && index + 1 < chars.len() {
            current.push(ch);
            current.push(chars[index + 1]);
            index += 2;
        } else if ch == '\'' {
            current.push(ch);
            index += 1;
            while index < chars.len() && chars[index] != '\'' {
                current.push(chars[index]);
                index += 1;
            }
            if index < chars.len() {
                current.push(chars[index]);
                index += 1;
            }
        } else if ch == '"' {
            current.push(ch);
            index += 1;
            while index < chars.len() && chars[index] != '"' {
                if chars[index] == '\\' && index + 1 < chars.len() {
                    current.push(chars[index]);
                    current.push(chars[index + 1]);
                    index += 2;
                } else {
                    current.push(chars[index]);
                    index += 1;
                }
            }
            if index < chars.len() {
                current.push(chars[index]);
                index += 1;
            }
        } else if ch == '#' && (index == 0 || chars[index - 1].is_whitespace()) {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
        } else if ";&|(){}\n".contains(ch) {
            let segment = current.trim();
            if !segment.is_empty() {
                segments.push(segment.to_string());
            }
            current.clear();
            index += 1;
            if index < chars.len() && chars[index] == ch && ";&|".contains(ch) {
                index += 1;
            }
        } else {
            current.push(ch);
            index += 1;
        }
    }

    let segment = current.trim();
    if !segment.is_empty() {
        segments.push(segment.to_string());
    }
    segments
}

fn contains_command_substitution(command: &str) -> bool {
    let chars = command.chars().collect::<Vec<_>>();
    let mut quote = None;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && quote != Some('\'') && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        if ch == '\'' && quote != Some('"') {
            quote = if quote == Some('\'') {
                None
            } else {
                Some('\'')
            };
            index += 1;
            continue;
        }
        if ch == '"' && quote != Some('\'') {
            quote = if quote == Some('"') { None } else { Some('"') };
            index += 1;
            continue;
        }
        if quote != Some('\'') {
            if ch == '`' {
                return true;
            }
            if index + 1 < chars.len()
                && matches!(
                    (chars[index], chars[index + 1]),
                    ('$', '(') | ('<', '(') | ('>', '(')
                )
            {
                return true;
            }
        }
        index += 1;
    }
    false
}

fn contains_unquoted_output_redirect(command: &str) -> bool {
    let chars = command.chars().collect::<Vec<_>>();
    let mut quote = None;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && quote != Some('\'') && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        if ch == '\'' && quote != Some('"') {
            quote = if quote == Some('\'') {
                None
            } else {
                Some('\'')
            };
            index += 1;
            continue;
        }
        if ch == '"' && quote != Some('\'') {
            quote = if quote == Some('"') { None } else { Some('"') };
            index += 1;
            continue;
        }
        if ch == '>' && quote.is_none() {
            return true;
        }
        index += 1;
    }
    false
}

fn command_substitution_bodies(command: &str) -> Vec<String> {
    let chars = command.chars().collect::<Vec<_>>();
    let mut bodies = Vec::new();
    let mut quote = None;
    let mut index = 0;

    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && quote != Some('\'') && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        if ch == '\'' && quote != Some('"') {
            quote = if quote == Some('\'') {
                None
            } else {
                Some('\'')
            };
            index += 1;
            continue;
        }
        if ch == '"' && quote != Some('\'') {
            quote = if quote == Some('"') { None } else { Some('"') };
            index += 1;
            continue;
        }
        if quote == Some('\'') {
            index += 1;
            continue;
        }
        if ch == '`' {
            let mut end = index + 1;
            while end < chars.len() {
                if chars[end] == '\\' && end + 1 < chars.len() {
                    end += 2;
                } else if chars[end] == '`' {
                    bodies.push(chars[index + 1..end].iter().collect());
                    index = end + 1;
                    break;
                } else {
                    end += 1;
                }
            }
            if end >= chars.len() {
                index += 1;
            }
            continue;
        }

        let is_prefix = index + 1 < chars.len()
            && matches!(
                (chars[index], chars[index + 1]),
                ('$', '(') | ('<', '(') | ('>', '(')
            );
        let is_arithmetic = index + 2 < chars.len()
            && chars[index] == '$'
            && chars[index + 1] == '('
            && chars[index + 2] == '(';
        if !is_prefix || is_arithmetic {
            index += 1;
            continue;
        }
        let mut depth = 1usize;
        let mut nested_quote = None;
        let mut end = index + 2;
        while end < chars.len() {
            let nested = chars[end];
            if nested == '\\' && nested_quote != Some('\'') && end + 1 < chars.len() {
                end += 2;
                continue;
            }
            if nested == '\'' && nested_quote != Some('"') {
                nested_quote = if nested_quote == Some('\'') {
                    None
                } else {
                    Some('\'')
                };
                end += 1;
                continue;
            }
            if nested == '"' && nested_quote != Some('\'') {
                nested_quote = if nested_quote == Some('"') {
                    None
                } else {
                    Some('"')
                };
                end += 1;
                continue;
            }
            if nested_quote.is_none() {
                if nested == '(' {
                    depth += 1;
                } else if nested == ')' {
                    depth -= 1;
                    if depth == 0 {
                        bodies.push(chars[index + 2..end].iter().collect());
                        index = end + 1;
                        break;
                    }
                }
            }
            end += 1;
        }
        if end >= chars.len() {
            index += 2;
        }
    }
    bodies
}

fn is_output_redirect_token(token: &str) -> bool {
    token.contains('>')
        && !token.starts_with("<<")
        && token
            .chars()
            .all(|character| "0123456789&>|".contains(character))
}

fn is_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn executable_name(token: &str) -> &str {
    token.rsplit(['/', '\\']).next().unwrap_or(token)
}

fn uni_edit_segment_subcommand(segment: &str, require_safe: bool) -> Option<String> {
    let tokens = shell_tokens(segment);
    if tokens.is_empty() {
        return None;
    }
    let mut index = 0;
    while index < tokens.len() && is_assignment(&tokens[index]) {
        index += 1;
    }
    if index + 1 >= tokens.len() {
        return None;
    }
    if !matches!(
        executable_name(&tokens[index]),
        "uni-edit" | "uni-edit.exe" | "uni-edit.py"
    ) {
        return None;
    }
    let subcommand = tokens[index + 1].as_str();
    if !UNI_EDIT_SUBCOMMANDS.contains(&subcommand) {
        return None;
    }
    if require_safe
        && (contains_command_substitution(segment) || contains_unquoted_output_redirect(segment))
    {
        return None;
    }
    Some(subcommand.to_string())
}

fn contains_uni_edit_invocation(command: &str) -> bool {
    split_compound_segments(command)
        .iter()
        .any(|segment| uni_edit_segment_subcommand(segment, false).is_some())
}

fn is_uni_edit_command(command: &str) -> bool {
    let segments = split_compound_segments(command);
    !segments.is_empty()
        && segments
            .iter()
            .all(|segment| uni_edit_segment_subcommand(segment, true).is_some())
}

fn is_uni_edit_write_command(command: &str) -> bool {
    if !is_uni_edit_command(command) {
        return false;
    }
    for segment in split_compound_segments(command) {
        let tokens = shell_tokens(&segment);
        let Some(subcommand) = uni_edit_segment_subcommand(&segment, true) else {
            continue;
        };
        let options_end = tokens
            .iter()
            .position(|token| token == "--")
            .unwrap_or(tokens.len());
        let option_tokens = &tokens[..options_end];
        let is_help = option_tokens
            .iter()
            .any(|token| token == "-h" || token == "--help");
        let is_dry_run = matches!(subcommand.as_str(), "apply" | "patch")
            && option_tokens.iter().any(|token| token == "--dry-run");
        if matches!(
            subcommand.as_str(),
            "create" | "patch" | "replace" | "apply"
        ) && !is_help
            && !is_dry_run
        {
            return true;
        }
    }
    false
}

fn bash_should_verify_changed(command: &str) -> bool {
    if is_uni_edit_command(command) {
        return is_uni_edit_write_command(command);
    }
    is_uni_edit_write_command(command) || has_write_pattern(command, 0)
}

fn allows_compound_uni_edit(command: &str) -> bool {
    !contains_uni_edit_invocation(command) || is_uni_edit_command(command)
}

fn command_parts(segment: &str) -> (String, Vec<String>) {
    let tokens = shell_tokens(segment);
    if tokens.is_empty() {
        return (String::new(), Vec::new());
    }
    let mut index = 0;
    while index < tokens.len() && is_assignment(&tokens[index]) {
        index += 1;
    }
    while index < tokens.len()
        && matches!(
            executable_name(&tokens[index]),
            "command" | "builtin" | "exec" | "nohup"
        )
    {
        index += 1;
    }
    if index >= tokens.len() {
        return (String::new(), Vec::new());
    }
    (
        executable_name(&tokens[index]).to_string(),
        tokens[index + 1..].to_vec(),
    )
}

fn redirect_targets(command: &str) -> Vec<String> {
    let tokens = shell_tokens(&strip_heredoc_bodies(command));
    let mut targets = Vec::new();
    for pair in tokens.windows(2) {
        if !is_output_redirect_token(&pair[0]) {
            continue;
        }
        let target = &pair[1];
        if target.chars().all(|character| character.is_ascii_digit())
            || matches!(
                target.as_str(),
                "-" | "/dev/null" | "/dev/stdout" | "/dev/stderr"
            )
        {
            continue;
        }
        if !target.is_empty() && !target.chars().any(|character| ";&|<>".contains(character)) {
            targets.push(target.clone());
        }
    }
    targets
}

fn embedded_shell_commands(command: &str) -> Vec<String> {
    let mut embedded = command_substitution_bodies(command);
    for segment in split_compound_segments(command) {
        let (executable, arguments) = command_parts(&segment);
        if matches!(executable.as_str(), "sh" | "bash" | "dash" | "ksh" | "zsh") {
            for pair in arguments.windows(2) {
                if pair[0] == "-c" || (pair[0].starts_with('-') && pair[0][1..].contains('c')) {
                    embedded.push(pair[1].clone());
                    break;
                }
            }
        } else if executable == "eval" && !arguments.is_empty() {
            embedded.push(arguments.join(" "));
        }
    }
    embedded
}

fn plain_operands(arguments: &[String]) -> Vec<String> {
    let mut operands = Vec::new();
    let mut skip_redirect_target = false;
    let mut options_done = false;
    for argument in arguments {
        if skip_redirect_target {
            skip_redirect_target = false;
            continue;
        }
        if is_output_redirect_token(argument) || argument.starts_with('<') {
            skip_redirect_target = true;
            continue;
        }
        if argument == "--" {
            options_done = true;
            continue;
        }
        if !options_done && argument.starts_with('-') {
            continue;
        }
        operands.push(argument.clone());
    }
    operands
}

fn utility_write_targets(executable: &str, arguments: &[String]) -> Vec<String> {
    let operands = plain_operands(arguments);
    if executable == "cp" {
        for pair in arguments.windows(2) {
            if matches!(pair[0].as_str(), "-t" | "--target-directory") {
                return vec![pair[1].clone()];
            }
        }
        for argument in arguments {
            if let Some(value) = argument.strip_prefix("--target-directory=") {
                return vec![value.to_string()];
            }
        }
        return operands.last().cloned().into_iter().collect();
    }
    if matches!(executable, "install" | "rsync") {
        return operands.last().cloned().into_iter().collect();
    }
    if executable == "mv" {
        return operands;
    }
    if matches!(
        executable,
        "truncate"
            | "touch"
            | "rm"
            | "unlink"
            | "ln"
            | "chmod"
            | "chown"
            | "chgrp"
            | "tee"
            | "sponge"
    ) {
        return operands;
    }
    if executable == "dd" {
        return arguments
            .iter()
            .filter_map(|argument| argument.strip_prefix("of="))
            .filter(|target| *target != "/dev/null")
            .map(str::to_string)
            .collect();
    }
    if executable == "sed"
        && arguments
            .iter()
            .any(|argument| argument == "-i" || argument.starts_with("-i"))
    {
        return if operands.len() > 1 {
            operands[1..].to_vec()
        } else {
            operands
        };
    }
    if executable == "perl"
        && arguments
            .iter()
            .filter(|argument| argument.starts_with('-'))
            .any(|argument| argument[1..].contains('i'))
    {
        return operands
            .into_iter()
            .filter(|argument| !argument.starts_with("s/") && !argument.starts_with("s\\"))
            .collect();
    }
    if matches!(executable, "curl" | "wget") {
        let mut targets = Vec::new();
        for pair in arguments.windows(2) {
            if matches!(pair[0].as_str(), "-o" | "--output" | "-O") {
                targets.push(pair[1].clone());
            }
        }
        for argument in arguments {
            if let Some(value) = argument.strip_prefix("--output=") {
                targets.push(value.to_string());
            }
        }
        return targets;
    }
    Vec::new()
}

fn literal_regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("native hook regex literals must compile")
}

fn has_write_pattern(command: &str, depth: usize) -> bool {
    if depth > 3 {
        return false;
    }
    let patterns = [
        r#"\bopen\(\s*['"][^'"]+['"]\s*,\s*['"][^'"]*[wax+]"#,
        r#"\.write(?:_text|_bytes)?\s*\("#,
        r#"\b(?:write|append)File(?:Sync)?\s*\("#,
        r#"\bcreateWriteStream\s*\("#,
        r#"\bFile\.(?:write|open)\s*\("#,
    ];
    if patterns
        .iter()
        .any(|pattern| literal_regex(pattern).is_match(command))
    {
        return true;
    }
    if !redirect_targets(command).is_empty() {
        return true;
    }
    for segment in split_compound_segments(command) {
        let (executable, arguments) = command_parts(&segment);
        if WRITE_UTILITIES.contains(&executable.as_str())
            || !utility_write_targets(&executable, &arguments).is_empty()
        {
            return true;
        }
    }
    embedded_shell_commands(command)
        .iter()
        .any(|embedded| has_write_pattern(embedded, depth + 1))
}

fn extract_candidate_paths(command: &str, depth: usize) -> Vec<String> {
    let mut paths = Vec::new();
    let mut add = |raw: &str| {
        let cleaned = raw
            .trim()
            .trim_matches(|character| matches!(character, '"' | '\'' | '`'))
            .to_string();
        if cleaned.is_empty()
            || cleaned.starts_with('-')
            || cleaned.chars().all(|character| character.is_ascii_digit())
            || matches!(
                cleaned.as_str(),
                "/dev/null" | "/dev/stdout" | "/dev/stderr"
            )
        {
            return;
        }
        paths.push(cleaned);
    };

    for target in redirect_targets(command) {
        add(&target);
    }
    for segment in split_compound_segments(command) {
        let (executable, arguments) = command_parts(&segment);
        for target in utility_write_targets(&executable, &arguments) {
            add(&target);
        }
    }

    let patterns = [
        r#"\bopen\(\s*['"]([^'"]+)['"]\s*,\s*['"][^'"]*[wax+]"#,
        r#"\bPath\(\s*['"]([^'"]+)['"]\s*\)\s*\.\s*write(?:_text|_bytes)\s*\("#,
        r#"\b(?:write|append)File(?:Sync)?\(\s*['"]([^'"]+)['"]"#,
        r#"\bcreateWriteStream\(\s*['"]([^'"]+)['"]"#,
        r#"\bFile\.(?:write|open)\(\s*['"]([^'"]+)['"]"#,
    ];
    for pattern in patterns {
        let regex = literal_regex(pattern);
        for captures in regex.captures_iter(command) {
            if let Some(path) = captures.get(1) {
                add(path.as_str());
            }
        }
    }

    if depth < 3 {
        for embedded in embedded_shell_commands(command) {
            for target in extract_candidate_paths(&embedded, depth + 1) {
                add(&target);
            }
        }
    }

    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

fn expand_tilde(path: &str) -> PathBuf {
    if path == "~"
        && let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

fn command_targets_managed_file(command: &str) -> bool {
    extract_candidate_paths(command, 0)
        .iter()
        .map(|path| config::resolve_lexical(&expand_tilde(path)))
        .any(|path| is_managed_file(&path.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_aware_write_detection_matches_hook_contract() {
        let safe = [
            r#"git commit -m "Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>""#,
            "git commit -m 'ticket: foo > bar'",
            r#"echo "x > y""#,
            r#"echo "x >> y""#,
            r#"echo "foo \\u003e bar""#,
            r#"echo \\u003e file.txt"#,
            "echo hi 2>/dev/null",
        ];
        for command in safe {
            assert!(!has_write_pattern(command, 0), "{command}");
        }

        let writes = [
            "echo hi > /tmp/out.txt",
            "echo hi >> /tmp/out.txt",
            "echo hi 2> managed.txt",
            r#"python3 -c 'open("managed.txt","w").write("x")'"#,
            r#"bash -c "echo x | tee managed.txt""#,
            "cp source.txt managed.txt",
            "truncate -s 0 managed.txt",
            "dd if=/dev/null of=managed.txt",
        ];
        for command in writes {
            assert!(has_write_pattern(command, 0), "{command}");
        }
    }

    #[test]
    fn only_safe_native_compounds_are_allowed() {
        let allowed = [
            "uni-edit read file.txt --json",
            "uni-edit read file.txt --find anchor --agent",
            "uni-edit read --continue uec2.abc_def-123.xyz --agent",
            "uni-edit read file.txt --find 'a > b; c | d < e $()' --agent",
            "uni-edit read file.txt --find '>' --agent",
            r#"uni-edit read file.txt --find "a > b" --agent"#,
            "uni-edit read file.txt --json && uni-edit verify file.txt --json",
            "uni-edit preview edit.json --agent && uni-edit diff file.txt --agent",
            "uni-edit read 'name;with|operators.txt' --json",
            "uni-edit apply - --json <<'JSON'\n{\"file\":\"x\",\"edits\":[]}\nJSON",
        ];
        for command in allowed {
            assert!(allows_compound_uni_edit(command), "{command}");
        }

        let denied = [
            "uni-edit replace file.txt --old a --new b && git commit -m msg",
            "uni-edit read file.txt --json; git status",
            "uni-edit read file.txt --json || true",
            "uni-edit read file.txt --json | tee file.txt",
            "uni-edit read file.txt --json & git status",
            "uni-edit read file.txt --json\ngit status",
            "uni-edit read file.txt --json > file.txt",
            "uni-edit read file.txt --find anchor --agent > output.json",
            "uni-edit read --continue uec2.abc.xyz --agent > output.json",
            r#"uni-edit read --continue "$(cp source.txt file.txt)" --agent"#,
            r#"uni-edit read file.txt --find "$(cp source.txt file.txt)" --agent"#,
            r#"uni-edit read "$(cp source.txt file.txt)" --json"#,
            "uni-edit apply - --json <<'JSON'\n{}\nJSON\ncp source.txt file.txt",
            "uni-edit patch sample.txt - --expect-hash abc --agent <<PATCH\n@@ -1 +1 @@\n-a\n+b\nPATCH",
        ];
        for command in denied {
            assert!(!allows_compound_uni_edit(command), "{command}");
        }
    }

    #[test]
    fn changed_verification_is_limited_to_real_writes() {
        let no_verify = [
            "uni-edit read file.txt --json",
            "uni-edit read file.txt --find anchor --agent",
            "uni-edit read file.txt --find=--dry-run --agent",
            "uni-edit read file.txt --find 'a > b; c | d' --agent",
            "uni-edit inspect file.txt --json",
            "uni-edit verify file.txt --json",
            "uni-edit preview edit.json --agent",
            "uni-edit diff file.txt --agent",
            "uni-edit apply edit.json --dry-run --agent",
            "uni-edit init --scan --agent",
            "uni-edit config check --agent",
            "uni-edit explain file.txt --agent",
            "uni-edit doctor --agent",
            "uni-edit create --help",
            "uni-edit patch sample.txt change.diff --expect-hash abc --dry-run --agent",
            "uni-edit patch --help",
            "uni-edit replace --help",
            "uni-edit apply --help",
            "ls -la LegacySrc",
            "echo $CLAUDE_PLUGIN_ROOT 2>/dev/null || true",
        ];
        for command in no_verify {
            assert!(!bash_should_verify_changed(command), "{command}");
        }

        let verify = [
            "uni-edit create new.txt --content hello --agent",
            "uni-edit patch sample.txt change.diff --expect-hash abc --agent",
            "uni-edit patch sample.txt - --expect-hash abc --agent <<'PATCH'\n@@ -1 +1 @@\n-a\n+--dry-run\nPATCH",
            "uni-edit patch --expect-hash abc sample.txt -- --dry-run",
            "uni-edit patch --expect-hash abc sample.txt -- --help",
            "uni-edit replace file.txt --old-file /tmp/o --new-file /tmp/n",
            "uni-edit apply edit.json --agent",
            "uni-edit apply - --agent <<'JSON'\n{\"file\":\"x\",\"edits\":[{\"new\":\"--dry-run\"}]}\nJSON",
            "uni-edit apply -- --dry-run",
            "echo hi > /tmp/out.txt",
            "cp source.txt target.txt",
            "truncate -s 0 target.txt",
            "dd if=/dev/null of=target.txt",
            "touch target.txt",
            "rm target.txt",
            "sed -i 's/a/b/' file.txt",
            r#"python3 -c 'open("target.txt","w").write("x")'"#,
            r#"node -e 'require("fs").writeFileSync("target.txt", "x")'"#,
        ];
        for command in verify {
            assert!(bash_should_verify_changed(command), "{command}");
        }
    }

    #[test]
    fn heredoc_parser_strips_only_literal_bodies() {
        let literal = "uni-edit patch x - --agent <<'PATCH'\n$(touch x) | > &&\nPATCH";
        assert_eq!(
            strip_heredoc_bodies(literal),
            "uni-edit patch x - --agent <<'PATCH'"
        );
        assert!(allows_compound_uni_edit(literal));

        let expanding = "uni-edit patch x - --agent <<PATCH\n@@ -1 +1 @@\n-a\n+b\nPATCH";
        assert_eq!(strip_heredoc_bodies(expanding), expanding);
        assert!(!allows_compound_uni_edit(expanding));
    }

    #[test]
    fn substitutions_are_extracted_without_trusting_quotes() {
        assert_eq!(
            command_substitution_bodies(r#"echo "$(cp a b)" `truncate -s 0 c`"#),
            vec!["cp a b", "truncate -s 0 c"]
        );
        assert!(command_substitution_bodies("echo '$(cp a b)'").is_empty());
    }

    #[test]
    fn malformed_hook_input_fails_closed() {
        let result = run_hook("pre-tool-guard", b"{").expect("hook response");
        assert_eq!(result["hookSpecificOutput"]["permissionDecision"], "deny");
        let result = run_hook("post-tool-verify", b"[]").expect("hook response");
        assert!(
            result["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .is_some_and(|value| value.contains("could not parse"))
        );
    }
}
