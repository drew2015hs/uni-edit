// Native create command: complete in-memory policy validation followed by the
// exclusive ownership-proving publisher from ADR-0046.

use crate::CommandOutput;
use serde_json::{Map, Value, json};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use uni_edit_rs::{
    UeResult, UniEditError, config, creation, profile, publication, semantic_diff, verify,
};

#[derive(Debug, Default)]
struct CreateArgs {
    file: Option<String>,
    content: Option<String>,
    content_file: Option<String>,
    encoding: Option<String>,
    newline: Option<String>,
    config: Option<String>,
    agent: bool,
    json: bool,
}

pub fn create_output(rest: &[String]) -> UeResult<CommandOutput> {
    let args = parse_args(rest)?;
    let file = args.file.as_deref().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "the following arguments are required: file",
        )
    })?;
    let content = load_content(args.content.as_deref(), args.content_file.as_deref())?;
    let path = resolve_creation_path(file)?;
    let config_path = args.config.as_deref().map(PathBuf::from);
    let (loaded_config, rule) = profile::resolve_config_rule(&path, config_path.as_ref())?;
    creation::ensure_target_absent(&path)?;

    if content.starts_with('\u{feff}') {
        return Err(UniEditError::new(
            "input_bom_not_allowed",
            "create content must not start with a BOM; output BOM is controlled by encoding policy",
        ));
    }

    let selected_encoding = resolve_create_encoding(&rule.encoding, args.encoding.as_deref())?;
    let selected_newline = resolve_create_newline(&rule.newline, args.newline.as_deref())?;
    let output_text = selected_newline
        .as_deref()
        .map(|style| normalize_newlines(&content, style))
        .unwrap_or(content);
    let (output_encoding, output_bom) = create_encoding_parts(&selected_encoding);
    let output_bytes = verify::encode_text(&output_text, output_encoding, output_bom)?;
    let candidate =
        profile::load_raw_file(path.clone(), output_bytes.clone(), loaded_config, rule)?;
    semantic_diff::ensure_semantic_text_safe(&candidate)?;
    let mut issues = verify::verification_issues(&candidate)?;
    if candidate.text != output_text {
        issues.insert(0, "candidate encode/decode changed text".to_string());
    }
    if !issues.is_empty() {
        return Err(UniEditError::new(
            "candidate_verification_failed",
            format!("candidate verification failed: {}", issues.join("; ")),
        ));
    }

    let payload = creation::create_exclusive_verified(&path, &output_bytes, |snapshot| {
        publication::assert_configuration_unchanged(&candidate)?;
        let mut refreshed = profile::load_raw_file(
            path.clone(),
            snapshot.raw.clone(),
            candidate.config.clone(),
            candidate.rule.clone(),
        )?;
        refreshed.metadata = Some(snapshot.metadata.clone());
        let verification = verify::verify_loaded(&refreshed)?;
        if verification.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(UniEditError::new(
                "post_write_verification_failed",
                format!("post-create verification failed for {}", path.display()),
            ));
        }
        Ok(create_payload(
            &refreshed,
            &selected_encoding,
            &verification,
        ))
    })?;

    Ok(if args.agent {
        CommandOutput::agent(Value::Object(agent_create_result(&payload)), 0)
    } else if args.json {
        CommandOutput::json(Value::Object(payload.clone()), 0)
    } else {
        CommandOutput::plain(render_create_result(&payload), 0)
    })
}

pub fn run_create(rest: &[String]) -> UeResult<u8> {
    let output = create_output(rest)?;
    output.emit();
    Ok(output.exit)
}

fn parse_args(rest: &[String]) -> UeResult<CreateArgs> {
    let mut args = CreateArgs::default();
    let mut index = 0usize;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
            "--content" => args.content = Some(flag_value(rest, &mut index, attached)?),
            "--content-file" => {
                args.content_file = Some(flag_value(rest, &mut index, attached)?);
            }
            "--encoding" => args.encoding = Some(flag_value(rest, &mut index, attached)?),
            "--newline" => args.newline = Some(flag_value(rest, &mut index, attached)?),
            "--config" => args.config = Some(flag_value(rest, &mut index, attached)?),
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
    if args.content.is_some() && args.content_file.is_some() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "use either --content or --content-file, not both",
        ));
    }
    if args.content.is_none() && args.content_file.is_none() {
        return Err(UniEditError::new(
            "invalid_arguments",
            "create requires --content or --content-file",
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

fn load_content(direct: Option<&str>, file: Option<&str>) -> UeResult<String> {
    if let Some(direct) = direct {
        return Ok(direct.to_string());
    }
    let file = file.ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            "create requires --content or --content-file",
        )
    })?;
    let (source, raw) = if file == "-" {
        let mut raw = Vec::new();
        std::io::stdin().read_to_end(&mut raw).map_err(|error| {
            UniEditError::new(
                "content_read_failed",
                format!("cannot read UTF-8 create content from stdin: {error}"),
            )
        })?;
        ("stdin".to_string(), raw)
    } else {
        let raw = fs::read(file).map_err(|error| {
            UniEditError::new(
                "content_read_failed",
                format!("cannot read UTF-8 create content from {file}: {error}"),
            )
        })?;
        (file.to_string(), raw)
    };
    strict_utf8(raw).map_err(|message| {
        UniEditError::new(
            "content_read_failed",
            format!("cannot read UTF-8 create content from {source}: {message}"),
        )
    })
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

fn resolve_creation_path(file: &str) -> UeResult<PathBuf> {
    let requested = PathBuf::from(file);
    let absolute = if requested.is_absolute() {
        requested
    } else {
        std::env::current_dir()
            .map_err(|error| {
                UniEditError::new(
                    "filesystem_error",
                    format!("cannot resolve current directory: {error}"),
                )
            })?
            .join(requested)
    };
    let name = absolute.file_name().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            format!("create target must name a file: {}", absolute.display()),
        )
    })?;
    let parent = absolute.parent().ok_or_else(|| {
        UniEditError::new(
            "invalid_arguments",
            format!("create target has no parent: {}", absolute.display()),
        )
    })?;
    Ok(config::resolve_lexical(parent).join(name))
}

