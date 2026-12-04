use crate::{
    apply_cli, create_cli, diagnostic_cli, diff_cli, doctor_cli, hook_cli, init_cli, patch_cli,
    replace_cli,
};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use uni_edit_rs::{ReadArgs, UeResult, UniEditError, config, help, jsonu, profile, read};

pub fn dispatch(argv: &[String]) -> UeResult<u8> {
    let command = argv.first().map(String::as_str).unwrap_or("");
    match command {
        "-h" | "--help" => {
            help::print(help::ROOT);
            Ok(0)
        }
        "read" if help::requested(&argv[1..]) => {
            help::print(help::READ);
            Ok(0)
        }
        "create" if help::requested(&argv[1..]) => {
            help::print(help::CREATE);
            Ok(0)
        }
        "init" if help::requested(&argv[1..]) => {
            help::print(help::INIT);
            Ok(0)
        }
        "replace" if help::requested(&argv[1..]) => {
            help::print(help::REPLACE);
            Ok(0)
        }
        "patch" if help::requested(&argv[1..]) => {
            help::print(help::PATCH);
            Ok(0)
        }
        "apply" if help::requested(&argv[1..]) => {
            help::print(help::APPLY);
            Ok(0)
        }
        "preview" if help::requested(&argv[1..]) => {
            help::print(help::PREVIEW);
            Ok(0)
        }
        "inspect" if help::requested(&argv[1..]) => {
            help::print(help::INSPECT);
            Ok(0)
        }
        "policy" if help::requested(&argv[1..]) => {
            help::print(help::POLICY);
            Ok(0)
        }
        "explain" if help::requested(&argv[1..]) => {
            help::print(help::EXPLAIN);
            Ok(0)
        }
        "doctor" if help::requested(&argv[1..]) => {
            help::print(help::DOCTOR);
            Ok(0)
        }
        "diff" if help::requested(&argv[1..]) => {
            help::print(help::DIFF);
            Ok(0)
        }
        "verify" if help::requested(&argv[1..]) => {
            help::print(help::VERIFY);
            Ok(0)
        }
        "config"
            if argv.get(1).map(String::as_str) == Some("check") && help::requested(&argv[2..]) =>
        {
            help::print(help::CONFIG_CHECK);
            Ok(0)
        }
        "config" if help::requested(&argv[1..]) => {
            help::print(help::CONFIG);
            Ok(0)
        }
        "read" => read::run_read(parse_read_args(&argv[1..])?),
        "create" => create_cli::run_create(&argv[1..]),
        "init" => init_cli::run_init(&argv[1..]),
        "replace" => replace_cli::run_replace(&argv[1..]),
        "patch" => patch_cli::run_patch(&argv[1..]),
        "apply" => apply_cli::run_apply(&argv[1..], false),
        "preview" => apply_cli::run_apply(&argv[1..], true),
        "inspect" => run_inspect(&argv[1..]),
        "config" => run_config_check(&argv[1..]),
        "policy" => run_policy(&argv[1..]),
        "explain" => diagnostic_cli::run_explain(&argv[1..]),
        "doctor" => doctor_cli::run_doctor(&argv[1..]),
        "__hook" => hook_cli::run_hook(&argv[1..]),
        "diff" => diff_cli::run_diff(&argv[1..]),
        "verify" => diagnostic_cli::run_verify(&argv[1..]),
        "--version" => {
            println!("uni-edit {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        // Whole-code audit round 2: the cutover-era wording claimed the Rust
        // core lacked the command, which is no longer true for anything the
        // typed MCP surface exposes. Name the surface split where it exists
        // and otherwise say plainly that the command is unknown.
        "resolve_patch" => Err(UniEditError::new(
            "invalid_arguments",
            "resolve_patch is exposed on the typed MCP surface (uni_edit_resolve_patch); the CLI does not offer it yet",
        )),
        _ => Err(UniEditError::new(
            "invalid_arguments",
            format!("unknown command: {command}; run uni-edit --help to list commands"),
        )),
    }
}

pub fn parse_read_args(rest: &[String]) -> UeResult<ReadArgs> {
    let mut args = ReadArgs::default();
    let mut index = 0;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" => args.agent = true,
            "--json" => args.json = true,
            "--config" => args.config = Some(flag_value(rest, &mut index, attached)?),
            "--lines" => args.lines = Some(flag_value(rest, &mut index, attached)?),
            "--find" => args.find = Some(flag_value(rest, &mut index, attached)?),
            "--continue" => args.continuation = Some(flag_value(rest, &mut index, attached)?),
            "--context" => args.context = Some(int_value(rest, &mut index, attached, "--context")?),
            "--occurrence" => {
                args.occurrence = Some(int_value(rest, &mut index, attached, "--occurrence")?)
            }
            "--within-lines" => {
                let spec = flag_value(rest, &mut index, attached)?;
                args.narrowing.within_lines =
                    Some(uni_edit_rs::narrowing::parse_within_lines_spec(&spec)?);
            }
            "--after-anchor" => {
                args.narrowing.after_anchor = Some(flag_value(rest, &mut index, attached)?);
            }
            "--before-anchor" => {
                args.narrowing.before_anchor = Some(flag_value(rest, &mut index, attached)?);
            }
            "--enclosing" => {
                args.narrowing.enclosing = Some(flag_value(rest, &mut index, attached)?);
            }
            "--context-before" => {
                args.narrowing.context_before = Some(flag_value(rest, &mut index, attached)?);
            }
            "--context-after" => {
                args.narrowing.context_after = Some(flag_value(rest, &mut index, attached)?);
            }
            "--max-bytes" => {
                args.max_bytes = Some(int_value(rest, &mut index, attached, "--max-bytes")?)
            }
            "--max-tokens" => {
                args.max_tokens = Some(int_value(rest, &mut index, attached, "--max-tokens")?)
            }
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

pub fn split_flag(raw: &str) -> (&str, Option<&str>) {
    if let Some(position) = raw.find('=')
        && raw.starts_with("--")
    {
        return (&raw[..position], Some(&raw[position + 1..]));
    }
    (raw, None)
}

pub fn flag_value(rest: &[String], index: &mut usize, attached: Option<&str>) -> UeResult<String> {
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

pub fn int_value(
    rest: &[String],
    index: &mut usize,
    attached: Option<&str>,
    flag: &str,
) -> UeResult<i64> {
    let text = flag_value(rest, index, attached)?;
    text.parse::<i64>().map_err(|_| {
        UniEditError::new(
            "invalid_arguments",
            format!("argument {flag}: invalid int value: '{text}'"),
        )
    })
}

pub struct CommonArgs {
    pub positional: Option<String>,
    config: Option<String>,
    field: Option<String>,
    agent: bool,
    json: bool,
}

pub fn parse_common_args(rest: &[String], allow_field: bool) -> UeResult<CommonArgs> {
    let mut common = CommonArgs {
        positional: None,
        config: None,
        field: None,
        agent: false,
        json: false,
    };
    let mut index = 0;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" => common.agent = true,
            "--json" => common.json = true,
            "--config" => common.config = Some(flag_value(rest, &mut index, attached)?),
            "--field" if allow_field => {
                common.field = Some(flag_value(rest, &mut index, attached)?)
            }
            _ if raw.starts_with("--") => {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!("unrecognized arguments: {raw}"),
                ));
            }
            _ => {
                if common.positional.is_some() {
                    return Err(UniEditError::new(
                        "invalid_arguments",
                        format!("unrecognized arguments: {raw}"),
                    ));
                }
                common.positional = Some(raw.clone());
            }
        }
        index += 1;
    }
    if common.agent && common.json {
        return Err(UniEditError::new(
            "invalid_arguments",
            "argument --agent: not allowed with argument --json",
        ));
    }
    Ok(common)
}

