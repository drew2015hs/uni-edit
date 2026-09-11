// File-profile verification shared by the CLI and future mutation gates.

use crate::profile::{self, FileProfile, LoadedFile};
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub fn verify_file(
    file_path: &Path,
    config_path: Option<&PathBuf>,
) -> UeResult<Map<String, Value>> {
    let loaded = profile::load_file(file_path, config_path)?;
    verify_loaded(&loaded)
}

pub fn verify_loaded(loaded: &LoadedFile) -> UeResult<Map<String, Value>> {
    let issues = verification_issues(loaded)?;
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(issues.is_empty()));
    result.insert("issues".to_string(), json!(issues));
    result.insert(
        "profile".to_string(),
        Value::Object(loaded.profile.to_map()),
    );
    Ok(result)
}

pub fn verification_issues(loaded: &LoadedFile) -> UeResult<Vec<String>> {
    let write_bom = resolve_write_bom(&loaded.rule.encoding, &loaded.profile.bom)?;
    let expected_bytes = encode_text(&loaded.text, &loaded.profile.encoding, write_bom)?;
    let mut issues = Vec::new();

    if expected_bytes != loaded.raw {
        issues.push("decode/encode roundtrip changed bytes".to_string());
    }
    if !loaded.profile.text_like || has_unsafe_control_characters(&loaded.text) {
        issues.push("file contains binary or unsafe control characters".to_string());
    }
    if loaded.profile.encoding_requires_rule && loaded.rule.encoding == "auto" {
        issues.push(encoding_rule_required_message(&loaded.profile, false));
    }
    issues.extend(encoding_rule_issues(
        &loaded.rule.encoding,
        &loaded.profile,
    )?);

    let (newline_mode, expected_newline) =
        parse_newline_policy(&loaded.rule.newline, &loaded.profile.dominant_newline)?;
    if newline_mode != "preserve" && loaded.profile.newline != "none" {
        let actual = &loaded.profile.dominant_newline;
        let detail = if loaded.profile.newline == "mixed" {
            format!("got mixed (dominant {actual})")
        } else if actual != &expected_newline {
            format!("got {actual}")
        } else {
            String::new()
        };
        if !detail.is_empty() {
            if newline_mode == "migrate" {
                issues.push(format!(
                    "newline migration pending: target {expected_newline}, {detail}"
                ));
            } else {
                issues.push(format!("required newline {expected_newline}, {detail}"));
            }
        }
    }
    Ok(issues)
}

pub fn encode_text(text: &str, encoding: &str, bom: &str) -> UeResult<Vec<u8>> {
    let mut output = bom_bytes(bom)?.to_vec();
    let body = match encoding {
        "ascii" => {
            if !text.is_ascii() {
                return Err(encode_error(encoding, text));
            }
            text.as_bytes().to_vec()
        }
        "utf-8" => text.as_bytes().to_vec(),
        "gbk" => {
            let (encoded, _, had_errors) = encoding_rs::GBK.encode(text);
            if had_errors {
                return Err(encode_error(encoding, text));
            }
            encoded.into_owned()
        }
        "utf-16-le" => text
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
        "utf-16-be" => text
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<_>>(),
        _ => {
            return Err(UniEditError::new(
                "unsupported_encoding",
                format!("unsupported configured encoding: {encoding}"),
            ));
        }
    };
    output.extend(body);
    Ok(output)
}

pub fn resolve_write_bom<'a>(rule_encoding: &str, current_bom: &'a str) -> UeResult<&'a str> {
    let normalized = profile::normalize_encoding_name(rule_encoding)?;
    if normalized == "utf-8-sig" {
        Ok("utf-8")
    } else {
        Ok(current_bom)
    }
}

pub fn encoding_rule_issues(
    rule_encoding: &str,
    file_profile: &FileProfile,
) -> UeResult<Vec<String>> {
    let expected = profile::normalize_encoding_name(rule_encoding)?;
    if expected == "auto" {
        return Ok(Vec::new());
    }
    if expected == "utf-8-sig" {
        let mut issues = Vec::new();
        if !matches!(file_profile.encoding.as_str(), "ascii" | "utf-8") {
            issues.push(format!(
                "expected encoding utf-8-sig, got {}",
                file_profile.encoding
            ));
        }
        if file_profile.bom != "utf-8" {
            issues.push(format!("expected BOM utf-8, got {}", file_profile.bom));
        }
        return Ok(issues);
    }
    if expected == "utf-8" && matches!(file_profile.encoding.as_str(), "ascii" | "utf-8") {
        return Ok(Vec::new());
    }
    if expected == "gbk" && matches!(file_profile.encoding.as_str(), "ascii" | "gbk") {
        return Ok(Vec::new());
    }
    if file_profile.encoding != expected {
        return Ok(vec![format!(
            "expected encoding {expected}, got {}",
            file_profile.encoding
        )]);
    }
    Ok(Vec::new())
}

