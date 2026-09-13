//! Revision-bound candidate tokens (uect1) for ambiguous matches (ADR-0063).
//!
//! A token pins the canonical target path, read policy fingerprint, exact
//! revision, an exclusive byte span of one exact candidate match, the sha256
//! digest of those decoded bytes, and encoding/BOM/newline evidence. Tokens are
//! integrity-bound state carriers, never bearer authorization; every use
//! repeats the normal root, policy, identity, revision, and candidate checks.
//! Size budget is 1,024 bytes (E0 contract). Oversized mint fails closed so
//! callers see omission / truncation guidance rather than truncated authority.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::profile::{self, FileProfile, LoadedFile};
use crate::read;
use crate::{UeResult, UniEditError};

pub const CANDIDATE_TOKEN_PREFIX: &str = "uect1";
pub const CANDIDATE_TOKEN_VERSION: i64 = 1;
pub const MAX_CANDIDATE_TOKEN_BYTES: usize = 1024;
const MAX_CANDIDATE_PAYLOAD_BYTES: usize = 768;
pub const MAX_CANDIDATES_PER_MATCH: usize = 8;
/// Bounded preview length for candidate selection contexts (E7).
pub const MAX_MATCH_PREVIEW_BYTES: usize = 240;

/// Clip candidate preview text at a char boundary with an explicit
/// truncation flag. Display-only; tokens still bind exact spans.
pub fn bounded_preview(raw: &str) -> (String, bool) {
    if raw.len() <= MAX_MATCH_PREVIEW_BYTES {
        (raw.to_string(), false)
    } else {
        let mut end = MAX_MATCH_PREVIEW_BYTES;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
        (raw[..end].to_string(), true)
    }
}

/// A decoded candidate token in canonical form.
#[derive(Debug)]
pub struct CandidateToken {
    pub path: String,
    pub policy: String,
    pub revision: String,
    pub byte_start: i64,
    pub byte_end: i64,
    pub line: i64,
    pub column: i64,
    pub digest: String,
    pub encoding: String,
    pub bom: String,
    pub newline: String,
}

fn invalid_token() -> UniEditError {
    UniEditError::new(
        "invalid_candidate_token",
        "candidate token is malformed or non-canonical",
    )
}

fn stale_token(reason: &str) -> UniEditError {
    UniEditError::new("candidate_token_stale", reason)
}

fn too_large() -> UniEditError {
    UniEditError::new(
        "candidate_token_too_large",
        "generated candidate token exceeds the supported size",
    )
}

fn canonical_payload(token: &CandidateToken) -> Value {
    json!({
        "bom": token.bom,
        "byte_end": token.byte_end,
        "byte_start": token.byte_start,
        "column": token.column,
        "digest": token.digest,
        "encoding": token.encoding,
        "line": token.line,
        "newline": token.newline,
        "path": token.path,
        "policy": token.policy,
        "revision": token.revision,
        "v": CANDIDATE_TOKEN_VERSION,
    })
}