pub fn run_inspect(rest: &[String]) -> UeResult<u8> {
    let common = parse_common_args(rest, true)?;
    let file = common.positional.clone().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file",
        )
    })?;
    let loaded = profile::load_file(
        &PathBuf::from(file),
        common.config.as_deref().map(PathBuf::from).as_ref(),
    )?;
    let payload = loaded.profile.to_map();
    if let Some(field) = common.field.as_deref() {
        let value = payload.get(field).ok_or_else(|| {
            UniEditError::new(
                "invalid_arguments",
                format!("unknown inspect field: {field}"),
            )
        })?;
        if common.agent {
            let mut projected = Map::new();
            projected.insert(field.to_string(), value.clone());
            emit_payload(&Value::Object(projected), true, false);
        } else if common.json {
            let mut projected = Map::new();
            projected.insert(field.to_string(), value.clone());
            emit_payload(&Value::Object(projected), false, true);
        } else {
            println!("{}", python_display(value));
        }
        return Ok(0);
    }
    if common.agent {
        // cli.agent_profile_result: revision, size, risks, optional encoding.
        let mut projected = Map::new();
        projected.insert("revision".to_string(), json!(loaded.profile.sha256));
        projected.insert("size".to_string(), json!(loaded.profile.size));
        projected.insert(
            "risks".to_string(),
            json!(profile::profile_risk_flags(&loaded.profile)),
        );
        if let Some(encoding) = read::agent_encoding_evidence(&loaded.profile) {
            projected.insert("encoding".to_string(), encoding);
        }
        emit_payload(&Value::Object(projected), true, false);
        return Ok(0);
    }
    if common.json {
        emit_payload(&Value::Object(payload), false, true);
    } else {
        println!("{}", render_profile(&loaded.profile));
    }
    Ok(0)
}

