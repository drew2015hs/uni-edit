//! Policy-gated deterministic quick replace (E5 / ADR-0061).
//!
//! Relaxes only the agent-supplied `expect_hash` requirement for opted-in
//! low-risk UTF-8/ASCII profiles. Byte identity, uniqueness, and publication
//! barriers remain unchanged.

use crate::candidate;
use crate::config::Rule;
use crate::profile::{self, LoadedFile};
use crate::publication;
use crate::structured_edit;
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};

const QUICK_REPLACE_WORKFLOW: &str = "next_action: use uni-edit read FILE --agent (or typed uni_edit_read), then uni_edit_replace with expect_hash set to the returned revision (or a selection_token / successor_proof).";

/// Why quick replace is unavailable for a resolved rule + optional profile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QuickReplaceBlockReason {
    NotOptedIn,
    EncodingNotLowRisk { encoding: String },
    MixedNewlines,
    EmptyFragment,
}

impl QuickReplaceBlockReason {
    pub fn code(&self) -> &'static str {
        "quick_replace_not_allowed"
    }

    pub fn message(&self) -> String {
        match self {
            Self::NotOptedIn => format!(
                "quick replace is not opted in for this path; set quick_replace = true on an explicit low-risk rule. {QUICK_REPLACE_WORKFLOW}"
            ),
            Self::EncodingNotLowRisk { encoding } => format!(
                "quick replace requires explicit encoding utf-8 or ascii (got '{encoding}'). {QUICK_REPLACE_WORKFLOW}"
            ),
            Self::MixedNewlines => format!(
                "quick replace is blocked because the file has mixed or ambiguous newlines. {QUICK_REPLACE_WORKFLOW}"
            ),
            Self::EmptyFragment => format!(
                "quick replace requires non-empty old and new UTF-8 text. {QUICK_REPLACE_WORKFLOW}"
            ),
        }
    }
}

/// Rule-level eligibility (encoding + opt-in) without reading file bytes.
pub fn rule_profile_eligible(rule: &Rule) -> Result<(), QuickReplaceBlockReason> {
    if !rule.quick_replace {
        return Err(QuickReplaceBlockReason::NotOptedIn);
    }
    match rule.encoding.as_str() {
        "utf-8" | "ascii" => Ok(()),
        other => Err(QuickReplaceBlockReason::EncodingNotLowRisk {
            encoding: other.to_string(),
        }),
    }
}

/// Full eligibility against a loaded snapshot (rule + newline risk).
pub fn assess_eligibility(loaded: &LoadedFile) -> Result<(), QuickReplaceBlockReason> {
    rule_profile_eligible(&loaded.rule)?;
    if loaded.profile.mixed_newlines || loaded.profile.newline == "mixed" {
        return Err(QuickReplaceBlockReason::MixedNewlines);
    }
    Ok(())
}

fn not_allowed(reason: QuickReplaceBlockReason) -> UniEditError {
    UniEditError::new(reason.code(), reason.message())
}

/// Explain/report fields for availability.
pub fn availability_report(
    rule: &Rule,
    profile: Option<&profile::FileProfile>,
) -> Map<String, Value> {
    let mut report = Map::new();
    report.insert("flag".to_string(), json!(rule.quick_replace));
    if let Err(reason) = rule_profile_eligible(rule) {
        report.insert("available".to_string(), json!(false));
        report.insert("blocked_by".to_string(), json!(reason_label(&reason)));
        report.insert("reason".to_string(), json!(reason.message()));
        return report;
    }
    if let Some(profile) = profile
        && (profile.mixed_newlines || profile.newline == "mixed")
    {
        let reason = QuickReplaceBlockReason::MixedNewlines;
        report.insert("available".to_string(), json!(false));
        report.insert("blocked_by".to_string(), json!(reason_label(&reason)));
        report.insert("reason".to_string(), json!(reason.message()));
        return report;
    }
    report.insert("available".to_string(), json!(true));
    report.insert("blocked_by".to_string(), Value::Null);
    report.insert("reason".to_string(), Value::Null);
    report
}

fn reason_label(reason: &QuickReplaceBlockReason) -> &'static str {
    match reason {
        QuickReplaceBlockReason::NotOptedIn => "not_opted_in",
        QuickReplaceBlockReason::EncodingNotLowRisk { .. } => "encoding",
        QuickReplaceBlockReason::MixedNewlines => "mixed_newlines",
        QuickReplaceBlockReason::EmptyFragment => "empty_fragment",
    }
}

