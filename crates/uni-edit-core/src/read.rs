// The read command surface: linear reads, literal search, continuation.
// Mirrors reference/python/uni_edit/core.py read paths and the cli.py agent projection.

use crate::config::{self, Config, Rule};
use crate::jsonu;
use crate::profile::{self, FileProfile, LoadedFile};
use crate::{ReadArgs, UeResult, UniEditError};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

const DEFAULT_AGENT_MAX_READ_BYTES: i64 = 64 * 1024;
const DEFAULT_AGENT_MAX_READ_TOKENS: i64 = 8192;
const DEFAULT_FIND_CONTEXT_LINES: i64 = 4;
const MAX_READ_INTEGER: i64 = i64::MAX;
const MAX_FIND_CONTEXT_LINES: i64 = 50;
const MAX_FIND_LITERAL_BYTES: usize = 16 * 1024;
const MAX_FIND_MATCH_LOCATIONS: usize = 8;
const MAX_CONTINUATION_TOKEN_BYTES: usize = 16 * 1024;
const MAX_CONTINUATION_PAYLOAD_BYTES: usize = 12 * 1024;
const CONTINUATION_PREFIX: &str = "uec2";

pub struct ReadOutcome {
    pub payload: Map<String, Value>,
    pub profile: FileProfile,
}

struct ReadContinuation {
    path: PathBuf,
    revision: String,
    budget_scope: String,
    line_start: i64,
    line_end: i64,
    config_path: Option<PathBuf>,
    policy: String,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
}

fn invalid_arguments(message: impl Into<String>) -> UniEditError {
    UniEditError::new("invalid_arguments", message)
}

pub struct ReadOutput {
    pub outcome: ReadOutcome,
    pub agent: bool,
    pub json_mode: bool,
}

pub fn read_output(args: ReadArgs) -> UeResult<ReadOutput> {
    if let Some(token) = &args.continuation {
        if args.file.is_some()
            || args.config.is_some()
            || args.lines.is_some()
            || args.find.is_some()
            || args.context.is_some()
            || args.occurrence.is_some()
            || args.max_bytes.is_some()
            || args.max_tokens.is_some()
        {
            return Err(invalid_arguments(
                "--continue cannot be combined with FILE, selection, config, or limit arguments",
            ));
        }
        if !(args.agent || args.json) {
            return Err(invalid_arguments("--continue requires --agent or --json"));
        }
        let outcome = continue_read(token, args.agent)?;
        return Ok(ReadOutput {
            outcome,
            agent: args.agent,
            json_mode: args.json,
        });
    }

    let file = args
        .file
        .clone()
        .ok_or_else(|| invalid_arguments("read requires FILE or --continue TOKEN"))?;
    let (line_start, line_end) = match &args.lines {
        Some(spec) => {
            let (start, end) = parse_line_range(spec)?;
            (Some(start), Some(end))
        }
        None => (None, None),
    };
    if args.find.is_none() && (args.context.is_some() || args.occurrence.is_some()) {
        return Err(invalid_arguments(
            "--context and --occurrence require --find",
        ));
    }
    if !(args.agent || args.json) && (args.max_bytes.is_some() || args.max_tokens.is_some()) {
        return Err(invalid_arguments(
            "--max-bytes and --max-tokens require --agent or --json",
        ));
    }
    let mut max_bytes = args.max_bytes;
    let mut max_tokens = args.max_tokens;
    if args.agent {
        if max_bytes.is_none() {
            max_bytes = Some(DEFAULT_AGENT_MAX_READ_BYTES);
        }
        if max_tokens.is_none() {
            max_tokens = Some(DEFAULT_AGENT_MAX_READ_TOKENS);
        }
    }

    validate_read_selection(
        line_start,
        line_end,
        args.find.as_deref(),
        args.context,
        args.occurrence,
    )?;
    let config_path = args.config.as_deref().map(PathBuf::from);
    let loaded = profile::load_file(Path::new(&file), config_path.as_ref())?;
    let outcome = if let Some(literal) = &args.find {
        let context_lines = args.context.unwrap_or(DEFAULT_FIND_CONTEXT_LINES);
        read_literal_context(
            loaded,
            config_path.as_ref(),
            literal,
            context_lines as usize,
            args.occurrence,
            max_bytes,
            max_tokens,
            args.agent,
            &args.narrowing,
        )?
    } else {
        let continuation_config = config_path
            .as_ref()
            .map(|value| config::resolve_lexical(value));
        read_loaded_linear(
            loaded,
            line_start,
            line_end,
            max_bytes,
            max_tokens,
            continuation_config,
            false,
            args.agent,
        )?
    };
    Ok(ReadOutput {
        outcome,
        agent: args.agent,
        json_mode: args.json,
    })
}

pub fn run_read(args: ReadArgs) -> UeResult<u8> {
    let output = read_output(args)?;
    emit_read(&output.outcome, output.agent, output.json_mode);
    Ok(0)
}

fn emit_read(outcome: &ReadOutcome, agent: bool, json_mode: bool) {
    use std::io::Write;
    if agent {
        let projected = agent_read_result(&outcome.payload, &outcome.profile);
        let rendered = jsonu::compact_json_line(&Value::Object(projected));
        std::io::stdout().write_all(&rendered).unwrap();
        return;
    }
    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(outcome.payload.clone())).unwrap()
        );
        return;
    }
    if let Some(entries) = outcome.payload.get("lines").and_then(Value::as_array) {
        std::io::stdout()
            .write_all(format_numbered_lines(entries).as_bytes())
            .unwrap();
        return;
    }
    let text = outcome
        .payload
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("");
    std::io::stdout().write_all(text.as_bytes()).unwrap();
}

pub fn parse_line_range(spec: &str) -> UeResult<(i64, i64)> {
    let value = spec.trim();
    if value.is_empty() {
        return Err(invalid_arguments("line range cannot be empty"));
    }
    let (line_start, line_end) = if let Some(position) = value.find('-') {
        let start_text = value[..position].trim();
        let end_text = value[position + 1..].trim();
        let start = start_text
            .parse::<i64>()
            .map_err(|_| invalid_arguments(format!("invalid line range: {spec}")))?;
        let end = end_text
            .parse::<i64>()
            .map_err(|_| invalid_arguments(format!("invalid line range: {spec}")))?;
        (start, end)
    } else {
        let start = value
            .parse::<i64>()
            .map_err(|_| invalid_arguments(format!("invalid line range: {spec}")))?;
        (start, start)
    };
    if line_start < 1 || line_end < line_start {
        return Err(invalid_arguments(format!("invalid line range: {spec}")));
    }
    Ok((line_start, line_end))
}

fn validate_read_selection(
    line_start: Option<i64>,
    line_end: Option<i64>,
    find_literal: Option<&str>,
    context_lines: Option<i64>,
    occurrence: Option<i64>,
) -> UeResult<()> {
    let has_line_range = line_start.is_some() || line_end.is_some();
    let literal = match find_literal {
        None => {
            if context_lines.is_some() || occurrence.is_some() {
                return Err(invalid_arguments(
                    "--context and --occurrence require --find",
                ));
            }
            return Ok(());
        }
        Some(literal) => literal,
    };
    if has_line_range {
        return Err(invalid_arguments("--find cannot be combined with --lines"));
    }
    if literal.is_empty() {
        return Err(invalid_arguments("--find must not be empty"));
    }
    if literal.contains('\0') {
        return Err(invalid_arguments("--find must not contain NUL"));
    }
    if literal.len() > MAX_FIND_LITERAL_BYTES {
        return Err(invalid_arguments(format!(
            "--find exceeds the {MAX_FIND_LITERAL_BYTES}-byte limit"
        )));
    }
    if let Some(context) = context_lines
        && !(0..=MAX_FIND_CONTEXT_LINES).contains(&context)
    {
        return Err(invalid_arguments(format!(
            "--context must be between 0 and {MAX_FIND_CONTEXT_LINES}"
        )));
    }
    if let Some(selected) = occurrence
        && selected < 1
    {
        return Err(invalid_arguments("--occurrence must be positive"));
    }
    Ok(())
}