pub fn run_policy(rest: &[String]) -> UeResult<u8> {
    let common = parse_common_args(rest, false)?;
    let file = common.positional.clone().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file",
        )
    })?;
    let result = profile::path_policy(
        &PathBuf::from(file),
        common.config.as_deref().map(PathBuf::from).as_ref(),
    )?;
    let is_error = result
        .get("state")
        .and_then(Value::as_str)
        .map(|state| state == "policy_error")
        .unwrap_or(false);
    if common.agent {
        // cli.agent_policy_result: state, root, relative_path, rule, then
        // error and reason only when an error is reported.
        let mut projected = Map::new();
        projected.insert("state".to_string(), result["state"].clone());
        projected.insert(
            "root".to_string(),
            result.get("root_dir").cloned().unwrap_or(Value::Null),
        );
        projected.insert(
            "relative_path".to_string(),
            result.get("relative_path").cloned().unwrap_or(Value::Null),
        );
        projected.insert(
            "rule".to_string(),
            result.get("matched_rule").cloned().unwrap_or(Value::Null),
        );
        let error_value = result.get("error").cloned().unwrap_or(Value::Null);
        if !error_value.is_null() {
            projected.insert("error".to_string(), error_value);
            projected.insert(
                "reason".to_string(),
                result.get("reason").cloned().unwrap_or(Value::Null),
            );
        }
        emit_payload(&Value::Object(projected), true, false);
        return Ok(if is_error { 1 } else { 0 });
    }
    if common.json {
        emit_payload(&Value::Object(result), false, true);
    } else {
        println!("{}", render_path_policy(&result));
    }
    Ok(if is_error { 1 } else { 0 })
}

pub fn run_config_check(rest: &[String]) -> UeResult<u8> {
    if rest.first().map(String::as_str) != Some("check") {
        return Err(UniEditError::new(
            "invalid_arguments",
            "config currently supports only the check subcommand",
        ));
    }
    let common = parse_common_args(&rest[1..], false)?;
    let start = common.positional.clone().unwrap_or_else(|| ".".to_string());
    let mut payload = config::check_config(
        &PathBuf::from(start),
        common.config.as_deref().map(PathBuf::from).as_ref(),
    )?;
    let ok = payload.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if !ok {
        payload.insert(
            "next_action".to_string(),
            json!("Fix the listed config issues, then run config check again."),
        );
    }
    if common.agent {
        // cli.agent_config_result: ok, config, rules, issues, next_action.
        let mut projected = Map::new();
        projected.insert("ok".to_string(), payload["ok"].clone());
        projected.insert("config".to_string(), payload["config_path"].clone());
        projected.insert("rules".to_string(), payload["rule_count"].clone());
        projected.insert("issues".to_string(), payload["issues"].clone());
        if let Some(next_action) = payload.get("next_action") {
            projected.insert("next_action".to_string(), next_action.clone());
        }
        emit_payload(&Value::Object(projected), true, false);
        return Ok(if ok { 0 } else { 1 });
    }
    if common.json {
        emit_payload(&Value::Object(payload), false, true);
    } else {
        println!("{}", render_config_check(&payload));
    }
    Ok(if ok { 0 } else { 1 })
}