/// Prepare and publish a unique exact replacement without `expect_hash`.
pub fn publish_quick_replace(
    loaded: LoadedFile,
    old: &str,
    new: &str,
    result_budget: Option<usize>,
) -> UeResult<Map<String, Value>> {
    if old.is_empty() || new.is_empty() {
        return Err(not_allowed(QuickReplaceBlockReason::EmptyFragment));
    }
    if let Err(reason) = assess_eligibility(&loaded) {
        return Err(not_allowed(reason));
    }

    // Exact-only matching: quick replace never inherits the newline
    // normalization fallback of the structured replace path, so `old` must be
    // a complete, unique, verbatim match of decoded snapshot bytes
    // (ADR-0061 amendment). `new` keeps the approved write-policy handling.
    let matches: Vec<usize> = loaded
        .text
        .match_indices(old)
        .map(|(index, _)| index)
        .collect();
    match matches.len() {
        0 => {
            return Err(UniEditError::with_details(
                "target_not_found",
                "quick replace requires a unique exact match; normalized newline matching is not available on this path",
                crate::match_report::miss_details(old, loaded.text.len(), &loaded.profile.sha256),
            ));
        }
        1 => {}
        _ => {
            return Err(UniEditError::with_details(
                "ambiguous_match",
                format!(
                    "quick replace target matched {} times; a unique exact match is required",
                    matches.len()
                ),
                crate::match_report::ambiguity_details(
                    &loaded.text,
                    &matches,
                    &loaded.profile.sha256,
                ),
            ));
        }
    }
    let byte_start = matches[0];
    let (_, target_newline) = crate::verify::parse_newline_policy(
        &loaded.rule.newline,
        &loaded.profile.dominant_newline,
    )?;
    let normalized_new = structured_edit::normalize_newlines(new, &target_newline)?;
    let mut updated = String::with_capacity(loaded.text.len() - old.len() + normalized_new.len());
    updated.push_str(&loaded.text[..byte_start]);
    updated.push_str(&normalized_new);
    updated.push_str(&loaded.text[byte_start + old.len()..]);
    let updated = structured_edit::apply_newline_write_policy(&loaded.rule.newline, &updated)?;
    let prepared = candidate::prepare_text_candidate(loaded, updated, 1, 1, old.to_string())?;
    publication::publish_prepared_optionally_budgeted(&prepared, result_budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{self, Rule};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_workspace(label: &str, config: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-e5-{label}-{serial}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join(".uni-edit.toml"), config).unwrap();
        path
    }

    #[test]
    fn config_defaults_quick_replace_false() {
        let root = temp_workspace(
            "cfg-default",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        );
        let config = config::discover_config(&root, None).unwrap();
        assert!(!config.default_quick_replace);
        let rule = config.resolve_for(&root.join("a.txt")).unwrap();
        assert!(!rule.quick_replace);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_inherits_quick_replace_from_defaults() {
        let root = temp_workspace(
            "cfg-inherit",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n\n[[rules]]\nglob = \"opted.txt\"\n",
        );
        let config = config::discover_config(&root, None).unwrap();
        assert!(config.default_quick_replace);
        let rule = config.resolve_for(&root.join("opted.txt")).unwrap();
        assert!(rule.quick_replace);
        assert_eq!(rule.encoding, "utf-8");
        let dump = config::check_config(&root, None).unwrap();
        assert_eq!(dump["defaults"]["quick_replace"], json!(true));
        assert_eq!(dump["rules"][0]["quick_replace"], json!(true));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_unknown_key_still_fails() {
        let root = temp_workspace(
            "cfg-unknown",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\nnope = 1\n",
        );
        let error = config::discover_config(&root, None).unwrap_err();
        assert_eq!(error.code, "invalid_config");
        assert!(error.message.contains("unknown key"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rule_eligibility_requires_opt_in_and_low_risk_encoding() {
        let ok = Rule {
            glob: "*".into(),
            encoding: "utf-8".into(),
            newline: "preserve".into(),
            managed: true,
            quick_replace: true,
        };
        assert!(rule_profile_eligible(&ok).is_ok());

        let mut auto = ok.clone();
        auto.encoding = "auto".into();
        assert!(matches!(
            rule_profile_eligible(&auto),
            Err(QuickReplaceBlockReason::EncodingNotLowRisk { .. })
        ));

        let mut off = ok.clone();
        off.quick_replace = false;
        assert_eq!(
            rule_profile_eligible(&off),
            Err(QuickReplaceBlockReason::NotOptedIn)
        );
    }

    #[test]
    fn opted_in_unique_succeeds_without_hash() {
        let root = temp_workspace(
            "qr-ok",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n",
        );
        let path = root.join("v.txt");
        fs::write(&path, "version = \"1.0.0\"\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let payload = publish_quick_replace(loaded, "1.0.0", "1.0.1", None).unwrap();
        assert_eq!(payload["changed"], json!(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "version = \"1.0.1\"\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zero_match_fails_without_write() {
        let root = temp_workspace(
            "qr-zero",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n",
        );
        let path = root.join("v.txt");
        fs::write(&path, "version = \"1.0.0\"\n").unwrap();
        let before = fs::read(&path).unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let error = publish_quick_replace(loaded, "missing", "x", None).unwrap_err();
        assert_eq!(error.code, "target_not_found");
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ambiguous_match_fails_without_write() {
        let root = temp_workspace(
            "qr-ambig",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n",
        );
        let path = root.join("v.txt");
        fs::write(&path, "aa aa\n").unwrap();
        let before = fs::read(&path).unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let error = publish_quick_replace(loaded, "aa", "bb", None).unwrap_err();
        assert_eq!(error.code, "ambiguous_match");
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f11_lf_anchor_is_exact_only_against_crlf_file() {
        // F11 regression: the quick path never falls back to normalized
        // newline matching — an LF anchor cannot touch a CRLF file.
        let root = temp_workspace(
            "qr-crlf-exact",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\nquick_replace = true\n",
        );
        let path = root.join("v.txt");
        fs::write(&path, "old\r\n").unwrap();
        let before = fs::read(&path).unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let error = publish_quick_replace(loaded, "old\n", "new\n", None).unwrap_err();
        assert_eq!(error.code, "target_not_found");
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn non_opt_in_fails_quick_replace_not_allowed() {
        let root = temp_workspace(
            "qr-off",
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\n",
        );
        let path = root.join("v.txt");
        fs::write(&path, "version = \"1.0.0\"\n").unwrap();
        let before = fs::read(&path).unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let error = publish_quick_replace(loaded, "1.0.0", "1.0.1", None).unwrap_err();
        assert_eq!(error.code, "quick_replace_not_allowed");
        assert!(error.message.contains("next_action"));
        assert_eq!(fs::read(&path).unwrap(), before);
        let _ = fs::remove_dir_all(&root);
    }
}