pub fn encoding_rule_required_message(file_profile: &FileProfile, before_writing: bool) -> String {
    let suffix = if before_writing {
        " before writing"
    } else {
        ""
    };
    if file_profile.ambiguous_encoding {
        return format!(
            "ambiguous encoding candidates ({}); add a config rule{suffix}",
            file_profile.encoding_candidates.join(", ")
        );
    }
    format!(
        "uncertain encoding detection ({} via {}, confidence {}); add a config rule{suffix}",
        file_profile.encoding, file_profile.encoding_source, file_profile.encoding_confidence
    )
}

pub fn parse_newline_policy(
    rule_newline: &str,
    dominant_newline: &str,
) -> UeResult<(String, String)> {
    if rule_newline == "preserve" {
        let selected = if dominant_newline == "none" {
            "lf"
        } else {
            validate_newline(dominant_newline)?
        };
        return Ok(("preserve".to_string(), selected.to_string()));
    }

    let normalized = match rule_newline
        .trim()
        .to_lowercase()
        .replace('_', "-")
        .as_str()
    {
        "lf" | "unix" => "require-lf".to_string(),
        "crlf" | "windows" => "require-crlf".to_string(),
        "cr" | "mac" => "require-cr".to_string(),
        "fix-lf" => "migrate-lf".to_string(),
        "fix-crlf" => "migrate-crlf".to_string(),
        "fix-cr" => "migrate-cr".to_string(),
        value => value.to_string(),
    };
    for mode in ["require", "migrate"] {
        let prefix = format!("{mode}-");
        if let Some(style) = normalized.strip_prefix(&prefix) {
            return Ok((mode.to_string(), validate_newline(style)?.to_string()));
        }
    }
    Err(UniEditError::new(
        "invalid_config",
        format!("unsupported newline policy: {rule_newline}"),
    ))
}

pub fn has_unsafe_control_characters(text: &str) -> bool {
    text.chars().any(|character| {
        !matches!(character, '\t' | '\n' | '\r' | '\u{c}')
            && ((character as u32) < 32 || character as u32 == 127)
    })
}

fn validate_newline(style: &str) -> UeResult<&str> {
    if matches!(style, "lf" | "crlf" | "cr") {
        Ok(style)
    } else {
        Err(UniEditError::new(
            "invalid_config",
            format!("unsupported newline style: {style}"),
        ))
    }
}

fn bom_bytes(bom: &str) -> UeResult<&'static [u8]> {
    match bom {
        "none" => Ok(b""),
        "utf-8" => Ok(profile::BOM_UTF8),
        "utf-16-le" => Ok(profile::BOM_UTF16_LE),
        "utf-16-be" => Ok(profile::BOM_UTF16_BE),
        _ => Err(UniEditError::new(
            "unsupported_encoding",
            format!("unsupported BOM: {bom}"),
        )),
    }
}

fn encode_error(encoding: &str, text: &str) -> UniEditError {
    let unsupported = text
        .chars()
        .enumerate()
        .find(|(_, character)| match encoding {
            "ascii" => !character.is_ascii(),
            "gbk" => {
                let value = character.to_string();
                let (_, _, had_errors) = encoding_rs::GBK.encode(&value);
                had_errors
            }
            _ => false,
        });
    let Some((position, character)) = unsupported else {
        return UniEditError::new("encode_failed", format!("cannot encode text as {encoding}"));
    };
    let code = character as u32;
    let escaped = if code <= 0xff {
        format!("\\x{code:02x}")
    } else if code <= 0xffff {
        format!("\\u{code:04x}")
    } else {
        format!("\\U{code:08x}")
    };
    let reason = match encoding {
        "ascii" => "ordinal not in range(128)",
        "gbk" => "illegal multibyte sequence",
        _ => "encoding rejected the character",
    };
    UniEditError::new(
        "encode_failed",
        format!(
            "cannot encode text as {encoding}: '{encoding}' codec can't encode character '{escaped}' in position {position}: {reason}"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_all_supported_native_forms() {
        assert_eq!(encode_text("A", "ascii", "none").unwrap(), b"A");
        assert_eq!(
            encode_text("中", "utf-8", "utf-8").unwrap(),
            b"\xef\xbb\xbf\xe4\xb8\xad"
        );
        assert_eq!(encode_text("中", "gbk", "none").unwrap(), b"\xd6\xd0");
        assert_eq!(
            encode_text("A", "utf-16-le", "utf-16-le").unwrap(),
            b"\xff\xfeA\0"
        );
        assert_eq!(
            encode_text("A", "utf-16-be", "utf-16-be").unwrap(),
            b"\xfe\xff\0A"
        );
    }

    #[test]
    fn distinguishes_required_and_migration_newlines() {
        assert_eq!(
            parse_newline_policy("require-crlf", "lf").unwrap(),
            ("require".to_string(), "crlf".to_string())
        );
        assert_eq!(
            parse_newline_policy("fix-lf", "crlf").unwrap(),
            ("migrate".to_string(), "lf".to_string())
        );
    }
}
