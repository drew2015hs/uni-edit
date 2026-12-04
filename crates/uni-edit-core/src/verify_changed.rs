// Git-aware verification of the current changed-file set.

use crate::UeResult;
use crate::git;
use crate::process::ProcessRunner;
use crate::profile::{self, FileProfile};
use crate::verify;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub fn verify_changed(
    start_path: &Path,
    config_path: Option<&PathBuf>,
    all_files: bool,
    runner: &dyn ProcessRunner,
) -> UeResult<Map<String, Value>> {
    let root = git::find_root(runner, start_path)?;
    let changed_paths = git::collect_changed_files(runner, &root)?;
    let mut files = Vec::new();
    let mut skipped_unmanaged = 0usize;
    let mut baseline_count = 0usize;

    for changed_path in &changed_paths {
        let path = crate::config::resolve_lexical(&root.join(&changed_path.relative));
        if !path.is_file() {
            continue;
        }
        let policy = profile::path_policy(&path, config_path)?;
        if policy.get("state").and_then(Value::as_str) == Some("unmanaged") && !all_files {
            // A94 (ADR-0077): an unmanaged file is not checked against
            // policy, but damage that only a wrong-encoding save causes is
            // still reported instead of being skipped silently.
            let damage = git::read_baseline(
                runner,
                &root,
                &changed_path.relative,
                changed_path.head_relative.as_deref(),
            )
            .ok()
            .flatten()
            .and_then(|baseline| unmanaged_damage(&path, config_path, &baseline));
            match damage {
                Some(mut result) => {
                    result.insert(
                        "path".to_string(),
                        json!(crate::config::display_path(&path)),
                    );
                    result.insert(
                        "relative_path".to_string(),
                        json!(git::path_display(&changed_path.relative)),
                    );
                    files.push(Value::Object(result));
                }
                None => skipped_unmanaged += 1,
            }
            continue;
        }

        let mut result = if policy.get("state").and_then(Value::as_str) == Some("policy_error") {
            policy_failure(&path, &policy)
        } else {
            let baseline = git::read_baseline(
                runner,
                &root,
                &changed_path.relative,
                changed_path.head_relative.as_deref(),
            )?;
            if baseline.is_some() {
                baseline_count += 1;
            }
            match verify_path_with_baseline(&path, config_path, baseline.as_ref()) {
                Ok(mut result) => {
                    if let (Some(baseline_value), Some(baseline)) =
                        (result.get_mut("baseline"), baseline.as_ref())
                        && let Some(evidence) = baseline_value.as_object_mut()
                    {
                        evidence.insert(
                            "relative_path".to_string(),
                            json!(git::path_display(&baseline.object_path)),
                        );
                    }
                    result
                }
                Err(error) => verification_failure(&path, &error.code, &error.message),
            }
        };
        result.insert(
            "path".to_string(),
            json!(crate::config::display_path(&path)),
        );
        result.insert(
            "relative_path".to_string(),
            json!(git::path_display(&changed_path.relative)),
        );
        files.push(Value::Object(result));
    }

    let ok = files
        .iter()
        .all(|item| item.get("ok").and_then(Value::as_bool).unwrap_or(false));
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(ok));
    result.insert(
        "root".to_string(),
        json!(crate::config::display_path(&root)),
    );
    result.insert("changed_count".to_string(), json!(changed_paths.len()));
    result.insert("count".to_string(), json!(files.len()));
    result.insert("skipped_unmanaged".to_string(), json!(skipped_unmanaged));
    result.insert("baseline_count".to_string(), json!(baseline_count));
    result.insert("all_files".to_string(), json!(all_files));
    if files.is_empty() && skipped_unmanaged > 0 {
        result.insert(
            "note".to_string(),
            json!(
                "No changed file is managed by a .uni-edit.toml rule, so only encoding damage against the Git baseline was checked. Add rules, or use --all-files, for full profile checks."
            ),
        );
    }
    result.insert("files".to_string(), Value::Array(files));
    Ok(result)
}