fn resolve_create_encoding(rule: &str, requested: Option<&str>) -> UeResult<String> {
    let configured = profile::normalize_encoding_name(rule)?;
    let requested = requested
        .map(profile::normalize_encoding_name)
        .transpose()?;
    if requested.as_deref() == Some("auto") {
        return Err(UniEditError::new(
            "invalid_arguments",
            "create --encoding cannot be auto",
        ));
    }
    if configured != "auto" {
        if let Some(requested) = &requested
            && requested != &configured
        {
            return Err(UniEditError::new(
                "policy_conflict",
                format!("create encoding {requested} conflicts with configured {configured}"),
            ));
        }
        return Ok(configured);
    }
    Ok(requested.unwrap_or_else(|| "utf-8".to_string()))
}

fn resolve_create_newline(rule: &str, requested: Option<&str>) -> UeResult<Option<String>> {
    let requested = requested.map(validate_newline).transpose()?;
    if rule == "preserve" {
        return Ok(requested.map(str::to_string));
    }
    let (_, configured) = verify::parse_newline_policy(rule, "none")?;
    if let Some(requested) = requested
        && requested != configured
    {
        return Err(UniEditError::new(
            "policy_conflict",
            format!("create newline {requested} conflicts with configured {configured}"),
        ));
    }
    Ok(Some(configured))
}

fn validate_newline(style: &str) -> UeResult<&str> {
    if matches!(style, "lf" | "crlf" | "cr") {
        Ok(style)
    } else {
        Err(UniEditError::new(
            "invalid_arguments",
            format!(
                "argument --newline: invalid choice: '{style}' (choose from 'lf', 'crlf', 'cr')"
            ),
        ))
    }
}

fn normalize_newlines(text: &str, style: &str) -> String {
    let canonical = text.replace("\r\n", "\n").replace('\r', "\n");
    match style {
        "lf" => canonical,
        "crlf" => canonical.replace('\n', "\r\n"),
        "cr" => canonical.replace('\n', "\r"),
        _ => unreachable!("validated newline"),
    }
}

fn create_encoding_parts(encoding: &str) -> (&str, &str) {
    if encoding == "utf-8-sig" {
        ("utf-8", "utf-8")
    } else {
        (encoding, "none")
    }
}

fn create_payload(
    refreshed: &profile::LoadedFile,
    requested_encoding: &str,
    verification: &Map<String, Value>,
) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("created".to_string(), json!(true));
    payload.insert("changed".to_string(), json!(true));
    payload.insert("before_sha256".to_string(), Value::Null);
    payload.insert("after_sha256".to_string(), json!(refreshed.profile.sha256));
    payload.insert("match_count".to_string(), json!(0));
    payload.insert("matched_text".to_string(), json!(""));
    payload.insert("requested_encoding".to_string(), json!(requested_encoding));
    payload.insert(
        "profile".to_string(),
        Value::Object(refreshed.profile.to_map()),
    );
    let mut verified = Map::new();
    verified.insert(
        "ok".to_string(),
        verification.get("ok").cloned().unwrap_or(json!(false)),
    );
    verified.insert(
        "issues".to_string(),
        verification
            .get("issues")
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    payload.insert("verified".to_string(), Value::Object(verified));
    payload
}

fn agent_create_result(payload: &Map<String, Value>) -> Map<String, Value> {
    let profile = payload["profile"].as_object().unwrap();
    let verified = payload["verified"].as_object().unwrap();
    let mut result = Map::new();
    result.insert(
        "ok".to_string(),
        json!(verified["ok"].as_bool() == Some(true)),
    );
    result.insert("created".to_string(), payload["created"].clone());
    result.insert("revision".to_string(), payload["after_sha256"].clone());
    result.insert("encoding".to_string(), profile["encoding"].clone());
    result.insert("bom".to_string(), profile["bom"].clone());
    result.insert("newline".to_string(), profile["newline"].clone());
    result
}

fn render_create_result(payload: &Map<String, Value>) -> String {
    let profile = payload["profile"].as_object().unwrap();
    let verified = payload["verified"].as_object().unwrap();
    [
        format!(
            "created: {}",
            python_bool(payload["created"].as_bool().unwrap())
        ),
        format!("path: {}", profile["path"].as_str().unwrap()),
        format!("revision: {}", payload["after_sha256"].as_str().unwrap()),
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

fn python_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_requires_exactly_one_content_source() {
        let error = parse_args(&["fresh.txt".to_string()]).unwrap_err();
        assert_eq!(error.code, "invalid_arguments");

        let error = parse_args(&[
            "fresh.txt".to_string(),
            "--content=x".to_string(),
            "--content-file=y".to_string(),
        ])
        .unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
    }

    #[test]
    fn newline_and_encoding_policy_conflicts_are_explicit() {
        let error = resolve_create_encoding("gbk", Some("utf-8")).unwrap_err();
        assert_eq!(error.code, "policy_conflict");
        let error = resolve_create_newline("require-crlf", Some("lf")).unwrap_err();
        assert_eq!(error.code, "policy_conflict");
    }

    #[test]
    fn strict_utf8_uses_python_compatible_error_shape() {
        let error = strict_utf8(b"valid\xffinvalid".to_vec()).unwrap_err();
        assert_eq!(
            error,
            "'utf-8' codec can't decode byte 0xff in position 5: invalid start byte"
        );
    }
}
