// Effective-policy explanation and focused risk recommendations.

use crate::config;
use crate::profile;
use crate::quick_replace;
use crate::verify;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub fn explain_file(
    file_path: &Path,
    config_path: Option<&PathBuf>,
) -> UeResult<Map<String, Value>> {
    let path = config::resolve_lexical(file_path);
    let policy = profile::path_policy(&path, config_path)?;
    if policy.get("state").and_then(Value::as_str) == Some("policy_error") {
        let message = policy
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("unable to resolve path policy");
        let code = policy
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("policy_error");
        return Err(UniEditError::new(code, message));
    }

    let (_, rule) = profile::resolve_config_rule(&path, config_path)?;
    let mut effective = Map::new();
    effective.insert("encoding".to_string(), json!(rule.encoding));
    effective.insert("newline".to_string(), json!(rule.newline));
    effective.insert("managed".to_string(), json!(rule.managed));
    effective.insert("quick_replace".to_string(), json!(rule.quick_replace));

    let mut result = Map::new();
    result.insert("ok".to_string(), json!(true));
    result.insert("path".to_string(), json!(config::display_path(&path)));
    result.insert("exists".to_string(), json!(path.is_file()));
    copy_policy_field(&mut result, &policy, "state");
    copy_policy_field(&mut result, &policy, "root_dir");
    copy_policy_field(&mut result, &policy, "config_path");
    copy_policy_field(&mut result, &policy, "relative_path");
    copy_policy_field(&mut result, &policy, "matched_rule");
    result.insert("effective".to_string(), Value::Object(effective));
    result.insert("profile".to_string(), Value::Null);
    result.insert("risks".to_string(), json!([]));
    result.insert("verification_ok".to_string(), Value::Null);
    result.insert("issues".to_string(), json!([]));
    result.insert("recommendations".to_string(), json!([]));

    let mut recommendations = Vec::new();
    if policy.get("state").and_then(Value::as_str) == Some("unmanaged") {
        recommendations.push(recommendation(
            "unmanaged",
            "Add an explicit managed rule if this file needs byte-preserving edits.",
        ));
    }

    let mut loaded_profile = None;
    if path.is_file() {
        let loaded = profile::load_file(&path, config_path)?;
        let verification = verify::verify_loaded(&loaded)?;
        let profile_value = verification.get("profile").cloned().ok_or_else(|| {
            UniEditError::new("verify_failed", "verification returned no file profile")
        })?;
        let profile_map = profile_value.as_object().ok_or_else(|| {
            UniEditError::new("verify_failed", "verification returned no file profile")
        })?;
        let risks = profile::profile_risk_flags(&loaded.profile)
            .into_iter()
            .filter(|risk| risk != "unmanaged")
            .collect::<Vec<_>>();
        result.insert("profile".to_string(), profile_value.clone());
        result.insert("risks".to_string(), json!(risks));
        result.insert(
            "verification_ok".to_string(),
            verification.get("ok").cloned().unwrap_or(Value::Null),
        );
        result.insert(
            "issues".to_string(),
            verification
                .get("issues")
                .cloned()
                .unwrap_or_else(|| json!([])),
        );

        if profile_map.get("encoding").and_then(Value::as_str) == Some("ascii")
            && rule.encoding == "auto"
        {
            recommendations.push(recommendation(
                "ascii_unicode_upgrade",
                "ASCII bytes are UTF-8 compatible, but auto preserves ASCII. Set encoding = \"utf-8\" for this path before inserting Unicode.",
            ));
        }
        if profile_map
            .get("encoding_requires_rule")
            .and_then(Value::as_bool)
            == Some(true)
            && rule.encoding == "auto"
        {
            let code = if profile_map
                .get("ambiguous_encoding")
                .and_then(Value::as_bool)
                == Some(true)
            {
                "ambiguous_encoding"
            } else {
                "uncertain_encoding"
            };
            recommendations.push(recommendation(
                code,
                "Review encoding_evidence and set an explicit encoding rule before writing this file.",
            ));
        }
        loaded_profile = Some(loaded.profile);
    }

    let availability =
        quick_replace::availability_report(&rule, loaded_profile.as_ref());
    if availability.get("available").and_then(Value::as_bool) != Some(true)
        && rule.quick_replace
    {
        if let Some(action) = availability.get("reason").and_then(Value::as_str) {
            recommendations.push(recommendation("quick_replace_blocked", action));
        }
    }
    result.insert("quick_replace".to_string(), Value::Object(availability));

    result.insert("recommendations".to_string(), Value::Array(recommendations));
    Ok(result)
}

fn copy_policy_field(result: &mut Map<String, Value>, policy: &Map<String, Value>, field: &str) {
    result.insert(
        field.to_string(),
        policy.get(field).cloned().unwrap_or(Value::Null),
    );
}

fn recommendation(code: &str, action: &str) -> Value {
    let mut item = Map::new();
    item.insert("code".to_string(), json!(code));
    item.insert("action".to_string(), json!(action));
    Value::Object(item)
}
