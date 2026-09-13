//! Revision-bound selection tokens (uest1) for typed edits (ADR-0057).
//!
//! A token pins the canonical target path, read policy fingerprint, exact
//! revision, an inclusive 1-based line range, and the sha256 digest of the
//! exact decoded selection text. Validation re-derives the same lines under
//! the current revision, so a matching digest pins the exact bytes without
//! encoding-dependent offset math. Tokens are integrity-bound state
//! carriers, never bearer authorization; every use repeats the normal
//! root, policy, identity, revision, and candidate checks.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::profile::{self, FileProfile, LoadedFile};
use crate::read;
use crate::{UeResult, UniEditError};

pub const SELECTION_TOKEN_PREFIX: &str = "uest1";
pub const SELECTION_TOKEN_VERSION: i64 = 1;
pub const MAX_SELECTION_TOKEN_BYTES: usize = 4096;
const MAX_SELECTION_PAYLOAD_BYTES: usize = 3072;

/// A decoded selection token in canonical form.
#[derive(Debug)]
pub struct SelectionToken {
    pub path: String,
    pub policy: String,
    pub revision: String,
    pub line_start: i64,
    pub line_end: i64,
    pub digest: String,
    pub encoding: String,
    pub bom: String,
    pub newline: String,
}

fn invalid_token() -> UniEditError {
    UniEditError::new(
        "invalid_selection_token",
        "selection token is malformed or non-canonical",
    )
}

fn stale_token(reason: &str) -> UniEditError {
    UniEditError::new("selection_token_stale", reason)
}

fn too_large() -> UniEditError {
    UniEditError::new(
        "selection_token_too_large",
        "generated selection token exceeds the supported size",
    )
}

fn canonical_payload(token: &SelectionToken) -> Value {
    json!({
        "bom": token.bom,
        "digest": token.digest,
        "encoding": token.encoding,
        "line_end": token.line_end,
        "line_start": token.line_start,
        "newline": token.newline,
        "path": token.path,
        "policy": token.policy,
        "revision": token.revision,
        "v": SELECTION_TOKEN_VERSION,
    })
}

/// Mint a selection token for a complete line selection observed under the
/// given profile. The selection text must be the exact decoded lines,
/// terminators included. Empty selection text is allowed only for an observed
/// zero-width caret (`line_start == line_end`), whose digest is sha256("").
pub fn mint_selection_token(
    path: &Path,
    config_path: Option<&PathBuf>,
    line_start: i64,
    line_end: i64,
    selection_text: &str,
    profile: &FileProfile,
) -> UeResult<String> {
    if line_start < 1 || line_end < line_start {
        return Err(stale_token("selection line range is empty or invalid"));
    }
    if selection_text.is_empty() {
        // E4.3 caret: empty text only when the declared range is a zero-width
        // line-anchored insertion point (before `line_start`, or EOF when
        // `line_start == line_count + 1` — validated against the loaded file).
        if line_start != line_end {
            return Err(stale_token(
                "empty selection text is only valid for a zero-width caret",
            ));
        }
    }
    let (config, rule) = profile::resolve_config_rule(path, config_path)?;
    let token = SelectionToken {
        path: crate::config::display_path(path),
        policy: read::read_policy_fingerprint(path, &config, &rule, config_path),
        revision: profile.sha256.clone(),
        line_start,
        line_end,
        digest: profile::sha256_hex(selection_text.as_bytes()),
        encoding: profile.encoding.clone(),
        bom: profile.bom.clone(),
        newline: profile.newline.clone(),
    };
    let payload_bytes = crate::jsonu::canonical_json_bytes(&canonical_payload(&token));
    if payload_bytes.len() > MAX_SELECTION_PAYLOAD_BYTES {
        return Err(too_large());
    }
    let checksum = Sha256::digest(&payload_bytes);
    let token_text = format!(
        "{}.{}.{}",
        SELECTION_TOKEN_PREFIX,
        URL_SAFE_NO_PAD.encode(&payload_bytes),
        URL_SAFE_NO_PAD.encode(checksum),
    );
    if token_text.len() > MAX_SELECTION_TOKEN_BYTES {
        return Err(too_large());
    }
    Ok(token_text)
}

fn strict_string(payload: &Value, key: &str) -> UeResult<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(invalid_token)
}