fn validate_read_limits(max_bytes: Option<i64>, max_tokens: Option<i64>) -> UeResult<()> {
    if let Some(value) = max_bytes
        && value < 1
    {
        return Err(invalid_arguments(format!(
            "--max-bytes must be a positive integer no greater than {MAX_READ_INTEGER}"
        )));
    }
    if let Some(value) = max_tokens
        && value < 1
    {
        return Err(invalid_arguments(format!(
            "--max-tokens must be a positive integer no greater than {MAX_READ_INTEGER}"
        )));
    }
    Ok(())
}

// CRLF/LF/CR logical line spans as byte offsets (newline bytes never occur
// inside multi-byte UTF-8 sequences, so byte scanning matches Python's
// char-based iter_text_line_spans structurally).
pub fn text_line_spans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte != b'\r' && byte != b'\n' {
            index += 1;
            continue;
        }
        let end = if byte == b'\r' && index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
            index + 2
        } else {
            index + 1
        };
        spans.push((start, end));
        start = end;
        index = end;
    }
    if start < bytes.len() {
        spans.push((start, bytes.len()));
    }
    spans
}

fn split_text_lines(text: &str) -> Vec<&str> {
    text_line_spans(text)
        .into_iter()
        .map(|(start, end)| &text[start..end])
        .collect()
}

fn slice_line_range_entries(text: &str, line_start: i64, line_end: i64) -> (String, Vec<Value>) {
    let lines = split_text_lines(text);
    if line_start as usize > lines.len() {
        return (String::new(), Vec::new());
    }
    let end = (line_end as usize).min(lines.len());
    let sliced = &lines[(line_start as usize) - 1..end];
    let mut entries = Vec::with_capacity(sliced.len());
    for (offset, line) in sliced.iter().enumerate() {
        entries.push(json!({
            "number": line_start + offset as i64,
            "text": line,
        }));
    }
    (sliced.concat(), entries)
}

fn read_content_metrics(text: &str, line_count: usize) -> Value {
    read_content_metrics_from_counts(text.len(), text.chars().count(), line_count)
}

fn read_content_metrics_from_counts(
    byte_count: usize,
    char_count: usize,
    line_count: usize,
) -> Value {
    json!({
        "bytes": byte_count,
        "estimated_tokens": jsonu::estimate_read_tokens_from_counts(byte_count, char_count),
        "lines": line_count,
    })
}