/// Damage check for an unmanaged changed file (A94, ADR-0077): the file no
/// longer decodes, its encoding flipped between two non-ASCII encodings, or
/// replacement characters appeared since the Git baseline. Returns a failing
/// file entry, or `None` when nothing of the kind is found.
fn unmanaged_damage(
    path: &Path,
    config_path: Option<&PathBuf>,
    baseline: &git::GitBaseline,
) -> Option<Map<String, Value>> {
    let raw = profile::read_snapshot(path).ok()?;
    // Pure ASCII can hold neither replacement characters nor a legacy
    // encoding, so most files need no baseline comparison at all.
    if raw.is_ascii() {
        return None;
    }
    let (loaded_config, rule) = profile::resolve_config_rule(path, config_path).ok()?;
    let before = profile::load_raw_file(
        path.to_path_buf(),
        baseline.raw.clone(),
        loaded_config.clone(),
        rule.clone(),
    )
    .ok()?;
    if !before.profile.text_like {
        return None;
    }
    let source = baseline.source;
    let mut issues: Vec<String> = Vec::new();
    match profile::load_raw_file(path.to_path_buf(), raw, loaded_config, rule) {
        Err(error) => issues.push(format!(
            "Git baseline ({source}) decodes as {}, but the file no longer decodes: {}",
            before.profile.encoding, error.message
        )),
        Ok(after) => {
            if before.profile.encoding != after.profile.encoding
                && before.profile.encoding != "ascii"
                && after.profile.encoding != "ascii"
            {
                issues.push(format!(
                    "Git baseline ({source}) encoding changed: {} -> {}",
                    before.profile.encoding, after.profile.encoding
                ));
            }
            if after.profile.replacement_chars > before.profile.replacement_chars {
                issues.push(format!(
                    "{} replacement character(s) (U+FFFD) appeared since the Git baseline ({source}); text was lost in a wrong-encoding save",
                    after.profile.replacement_chars - before.profile.replacement_chars
                ));
            }
        }
    }
    if issues.is_empty() {
        return None;
    }
    let mut result = failure(path, json!("unmanaged_encoding_damage"), Value::Null);
    result.insert("issues".to_string(), json!(issues));
    result.insert("managed".to_string(), json!(false));
    Some(result)
}

fn verify_path_with_baseline(
    path: &Path,
    config_path: Option<&PathBuf>,
    baseline: Option<&git::GitBaseline>,
) -> UeResult<Map<String, Value>> {
    let loaded = profile::load_file(path, config_path)?;
    let mut issues = verify::verification_issues(&loaded)?;
    let mut baseline_value = None;

    if let Some(baseline) = baseline {
        let source = baseline.source;
        match profile::load_raw_file(
            loaded.path.clone(),
            baseline.raw.clone(),
            loaded.config.clone(),
            loaded.rule.clone(),
        ) {
            Ok(before) => {
                issues.extend(git_baseline_profile_issues(
                    &before.profile,
                    &loaded.profile,
                    source,
                ));
                let mut evidence = Map::new();
                evidence.insert("source".to_string(), json!(source));
                evidence.insert(
                    "profile".to_string(),
                    Value::Object(before.profile.to_map()),
                );
                baseline_value = Some(Value::Object(evidence));
            }
            Err(error) => {
                issues.push(format!(
                    "Git baseline ({source}) could not be profiled: {}",
                    error.message
                ));
                let mut evidence = Map::new();
                evidence.insert("source".to_string(), json!(source));
                evidence.insert("error".to_string(), json!(error.code));
                evidence.insert("message".to_string(), json!(error.message));
                baseline_value = Some(Value::Object(evidence));
            }
        }
    }

    let mut result = Map::new();
    result.insert("ok".to_string(), json!(issues.is_empty()));
    result.insert("issues".to_string(), json!(issues));
    result.insert(
        "profile".to_string(),
        Value::Object(loaded.profile.to_map()),
    );
    if let Some(baseline) = baseline_value {
        result.insert("baseline".to_string(), baseline);
    }
    Ok(result)
}