/// Mint a candidate token for an exact observed match span under the given
/// profile. `candidate_text` must equal `text[byte_start..byte_end]` and must
/// be non-empty. `line`/`column` are 1-based start coordinates for display and
/// binding checks.
#[allow(clippy::too_many_arguments)]
pub fn mint_candidate_token(
    path: &Path,
    config_path: Option<&PathBuf>,
    byte_start: usize,
    byte_end: usize,
    line: i64,
    column: i64,
    candidate_text: &str,
    profile: &FileProfile,
) -> UeResult<String> {
    if byte_end <= byte_start || candidate_text.is_empty() {
        return Err(stale_token("candidate byte span is empty or invalid"));
    }
    if candidate_text.len() != byte_end - byte_start {
        return Err(stale_token(
            "candidate text length does not match the declared byte span",
        ));
    }
    if line < 1 || column < 1 {
        return Err(stale_token("candidate line/column is empty or invalid"));
    }
    let (config, rule) = profile::resolve_config_rule(path, config_path)?;
    let token = CandidateToken {
        path: crate::config::display_path(path),
        policy: read::read_policy_fingerprint(path, &config, &rule, config_path),
        revision: profile.sha256.clone(),
        byte_start: byte_start as i64,
        byte_end: byte_end as i64,
        line,
        column,
        digest: profile::sha256_hex(candidate_text.as_bytes()),
        encoding: profile.encoding.clone(),
        bom: profile.bom.clone(),
        newline: profile.newline.clone(),
    };
    let payload_bytes = crate::jsonu::canonical_json_bytes(&canonical_payload(&token));
    if payload_bytes.len() > MAX_CANDIDATE_PAYLOAD_BYTES {
        return Err(too_large());
    }
    let checksum = Sha256::digest(&payload_bytes);
    let token_text = format!(
        "{}.{}.{}",
        CANDIDATE_TOKEN_PREFIX,
        URL_SAFE_NO_PAD.encode(&payload_bytes),
        URL_SAFE_NO_PAD.encode(checksum),
    );
    if token_text.len() > MAX_CANDIDATE_TOKEN_BYTES {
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

fn strict_i64(payload: &Value, key: &str) -> UeResult<i64> {
    payload
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(invalid_token)
}

/// Strictly decode a candidate token: canonical prefix, canonical base64url,
/// checksum over the payload bytes, exact field set, and validated values.
pub fn decode_candidate_token(token: &str) -> UeResult<CandidateToken> {
    if token.len() > MAX_CANDIDATE_TOKEN_BYTES {
        return Err(too_large());
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts[0] != CANDIDATE_TOKEN_PREFIX {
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
    if payload.as_object().map(|object| object.len()) != Some(12) {
        return Err(invalid_token());
    }
    if payload.get("v").and_then(Value::as_i64) != Some(CANDIDATE_TOKEN_VERSION) {
        return Err(invalid_token());
    }
    let path = strict_string(&payload, "path")?;
    if !read::valid_token_path_text(&path) {
        return Err(invalid_token());
    }
    let token = CandidateToken {
        path,
        policy: strict_string(&payload, "policy")?,
        revision: strict_string(&payload, "revision")?,
        byte_start: strict_i64(&payload, "byte_start")?,
        byte_end: strict_i64(&payload, "byte_end")?,
        line: strict_i64(&payload, "line")?,
        column: strict_i64(&payload, "column")?,
        digest: strict_string(&payload, "digest")?,
        encoding: strict_string(&payload, "encoding")?,
        bom: strict_string(&payload, "bom")?,
        newline: strict_string(&payload, "newline")?,
    };
    if !read::valid_digest(&token.digest) {
        return Err(invalid_token());
    }
    if token.byte_start < 0
        || token.byte_end <= token.byte_start
        || token.line < 1
        || token.column < 1
    {
        return Err(invalid_token());
    }
    Ok(token)
}

/// A candidate token that has been validated against one loaded snapshot.
#[derive(Debug)]
pub struct ValidatedCandidate {
    pub token: CandidateToken,
    pub byte_start: usize,
    pub byte_end: usize,
    pub candidate_text: String,
    pub occurrence: i64,
    pub prior_scope: crate::successor_proof::LineRange,
}

/// Map a byte offset to 1-based line and column in decoded text.
///
/// `position` is floored to the nearest UTF-8 char boundary, so a caller that
/// lands inside a multi-byte scalar (for example `byte_end - 1` of a span
/// ending in a multi-byte character) is attributed to the character containing
/// it instead of panicking on a non-boundary slice.
pub fn line_column_at(text: &str, position: usize) -> (i64, i64) {
    let bytes = text.as_bytes();
    let mut position = position.min(text.len());
    while position > 0 && !text.is_char_boundary(position) {
        position -= 1;
    }
    let mut scan = 0usize;
    let mut line_number = 1i64;
    let mut line_start = 0usize;
    while scan < position {
        let byte = bytes[scan];
        if byte != b'\r' && byte != b'\n' {
            scan += 1;
            continue;
        }
        let next_line_start = if byte == b'\r' && scan + 1 < bytes.len() && bytes[scan + 1] == b'\n'
        {
            scan + 2
        } else {
            scan + 1
        };
        if next_line_start > position {
            break;
        }
        line_number += 1;
        line_start = next_line_start;
        scan = next_line_start;
    }
    let column = text[line_start..position].chars().count() as i64 + 1;
    (line_number, column)
}

/// Validate a decoded token against the freshly loaded file without publishing.
pub fn validate_candidate_token_against_loaded(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    token_text: &str,
) -> UeResult<ValidatedCandidate> {
    let parsed = decode_candidate_token(token_text)?;
    if crate::config::display_path(&loaded.path) != parsed.path {
        return Err(stale_token("candidate token is bound to a different path"));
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
    let byte_start = parsed.byte_start as usize;
    let byte_end = parsed.byte_end as usize;
    if byte_end > loaded.text.len() || byte_start >= byte_end {
        return Err(stale_token(
            "candidate span extends past the end of the file",
        ));
    }
    // Reject spans that split a multi-byte UTF-8 scalar.
    if !loaded.text.is_char_boundary(byte_start) || !loaded.text.is_char_boundary(byte_end) {
        return Err(stale_token("candidate span is not UTF-8 char aligned"));
    }
    let candidate_text = loaded.text[byte_start..byte_end].to_string();
    if profile::sha256_hex(candidate_text.as_bytes()) != parsed.digest {
        return Err(stale_token(
            "candidate bytes no longer match the token digest",
        ));
    }
    let (line, column) = line_column_at(&loaded.text, byte_start);
    if line != parsed.line || column != parsed.column {
        return Err(stale_token(
            "candidate line/column no longer match the bound span",
        ));
    }
    let (end_line, _) = line_column_at(&loaded.text, byte_end.saturating_sub(1).max(byte_start));
    let prior_scope = crate::successor_proof::LineRange::new(line, end_line)?;

    let mut occurrence: i64 = 1;
    let mut from = 0usize;
    while let Some(position) = loaded.text[from..].find(&candidate_text) {
        let absolute = from + position;
        if absolute >= byte_start {
            break;
        }
        occurrence += 1;
        from = absolute + candidate_text.len();
    }
    Ok(ValidatedCandidate {
        token: parsed,
        byte_start,
        byte_end,
        candidate_text,
        occurrence,
        prior_scope,
    })
}

/// Validate a candidate token and publish a strict replacement of its span.
///
/// The replacement is spliced at the exact validated snapshot byte span; the
/// match occurrence is never re-derived by a full-text search, which cannot
/// represent overlapping repeated selections (ADR-0063 amendment).
pub fn replace_with_candidate_token(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    token_text: &str,
    new_text: &str,
    result_budget: Option<usize>,
) -> UeResult<Value> {
    let validated = validate_candidate_token_against_loaded(&loaded, config_path, token_text)?;
    let (_, target_newline) = crate::verify::parse_newline_policy(
        &loaded.rule.newline,
        &loaded.profile.dominant_newline,
    )?;
    let normalized_new = crate::structured_edit::normalize_newlines(new_text, &target_newline)?;
    let mut updated = String::with_capacity(
        loaded.text.len() - validated.candidate_text.len() + normalized_new.len(),
    );
    updated.push_str(&loaded.text[..validated.byte_start]);
    updated.push_str(&normalized_new);
    updated.push_str(&loaded.text[validated.byte_end..]);
    let updated =
        crate::structured_edit::apply_newline_write_policy(&loaded.rule.newline, &updated)?;
    let mut prepared = crate::candidate::prepare_text_candidate(
        loaded,
        updated,
        1,
        1,
        validated.candidate_text.clone(),
    )?;
    prepared.active_occurrence = validated.occurrence as usize;
    prepared.prior_scope = Some(validated.prior_scope);
    prepared.edit_spans = vec![crate::candidate::EditSpan {
        old_start: validated.byte_start,
        old_end: validated.byte_end,
        new_len: normalized_new.len(),
        prior_scope: Some(validated.prior_scope),
        // The token digest binds only the exact match span; containing lines
        // are not observed content.
        scope_observed: false,
    }];
    Ok(Value::Object(
        crate::publication::publish_prepared_optionally_budgeted(&prepared, result_budget)?,
    ))
}

/// Try to mint a token for one candidate; on size failure return None so the
/// caller can omit the field and set truncation guidance (ADR-0063).
#[allow(clippy::too_many_arguments)]
pub fn try_mint_candidate_token(
    path: &Path,
    config_path: Option<&PathBuf>,
    byte_start: usize,
    byte_end: usize,
    line: i64,
    column: i64,
    candidate_text: &str,
    profile: &FileProfile,
) -> Option<String> {
    mint_candidate_token(
        path,
        config_path,
        byte_start,
        byte_end,
        line,
        column,
        candidate_text,
        profile,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-uect1-{label}-{serial}"));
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
        let start = loaded.text.find("select me").unwrap();
        let end = start + "select me".len();
        let (line, column) = line_column_at(&loaded.text, start);
        let token = mint_candidate_token(
            &loaded.path,
            None,
            start,
            end,
            line,
            column,
            &loaded.text[start..end],
            &loaded.profile,
        )
        .unwrap();
        assert!(token.starts_with("uect1."));
        assert!(token.len() <= MAX_CANDIDATE_TOKEN_BYTES);
        let decoded = decode_candidate_token(&token).unwrap();
        assert_eq!(decoded.byte_start, start as i64);
        assert_eq!(decoded.byte_end, end as i64);
        assert_eq!(decoded.line, line);
        assert_eq!(decoded.column, column);
        assert_eq!(decoded.revision, loaded.profile.sha256);
        let validated = validate_candidate_token_against_loaded(&loaded, None, &token).unwrap();
        assert_eq!(validated.candidate_text, "select me");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_revision_fails_validation() {
        let root = temp_dir("stale");
        let path = root.join("a.txt");
        fs::write(&path, "alpha\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let start = 0usize;
        let end = "alpha".len();
        let (line, column) = line_column_at(&loaded.text, start);
        let token = mint_candidate_token(
            &loaded.path,
            None,
            start,
            end,
            line,
            column,
            &loaded.text[start..end],
            &loaded.profile,
        )
        .unwrap();
        fs::write(&path, "beta\n").unwrap();
        let refreshed = profile::load_file(&path, None).unwrap();
        let error = validate_candidate_token_against_loaded(&refreshed, None, &token).unwrap_err();
        assert_eq!(error.code, "candidate_token_stale");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn wrong_path_fails_validation() {
        let root = temp_dir("path");
        let path_a = root.join("a.txt");
        let path_b = root.join("b.txt");
        fs::write(&path_a, "same\n").unwrap();
        fs::write(&path_b, "same\n").unwrap();
        let loaded_a = profile::load_file(&path_a, None).unwrap();
        let loaded_b = profile::load_file(&path_b, None).unwrap();
        let end = "same".len();
        let (line, column) = line_column_at(&loaded_a.text, 0);
        let token = mint_candidate_token(
            &loaded_a.path,
            None,
            0,
            end,
            line,
            column,
            &loaded_a.text[0..end],
            &loaded_a.profile,
        )
        .unwrap();
        let error = validate_candidate_token_against_loaded(&loaded_b, None, &token).unwrap_err();
        assert_eq!(error.code, "candidate_token_stale");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn token_envelope_boundary_is_host_independent() {
        // Host-independent token envelope boundary: a short-path mint must
        // succeed inside the frozen envelope, and the decode path must fail
        // closed on an explicitly oversized envelope. Neither leg depends on
        // host path limits (R06).
        let root = temp_dir("oversize-payload");
        let path = root.join("a.txt");
        fs::write(&path, "body\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let end = "body".len();
        let (line, column) = line_column_at(&loaded.text, 0);
        let token = mint_candidate_token(
            &loaded.path,
            None,
            0,
            end,
            line,
            column,
            &loaded.text[0..end],
            &loaded.profile,
        )
        .unwrap();
        assert!(
            token.len() <= MAX_CANDIDATE_TOKEN_BYTES,
            "short-path token {} exceeds the frozen envelope {}",
            token.len(),
            MAX_CANDIDATE_TOKEN_BYTES
        );
        let oversized = format!(
            "uect1.{}.{}",
            "A".repeat(MAX_CANDIDATE_TOKEN_BYTES),
            "B".repeat(44)
        );
        let error = decode_candidate_token(&oversized).unwrap_err();
        assert_eq!(error.code, "candidate_token_too_large");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_display_path_stays_within_host_and_token_limits() {
        // The nesting stays under the tightest supported host PATH_MAX
        // (macOS 1024) while inflating display_path: mint must either fit the
        // frozen token envelope or fail closed with the budget error — it
        // must never surface a host filesystem error (R06; the previous
        // 12x80 nesting exceeded macOS PATH_MAX during setup).
        let root = temp_dir("oversize-path");
        let mut nested = root.clone();
        for i in 0..10 {
            nested = nested.join(format!("d{i:02}-{}", "x".repeat(48)));
        }
        fs::create_dir_all(&nested).unwrap();
        let path = nested.join("a.txt");
        fs::write(&path, "body\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let end = "body".len();
        let (line, column) = line_column_at(&loaded.text, 0);
        match mint_candidate_token(
            &loaded.path,
            None,
            0,
            end,
            line,
            column,
            &loaded.text[0..end],
            &loaded.profile,
        ) {
            Ok(token) => {
                assert!(
                    token.len() <= MAX_CANDIDATE_TOKEN_BYTES,
                    "minted token {} exceeds the frozen envelope",
                    token.len()
                );
            }
            Err(error) => assert_eq!(
                error.code, "candidate_token_too_large",
                "a long display path must fail closed on the budget, not {error:?}"
            ),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn line_column_at_floors_to_char_boundaries() {
        // F06 regression: byte_end-1 of a multi-byte character must not panic;
        // it attributes to the character containing that byte.
        let text = "中\n中\n";
        let (line, column) = line_column_at(text, 6); // inside the second 中
        assert_eq!((line, column), (2, 1));
        let (line, column) = line_column_at(text, 2); // inside the first 中
        assert_eq!((line, column), (1, 1));
    }

    #[test]
    fn multibyte_candidate_token_replaces_exact_span() {
        // F06 regression: minting, validating, and replacing the second of two
        // repeated multi-byte candidates previously panicked on byte_end-1.
        let root = temp_dir("f06-cjk");
        let path = root.join("a.txt");
        for (original, updated) in [("中\n中\n", "X\n中\n"), ("中\n中\n", "中\nX\n")] {
            fs::write(&path, original).unwrap();
            let loaded = profile::load_file(&path, None).unwrap();
            let first = loaded.text.find("中").unwrap();
            let second = loaded.text[first + "中".len()..].find("中").unwrap() + first + "中".len();
            let start = if updated == "中\nX\n" { second } else { first };
            let end = start + "中".len();
            let (line, column) = line_column_at(&loaded.text, start);
            let token = mint_candidate_token(
                &loaded.path,
                None,
                start,
                end,
                line,
                column,
                "中",
                &loaded.profile,
            )
            .unwrap();
            let payload = replace_with_candidate_token(loaded, None, &token, "X", None).unwrap();
            assert_eq!(payload["changed"], json!(true));
            assert_eq!(fs::read_to_string(&path).unwrap(), updated);
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_with_token_updates_exact_span() {
        let root = temp_dir("replace");
        let path = root.join("a.txt");
        fs::write(&path, "one target two target three\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let first = loaded.text.find("target").unwrap();
        let end = first + "target".len();
        let (line, column) = line_column_at(&loaded.text, first);
        let token = mint_candidate_token(
            &loaded.path,
            None,
            first,
            end,
            line,
            column,
            &loaded.text[first..end],
            &loaded.profile,
        )
        .unwrap();
        let payload = replace_with_candidate_token(loaded, None, &token, "TARGET", None).unwrap();
        assert_eq!(payload["changed"], json!(true));
        assert_eq!(payload["verified"]["ok"], json!(true));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "one TARGET two target three\n"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