pub fn render_profile(profile: &profile::FileProfile) -> String {
    let evidence = python_repr(&profile.encoding_evidence);
    [
        format!("path: {}", profile.path),
        format!("sha256: {}", profile.sha256),
        format!(
            "encoding: {} ({})",
            profile.encoding, profile.encoding_source
        ),
        format!("encoding_confidence: {}", profile.encoding_confidence),
        format!(
            "encoding_requires_rule: {}",
            python_bool(profile.encoding_requires_rule)
        ),
        format!("encoding_evidence: {evidence}"),
        format!("bom: {}", profile.bom),
        format!("newline: {}", profile.newline),
        format!("dominant_newline: {}", profile.dominant_newline),
        format!("trailing_newline: {}", profile.trailing_newline),
        format!("mixed_newlines: {}", python_bool(profile.mixed_newlines)),
        format!(
            "newline_counts: crlf={} lf={} cr={}",
            profile.newline_counts.0, profile.newline_counts.1, profile.newline_counts.2
        ),
        format!(
            "config_path: {}",
            profile.config_path.as_deref().unwrap_or("None")
        ),
        format!("matched_rule: {}", profile.matched_rule),
        format!("managed: {}", python_bool(profile.managed)),
    ]
    .join("\n")
}

pub fn render_path_policy(payload: &Map<String, Value>) -> String {
    [
        "state",
        "managed",
        "path",
        "exists",
        "config_path",
        "root_dir",
        "relative_path",
        "matched_rule",
        "error",
        "reason",
    ]
    .iter()
    .map(|field| {
        let value = payload.get(*field).unwrap_or(&Value::Null);
        format!("{field}: {}", python_display(value))
    })
    .collect::<Vec<_>>()
    .join("\n")
}

pub fn render_config_check(payload: &Map<String, Value>) -> String {
    let mut lines = vec![
        format!("ok: {}", python_display(&payload["ok"])),
        format!("config_path: {}", python_display(&payload["config_path"])),
        format!("root_dir: {}", python_display(&payload["root_dir"])),
        format!("rule_count: {}", python_display(&payload["rule_count"])),
    ];
    if let Some(issues) = payload.get("issues").and_then(Value::as_array) {
        for issue in issues {
            if let Some(issue) = issue.as_object() {
                lines.push(format!(
                    "issue[{}]: {}",
                    issue
                        .get("code")
                        .map(python_display)
                        .unwrap_or_else(|| "None".to_string()),
                    issue
                        .get("message")
                        .map(python_display)
                        .unwrap_or_else(|| "None".to_string())
                ));
            }
        }
    }
    if let Some(next_action) = payload.get("next_action").filter(|value| !value.is_null()) {
        lines.push(format!("next_action: {}", python_display(next_action)));
    }
    lines.join("\n")
}

pub fn python_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

pub fn python_display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        _ => python_repr(value),
    }
}