fn read_limit_names_from_counts(
    byte_count: usize,
    char_count: usize,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> Vec<String> {
    let mut limited_by = Vec::new();
    if let Some(limit) = max_bytes
        && byte_count as i64 > limit
    {
        limited_by.push("max_bytes".to_string());
    }
    let estimated = jsonu::estimate_read_tokens_from_counts(byte_count, char_count);
    if let Some(limit) = max_tokens
        && estimated as i64 > limit
    {
        limited_by.push("max_tokens".to_string());
    }
    limited_by
}

fn read_result_limit_names(
    metrics: (usize, usize),
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> Vec<String> {
    let (byte_count, token_count) = metrics;
    let mut limited_by = Vec::new();
    if let Some(limit) = max_bytes
        && byte_count as i64 > limit
    {
        limited_by.push("max_bytes".to_string());
    }
    if let Some(limit) = max_tokens
        && token_count as i64 > limit
    {
        limited_by.push("max_tokens".to_string());
    }
    limited_by
}

fn read_result_fits(
    metrics: (usize, usize),
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> bool {
    read_result_limit_names(metrics, max_bytes, max_tokens).is_empty()
}

// ---------------------------------------------------------------------------
// Linear reads (full file or --lines), including the exact envelope meter.
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn read_loaded_linear(
    loaded: LoadedFile,
    line_start: Option<i64>,
    line_end: Option<i64>,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
    continuation_config: Option<PathBuf>,
    continuing: bool,
    metered: bool,
) -> UeResult<ReadOutcome> {
    let mut data = loaded.profile.to_map();
    let selected_text: String;
    let mut line_entries: Option<Vec<Value>> = None;
    let mut first_selected_line = 1i64;
    if line_start.is_some() || line_end.is_some() {
        let (start, end) = match (line_start, line_end) {
            (Some(start), Some(end)) => (start, end),
            _ => {
                return Err(invalid_arguments("line range requires both start and end"));
            }
        };
        let (sliced, entries) = slice_line_range_entries(&loaded.text, start, end);
        selected_text = sliced;
        line_entries = Some(entries);
        first_selected_line = start;
        data.insert("line_start".to_string(), json!(start));
        data.insert("line_end".to_string(), json!(end));
    } else {
        selected_text = loaded.text.clone();
    }

    if max_bytes.is_none() && max_tokens.is_none() {
        data.insert("text".to_string(), json!(selected_text));
        if let Some(entries) = line_entries {
            data.insert("lines".to_string(), Value::Array(entries));
        }
        return Ok(ReadOutcome {
            payload: data,
            profile: loaded.profile.clone(),
        });
    }

    validate_read_limits(max_bytes, max_tokens)?;
    if metered {
        return envelope_bounded_linear_result(
            &loaded,
            data,
            &selected_text,
            line_entries.as_deref(),
            first_selected_line,
            max_bytes,
            max_tokens,
            continuation_config.as_ref(),
            continuing,
        );
    }

    let (bounded_text, returned_lines, read_limit) =
        limit_read_text(&selected_text, first_selected_line, max_bytes, max_tokens);
    data.insert("text".to_string(), json!(bounded_text));
    if let Some(entries) = &line_entries {
        data.insert(
            "lines".to_string(),
            Value::Array(entries[..returned_lines].to_vec()),
        );
    }
    if let Some(mut limit_map) = read_limit {
        if continuing && returned_lines == 0 {
            let lines = split_text_lines(&selected_text);
            let first_line = lines.first().copied().unwrap_or("");
            return Err(UniEditError::with_details(
                "read_budget_exceeded",
                "the next complete line exceeds the continuation read budget",
                vec![
                    ("revision".to_string(), json!(loaded.profile.sha256)),
                    ("next_line".to_string(), limit_map["next_line"].clone()),
                    ("limits".to_string(), limit_map["limits"].clone()),
                    (
                        "required".to_string(),
                        read_content_metrics(first_line, if lines.is_empty() { 0 } else { 1 }),
                    ),
                ],
            ));
        }
        data.insert("truncated".to_string(), json!(true));
        if returned_lines > 0 {
            let total_lines = limit_map["total"]["lines"].as_i64().unwrap_or(0);
            let next_line = limit_map["next_line"].as_i64().unwrap_or(0);
            let actual_end = first_selected_line + total_lines - 1;
            if next_line <= actual_end {
                let token = encode_read_continuation(
                    &loaded,
                    "content",
                    next_line,
                    actual_end,
                    continuation_config.as_ref(),
                    max_bytes,
                    max_tokens,
                )?;
                limit_map.insert("continuation".to_string(), json!(token));
            }
        }
        data.insert("read_limit".to_string(), Value::Object(limit_map));
    }
    Ok(ReadOutcome {
        payload: data,
        profile: loaded.profile.clone(),
    })
}

#[allow(clippy::too_many_arguments)]
fn envelope_bounded_linear_result(
    loaded: &LoadedFile,
    base_data: Map<String, Value>,
    selected_text: &str,
    line_entries: Option<&[Value]>,
    first_selected_line: i64,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
    continuation_config: Option<&PathBuf>,
    continuing: bool,
) -> UeResult<ReadOutcome> {
    let selected_lines = split_text_lines(selected_text);
    let total_lines = selected_lines.len();
    let total_metrics = read_content_metrics(selected_text, total_lines);

    let build = |returned_lines: usize, limited_by: &[String]| -> UeResult<Map<String, Value>> {
        build_linear_read_candidate(
            loaded,
            &base_data,
            &selected_lines,
            line_entries,
            first_selected_line,
            returned_lines,
            &total_metrics,
            limited_by,
            max_bytes,
            max_tokens,
            continuation_config,
        )
    };
    let meter = |candidate: &Map<String, Value>| -> (usize, usize) {
        let projected = agent_read_result(candidate, &loaded.profile);
        jsonu::compact_json_line_metrics(&Value::Object(projected))
    };

    let full = build(total_lines, &[])?;
    let full_output = meter(&full);
    if read_result_fits(full_output, max_bytes, max_tokens) {
        return Ok(ReadOutcome {
            payload: full,
            profile: loaded.profile.clone(),
        });
    }
    let limited_by = read_result_limit_names(full_output, max_bytes, max_tokens);
    if total_lines == 0 {
        return Err(envelope_read_budget_error(
            loaded,
            first_selected_line,
            read_content_metrics("", 0),
            full_output,
            read_result_limit_names(full_output, max_bytes, max_tokens),
            max_bytes,
            max_tokens,
        ));
    }

    let (_bounded, content_upper, _limit) =
        limit_read_text(selected_text, first_selected_line, max_bytes, max_tokens);
    let upper = content_upper.min(total_lines - 1) as i64;
    let mut best: Option<Map<String, Value>> = None;
    let mut low = 1i64;
    let mut high = upper;
    while low <= high {
        let candidate_lines = ((low + high) / 2) as usize;
        let candidate = build(candidate_lines, &limited_by)?;
        if read_result_fits(meter(&candidate), max_bytes, max_tokens) {
            best = Some(candidate);
            low = candidate_lines as i64 + 1;
        } else {
            high = candidate_lines as i64 - 1;
        }
    }
    if let Some(payload) = best {
        return Ok(ReadOutcome {
            payload,
            profile: loaded.profile.clone(),
        });
    }

    let zero = build(0, &limited_by)?;
    let zero_output = meter(&zero);
    if !continuing && read_result_fits(zero_output, max_bytes, max_tokens) {
        return Ok(ReadOutcome {
            payload: zero,
            profile: loaded.profile.clone(),
        });
    }

    let smallest = build(1, &limited_by)?;
    let smallest_output = meter(&smallest);
    let required_output = if continuing {
        smallest_output
    } else {
        zero_output
    };
    Err(envelope_read_budget_error(
        loaded,
        first_selected_line,
        read_content_metrics(selected_lines[0], 1),
        required_output,
        read_result_limit_names(required_output, max_bytes, max_tokens),
        max_bytes,
        max_tokens,
    ))
}

fn envelope_read_budget_error(
    loaded: &LoadedFile,
    next_line: i64,
    required: Value,
    required_output: (usize, usize),
    limited_by: Vec<String>,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> UniEditError {
    UniEditError::with_details(
        "read_budget_exceeded",
        "no complete line plus compact metadata fits within the read budget",
        vec![
            ("revision".to_string(), json!(loaded.profile.sha256)),
            ("next_line".to_string(), json!(next_line)),
            (
                "limits".to_string(),
                json!({"max_bytes": max_bytes, "max_tokens": max_tokens}),
            ),
            ("required".to_string(), required),
            (
                "required_output".to_string(),
                json!({"bytes": required_output.0, "estimated_tokens": required_output.1}),
            ),
            ("limited_by".to_string(), json!(limited_by)),
        ],
    )
}

#[allow(clippy::too_many_arguments)]
fn build_linear_read_candidate(
    loaded: &LoadedFile,
    base_data: &Map<String, Value>,
    selected_lines: &[&str],
    line_entries: Option<&[Value]>,
    first_selected_line: i64,
    returned_lines: usize,
    total_metrics: &Value,
    limited_by: &[String],
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
    continuation_config: Option<&PathBuf>,
) -> UeResult<Map<String, Value>> {
    let mut data = base_data.clone();
    let returned_text = selected_lines[..returned_lines].concat();
    data.insert("text".to_string(), json!(returned_text));
    if let Some(entries) = line_entries {
        data.insert(
            "lines".to_string(),
            Value::Array(entries[..returned_lines].to_vec()),
        );
    }
    let total_lines = selected_lines.len();
    if returned_lines >= total_lines {
        return Ok(data);
    }

    let next_line = first_selected_line + returned_lines as i64;
    data.insert("truncated".to_string(), json!(true));
    let mut read_limit = Map::new();
    read_limit.insert(
        "limits".to_string(),
        json!({"max_bytes": max_bytes, "max_tokens": max_tokens}),
    );
    read_limit.insert("limited_by".to_string(), json!(limited_by));
    read_limit.insert(
        "returned".to_string(),
        read_content_metrics(&returned_text, returned_lines),
    );
    read_limit.insert("total".to_string(), total_metrics.clone());
    read_limit.insert("next_line".to_string(), json!(next_line));
    if returned_lines > 0 {
        let actual_end = first_selected_line + total_lines as i64 - 1;
        let token = encode_read_continuation(
            loaded,
            "compact",
            next_line,
            actual_end,
            continuation_config,
            max_bytes,
            max_tokens,
        )?;
        read_limit.insert("continuation".to_string(), json!(token));
    }
    data.insert("read_limit".to_string(), Value::Object(read_limit));
    Ok(data)
}

// Greedy content-only limiter; mirrors core.limit_read_text.
fn limit_read_text(
    text: &str,
    first_line: i64,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> (String, usize, Option<Map<String, Value>>) {
    let lines = split_text_lines(text);
    if max_bytes.is_none() && max_tokens.is_none() {
        return (text.to_string(), lines.len(), None);
    }
    let selected_bytes = text.len();
    let selected_chars = text.chars().count();
    let selected_tokens = jsonu::estimate_read_tokens_from_counts(selected_bytes, selected_chars);
    let mut limited_by: Vec<String> = Vec::new();
    if let Some(limit) = max_bytes
        && selected_bytes as i64 > limit
    {
        limited_by.push("max_bytes".to_string());
    }
    if let Some(limit) = max_tokens
        && selected_tokens as i64 > limit
    {
        limited_by.push("max_tokens".to_string());
    }
    if limited_by.is_empty() {
        return (text.to_string(), lines.len(), None);
    }

    let mut returned: Vec<&str> = Vec::new();
    let mut returned_bytes = 0usize;
    let mut returned_chars = 0usize;
    for line in &lines {
        let candidate_bytes = returned_bytes + line.len();
        let candidate_chars = returned_chars + line.chars().count();
        let candidate_tokens =
            jsonu::estimate_read_tokens_from_counts(candidate_bytes, candidate_chars);
        if let Some(limit) = max_bytes
            && candidate_bytes as i64 > limit
        {
            break;
        }
        if let Some(limit) = max_tokens
            && candidate_tokens as i64 > limit
        {
            break;
        }
        returned.push(line);
        returned_bytes = candidate_bytes;
        returned_chars = candidate_chars;
    }
    let returned_text = returned.concat();
    let returned_tokens = jsonu::estimate_read_tokens_from_counts(returned_bytes, returned_chars);
    let returned_line_count = returned.len();
    let mut limit_map = Map::new();
    limit_map.insert(
        "limits".to_string(),
        json!({"max_bytes": max_bytes, "max_tokens": max_tokens}),
    );
    limit_map.insert("limited_by".to_string(), json!(limited_by));
    limit_map.insert(
        "returned".to_string(),
        json!({
            "bytes": returned_bytes,
            "estimated_tokens": returned_tokens,
            "lines": returned_line_count,
        }),
    );
    limit_map.insert(
        "total".to_string(),
        json!({
            "bytes": selected_bytes,
            "estimated_tokens": selected_tokens,
            "lines": lines.len(),
        }),
    );
    limit_map.insert(
        "next_line".to_string(),
        json!(first_line + returned_line_count as i64),
    );
    (returned_text, returned_line_count, Some(limit_map))
}

fn format_numbered_lines(entries: &[Value]) -> String {
    let mut parts = String::new();
    for entry in entries {
        let number = entry.get("number").and_then(Value::as_i64).unwrap_or(0);
        let text = entry.get("text").and_then(Value::as_str).unwrap_or("");
        let stripped = text.trim_end_matches(['\n', '\r']);
        parts.push_str(&format!("{number}:{stripped}\n"));
    }
    parts
}

// ---------------------------------------------------------------------------
// Literal search (--find).
// ---------------------------------------------------------------------------

fn literal_match_positions(text: &str, literal: &str, limit: usize) -> Vec<usize> {
    let mut positions = Vec::new();
    let mut start = 0usize;
    while positions.len() < limit {
        match text[start..].find(literal) {
            Some(relative) => {
                let position = start + relative;
                positions.push(position);
                start = position + literal.len();
            }
            None => break,
        }
    }
    positions
}

fn count_literal_matches(text: &str, literal: &str) -> usize {
    let mut count = 0usize;
    let mut start = 0usize;
    while let Some(relative) = text[start..].find(literal) {
        count += 1;
        start += relative + literal.len();
    }
    count
}

fn compact_match_locations(text: &str, positions: &[usize]) -> Vec<Value> {
    let bytes = text.as_bytes();
    let mut locations = Vec::new();
    let mut scan = 0usize;
    let mut line_number = 1i64;
    let mut line_start = 0usize;
    for (offset, &position) in positions.iter().enumerate() {
        while scan < position {
            let byte = bytes[scan];
            if byte != b'\r' && byte != b'\n' {
                scan += 1;
                continue;
            }
            let next_line_start =
                if byte == b'\r' && scan + 1 < bytes.len() && bytes[scan + 1] == b'\n' {
                    scan + 2
                } else {
                    scan + 1
                };
            if next_line_start > position {
                scan = position;
                break;
            }
            line_number += 1;
            line_start = next_line_start;
            scan = next_line_start;
        }
        let column = text[line_start..position].chars().count() as i64 + 1;
        // Bounded, distinguishable context for candidate selection (E7): the
        // complete matched line without its terminator, clipped at a char
        // boundary with an explicit truncation flag. Display-only; the
        // candidate token still binds the exact match span.
        let mut content_end = position;
        while content_end < bytes.len()
            && bytes[content_end] != b'\r'
            && bytes[content_end] != b'\n'
        {
            content_end += 1;
        }
        let raw = &text[line_start..content_end];
        let (preview, preview_truncated) = crate::candidate_token::bounded_preview(raw);
        locations.push(json!({
            "occurrence": offset as i64 + 1,
            "line": line_number,
            "column": column,
            "preview": preview,
            "preview_truncated": preview_truncated,
        }));
    }
    locations
}

struct CandidateListing {
    entries: Vec<Value>,
    truncated: bool,
}

fn compact_match_candidates(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    literal: &str,
    positions: &[usize],
    locations: &[Value],
) -> CandidateListing {
    let mut entries = Vec::new();
    let mut truncated = false;
    for (position, location) in positions.iter().zip(locations.iter()) {
        let byte_start = *position;
        let byte_end = byte_start + literal.len();
        let line = location.get("line").and_then(Value::as_i64).unwrap_or(1);
        let column = location.get("column").and_then(Value::as_i64).unwrap_or(1);
        let occurrence = location
            .get("occurrence")
            .and_then(Value::as_i64)
            .unwrap_or(1);
        let mut entry = json!({
            "occurrence": occurrence,
            "line": line,
            "column": column,
        });
        match crate::candidate_token::try_mint_candidate_token(
            &loaded.path,
            config_path,
            byte_start,
            byte_end,
            line,
            column,
            literal,
            &loaded.profile,
        ) {
            Some(token) => {
                entry
                    .as_object_mut()
                    .expect("candidate object")
                    .insert("candidate_token".to_string(), json!(token));
            }
            None => {
                truncated = true;
            }
        }
        entries.push(entry);
    }
    CandidateListing { entries, truncated }
}

struct LiteralSpans {
    spans: Vec<(usize, usize)>,
    requested_start_line: i64,
    selected: Map<String, Value>,
    mandatory_start: usize,
    mandatory_end: usize,
}

// Matched logical line spans plus bounded context; mirrors
// core.literal_context_spans (deque of at most context_lines lines before).
fn literal_context_spans(
    text: &str,
    position: usize,
    literal_len: usize,
    context_lines: usize,
    occurrence: i64,
) -> LiteralSpans {
    let end_position = position + literal_len - 1;
    let mut before: VecDeque<(i64, usize, usize)> = VecDeque::new();
    let mut window_spans: Vec<(usize, usize)> = Vec::new();
    let mut requested_start_line = 0i64;
    let mut selected: Option<Map<String, Value>> = None;
    let mut selected_line = 0i64;
    let mut mandatory_end_line = 0i64;
    let mut after_count = 0usize;

    for (offset, (line_start, line_end)) in text_line_spans(text).into_iter().enumerate() {
        let line_number = offset as i64 + 1;
        if selected.is_none() {
            if !(line_start <= position && position < line_end) {
                if context_lines == 0 {
                    before.clear();
                } else {
                    if before.len() == context_lines {
                        before.pop_front();
                    }
                    before.push_back((line_number, line_start, line_end));
                }
                continue;
            }
            requested_start_line = before.front().map(|item| item.0).unwrap_or(line_number);
            window_spans.extend(before.iter().map(|&(_, start, end)| (start, end)));
            let mut selected_map = Map::new();
            selected_map.insert("occurrence".to_string(), json!(occurrence));
            selected_map.insert("line".to_string(), json!(line_number));
            selected_map.insert(
                "column".to_string(),
                json!(text[line_start..position].chars().count() as i64 + 1),
            );
            selected_line = line_number;
            selected = Some(selected_map);
        }

        window_spans.push((line_start, line_end));
        if mandatory_end_line == 0 && end_position < line_end {
            mandatory_end_line = line_number;
            let selected_map = selected.as_mut().expect("selected line already recorded");
            selected_map.insert("end_line".to_string(), json!(line_number));
            selected_map.insert(
                "end_column".to_string(),
                json!(text[line_start..position + literal_len].chars().count() as i64),
            );
            if context_lines == 0 {
                break;
            }
        } else if mandatory_end_line != 0 {
            after_count += 1;
            if after_count == context_lines {
                break;
            }
        }
    }

    let selected = selected.expect("validated literal span could not be located");
    assert!(
        mandatory_end_line != 0,
        "validated literal span could not be located"
    );
    LiteralSpans {
        spans: window_spans,
        requested_start_line,
        mandatory_start: (selected_line - requested_start_line) as usize,
        mandatory_end: (mandatory_end_line - requested_start_line) as usize,
        selected,
    }
}

fn utf8_span_counts(text: &str, start: usize, end: usize) -> (usize, usize) {
    (end - start, text[start..end].chars().count())
}

#[allow(clippy::too_many_arguments)]
fn read_literal_context(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    literal: &str,
    context_lines: usize,
    occurrence: Option<i64>,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
    metered: bool,
    narrowing: &crate::narrowing::FindNarrowing,
) -> UeResult<ReadOutcome> {
    validate_read_limits(max_bytes, max_tokens)?;
    crate::narrowing::validate_find_narrowing(narrowing)?;
    let text = &loaded.text;
    let raw_count = count_literal_matches(text, literal);
    if raw_count == 0 {
        return Err(UniEditError::with_details(
            "target_not_found",
            "literal was not found in the decoded file",
            vec![
                ("revision".to_string(), json!(loaded.profile.sha256)),
                ("matches".to_string(), json!(0)),
            ],
        ));
    }

    // Discover matches, then apply exact find-side narrowing before
    // unique / ambiguous / not-found decisions (never auto-pick).
    let discover_limit = if narrowing.has_any() {
        raw_count
    } else {
        raw_count.min(MAX_FIND_MATCH_LOCATIONS)
    };
    let raw_positions = literal_match_positions(text, literal, discover_limit);
    let filtered_positions =
        crate::narrowing::filter_match_positions(text, literal, &raw_positions, narrowing)?;
    let match_count = if narrowing.has_any() {
        filtered_positions.len()
    } else {
        raw_count
    };
    if match_count == 0 {
        return Err(UniEditError::with_details(
            "target_not_found",
            "literal matched raw candidates but none survived exact narrowing",
            vec![
                ("revision".to_string(), json!(loaded.profile.sha256)),
                ("matches".to_string(), json!(0)),
                ("raw_matches".to_string(), json!(raw_count)),
            ],
        ));
    }

    let preview_source = if narrowing.has_any() {
        &filtered_positions[..]
    } else {
        &raw_positions[..]
    };
    let preview_positions: Vec<usize> = preview_source
        .iter()
        .copied()
        .take(MAX_FIND_MATCH_LOCATIONS)
        .collect();
    let locations = compact_match_locations(text, &preview_positions);
    let candidates = compact_match_candidates(
        &loaded,
        config_path,
        literal,
        &preview_positions,
        &locations,
    );
    let location_details = |mut details: Vec<(String, Value)>| -> Vec<(String, Value)> {
        details.push(("locations".to_string(), json!(locations)));
        details.push(("candidates".to_string(), json!(candidates.entries)));
        if match_count > locations.len() {
            details.push(("locations_truncated".to_string(), json!(true)));
        }
        if candidates.truncated || match_count > locations.len() {
            details.push(("candidates_truncated".to_string(), json!(true)));
        }
        details
    };
    if occurrence.is_none() && match_count != 1 {
        return Err(UniEditError::with_details(
            "ambiguous_match",
            format!(
                "literal matched {match_count} times; specify --occurrence or a candidate_token"
            ),
            location_details(vec![
                ("revision".to_string(), json!(loaded.profile.sha256)),
                ("matches".to_string(), json!(match_count)),
            ]),
        ));
    }
    let selected_occurrence = occurrence.unwrap_or(1);
    if selected_occurrence as usize > match_count {
        return Err(UniEditError::with_details(
            "occurrence_out_of_range",
            format!(
                "occurrence {selected_occurrence} out of range; only {match_count} matches found"
            ),
            location_details(vec![
                ("revision".to_string(), json!(loaded.profile.sha256)),
                ("matches".to_string(), json!(match_count)),
            ]),
        ));
    }

    let selected_position = if narrowing.has_any() {
        filtered_positions[selected_occurrence as usize - 1]
    } else {
        let all_positions = literal_match_positions(text, literal, selected_occurrence as usize);
        *all_positions
            .last()
            .expect("validated literal occurrence disappeared")
    };
    let layout = literal_context_spans(
        text,
        selected_position,
        literal.len(),
        context_lines,
        selected_occurrence,
    );
    let line_metrics: Vec<(usize, usize)> = layout
        .spans
        .iter()
        .map(|&(start, end)| utf8_span_counts(text, start, end))
        .collect();
    let requested_start = 0usize;
    let requested_end = layout.spans.len() - 1;

    if metered {
        return envelope_bounded_literal_result(
            &loaded,
            text,
            &layout,
            &line_metrics,
            context_lines,
            match_count,
            max_bytes,
            max_tokens,
        );
    }

    let (returned_start, returned_end) = fit_literal_context_window(
        &loaded,
        &line_metrics,
        layout.mandatory_start,
        layout.mandatory_end,
        requested_start,
        requested_end,
        max_bytes,
        max_tokens,
        match_count,
        &layout.selected,
    )?;
    let limited_by = read_limit_names_from_counts(
        line_metrics.iter().map(|item| item.0).sum(),
        line_metrics.iter().map(|item| item.1).sum(),
        max_bytes,
        max_tokens,
    );
    let payload = build_literal_context_result(
        &loaded,
        text,
        &layout,
        &line_metrics,
        context_lines,
        match_count,
        returned_start,
        returned_end,
        &limited_by,
        max_bytes,
        max_tokens,
    );
    Ok(ReadOutcome {
        payload,
        profile: loaded.profile.clone(),
    })
}

#[allow(clippy::too_many_arguments)]
fn envelope_bounded_literal_result(
    loaded: &LoadedFile,
    text: &str,
    layout: &LiteralSpans,
    line_metrics: &[(usize, usize)],
    context_lines: usize,
    match_count: usize,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> UeResult<ReadOutcome> {
    let requested_start = 0usize;
    let requested_end = layout.spans.len() - 1;
    let build =
        |returned_start: usize, returned_end: usize, limited_by: &[String]| -> Map<String, Value> {
            build_literal_context_result(
                loaded,
                text,
                layout,
                line_metrics,
                context_lines,
                match_count,
                returned_start,
                returned_end,
                limited_by,
                max_bytes,
                max_tokens,
            )
        };
    let meter = |candidate: &Map<String, Value>| -> (usize, usize) {
        let projected = agent_read_result(candidate, &loaded.profile);
        jsonu::compact_json_line_metrics(&Value::Object(projected))
    };

    let full = build(requested_start, requested_end, &[]);
    let full_output = meter(&full);
    if read_result_fits(full_output, max_bytes, max_tokens) {
        return Ok(ReadOutcome {
            payload: full,
            profile: loaded.profile.clone(),
        });
    }
    let limited_by = read_result_limit_names(full_output, max_bytes, max_tokens);

    let mut returned_start = layout.mandatory_start;
    let mut returned_end = layout.mandatory_end;
    let mandatory = build(returned_start, returned_end, &limited_by);
    let mandatory_output = meter(&mandatory);
    if !read_result_fits(mandatory_output, max_bytes, max_tokens) {
        let mandatory_metrics = &line_metrics[layout.mandatory_start..=layout.mandatory_end];
        return Err(UniEditError::with_details(
            "read_budget_exceeded",
            "the complete matched line span plus compact metadata exceeds the read budget",
            vec![
                ("revision".to_string(), json!(loaded.profile.sha256)),
                ("matches".to_string(), json!(match_count)),
                (
                    "selected".to_string(),
                    Value::Object(layout.selected.clone()),
                ),
                (
                    "required".to_string(),
                    read_content_metrics_from_counts(
                        mandatory_metrics.iter().map(|item| item.0).sum(),
                        mandatory_metrics.iter().map(|item| item.1).sum(),
                        mandatory_metrics.len(),
                    ),
                ),
                (
                    "required_output".to_string(),
                    json!({
                        "bytes": mandatory_output.0,
                        "estimated_tokens": mandatory_output.1,
                    }),
                ),
                (
                    "limits".to_string(),
                    json!({"max_bytes": max_bytes, "max_tokens": max_tokens}),
                ),
                (
                    "limited_by".to_string(),
                    json!(read_result_limit_names(
                        mandatory_output,
                        max_bytes,
                        max_tokens
                    )),
                ),
            ],
        ));
    }

    let mut before_open = true;
    let mut after_open = true;
    let max_distance =
        (layout.mandatory_start - requested_start).max(requested_end - layout.mandatory_end);
    for distance in 1..=max_distance {
        if before_open && layout.mandatory_start >= requested_start + distance {
            let before_index = layout.mandatory_start - distance;
            let candidate = build(before_index, returned_end, &limited_by);
            if read_result_fits(meter(&candidate), max_bytes, max_tokens) {
                returned_start = before_index;
            } else {
                before_open = false;
            }
        }
        let after_index = layout.mandatory_end + distance;
        if after_open && after_index <= requested_end {
            let candidate = build(returned_start, after_index, &limited_by);
            if read_result_fits(meter(&candidate), max_bytes, max_tokens) {
                returned_end = after_index;
            } else {
                after_open = false;
            }
        }
    }

    let payload = build(returned_start, returned_end, &limited_by);
    Ok(ReadOutcome {
        payload,
        profile: loaded.profile.clone(),
    })
}

#[allow(clippy::too_many_arguments)]
fn fit_literal_context_window(
    loaded: &LoadedFile,
    line_metrics: &[(usize, usize)],
    mandatory_start: usize,
    mandatory_end: usize,
    requested_start: usize,
    requested_end: usize,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
    match_count: usize,
    selected: &Map<String, Value>,
) -> UeResult<(usize, usize)> {
    let mandatory_metrics = &line_metrics[mandatory_start..=mandatory_end];
    let mandatory_bytes: usize = mandatory_metrics.iter().map(|item| item.0).sum();
    let mandatory_chars: usize = mandatory_metrics.iter().map(|item| item.1).sum();
    let mandatory_limits =
        read_limit_names_from_counts(mandatory_bytes, mandatory_chars, max_bytes, max_tokens);
    if !mandatory_limits.is_empty() {
        return Err(UniEditError::with_details(
            "read_budget_exceeded",
            "the complete matched line span exceeds the read budget",
            vec![
                ("revision".to_string(), json!(loaded.profile.sha256)),
                ("matches".to_string(), json!(match_count)),
                ("selected".to_string(), Value::Object(selected.clone())),
                (
                    "required".to_string(),
                    read_content_metrics_from_counts(
                        mandatory_bytes,
                        mandatory_chars,
                        mandatory_metrics.len(),
                    ),
                ),
                (
                    "limits".to_string(),
                    json!({"max_bytes": max_bytes, "max_tokens": max_tokens}),
                ),
                ("limited_by".to_string(), json!(mandatory_limits)),
            ],
        ));
    }

    let mut returned_start = mandatory_start;
    let mut returned_end = mandatory_end;
    let mut returned_bytes = mandatory_bytes;
    let mut returned_chars = mandatory_chars;
    let mut before_open = true;
    let mut after_open = true;
    let max_distance = (mandatory_start - requested_start).max(requested_end - mandatory_end);
    for distance in 1..=max_distance {
        if before_open && mandatory_start >= requested_start + distance {
            let before_index = mandatory_start - distance;
            let (before_bytes, before_chars) = line_metrics[before_index];
            let candidate_bytes = returned_bytes + before_bytes;
            let candidate_chars = returned_chars + before_chars;
            if read_limit_names_from_counts(candidate_bytes, candidate_chars, max_bytes, max_tokens)
                .is_empty()
            {
                returned_start = before_index;
                returned_bytes = candidate_bytes;
                returned_chars = candidate_chars;
            } else {
                before_open = false;
            }
        }
        let after_index = mandatory_end + distance;
        if after_open && after_index <= requested_end {
            let (after_bytes, after_chars) = line_metrics[after_index];
            let candidate_bytes = returned_bytes + after_bytes;
            let candidate_chars = returned_chars + after_chars;
            if read_limit_names_from_counts(candidate_bytes, candidate_chars, max_bytes, max_tokens)
                .is_empty()
            {
                returned_end = after_index;
                returned_bytes = candidate_bytes;
                returned_chars = candidate_chars;
            } else {
                after_open = false;
            }
        }
    }
    Ok((returned_start, returned_end))
}

#[allow(clippy::too_many_arguments)]
fn build_literal_context_result(
    loaded: &LoadedFile,
    text: &str,
    layout: &LiteralSpans,
    line_metrics: &[(usize, usize)],
    context_lines: usize,
    match_count: usize,
    returned_start: usize,
    returned_end: usize,
    limited_by: &[String],
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> Map<String, Value> {
    let requested_start = 0usize;
    let requested_end = layout.spans.len() - 1;
    let returned_spans = &layout.spans[returned_start..=returned_end];
    let returned_lines: Vec<&str> = returned_spans
        .iter()
        .map(|&(start, end)| &text[start..end])
        .collect();
    let returned_text = returned_lines.concat();
    let returned_start_line = layout.requested_start_line + returned_start as i64;
    let returned_end_line = layout.requested_start_line + returned_end as i64;
    let mut data = loaded.profile.to_map();
    data.insert("text".to_string(), json!(returned_text));
    let entries: Vec<Value> = returned_lines
        .iter()
        .enumerate()
        .map(|(offset, line)| {
            json!({
                "number": returned_start_line + offset as i64,
                "text": line,
            })
        })
        .collect();
    data.insert("lines".to_string(), Value::Array(entries));
    data.insert("matches".to_string(), json!(match_count));
    data.insert(
        "selected".to_string(),
        Value::Object(layout.selected.clone()),
    );
    let mandatory_start =
        layout.selected["line"].as_i64().unwrap_or(0) - layout.requested_start_line;
    let mandatory_end =
        layout.selected["end_line"].as_i64().unwrap_or(0) - layout.requested_start_line;
    data.insert(
        "context".to_string(),
        json!({
            "requested": context_lines,
            "before": mandatory_start - returned_start as i64,
            "after": returned_end as i64 - mandatory_end,
        }),
    );
    if returned_start != requested_start || returned_end != requested_end {
        let requested_bytes: usize = line_metrics.iter().map(|item| item.0).sum();
        let requested_chars: usize = line_metrics.iter().map(|item| item.1).sum();
        let returned_metrics = &line_metrics[returned_start..=returned_end];
        let returned_bytes: usize = returned_metrics.iter().map(|item| item.0).sum();
        let returned_chars: usize = returned_metrics.iter().map(|item| item.1).sum();
        data.insert("truncated".to_string(), json!(true));
        let mut read_limit = Map::new();
        read_limit.insert(
            "limits".to_string(),
            json!({"max_bytes": max_bytes, "max_tokens": max_tokens}),
        );
        read_limit.insert("limited_by".to_string(), json!(limited_by));
        read_limit.insert(
            "returned".to_string(),
            read_content_metrics_from_counts(returned_bytes, returned_chars, returned_spans.len()),
        );
        read_limit.insert(
            "total".to_string(),
            read_content_metrics_from_counts(requested_bytes, requested_chars, layout.spans.len()),
        );
        read_limit.insert(
            "window".to_string(),
            json!({
                "requested": {
                    "start": layout.requested_start_line,
                    "end": layout.requested_start_line + requested_end as i64,
                },
                "returned": {
                    "start": returned_start_line,
                    "end": returned_end_line,
                },
            }),
        );
        data.insert("read_limit".to_string(), Value::Object(read_limit));
    }
    data
}

// ---------------------------------------------------------------------------
// Continuation tokens (uec2) and the read policy fingerprint.
// ---------------------------------------------------------------------------

pub(crate) fn read_policy_fingerprint(
    path: &Path,
    loaded_config: &Config,
    rule: &Rule,
    explicit_config: Option<&PathBuf>,
) -> String {
    let resolved_root = config::resolve_lexical(&loaded_config.root_dir);
    let mode = if explicit_config.is_some() {
        "explicit"
    } else if loaded_config.config_path.is_some() {
        "discovered"
    } else {
        "none"
    };
    let relative_path: Option<String> = loaded_config.config_path.as_ref().map(|_| {
        path.strip_prefix(&resolved_root)
            .map(|value| value.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default()
    });
    let evidence = json!({
        "evidence_version": 1,
        "target": config::display_path(path),
        "config_mode": mode,
        "config_path": loaded_config
            .config_path
            .as_ref()
            .map(|value| config::display_path(&config::resolve_lexical(value))),
        "root": config::display_path(&resolved_root),
        "relative_path": relative_path,
        "rule": {
            "glob": rule.glob,
            "encoding": rule.encoding,
            "newline": rule.newline,
            "managed": rule.managed,
        },
    });
    profile::sha256_hex(&jsonu::canonical_json_bytes(&evidence))
}

fn continuation_too_large(message: &str) -> UniEditError {
    UniEditError::new("continuation_too_large", message)
}

fn invalid_continuation() -> UniEditError {
    UniEditError::new(
        "invalid_continuation",
        "continuation token is malformed or non-canonical",
    )
}

#[allow(clippy::too_many_arguments)]
fn encode_read_continuation(
    loaded: &LoadedFile,
    budget_scope: &str,
    line_start: i64,
    line_end: i64,
    config_path: Option<&PathBuf>,
    max_bytes: Option<i64>,
    max_tokens: Option<i64>,
) -> UeResult<String> {
    let policy = read_policy_fingerprint(&loaded.path, &loaded.config, &loaded.rule, config_path);
    let payload = json!({
        "budget_scope": budget_scope,
        "config": config_path.map(|value| config::display_path(value)),
        "limits": {"max_bytes": max_bytes, "max_tokens": max_tokens},
        "path": config::display_path(&loaded.path),
        "policy": policy,
        "range": [line_start, line_end],
        "revision": loaded.profile.sha256,
    });
    let payload_bytes = jsonu::canonical_json_bytes(&payload);
    if payload_bytes.len() > MAX_CONTINUATION_PAYLOAD_BYTES {
        return Err(continuation_too_large(
            "generated continuation payload exceeds the supported size",
        ));
    }
    let checksum = Sha256::digest(&payload_bytes);
    let token = format!(
        "{CONTINUATION_PREFIX}.{}.{}",
        URL_SAFE_NO_PAD.encode(&payload_bytes),
        URL_SAFE_NO_PAD.encode(checksum),
    );
    if token.len() > MAX_CONTINUATION_TOKEN_BYTES {
        return Err(continuation_too_large(
            "generated continuation token exceeds the supported size",
        ));
    }
    Ok(token)
}

/// Resolve the target path and explicit config bound by a continuation token
/// without re-reading the file. The typed transport uses this to mint a
/// selection token for a continuation observation from the token's own
/// bindings; the observation itself is supplied by the caller's read
/// (ADR-0030 amendment).
pub fn continuation_source(token: &str) -> UeResult<(PathBuf, Option<PathBuf>)> {
    let continuation = decode_read_continuation(token)?;
    Ok((continuation.path, continuation.config_path))
}

pub(crate) fn base64url_decode(value: &str) -> UeResult<Vec<u8>> {
    if value.is_empty() || value.contains('=') {
        return Err(invalid_continuation());
    }
    let raw = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| invalid_continuation())?;
    if URL_SAFE_NO_PAD.encode(&raw) != value {
        return Err(invalid_continuation());
    }
    Ok(raw)
}

#[cfg(windows)]
pub(crate) fn valid_token_path_text(value: &str) -> bool {
    if value.is_empty() || value.contains('\0') {
        return false;
    }
    let path = Path::new(value);
    path.is_absolute()
        && config::display_path(path) == value
        && !path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
}

#[cfg(not(windows))]
pub(crate) fn valid_token_path_text(value: &str) -> bool {
    if value.is_empty() || value.contains('\0') {
        return false;
    }
    if !value.starts_with('/') {
        return false;
    }
    if value.starts_with("//") {
        return false;
    }
    // Path(value) round-trip: no duplicate slashes, no trailing slash, and
    // no "." or ".." components.
    if value.contains("//") {
        return false;
    }
    if value.len() > 1 && value.ends_with('/') {
        return false;
    }
    !value
        .split('/')
        .any(|component| component == "." || component == "..")
}

pub(crate) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .chars()
            .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase())
}

fn validated_token_integer(value: &Value) -> UeResult<i64> {
    // as_i64 rejects booleans, floats, and values above MAX_READ_INTEGER.
    let number = value.as_i64().ok_or_else(invalid_continuation)?;
    if number < 1 {
        return Err(invalid_continuation());
    }
    Ok(number)
}

fn validated_optional_token_integer(value: &Value) -> UeResult<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(validated_token_integer(value)?))
}

fn decode_read_continuation(token: &str) -> UeResult<ReadContinuation> {
    if token.len() > MAX_CONTINUATION_TOKEN_BYTES {
        return Err(continuation_too_large(
            "continuation token exceeds the supported size",
        ));
    }
    if !token.is_ascii() {
        return Err(invalid_continuation());
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(invalid_continuation());
    }
    let (prefix, payload_text, checksum_text) = (parts[0], parts[1], parts[2]);
    if prefix != CONTINUATION_PREFIX {
        if prefix.starts_with("uec") {
            return Err(UniEditError::new(
                "unsupported_continuation_version",
                "continuation token version is not supported",
            ));
        }
        return Err(invalid_continuation());
    }
    let payload_bytes = base64url_decode(payload_text)?;
    if payload_bytes.len() > MAX_CONTINUATION_PAYLOAD_BYTES {
        return Err(continuation_too_large(
            "continuation payload exceeds the supported size",
        ));
    }
    let checksum = base64url_decode(checksum_text)?;
    if checksum.len() != 32 {
        return Err(invalid_continuation());
    }
    if Sha256::digest(&payload_bytes).as_slice() != checksum.as_slice() {
        return Err(invalid_continuation());
    }

    let parsed: Value =
        serde_json::from_slice(&payload_bytes).map_err(|_| invalid_continuation())?;
    // Canonical round-trip rejects duplicate keys, reordered keys, and any
    // non-canonical number or whitespace formatting.
    if jsonu::canonical_json_bytes(&parsed) != payload_bytes {
        return Err(invalid_continuation());
    }
    let object = parsed.as_object().ok_or_else(invalid_continuation)?;
    let expected_keys = [
        "budget_scope",
        "config",
        "limits",
        "path",
        "policy",
        "range",
        "revision",
    ];
    if object.len() != expected_keys.len()
        || !expected_keys.iter().all(|key| object.contains_key(*key))
    {
        return Err(invalid_continuation());
    }

    let budget_scope = object["budget_scope"]
        .as_str()
        .ok_or_else(invalid_continuation)?;
    if budget_scope != "content" && budget_scope != "compact" {
        return Err(invalid_continuation());
    }
    let path_text = object["path"].as_str().ok_or_else(invalid_continuation)?;
    if !valid_token_path_text(path_text) {
        return Err(invalid_continuation());
    }
    let config_text = match &object["config"] {
        Value::Null => None,
        Value::String(text) => {
            if !valid_token_path_text(text) {
                return Err(invalid_continuation());
            }
            Some(text.clone())
        }
        _ => return Err(invalid_continuation()),
    };
    let revision = object["revision"]
        .as_str()
        .ok_or_else(invalid_continuation)?;
    if !valid_digest(revision) {
        return Err(invalid_continuation());
    }
    let policy = object["policy"].as_str().ok_or_else(invalid_continuation)?;
    if !valid_digest(policy) {
        return Err(invalid_continuation());
    }
    let line_range = object["range"]
        .as_array()
        .ok_or_else(invalid_continuation)?;
    if line_range.len() != 2 {
        return Err(invalid_continuation());
    }
    let line_start = validated_token_integer(&line_range[0])?;
    let line_end = validated_token_integer(&line_range[1])?;
    if line_end < line_start {
        return Err(invalid_continuation());
    }
    let limits = object["limits"]
        .as_object()
        .ok_or_else(invalid_continuation)?;
    if limits.len() != 2 || !limits.contains_key("max_bytes") || !limits.contains_key("max_tokens")
    {
        return Err(invalid_continuation());
    }
    let max_bytes = validated_optional_token_integer(&limits["max_bytes"])?;
    let max_tokens = validated_optional_token_integer(&limits["max_tokens"])?;
    if max_bytes.is_none() && max_tokens.is_none() {
        return Err(invalid_continuation());
    }
    Ok(ReadContinuation {
        path: PathBuf::from(path_text),
        revision: revision.to_string(),
        budget_scope: budget_scope.to_string(),
        line_start,
        line_end,
        config_path: config_text.map(PathBuf::from),
        policy: policy.to_string(),
        max_bytes,
        max_tokens,
    })
}

fn continue_read(token: &str, metered: bool) -> UeResult<ReadOutcome> {
    let continuation = decode_read_continuation(token)?;
    let requested_scope = if metered { "compact" } else { "content" };
    if continuation.budget_scope != requested_scope {
        return Err(UniEditError::with_details(
            "continuation_scope_mismatch",
            "continuation budget scope does not match the selected output mode",
            vec![
                ("token_scope".to_string(), json!(continuation.budget_scope)),
                ("requested_scope".to_string(), json!(requested_scope)),
            ],
        ));
    }
    let path = continuation.path.clone();
    if config::resolve_lexical(&path) != path {
        return Err(UniEditError::new(
            "continuation_path_mismatch",
            "continuation target no longer resolves to its bound canonical path",
        ));
    }
    if !path.is_file() {
        return Err(UniEditError::new(
            "stale_continuation",
            "continuation target is missing or is no longer a regular file",
        ));
    }

    let policy_mismatch = || {
        UniEditError::new(
            "continuation_policy_mismatch",
            "continuation configuration or effective policy changed",
        )
    };
    let (loaded_config, rule) =
        profile::resolve_config_rule(&path, continuation.config_path.as_ref())
            .map_err(|_| policy_mismatch())?;
    let current_policy = read_policy_fingerprint(
        &path,
        &loaded_config,
        &rule,
        continuation.config_path.as_ref(),
    );
    if current_policy != continuation.policy {
        return Err(policy_mismatch());
    }

    let raw = profile::read_snapshot(&path).map_err(|error| {
        if error.code == "file_not_found" {
            UniEditError::new(
                "stale_continuation",
                "continuation target is missing or is no longer a regular file",
            )
        } else {
            error
        }
    })?;
    if profile::sha256_hex(&raw) != continuation.revision {
        return Err(UniEditError::new(
            "stale_continuation",
            "continuation target bytes changed after the prior read",
        ));
    }

    let loaded = profile::load_raw_file(path, raw, loaded_config, rule)?;
    read_loaded_linear(
        loaded,
        Some(continuation.line_start),
        Some(continuation.line_end),
        continuation.max_bytes,
        continuation.max_tokens,
        continuation.config_path.clone(),
        true,
        metered,
    )
}

// ---------------------------------------------------------------------------
// Agent projection; mirrors cli.agent_read_result byte-for-byte.
// ---------------------------------------------------------------------------

pub fn agent_encoding_evidence(profile: &FileProfile) -> Option<Value> {
    if !profile.encoding_requires_rule {
        return None;
    }
    Some(json!({
        "selected": profile.encoding,
        "source": profile.encoding_source,
        "confidence": profile.encoding_confidence,
        "candidates": profile.encoding_candidates,
        "evidence": profile.encoding_evidence,
        "requires_rule": true,
    }))
}

pub fn agent_read_result(
    payload: &Map<String, Value>,
    profile: &FileProfile,
) -> Map<String, Value> {
    let mut result = Map::new();
    result.insert("revision".to_string(), json!(profile.sha256));
    result.insert(
        "risks".to_string(),
        json!(profile::profile_risk_flags(profile)),
    );
    let has_selected = payload.contains_key("selected");
    if has_selected {
        result.insert("matches".to_string(), payload["matches"].clone());
        result.insert("selected".to_string(), payload["selected"].clone());
        result.insert("context".to_string(), payload["context"].clone());
    }
    if let Some(lines) = payload.get("lines") {
        result.insert("lines".to_string(), lines.clone());
    } else {
        result.insert(
            "text".to_string(),
            payload.get("text").cloned().unwrap_or(Value::Null),
        );
    }
    if let Some(encoding) = agent_encoding_evidence(profile) {
        result.insert("encoding".to_string(), encoding);
    }
    if payload.get("truncated") != Some(&json!(true)) {
        return result;
    }
    let read_limit = payload["read_limit"]
        .as_object()
        .expect("truncated read carries a read_limit object");
    result.insert("truncated".to_string(), json!(true));
    result.insert("returned".to_string(), read_limit["returned"].clone());
    result.insert("total".to_string(), read_limit["total"].clone());
    result.insert("limited_by".to_string(), read_limit["limited_by"].clone());
    result.insert("limits".to_string(), read_limit["limits"].clone());
    if has_selected {
        result.insert("window".to_string(), read_limit["window"].clone());
        result.insert(
            "next_action".to_string(),
            json!(
                "The complete match is present; raise the reported read limit \
                 only if the omitted optional context is required."
            ),
        );
        return result;
    }
    result.insert("next_line".to_string(), read_limit["next_line"].clone());
    let continuation = read_limit.get("continuation");
    if let Some(token) = continuation {
        result.insert("continuation".to_string(), token.clone());
    }
    let returned_lines = read_limit["returned"]["lines"].as_i64().unwrap_or(0);
    let total_lines = read_limit["total"]["lines"].as_i64().unwrap_or(0);
    let next_line = read_limit["next_line"].as_i64().unwrap_or(0);
    let next_action = if returned_lines == 0 {
        let limited_by: Vec<String> = read_limit["limited_by"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|name| format!("--{}", name.replace('_', "-")))
                    .collect()
            })
            .unwrap_or_default();
        let limit_flags = limited_by.join(" and ");
        format!(
            "No complete line plus compact metadata fits at line {next_line}; re-run \
             --lines {next_line}-{next_line} --agent with a deliberately \
             higher {limit_flags}."
        )
    } else if continuation.is_some() {
        "Continue with read --continue CONTINUATION --agent.".to_string()
    } else {
        let last_line = next_line + total_lines - returned_lines - 1;
        format!(
            "Continue with read --lines {next_line}-{last_line} --agent; \
             use read --find when the exact target literal is known."
        )
    };
    result.insert("next_action".to_string(), json!(next_action));
    result
}