fn git_baseline_profile_issues(
    before: &FileProfile,
    after: &FileProfile,
    source: &str,
) -> Vec<String> {
    let prefix = format!("Git baseline ({source})");
    let mut issues = Vec::new();
    compare_profile_field(
        &mut issues,
        &prefix,
        "encoding",
        &before.encoding,
        &after.encoding,
    );
    compare_profile_field(&mut issues, &prefix, "BOM", &before.bom, &after.bom);
    compare_profile_field(
        &mut issues,
        &prefix,
        "newline profile",
        &before.newline,
        &after.newline,
    );
    compare_profile_field(
        &mut issues,
        &prefix,
        "trailing newline",
        &before.trailing_newline,
        &after.trailing_newline,
    );
    if before.newline == "mixed"
        && after.newline == "mixed"
        && before.dominant_newline != after.dominant_newline
    {
        issues.push(format!(
            "{prefix} dominant newline changed: {} -> {}",
            before.dominant_newline, after.dominant_newline
        ));
    }
    if before.text_like != after.text_like {
        let before_kind = if before.text_like {
            "text"
        } else {
            "binary/control"
        };
        let after_kind = if after.text_like {
            "text"
        } else {
            "binary/control"
        };
        issues.push(format!(
            "{prefix} content classification changed: {before_kind} -> {after_kind}"
        ));
    }
    issues
}

fn compare_profile_field(
    issues: &mut Vec<String>,
    prefix: &str,
    label: &str,
    before: &str,
    after: &str,
) {
    if before != after {
        issues.push(format!("{prefix} {label} changed: {before} -> {after}"));
    }
}

fn policy_failure(path: &Path, policy: &Map<String, Value>) -> Map<String, Value> {
    let reason = policy
        .get("reason")
        .cloned()
        .unwrap_or_else(|| json!("unable to resolve path policy"));
    let error = policy
        .get("error")
        .cloned()
        .unwrap_or_else(|| json!("policy_error"));
    failure(path, error, reason)
}

fn verification_failure(path: &Path, code: &str, message: &str) -> Map<String, Value> {
    failure(path, json!(code), json!(message))
}

fn failure(path: &Path, error: Value, reason: Value) -> Map<String, Value> {
    let mut profile = Map::new();
    profile.insert("path".to_string(), json!(crate::config::display_path(path)));
    let mut result = Map::new();
    result.insert("ok".to_string(), json!(false));
    result.insert("issues".to_string(), Value::Array(vec![reason]));
    result.insert("error".to_string(), error);
    result.insert("profile".to_string(), Value::Object(profile));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_profile(encoding: &str, newline: &str, trailing: &str) -> FileProfile {
        FileProfile {
            path: "x".to_string(),
            sha256: "0".repeat(64),
            size: 1,
            encoding: encoding.to_string(),
            encoding_source: "test".to_string(),
            bom: "none".to_string(),
            newline: newline.to_string(),
            dominant_newline: newline.to_string(),
            trailing_newline: trailing.to_string(),
            mixed_newlines: false,
            newline_counts: (0, 1, 0),
            text_like: true,
            config_path: None,
            matched_rule: "*".to_string(),
            managed: true,
            encoding_candidates: vec![encoding.to_string()],
            ambiguous_encoding: false,
            encoding_confidence: "certain".to_string(),
            encoding_requires_rule: false,
            encoding_evidence: json!({}),
            replacement_chars: 0,
        }
    }

    #[test]
    fn baseline_issue_order_is_stable() {
        let before = file_profile("gbk", "crlf", "crlf");
        let after = file_profile("utf-8", "lf", "none");
        assert_eq!(
            git_baseline_profile_issues(&before, &after, "HEAD"),
            vec![
                "Git baseline (HEAD) encoding changed: gbk -> utf-8",
                "Git baseline (HEAD) newline profile changed: crlf -> lf",
                "Git baseline (HEAD) trailing newline changed: crlf -> none",
            ]
        );
    }
}