pub fn python_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => python_bool(*flag).to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => format!(
            "'{}'",
            text.replace('\\', "\\\\")
                .replace('\'', "\\'")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('\t', "\\t")
        ),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(python_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(items) => format!(
            "{{{}}}",
            items
                .iter()
                .map(|(key, value)| format!("{}: {}", python_repr(&json!(key)), python_repr(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

pub fn emit_payload(payload: &Value, agent: bool, json_mode: bool) {
    if agent {
        let rendered = jsonu::compact_json_line(payload);
        use std::io::Write;
        std::io::stdout().write_all(&rendered).unwrap();
        return;
    }
    if json_mode {
        println!("{}", serde_json::to_string_pretty(payload).unwrap());
        return;
    }
    // Plain rendering is not exercised by the v1 corpus surface for these
    // commands; detailed JSON remains available.
    println!("{}", serde_json::to_string_pretty(payload).unwrap());
}

/// Which caller surface an error response is rendered for: recovery wording
/// names CLI flags on the CLI and typed tool/argument names on the typed MCP
/// surface, because a model cannot execute `--agent` or `--json` inside a
/// tools/call (A80).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Surface {
    Cli,
    Typed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NextActionContext {
    pub surface: Surface,
    pub find_read: bool,
    pub continuation_read: bool,
}

pub fn error_next_action(code: &str, context: NextActionContext) -> String {
    match context.surface {
        Surface::Cli => cli_next_action(code, context),
        Surface::Typed => typed_next_action(code),
    }
}

/// Every error code with dedicated recovery wording. Tests iterate this
/// table so a new code cannot ship without a typed-surface wording review.
pub fn next_action_error_codes() -> &'static [&'static str] {
    &[
        "hash_required",
        "hash_mismatch",
        "concurrent_modification",
        "ambiguous_match",
        "occurrence_out_of_range",
        "span_mismatch",
        "span_out_of_range",
        "target_not_found",
        "read_budget_exceeded",
        "continuation_too_large",
        "invalid_continuation",
        "unsupported_continuation_version",
        "continuation_path_mismatch",
        "continuation_policy_mismatch",
        "continuation_scope_mismatch",
        "stale_continuation",
        "overlapping_edit",
        "duplicate_edit_range",
        "mixed_revision",
        "invalid_arguments",
        "invalid_edit",
        "invalid_spec",
        "unsupported_edit",
        "relative_path_rejected",
        "config_not_found",
        "invalid_config",
        "path_outside_root",
        "path_exists",
        "parent_not_found",
        "policy_conflict",
        "content_read_failed",
        "input_bom_not_allowed",
        "create_recovery_required",
        "proposal_exists",
        "patch_read_failed",
        "patch_resolve_window_exceeded",
        "patch_resolve_failed",
        "invalid_patch",
        "unsupported_patch_operation",
        "patch_context_mismatch",
        "patch_coordinate_mismatch",
        "patch_no_change",
        "patch_eof_mismatch",
        "patch_overlap",
        "patch_too_large",
        "ambiguous_encoding",
        "uncertain_encoding",
        "quick_replace_not_allowed",
        "not_git_repository",
        "successor_proof_stale",
        "successor_proof_replay",
        "invalid_successor_proof",
        "successor_proof_too_large",
        "selection_token_stale",
        "invalid_selection_token",
        "selection_token_too_large",
        "candidate_token_stale",
        "invalid_candidate_token",
        "candidate_token_too_large",
        "response_too_large",
        "decode_failed",
        "encoding_detection_failed",
        "encode_failed",
        "unsupported_encoding",
        "file_not_found",
    ]
}

fn typed_next_action(code: &str) -> String {
    if matches!(code, "hash_required" | "hash_mismatch") {
        return "Call uni_edit_read on this file, then retry with expect_hash set to the returned revision."
            .to_string();
    }
    if code == "concurrent_modification" {
        return "The active .uni-edit.toml changed during the operation. Confirm the configuration, then re-read (existing file) or retry create (new file)."
            .to_string();
    }
    if code == "ambiguous_match" {
        return "Choose one of the reported locations and retry with occurrence set.".to_string();
    }
    if code == "occurrence_out_of_range" {
        return "Choose a reported occurrence between 1 and matches, then retry.".to_string();
    }
    if matches!(code, "span_mismatch" | "span_out_of_range") {
        return "Call uni_edit_read on this file and mint a fresh selection token for the current revision."
            .to_string();
    }
    if code == "target_not_found" {
        return "old text must match the file byte-for-byte including indentation; re-read the exact lines with uni_edit_read and copy them verbatim."
            .to_string();
    }
    if code == "read_budget_exceeded" {
        return "Retry the read with higher max_bytes or max_tokens so the required response fits."
            .to_string();
    }
    if matches!(
        code,
        "continuation_too_large"
            | "invalid_continuation"
            | "unsupported_continuation_version"
            | "continuation_path_mismatch"
            | "continuation_policy_mismatch"
            | "continuation_scope_mismatch"
            | "stale_continuation"
    ) {
        return "Start a fresh bounded uni_edit_read for the target and continue from its new revision and token."
            .to_string();
    }
    if matches!(
        code,
        "overlapping_edit" | "duplicate_edit_range" | "mixed_revision"
    ) {
        return "Call uni_edit_read once, choose non-overlapping spans on that same revision, then retry the transactional apply."
            .to_string();
    }
    if matches!(
        code,
        "invalid_arguments" | "invalid_edit" | "invalid_spec" | "unsupported_edit"
    ) {
        return "Check the tool arguments against the reported schema issue, then retry."
            .to_string();
    }
    if code == "relative_path_rejected" {
        return "Pass an absolute filesystem path for file/config (or every apply-spec target); relative paths are rejected on the typed MCP surface."
            .to_string();
    }
    if code == "config_not_found" {
        return "Run `uni-edit init --scan` in a shell to generate a configuration proposal; the typed surface cannot initialize configuration."
            .to_string();
    }
    if code == "invalid_config" {
        return "Fix the reported .uni-edit.toml issue, then retry; uni-edit config check in a shell prints the same diagnostics."
            .to_string();
    }
    if code == "not_git_repository" {
        return "This directory is not a git repository; diff and verify --changed are unavailable. Use uni_edit_read to confirm the current content."
            .to_string();
    }
    if code == "quick_replace_not_allowed" {
        return "Call uni_edit_read on this file, then uni_edit_replace with expect_hash set to the returned revision (or a selection_token / successor_proof)."
            .to_string();
    }
    if code == "path_outside_root" {
        return "Use a path inside the configured repository root or select the intended config."
            .to_string();
    }
    if code == "path_exists" {
        return "Choose an absent path for create, or call uni_edit_read on the existing file and use a verified write tool."
            .to_string();
    }
    if code == "parent_not_found" {
        return "Create or select the intended parent directory, then retry create.".to_string();
    }
    if code == "policy_conflict" {
        return "Use the configured encoding/newline, or update the explicit path rule before retrying."
            .to_string();
    }
    if code == "content_read_failed" {
        return "Provide readable UTF-8 content for the content argument, then retry.".to_string();
    }
    if code == "input_bom_not_allowed" {
        return "Remove the input BOM and select the output BOM through the encoding policy."
            .to_string();
    }
    if code == "create_recovery_required" {
        return "Inspect the retained target before deciding whether to keep, move, or remove it."
            .to_string();
    }
    if code == "proposal_exists" {
        return "Review the existing proposal or choose a different output path.".to_string();
    }
    if code == "patch_read_failed" {
        return "Pass the unified diff as the diff argument string, then retry.".to_string();
    }
    if matches!(
        code,
        "patch_resolve_window_exceeded" | "patch_resolve_failed"
    ) {
        return "Call uni_edit_read to re-anchor the changed lines, then regenerate a strict unified diff for the current revision."
            .to_string();
    }
    if matches!(
        code,
        "invalid_patch"
            | "unsupported_patch_operation"
            | "patch_context_mismatch"
            | "patch_coordinate_mismatch"
            | "patch_no_change"
            | "patch_eof_mismatch"
            | "patch_overlap"
            | "patch_too_large"
    ) {
        return "Regenerate one strict unified diff for this exact revision, then retry without fuzz."
            .to_string();
    }
    if matches!(code, "ambiguous_encoding" | "uncertain_encoding") {
        return "Set an explicit encoding rule; for existing files review the prior read's encoding_evidence, then retry."
            .to_string();
    }
    // A91 (ADR-0075): the codes below reached agents in the field with the
    // fallback wording, which names no next step.
    if matches!(
        code,
        "successor_proof_stale"
            | "successor_proof_replay"
            | "invalid_successor_proof"
            | "successor_proof_too_large"
    ) {
        return "The successor_proof does not match the file as it is now. Call uni_edit_read on the lines to edit, then retry with expect_hash set to the returned revision."
            .to_string();
    }
    if matches!(
        code,
        "selection_token_stale" | "invalid_selection_token" | "selection_token_too_large"
    ) {
        return "The selection_token does not match the file as it is now. Call uni_edit_read again, then retry with expect_hash set to the returned revision."
            .to_string();
    }
    if matches!(
        code,
        "candidate_token_stale" | "invalid_candidate_token" | "candidate_token_too_large"
    ) {
        return "The candidate_token does not match the file as it is now. Repeat the call that listed the candidates and use a fresh token, or retry with occurrence set."
            .to_string();
    }
    if code == "response_too_large" {
        return "Ask for less in one call: fewer edits or steps, a smaller max_diff_lines for a preview or diff, or shorter paths."
            .to_string();
    }
    if code == "decode_failed" {
        return "The file's bytes are not valid in the encoding that applies to it. Call uni_edit_explain on the file to see the rule. If the rule is right, another tool damaged the file: restore it from version control. If the rule is wrong, correct .uni-edit.toml. Nothing was changed."
            .to_string();
    }
    if code == "encoding_detection_failed" {
        return "No supported encoding decodes the whole file. It usually mixes encodings (for example UTF-8 text written into a GBK file) or is binary. Restore it from version control, or set an explicit encoding rule if the file is intact. Nothing was changed."
            .to_string();
    }
    if code == "encode_failed" {
        return "The new text has a character the file's encoding cannot represent. Use text the encoding supports, or change the file's encoding rule first. Nothing was written."
            .to_string();
    }
    if code == "unsupported_encoding" {
        return "Use a supported encoding: utf-8, utf-8-sig, gbk, utf-16-le, utf-16-be or ascii."
            .to_string();
    }
    if code == "file_not_found" {
        return "Check the absolute path. To make a new file, call uni_edit_create.".to_string();
    }
    "Inspect the error and message fields; no automatic recovery applies.".to_string()
}

fn cli_next_action(code: &str, context: NextActionContext) -> String {
    if matches!(
        code,
        "hash_required" | "hash_mismatch" | "concurrent_modification"
    ) {
        return "Re-read the target with read --agent, then retry with its new revision."
            .to_string();
    }
    if context.find_read && matches!(code, "ambiguous_match" | "occurrence_out_of_range") {
        return "Refine read --find or select a reported --occurrence N, then retry.".to_string();
    }
    if context.find_read && code == "target_not_found" {
        return "Check the exact case-sensitive literal and retry read --find with a broader anchor."
            .to_string();
    }
    if matches!(
        code,
        "ambiguous_match"
            | "occurrence_out_of_range"
            | "span_mismatch"
            | "span_out_of_range"
            | "target_not_found"
    ) {
        return "Read a wider focused range with --agent, make the anchor unique, and retry."
            .to_string();
    }
    if context.continuation_read && code == "read_budget_exceeded" {
        return "Start a fresh ordinary read for the reported line with deliberately higher structured-output limits."
            .to_string();
    }
    if context.find_read && code == "read_budget_exceeded" {
        return "Re-run read --find with deliberately higher reported --max-bytes or --max-tokens so the complete matched line span fits."
            .to_string();
    }
    if code == "read_budget_exceeded" {
        return "Re-run the same ordinary read with deliberately higher --max-bytes or --max-tokens so the required compact response fits."
            .to_string();
    }
    if matches!(
        code,
        "continuation_too_large"
            | "invalid_continuation"
            | "unsupported_continuation_version"
            | "continuation_path_mismatch"
            | "continuation_policy_mismatch"
            | "continuation_scope_mismatch"
            | "stale_continuation"
    ) {
        return "Start a fresh bounded read --agent for the target and continue from its new revision and token."
            .to_string();
    }
    if matches!(
        code,
        "overlapping_edit" | "duplicate_edit_range" | "mixed_revision"
    ) {
        return "Re-read the target once, choose non-overlapping spans on that same revision, then retry the transactional apply.".to_string();
    }
    if matches!(
        code,
        "invalid_arguments" | "invalid_edit" | "invalid_spec" | "unsupported_edit"
    ) {
        return "Check the command or spec with uni-edit <command> --help, then retry.".to_string();
    }
    if code == "relative_path_rejected" {
        return "Pass an absolute filesystem path for file/config (or every apply-spec target); relative paths are rejected on the typed MCP surface."
            .to_string();
    }
    if code == "config_not_found" {
        return "Run uni-edit init --scan, review the proposal, then activate .uni-edit.toml."
            .to_string();
    }
    if code == "invalid_config" {
        return "Run uni-edit config check --json and correct the reported configuration issue."
            .to_string();
    }
    if code == "path_outside_root" {
        return "Use a path inside the configured repository root or select the intended config."
            .to_string();
    }
    if code == "path_exists" {
        return "Choose an absent path for create, or read the existing file and use a verified write command.".to_string();
    }
    if code == "parent_not_found" {
        return "Create or select the intended parent directory, then retry create.".to_string();
    }
    if code == "policy_conflict" {
        return "Use the configured encoding/newline, or update the explicit path rule before retrying.".to_string();
    }
    if code == "content_read_failed" {
        return "Provide readable UTF-8 content with --content or --content-file, then retry."
            .to_string();
    }
    if code == "input_bom_not_allowed" {
        return "Remove the input BOM and select the output BOM through the encoding policy."
            .to_string();
    }
    if code == "create_recovery_required" {
        return "Inspect the retained target before deciding whether to keep, move, or remove it."
            .to_string();
    }
    if code == "proposal_exists" {
        return "Review the existing proposal or choose a different --output path.".to_string();
    }
    if code == "patch_read_failed" {
        return "Provide a readable UTF-8 PATCH_SOURCE path, or use - for stdin, then retry."
            .to_string();
    }
    if matches!(
        code,
        "patch_resolve_window_exceeded" | "patch_resolve_failed"
    ) {
        return "Re-read the target, narrow the proposal, or regenerate a strict unified diff for the current revision."
            .to_string();
    }
    if matches!(
        code,
        "invalid_patch"
            | "unsupported_patch_operation"
            | "patch_context_mismatch"
            | "patch_coordinate_mismatch"
            | "patch_no_change"
            | "patch_eof_mismatch"
            | "patch_overlap"
            | "patch_too_large"
    ) {
        return "Regenerate one strict unified diff for this exact revision, then retry without fuzz."
            .to_string();
    }
    if matches!(code, "ambiguous_encoding" | "uncertain_encoding") {
        return "Set an explicit encoding rule; for existing files review the prior read's encoding_evidence, then retry."
            .to_string();
    }
    if code == "quick_replace_not_allowed" {
        return "Use read --agent first, then replace with --expect-hash (or a selection token); quick replace stays opt-in per rule."
            .to_string();
    }
    "Retry with --json and inspect the reported file profile or verification issue.".to_string()
}

pub fn emit_cli_error(error: &UniEditError, argv: &[String]) {
    let command = argv.first().map(String::as_str).unwrap_or("");
    let has_flag = |name: &str| {
        argv.iter()
            .any(|argument| argument == name || argument.starts_with(&format!("{name}=")))
    };
    let find_read = command == "read" && has_flag("--find");
    let continuation_read = command == "read" && has_flag("--continue");
    let mut payload = Map::new();
    payload.insert("ok".to_string(), json!(false));
    payload.insert("error".to_string(), json!(error.code));
    payload.insert("message".to_string(), json!(error.message));
    payload.insert(
        "next_action".to_string(),
        json!(error_next_action(
            &error.code,
            NextActionContext {
                surface: Surface::Cli,
                find_read,
                continuation_read,
            }
        )),
    );
    for (key, value) in &error.details {
        if !payload.contains_key(key) {
            payload.insert(key.clone(), value.clone());
        }
    }
    use std::io::Write;
    if argv.iter().any(|argument| argument == "--agent") {
        let rendered = jsonu::compact_json_line(&Value::Object(payload));
        std::io::stderr().write_all(&rendered).unwrap();
    } else if argv.iter().any(|argument| argument == "--json") {
        eprintln!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(payload)).unwrap()
        );
    } else {
        eprintln!("{}: {}", error.code, error.message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed_action(code: &str) -> String {
        error_next_action(
            code,
            NextActionContext {
                surface: Surface::Typed,
                find_read: false,
                continuation_read: false,
            },
        )
    }

    fn cli_action(code: &str) -> String {
        error_next_action(
            code,
            NextActionContext {
                surface: Surface::Cli,
                find_read: false,
                continuation_read: false,
            },
        )
    }

    #[test]
    fn typed_next_action_never_embeds_cli_flags() {
        for code in next_action_error_codes() {
            let action = typed_action(code);
            assert!(!action.is_empty(), "{code}: typed wording missing");
            for flag in ["--agent", "--json", "--help", "--occurrence"] {
                assert!(
                    !action.contains(flag),
                    "{code}: typed wording leaks CLI flag {flag}: {action}"
                );
            }
        }
    }

    #[test]
    fn unknown_codes_use_the_typed_fallback_without_json_hint() {
        let action = typed_action("a_code_without_dedicated_wording");
        assert_eq!(
            action,
            "Inspect the error and message fields; no automatic recovery applies."
        );
        assert!(!action.contains("--json"));
    }

    #[test]
    fn cli_wording_keeps_its_corpus_frozen_flags() {
        assert_eq!(
            cli_action("hash_mismatch"),
            "Re-read the target with read --agent, then retry with its new revision."
        );
        assert_eq!(
            cli_action("quick_replace_not_allowed"),
            "Use read --agent first, then replace with --expect-hash (or a selection token); quick replace stays opt-in per rule."
        );
    }
}
