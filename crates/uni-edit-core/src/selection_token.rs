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
/// terminators included.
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
        return Err(stale_token("selection text is empty"));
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

/// Validate a decoded token against the freshly loaded file and publish a
/// strict replacement of the bound selection with `new_text`.
pub fn replace_with_selection_token(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    token_text: &str,
    new_text: &str,
) -> UeResult<Value> {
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
    if parsed.line_end as usize > spans.len() {
        return Err(stale_token("selection extends past the end of the file"));
    }
    let selection_start = spans[(parsed.line_start - 1) as usize].0;
    let selection_end = spans[(parsed.line_end - 1) as usize].1;
    let selection_text = &loaded.text[selection_start..selection_end];
    if profile::sha256_hex(selection_text.as_bytes()) != parsed.digest {
        return Err(stale_token(
            "selection bytes no longer match the token digest",
        ));
    }
    let mut occurrence: i64 = 1;
    let mut from = 0usize;
    while let Some(position) = loaded.text[from..].find(selection_text) {
        let absolute = from + position;
        if absolute >= selection_start {
            break;
        }
        occurrence += 1;
        from = absolute + selection_text.len();
    }
    let mut edit = serde_json::Map::new();
    edit.insert("type".to_string(), json!("replace"));
    edit.insert("old".to_string(), json!(selection_text));
    edit.insert("new".to_string(), json!(new_text));
    edit.insert("occurrence".to_string(), json!(occurrence));
    let transformed = crate::structured_edit::prepare_structured_apply_text(&loaded, &[edit])?;
    let prepared = crate::candidate::prepare_text_candidate(
        loaded,
        transformed.text,
        1,
        transformed.match_count,
        transformed.last_active_old,
    )?;
    Ok(Value::Object(crate::publication::publish_prepared(
        &prepared,
    )?))
}