/// Strictly decode a selection token: canonical prefix, canonical base64url,
/// checksum over the payload bytes, exact field set, and validated values.
pub fn decode_selection_token(token: &str) -> UeResult<SelectionToken> {
    if token.len() > MAX_SELECTION_TOKEN_BYTES {
        return Err(too_large());
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts[0] != SELECTION_TOKEN_PREFIX {
        return Err(invalid_token());
    }
    let payload_bytes = read::base64url_decode(parts[1]).map_err(|_| invalid_token())?;
    let checksum = read::base64url_decode(parts[2]).map_err(|_| invalid_token())?;
    if URL_SAFE_NO_PAD.encode(&payload_bytes) != parts[1] {
        return Err(invalid_token());
    }
    if URL_SAFE_NO_PAD.encode(&checksum) != parts[2] {
        return Err(invalid_token());
    }
    if Sha256::digest(&payload_bytes).as_slice() != checksum.as_slice() {
        return Err(invalid_token());
    }
    let payload: Value = serde_json::from_slice(&payload_bytes).map_err(|_| invalid_token())?;
    if payload.as_object().map(|object| object.len()) != Some(10) {
        return Err(invalid_token());
    }
    if payload.get("v").and_then(Value::as_i64) != Some(SELECTION_TOKEN_VERSION) {
        return Err(invalid_token());
    }
    let path = strict_string(&payload, "path")?;
    if !read::valid_token_path_text(&path) {
        return Err(invalid_token());
    }
    let token = SelectionToken {
        path,
        policy: strict_string(&payload, "policy")?,
        revision: strict_string(&payload, "revision")?,
        line_start: payload
            .get("line_start")
            .and_then(Value::as_i64)
            .ok_or_else(invalid_token)?,
        line_end: payload
            .get("line_end")
            .and_then(Value::as_i64)
            .ok_or_else(invalid_token)?,
        digest: strict_string(&payload, "digest")?,
        encoding: strict_string(&payload, "encoding")?,
        bom: strict_string(&payload, "bom")?,
        newline: strict_string(&payload, "newline")?,
    };
    if !read::valid_digest(&token.digest) {
        return Err(invalid_token());
    }
    if token.line_start < 1 || token.line_end < token.line_start {
        return Err(invalid_token());
    }
    Ok(token)
}

/// A selection token that has been validated against one loaded snapshot.
#[derive(Debug)]
pub struct ValidatedSelection {
    pub token: SelectionToken,
    pub byte_start: usize,
    pub byte_end: usize,
    pub selection_text: String,
    pub occurrence: i64,
    pub prior_scope: crate::successor_proof::LineRange,
}

/// Validate a decoded token against the freshly loaded file without publishing.
pub fn validate_selection_token_against_loaded(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    token_text: &str,
) -> UeResult<ValidatedSelection> {
    let parsed = decode_selection_token(token_text)?;
    if crate::config::display_path(&loaded.path) != parsed.path {
        return Err(stale_token("selection token is bound to a different path"));
    }
    let policy =
        read::read_policy_fingerprint(&loaded.path, &loaded.config, &loaded.rule, config_path);
    if policy != parsed.policy {
        return Err(stale_token(
            "effective policy changed since the establishing read",
        ));
    }
    if loaded.profile.sha256 != parsed.revision {
        return Err(stale_token(
            "file revision changed since the establishing read",
        ));
    }
    if loaded.profile.encoding != parsed.encoding
        || loaded.profile.bom != parsed.bom
        || loaded.profile.newline != parsed.newline
    {
        return Err(stale_token(
            "byte profile changed since the establishing read",
        ));
    }
    let spans = read::text_line_spans(&loaded.text);
    let line_count = spans.len() as i64;
    let empty_digest = profile::sha256_hex(b"");
    let is_caret = parsed.line_start == parsed.line_end && parsed.digest == empty_digest;

    let (selection_start, selection_end, selection_text, prior_scope) = if is_caret {
        // Zero-width caret: before line N, or EOF when N == line_count + 1.
        // Empty files mint/validate caret at line 1 only.
        let caret_line = parsed.line_start;
        let (byte_offset, scope_line) = if line_count == 0 {
            if caret_line != 1 {
                return Err(stale_token(
                    "empty-file caret must use line_start == line_end == 1",
                ));
            }
            (0usize, 1i64)
        } else if caret_line >= 1 && caret_line <= line_count {
            (spans[(caret_line - 1) as usize].0, caret_line)
        } else if caret_line == line_count + 1 {
            (loaded.text.len(), line_count)
        } else {
            return Err(stale_token(
                "caret line is outside the observed file line range",
            ));
        };
        (
            byte_offset,
            byte_offset,
            String::new(),
            crate::successor_proof::LineRange::new(scope_line, scope_line)?,
        )
    } else {
        if parsed.line_end as usize > spans.len() || parsed.line_start as usize > spans.len() {
            return Err(stale_token("selection extends past the end of the file"));
        }
        let selection_start = spans[(parsed.line_start - 1) as usize].0;
        let selection_end = spans[(parsed.line_end - 1) as usize].1;
        let selection_text = loaded.text[selection_start..selection_end].to_string();
        if profile::sha256_hex(selection_text.as_bytes()) != parsed.digest {
            return Err(stale_token(
                "selection bytes no longer match the token digest",
            ));
        }
        if selection_text.is_empty() {
            return Err(stale_token(
                "empty selection text is only valid for a zero-width caret",
            ));
        }
        let prior_scope =
            crate::successor_proof::LineRange::new(parsed.line_start, parsed.line_end)?;
        (selection_start, selection_end, selection_text, prior_scope)
    };

    let mut occurrence: i64 = 1;
    if !selection_text.is_empty() {
        let mut from = 0usize;
        while let Some(position) = loaded.text[from..].find(&selection_text) {
            let absolute = from + position;
            if absolute >= selection_start {
                break;
            }
            occurrence += 1;
            from = absolute + selection_text.len();
        }
    }
    Ok(ValidatedSelection {
        token: parsed,
        byte_start: selection_start,
        byte_end: selection_end,
        selection_text,
        occurrence,
        prior_scope,
    })
}

/// Validate a decoded token against the freshly loaded file and publish a
/// strict replacement of the bound selection with `new_text`.
///
/// The replacement is spliced at the exact validated snapshot byte span; the
/// match occurrence is never re-derived by a full-text search, which cannot
/// represent overlapping repeated selections (ADR-0057 amendment).
pub fn replace_with_selection_token(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    token_text: &str,
    new_text: &str,
    result_budget: Option<usize>,
) -> UeResult<Value> {
    let validated = validate_selection_token_against_loaded(&loaded, config_path, token_text)?;
    let (_, target_newline) = crate::verify::parse_newline_policy(
        &loaded.rule.newline,
        &loaded.profile.dominant_newline,
    )?;
    let normalized_new = crate::structured_edit::normalize_newlines(new_text, &target_newline)?;
    let mut updated = String::with_capacity(
        loaded.text.len() - validated.selection_text.len() + normalized_new.len(),
    );
    updated.push_str(&loaded.text[..validated.byte_start]);
    updated.push_str(&normalized_new);
    updated.push_str(&loaded.text[validated.byte_end..]);
    let updated =
        crate::structured_edit::apply_newline_write_policy(&loaded.rule.newline, &updated)?;
    // Caret inserts report an empty active old, so they mint no successor
    // fields; whole-line replacements report the exact replaced selection.
    let match_count = usize::from(!validated.selection_text.is_empty()).max(1);
    let mut prepared = crate::candidate::prepare_text_candidate(
        loaded,
        updated,
        1,
        match_count,
        validated.selection_text.clone(),
    )?;
    prepared.active_occurrence = validated.occurrence as usize;
    // A zero-width caret proves only the insertion offset: its empty text
    // has no line digest, so the neighboring line stays unobserved and
    // outside any successor scope (R01).
    let observed_scope = if validated.selection_text.is_empty() {
        None
    } else {
        Some(validated.prior_scope)
    };
    prepared.prior_scope = observed_scope;
    prepared.edit_spans = vec![crate::candidate::EditSpan {
        old_start: validated.byte_start,
        old_end: validated.byte_end,
        new_len: normalized_new.len(),
        prior_scope: observed_scope,
        // Non-empty selections digest-bind the exact replaced whole lines.
        scope_observed: !validated.selection_text.is_empty(),
    }];
    Ok(Value::Object(
        crate::publication::publish_prepared_optionally_budgeted(&prepared, result_budget)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-uest1-{label}-{serial}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        path
    }

    #[test]
    fn mint_decode_round_trip_preserves_bindings() {
        let root = temp_dir("roundtrip");
        let path = root.join("a.txt");
        fs::write(&path, "keep\nselect me\ntail\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let selection = "select me\n";
        let token = mint_selection_token(&path, None, 2, 2, selection, &loaded.profile).unwrap();
        let decoded = decode_selection_token(&token).unwrap();
        assert_eq!(decoded.line_start, 2);
        assert_eq!(decoded.line_end, 2);
        assert_eq!(decoded.revision, loaded.profile.sha256);
        assert_eq!(decoded.digest, profile::sha256_hex(selection.as_bytes()));
        assert_eq!(decoded.encoding, "utf-8");
        assert_eq!(decoded.newline, "lf");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_or_invalid_range_is_rejected() {
        let root = temp_dir("empty");
        let path = root.join("a.txt");
        fs::write(&path, "one\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let error = mint_selection_token(&path, None, 2, 1, "x", &loaded.profile).unwrap_err();
        assert_eq!(error.code, "selection_token_stale");
        // Empty text with a non-caret (unequal) range stays fail-closed.
        let error = mint_selection_token(&path, None, 1, 2, "", &loaded.profile).unwrap_err();
        assert_eq!(error.code, "selection_token_stale");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn caret_mint_validate_inserts_before_line_and_at_eof() {
        let root = temp_dir("caret");
        let path = root.join("a.txt");
        fs::write(&path, "one\ntwo\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();

        let before_two =
            mint_selection_token(&loaded.path, None, 2, 2, "", &loaded.profile).unwrap();
        let validated =
            validate_selection_token_against_loaded(&loaded, None, &before_two).unwrap();
        assert_eq!(validated.byte_start, validated.byte_end);
        assert_eq!(validated.byte_start, 4); // after "one\n"
        assert!(validated.selection_text.is_empty());
        assert_eq!(validated.token.digest, profile::sha256_hex(b""));

        let at_eof = mint_selection_token(&loaded.path, None, 3, 3, "", &loaded.profile).unwrap();
        let validated = validate_selection_token_against_loaded(&loaded, None, &at_eof).unwrap();
        assert_eq!(validated.byte_start, loaded.text.len());
        assert_eq!(validated.byte_end, loaded.text.len());

        let out_of_range =
            mint_selection_token(&loaded.path, None, 4, 4, "", &loaded.profile).unwrap();
        let error =
            validate_selection_token_against_loaded(&loaded, None, &out_of_range).unwrap_err();
        assert_eq!(error.code, "selection_token_stale");

        let published =
            replace_with_selection_token(loaded, None, &before_two, "IN\n", None).unwrap();
        assert_eq!(published["changed"], json!(true));
        assert_eq!(published["verified"]["ok"], json!(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\nIN\ntwo\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn overlapping_repeated_selection_replaces_exact_lines() {
        // F03 regression: the selected fragment `A\nA\n` occurs non-overlapping
        // at lines 1 and 3, so occurrence-based re-location cannot address the
        // selected lines 2-3 at all. The token's exact snapshot span must win.
        let root = temp_dir("f03-overlap");
        let path = root.join("a.txt");
        fs::write(&path, "A\nA\nA\nA\nA\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let token =
            mint_selection_token(&loaded.path, None, 2, 3, "A\nA\n", &loaded.profile).unwrap();
        let payload = replace_with_selection_token(loaded, None, &token, "X\n", None).unwrap();
        assert_eq!(payload["changed"], json!(true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "A\nX\nA\nA\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bad_checksum_and_oversized_tokens_fail_closed() {
        let root = temp_dir("faults");
        let path = root.join("a.txt");
        fs::write(&path, "one\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let token = mint_selection_token(&path, None, 1, 1, "one\n", &loaded.profile).unwrap();
        let parts: Vec<&str> = token.split('.').collect();
        let mut checksum = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        checksum[0] ^= 0x01;
        let tampered = format!(
            "{}.{}.{}",
            parts[0],
            parts[1],
            URL_SAFE_NO_PAD.encode(checksum)
        );
        let error = decode_selection_token(&tampered).unwrap_err();
        assert_eq!(error.code, "invalid_selection_token");

        let oversized = format!(
            "{}.{}.{}",
            SELECTION_TOKEN_PREFIX,
            "A".repeat(MAX_SELECTION_TOKEN_BYTES),
            "B".repeat(44)
        );
        let error = decode_selection_token(&oversized).unwrap_err();
        assert_eq!(error.code, "selection_token_too_large");
        let _ = fs::remove_dir_all(&root);
    }
}
