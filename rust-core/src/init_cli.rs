// CLI parsing and presentation for proposal-first native onboarding.

use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use uni_edit_rs::{UeResult, UniEditError, onboarding};

#[derive(Debug)]
struct InitArgs {
    path: String,
    scan: bool,
    output: Option<String>,
    max_files: i64,
    max_bytes: i64,
    agent: bool,
    json: bool,
}

impl Default for InitArgs {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            scan: false,
            output: None,
            max_files: 10_000,
            max_bytes: 2 * 1024 * 1024,
            agent: false,
            json: false,
        }
    }
}

pub fn run_init(rest: &[String]) -> UeResult<u8> {
    let args = parse_args(rest)?;
    if !args.scan {
        return Err(UniEditError::new(
            "invalid_arguments",
            "init currently requires --scan",
        ));
    }
    if args.max_files < 1 || args.max_bytes < 1 {
        return Err(UniEditError::new(
            "invalid_arguments",
            "--max-files and --max-bytes must be positive",
        ));
    }
    let output = args.output.as_deref().map(PathBuf::from);
    let payload = onboarding::init_scan(
        Path::new(&args.path),
        output.as_deref(),
        usize::try_from(args.max_files)
            .map_err(|_| UniEditError::new("invalid_arguments", "--max-files is too large"))?,
        u64::try_from(args.max_bytes)
            .map_err(|_| UniEditError::new("invalid_arguments", "--max-bytes is too large"))?,
    )?;

    if args.agent {
        crate::emit_payload(&Value::Object(agent_init_result(&payload)), true, false);
    } else if args.json {
        crate::emit_payload(&Value::Object(payload.clone()), false, true);
    } else {
        println!("{}", render_init_result(&payload));
    }
    Ok(0)
}

fn parse_args(rest: &[String]) -> UeResult<InitArgs> {
    let mut args = InitArgs::default();
    let mut positional = false;
    let mut index = 0usize;
    while index < rest.len() {
        let raw = &rest[index];
        let (flag, attached) = split_flag(raw);
        match flag {
            "--scan" if attached.is_none() => args.scan = true,
            "--agent" if attached.is_none() => args.agent = true,
            "--json" if attached.is_none() => args.json = true,
            "--output" => args.output = Some(flag_value(rest, &mut index, attached)?),
            "--max-files" => {
                args.max_files = int_value(rest, &mut index, attached, "--max-files")?;
            }
            "--max-bytes" => {
                args.max_bytes = int_value(rest, &mut index, attached, "--max-bytes")?;
            }
            _ if raw.starts_with('-') => {
                return Err(UniEditError::new(
                    "invalid_arguments",
                    format!("unrecognized arguments: {raw}"),
                ));
            }
            _ => {
                if positional {
                    return Err(UniEditError::new(
                        "invalid_arguments",
                        format!("unrecognized arguments: {raw}"),
                    ));
                }
                args.path = raw.clone();
                positional = true;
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

fn int_value(
    rest: &[String],
    index: &mut usize,
    attached: Option<&str>,
    flag: &str,
) -> UeResult<i64> {
    let value = flag_value(rest, index, attached)?;
    value.parse::<i64>().map_err(|_| {
        UniEditError::new(
            "invalid_arguments",
            format!("argument {flag}: invalid int value: '{value}'"),
        )
    })
}

fn agent_init_result(payload: &Map<String, Value>) -> Map<String, Value> {
    let mut result = Map::new();
    for (source, target) in [
        ("ok", "ok"),
        ("output", "output"),
        ("scanned", "scanned"),
        ("proposed_count", "proposed"),
        ("review_count", "review"),
        ("skipped_count", "skipped"),
    ] {
        result.insert(
            target.to_string(),
            payload.get(source).cloned().unwrap_or(Value::Null),
        );
    }
    result
}

fn render_init_result(payload: &Map<String, Value>) -> String {
    [
        format!("ok: {}", python_bool(payload["ok"].as_bool().unwrap())),
        format!("root: {}", payload["root"].as_str().unwrap()),
        format!("output: {}", payload["output"].as_str().unwrap()),
        format!("scanned: {}", payload["scanned"]),
        format!("proposed: {}", payload["proposed_count"]),
        format!("needs_review: {}", payload["review_count"]),
        format!("skipped: {}", payload["skipped_count"]),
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
    fn parser_owns_bounds_attached_values_and_output_conflicts() {
        let args = parse_args(&[
            "repo".to_string(),
            "--scan".to_string(),
            "--max-files=12".to_string(),
            "--max-bytes".to_string(),
            "34".to_string(),
            "--agent".to_string(),
        ])
        .unwrap();
        assert!(args.scan);
        assert_eq!(args.path, "repo");
        assert_eq!(args.max_files, 12);
        assert_eq!(args.max_bytes, 34);
        assert!(args.agent);

        let error = parse_args(&["--agent".to_string(), "--json".to_string()]).unwrap_err();
        assert_eq!(error.code, "invalid_arguments");
    }
}
