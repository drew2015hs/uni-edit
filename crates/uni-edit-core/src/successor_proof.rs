//! Post-write successor proofs (uesp1) for continued editing (ADR-0059).
//!
//! A proof binds the canonical path, policy fingerprint, the **new** post-write
//! revision, an inclusive 1-based scope line range, the sha256 digest of that
//! scoped decoded text, and encoding / BOM / newline evidence. Exact post-write
//! text for the agent lives in the additive write-result `changed_range`, not
//! inside the 512-byte proof blob. Proofs are integrity-bound state carriers,
//! never bearer authorization.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::profile::{self, FileProfile, LoadedFile};
use crate::read;
use crate::{UeResult, UniEditError};

pub const SUCCESSOR_PROOF_PREFIX: &str = "uesp1";
pub const SUCCESSOR_PROOF_VERSION: i64 = 1;
pub const MAX_SUCCESSOR_PROOF_BYTES: usize = 512;
const MAX_SUCCESSOR_PAYLOAD_BYTES: usize = 384;

/// Inclusive 1-based line range covering produced or observed text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LineRange {
    pub start: i64,
    pub end: i64,
}

impl LineRange {
    pub fn new(start: i64, end: i64) -> UeResult<Self> {
        if start < 1 || end < start {
            return Err(stale_proof("successor scope line range is empty or invalid"));
        }
        Ok(Self { start, end })
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

/// A decoded successor proof in canonical form.
#[derive(Debug)]
pub struct SuccessorProof {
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

fn invalid_proof() -> UniEditError {
    UniEditError::new(
        "invalid_successor_proof",
        "successor proof is malformed or non-canonical",
    )
}

fn stale_proof(reason: &str) -> UniEditError {
    UniEditError::new("successor_proof_stale", reason)
}

fn too_large() -> UniEditError {
    UniEditError::new(
        "successor_proof_too_large",
        "generated successor proof exceeds the supported size",
    )
}

fn out_of_scope(reason: impl Into<String>) -> UniEditError {
    UniEditError::new("successor_proof_out_of_scope", reason)
}

fn replay_proof(reason: impl Into<String>) -> UniEditError {
    UniEditError::new("successor_proof_replay", reason)
}

fn canonical_payload(proof: &SuccessorProof) -> Value {
    json!({
        "bom": proof.bom,
        "digest": proof.digest,
        "encoding": proof.encoding,
        "line_end": proof.line_end,
        "line_start": proof.line_start,
        "newline": proof.newline,
        "path": proof.path,
        "policy": proof.policy,
        "revision": proof.revision,
        "v": SUCCESSOR_PROOF_VERSION,
    })
}

/// Compact sha256 as base64url (43 chars) so absolute Windows paths still fit
/// inside the 512-byte envelope with the required binding fields.
fn sha256_b64url(raw: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(raw))
}

fn hex_sha256_to_b64url(hex: &str) -> UeResult<String> {
    if !read::valid_digest(hex) {
        return Err(invalid_proof());
    }
    let mut bytes = [0u8; 32];
    for (index, slot) in bytes.iter_mut().enumerate() {
        let start = index * 2;
        *slot = u8::from_str_radix(&hex[start..start + 2], 16).map_err(|_| invalid_proof())?;
    }
    let encoded = URL_SAFE_NO_PAD.encode(bytes);
    Ok(encoded)
}

fn valid_b64url_digest(value: &str) -> bool {
    match URL_SAFE_NO_PAD.decode(value) {
        Ok(bytes)
            if bytes.len() == 32 && URL_SAFE_NO_PAD.encode(&bytes) == value =>
        {
            true
        }
        _ => false,
    }
}

/// Prefer a config-root-relative POSIX path so the 512-byte budget survives
/// Windows verbatim absolute prefixes; fall back to display_path when the
/// target is outside the discovered root.
fn bound_proof_path(path: &Path, config: &crate::config::Config) -> String {
    let resolved = crate::config::resolve_lexical(path);
    let root = crate::config::resolve_lexical(&config.root_dir);
    match resolved.strip_prefix(&root) {
        Ok(relative) => {
            let text = relative.to_string_lossy().replace('\\', "/");
            if !text.is_empty()
                && !text
                    .split('/')
                    .any(|component| component.is_empty() || component == "." || component == "..")
            {
                return text;
            }
        }
        Err(_) => {}
    }
    crate::config::display_path(&resolved)
}

fn valid_bound_proof_path(value: &str) -> bool {
    if value.is_empty() || value.contains('\0') {
        return false;
    }
    if read::valid_token_path_text(value) {
        return true;
    }
    if value.starts_with('/') || value.contains('\\') {
        return false;
    }
    !value
        .split('/')
        .any(|component| component.is_empty() || component == "." || component == "..")
}

/// Map an exclusive byte span onto inclusive 1-based line numbers.
pub fn line_range_for_byte_span(text: &str, byte_start: usize, byte_end: usize) -> UeResult<LineRange> {
    if byte_start > byte_end || byte_end > text.len() {
        return Err(stale_proof("produced byte span is invalid"));
    }
    if byte_start == byte_end {
        // Empty insertion: attribute to the line that begins at byte_start, or
        // the last line when appending at EOF on a trailing newline boundary.
        let spans = read::text_line_spans(text);
        if spans.is_empty() {
            return LineRange::new(1, 1);
        }
        for (index, (start, end)) in spans.iter().enumerate() {
            if byte_start >= *start && byte_start < *end {
                let line = (index + 1) as i64;
                return LineRange::new(line, line);
            }
            if byte_start == *end && index + 1 < spans.len() {
                let line = (index + 2) as i64;
                return LineRange::new(line, line);
            }
        }
        let line = spans.len() as i64;
        return LineRange::new(line, line);
    }
    let spans = read::text_line_spans(text);
    let mut start_line = None;
    let mut end_line = None;
    for (index, (start, end)) in spans.iter().enumerate() {
        let line = (index + 1) as i64;
        if start_line.is_none() && byte_start < *end && byte_start >= *start {
            start_line = Some(line);
        }
        if byte_end > *start && byte_end <= *end {
            end_line = Some(line);
        } else if byte_end > *start && byte_end > *end && start_line.is_some() {
            end_line = Some(line);
        }
    }
    match (start_line, end_line) {
        (Some(start), Some(end)) => LineRange::new(start, end),
        _ => Err(stale_proof("produced byte span does not map onto file lines")),
    }
}

/// Locate the produced replacement span in `after` given the pre-image `old`
/// text that was replaced (nth non-overlapping occurrence, 1-based).
pub fn produced_byte_span_after_replace(
    before: &str,
    after: &str,
    old: &str,
    occurrence: usize,
) -> UeResult<(usize, usize)> {
    if old.is_empty() || occurrence == 0 {
        return Err(stale_proof("cannot derive produced span without an active old text"));
    }
    let mut from = 0usize;
    let mut seen = 0usize;
    let mut old_start = None;
    while let Some(position) = before[from..].find(old) {
        let absolute = from + position;
        seen += 1;
        if seen == occurrence {
            old_start = Some(absolute);
            break;
        }
        from = absolute + old.len();
    }
    let old_start = old_start.ok_or_else(|| {
        stale_proof("active old text was not found while deriving produced span")
    })?;
    let new_len = after
        .len()
        .checked_add(old.len())
        .and_then(|value| value.checked_sub(before.len()))
        .ok_or_else(|| stale_proof("produced span length underflow"))?;
    let new_start = old_start;
    let new_end = new_start
        .checked_add(new_len)
        .ok_or_else(|| stale_proof("produced span length overflow"))?;
    if new_end > after.len() {
        return Err(stale_proof("produced span extends past the post-write text"));
    }
    // Sanity: prefix and suffix around the edit must match.
    if before[..old_start] != after[..new_start] {
        return Err(stale_proof("produced span prefix drifted"));
    }
    if before[old_start + old.len()..] != after[new_end..] {
        return Err(stale_proof("produced span suffix drifted"));
    }
    Ok((new_start, new_end))
}

/// Slice inclusive line range text (terminators included) from decoded text.
pub fn slice_line_range<'a>(text: &'a str, range: LineRange) -> UeResult<&'a str> {
    let spans = read::text_line_spans(text);
    if range.end as usize > spans.len() {
        return Err(stale_proof("successor scope extends past the end of the file"));
    }
    let start = spans[(range.start - 1) as usize].0;
    let end = spans[(range.end - 1) as usize].1;
    Ok(&text[start..end])
}

/// Mint a successor proof for a scoped post-write observation.
pub fn mint_successor_proof(
    path: &Path,
    config_path: Option<&PathBuf>,
    scope: LineRange,
    scoped_text: &str,
    profile: &FileProfile,
) -> UeResult<String> {
    if scoped_text.is_empty() {
        return Err(stale_proof("successor scope text is empty"));
    }
    let resolved = crate::config::resolve_lexical(path);
    let (config, rule) = profile::resolve_config_rule(&resolved, config_path)?;
    let proof = SuccessorProof {
        path: bound_proof_path(&resolved, &config),
        policy: hex_sha256_to_b64url(&read::read_policy_fingerprint(
            &resolved,
            &config,
            &rule,
            config_path,
        ))?,
        revision: hex_sha256_to_b64url(&profile.sha256)?,
        line_start: scope.start,
        line_end: scope.end,
        digest: sha256_b64url(scoped_text.as_bytes()),
        encoding: profile.encoding.clone(),
        bom: profile.bom.clone(),
        newline: profile.newline.clone(),
    };
    let payload_bytes = crate::jsonu::canonical_json_bytes(&canonical_payload(&proof));
    if payload_bytes.len() > MAX_SUCCESSOR_PAYLOAD_BYTES {
        return Err(too_large());
    }
    let checksum = Sha256::digest(&payload_bytes);
    let proof_text = format!(
        "{}.{}.{}",
        SUCCESSOR_PROOF_PREFIX,
        URL_SAFE_NO_PAD.encode(&payload_bytes),
        URL_SAFE_NO_PAD.encode(checksum),
    );
    if proof_text.len() > MAX_SUCCESSOR_PROOF_BYTES {
        return Err(too_large());
    }
    Ok(proof_text)
}

fn strict_string(payload: &Value, key: &str) -> UeResult<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(invalid_proof)
}

/// Strictly decode a successor proof envelope.
pub fn decode_successor_proof(proof: &str) -> UeResult<SuccessorProof> {
    if proof.len() > MAX_SUCCESSOR_PROOF_BYTES {
        return Err(too_large());
    }
    let parts: Vec<&str> = proof.split('.').collect();
    if parts.len() != 3 || parts[0] != SUCCESSOR_PROOF_PREFIX {
        return Err(invalid_proof());
    }
    let payload_bytes = read::base64url_decode(parts[1]).map_err(|_| invalid_proof())?;
    let checksum = read::base64url_decode(parts[2]).map_err(|_| invalid_proof())?;
    if URL_SAFE_NO_PAD.encode(&payload_bytes) != parts[1] {
        return Err(invalid_proof());
    }
    if URL_SAFE_NO_PAD.encode(&checksum) != parts[2] {
        return Err(invalid_proof());
    }
    if Sha256::digest(&payload_bytes).as_slice() != checksum.as_slice() {
        return Err(invalid_proof());
    }
    let payload: Value = serde_json::from_slice(&payload_bytes).map_err(|_| invalid_proof())?;
    if payload.as_object().map(|object| object.len()) != Some(10) {
        return Err(invalid_proof());
    }
    if payload.get("v").and_then(Value::as_i64) != Some(SUCCESSOR_PROOF_VERSION) {
        return Err(invalid_proof());
    }
    let path = strict_string(&payload, "path")?;
    if !valid_bound_proof_path(&path) {
        return Err(invalid_proof());
    }
    let proof = SuccessorProof {
        path,
        policy: strict_string(&payload, "policy")?,
        revision: strict_string(&payload, "revision")?,
        line_start: payload
            .get("line_start")
            .and_then(Value::as_i64)
            .ok_or_else(invalid_proof)?,
        line_end: payload
            .get("line_end")
            .and_then(Value::as_i64)
            .ok_or_else(invalid_proof)?,
        digest: strict_string(&payload, "digest")?,
        encoding: strict_string(&payload, "encoding")?,
        bom: strict_string(&payload, "bom")?,
        newline: strict_string(&payload, "newline")?,
    };
    if !valid_b64url_digest(&proof.digest)
        || !valid_b64url_digest(&proof.policy)
        || !valid_b64url_digest(&proof.revision)
    {
        return Err(invalid_proof());
    }
    if proof.line_start < 1 || proof.line_end < proof.line_start {
        return Err(invalid_proof());
    }
    Ok(proof)
}

fn validate_proof_bindings(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    parsed: &SuccessorProof,
) -> UeResult<LineRange> {
    if bound_proof_path(&loaded.path, &loaded.config) != parsed.path {
        return Err(stale_proof("successor proof is bound to a different path"));
    }
    let policy = hex_sha256_to_b64url(&read::read_policy_fingerprint(
        &loaded.path,
        &loaded.config,
        &loaded.rule,
        config_path,
    ))?;
    if policy != parsed.policy {
        return Err(stale_proof(
            "effective policy changed since the successor proof was issued",
        ));
    }
    if hex_sha256_to_b64url(&loaded.profile.sha256)? != parsed.revision {
        return Err(replay_proof(
            "file revision changed since the successor proof was issued",
        ));
    }
    if loaded.profile.encoding != parsed.encoding
        || loaded.profile.bom != parsed.bom
        || loaded.profile.newline != parsed.newline
    {
        return Err(stale_proof(
            "byte profile changed since the successor proof was issued",
        ));
    }
    let scope = LineRange::new(parsed.line_start, parsed.line_end)?;
    let scoped_text = slice_line_range(&loaded.text, scope)?;
    if sha256_b64url(scoped_text.as_bytes()) != parsed.digest {
        return Err(stale_proof(
            "successor scope bytes no longer match the proof digest",
        ));
    }
    Ok(scope)
}

/// A successor proof validated against one loaded snapshot without publishing.
#[derive(Debug)]
pub struct ValidatedSuccessor {
    pub proof: SuccessorProof,
    pub byte_start: usize,
    pub byte_end: usize,
    pub scoped_text: String,
    pub occurrence: i64,
    pub prior_scope: LineRange,
}

/// Validate a successor proof against the freshly loaded file without publishing.
pub fn validate_successor_proof_against_loaded(
    loaded: &LoadedFile,
    config_path: Option<&PathBuf>,
    proof_text: &str,
) -> UeResult<ValidatedSuccessor> {
    let parsed = decode_successor_proof(proof_text)?;
    let scope = validate_proof_bindings(loaded, config_path, &parsed)?;
    let scoped_text = slice_line_range(&loaded.text, scope)?.to_string();
    let spans = read::text_line_spans(&loaded.text);
    let byte_start = spans[(scope.start - 1) as usize].0;
    let byte_end = spans[(scope.end - 1) as usize].1;
    let mut occurrence: i64 = 1;
    let mut from = 0usize;
    while let Some(position) = loaded.text[from..].find(&scoped_text) {
        let absolute = from + position;
        if absolute >= byte_start {
            break;
        }
        occurrence += 1;
        from = absolute + scoped_text.len();
    }
    Ok(ValidatedSuccessor {
        proof: parsed,
        byte_start,
        byte_end,
        scoped_text,
        occurrence,
        prior_scope: scope,
    })
}

/// Ensure `old` lies entirely inside `scope` and return its 1-based occurrence
/// within the full file text (for the structured replace pipeline).
pub fn locate_old_inside_scope(
    text: &str,
    scope: LineRange,
    old: &str,
    occurrence_in_scope: Option<i64>,
) -> UeResult<(String, i64)> {
    if old.is_empty() {
        return Err(out_of_scope("replacement target is empty"));
    }
    let scoped = slice_line_range(text, scope)?;
    let spans = read::text_line_spans(text);
    let scope_start = spans[(scope.start - 1) as usize].0;
    let mut matches_in_scope = Vec::new();
    let mut from = 0usize;
    while let Some(position) = scoped[from..].find(old) {
        let absolute = scope_start + from + position;
        matches_in_scope.push(absolute);
        from += position + old.len();
    }
    if matches_in_scope.is_empty() {
        // Distinguish "exists in file but outside scope" from "missing".
        if text.find(old).is_some() {
            return Err(out_of_scope(
                "replacement target lies outside the successor proof scope; re-read first",
            ));
        }
        return Err(out_of_scope(
            "replacement target was not found inside the successor proof scope",
        ));
    }
    let selected = match occurrence_in_scope {
        None if matches_in_scope.len() == 1 => 0usize,
        None => {
            return Err(out_of_scope(format!(
                "replacement target matched {} times inside scope; specify occurrence",
                matches_in_scope.len()
            )));
        }
        Some(value) if value >= 1 && (value as usize) <= matches_in_scope.len() => {
            (value as usize) - 1
        }
        Some(value) => {
            return Err(out_of_scope(format!(
                "occurrence {value} out of range inside successor scope; only {} matches found",
                matches_in_scope.len()
            )));
        }
    };
    let absolute = matches_in_scope[selected];
    // Convert to full-file occurrence index for prepare_structured_apply_text.
    let mut occurrence: i64 = 1;
    let mut from = 0usize;
    while let Some(position) = text[from..].find(old) {
        let at = from + position;
        if at == absolute {
            break;
        }
        if at > absolute {
            return Err(out_of_scope(
                "failed to bind in-scope occurrence to the full-file match list",
            ));
        }
        occurrence += 1;
        from = at + old.len();
    }
    Ok((old.to_string(), occurrence))
}

/// Replace the entire successor scope with `new_text` and publish.
pub fn replace_with_successor_proof(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    proof_text: &str,
    new_text: &str,
) -> UeResult<Value> {
    let validated =
        validate_successor_proof_against_loaded(&loaded, config_path, proof_text)?;
    let mut edit = Map::new();
    edit.insert("type".to_string(), json!("replace"));
    edit.insert("old".to_string(), json!(validated.scoped_text));
    edit.insert("new".to_string(), json!(new_text));
    edit.insert("occurrence".to_string(), json!(validated.occurrence));
    let transformed = crate::structured_edit::prepare_structured_apply_text(&loaded, &[edit])?;
    let mut prepared = crate::candidate::prepare_text_candidate(
        loaded,
        transformed.text,
        1,
        transformed.match_count,
        transformed.last_active_old,
    )?;
    prepared.active_occurrence = validated.occurrence as usize;
    prepared.prior_scope = Some(validated.prior_scope);
    Ok(Value::Object(crate::publication::publish_prepared(
        &prepared,
    )?))
}

/// Build additive `changed_range` + `successor_proof` fields after a verified write.
pub fn attach_successor_fields(
    payload: &mut Map<String, Value>,
    candidate: &crate::candidate::PreparedCandidate,
    refreshed: &LoadedFile,
    config_path: Option<&PathBuf>,
) -> UeResult<()> {
    if !candidate.changed() {
        return Ok(());
    }
    if candidate.last_active_old.is_empty() {
        return Ok(());
    }
    let Ok((byte_start, byte_end)) = produced_byte_span_after_replace(
        &candidate.loaded.text,
        &refreshed.text,
        &candidate.last_active_old,
        candidate.active_occurrence,
    ) else {
        return Ok(());
    };
    let Ok(produced) = line_range_for_byte_span(&refreshed.text, byte_start, byte_end) else {
        return Ok(());
    };
    let scope = match candidate.prior_scope {
        Some(prior) => produced.union(prior),
        None => produced,
    };
    // Clamp union to the post-write line count (prior selection may have shrunk).
    // Full-file prior_scope (1..line_count) is allowed under ADR-0060 E4.4.
    let line_count = read::text_line_spans(&refreshed.text).len() as i64;
    if line_count == 0 {
        return Ok(());
    }
    let scope = LineRange {
        start: scope.start.clamp(1, line_count),
        end: scope.end.clamp(1, line_count),
    };
    if scope.end < scope.start {
        return Ok(());
    }
    let Ok(scoped_text) = slice_line_range(&refreshed.text, scope) else {
        return Ok(());
    };
    let Ok(produced_text) = slice_line_range(&refreshed.text, produced) else {
        return Ok(());
    };
    // E4.4: oversized proofs fail closed instead of silently omitting fields.
    let proof = match mint_successor_proof(
        &refreshed.path,
        config_path,
        scope,
        scoped_text,
        &refreshed.profile,
    ) {
        Ok(proof) => proof,
        Err(error) if error.code == "successor_proof_too_large" => return Err(error),
        Err(_) => return Ok(()),
    };
    let mut changed_range = Map::new();
    changed_range.insert("line_start".to_string(), json!(produced.start));
    changed_range.insert("line_end".to_string(), json!(produced.end));
    changed_range.insert("text".to_string(), json!(produced_text));
    payload.insert("changed_range".to_string(), Value::Object(changed_range));
    payload.insert("successor_proof".to_string(), json!(proof));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-uesp1-{label}-{serial}"));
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
        let scoped = "select me\n";
        let proof = mint_successor_proof(
            &path,
            None,
            LineRange::new(2, 2).unwrap(),
            scoped,
            &loaded.profile,
        )
        .unwrap();
        assert!(proof.len() <= MAX_SUCCESSOR_PROOF_BYTES);
        let decoded = decode_successor_proof(&proof).unwrap();
        assert_eq!(decoded.line_start, 2);
        assert_eq!(decoded.line_end, 2);
        assert_eq!(decoded.path, "a.txt");
        assert_eq!(
            decoded.revision,
            hex_sha256_to_b64url(&loaded.profile.sha256).unwrap()
        );
        assert_eq!(decoded.digest, sha256_b64url(scoped.as_bytes()));
        assert_eq!(decoded.encoding, "utf-8");
        assert_eq!(decoded.newline, "lf");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bad_checksum_and_oversized_proofs_fail_closed() {
        let root = temp_dir("faults");
        let path = root.join("a.txt");
        fs::write(&path, "one\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let proof =
            mint_successor_proof(&path, None, LineRange::new(1, 1).unwrap(), "one\n", &loaded.profile)
                .unwrap();
        let parts: Vec<&str> = proof.split('.').collect();
        let mut checksum = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        checksum[0] ^= 0x01;
        let tampered = format!(
            "{}.{}.{}",
            parts[0],
            parts[1],
            URL_SAFE_NO_PAD.encode(checksum)
        );
        let error = decode_successor_proof(&tampered).unwrap_err();
        assert_eq!(error.code, "invalid_successor_proof");

        let oversized = format!(
            "{}.{}.{}",
            SUCCESSOR_PROOF_PREFIX,
            "A".repeat(MAX_SUCCESSOR_PROOF_BYTES),
            "B".repeat(44)
        );
        let error = decode_successor_proof(&oversized).unwrap_err();
        assert_eq!(error.code, "successor_proof_too_large");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn produced_span_and_out_of_scope_helpers() {
        let before = "a\nold\nc\n";
        let after = "a\nnew\nc\n";
        let (start, end) = produced_byte_span_after_replace(before, after, "old\n", 1).unwrap();
        assert_eq!(&after[start..end], "new\n");
        let range = line_range_for_byte_span(after, start, end).unwrap();
        assert_eq!(range, LineRange { start: 2, end: 2 });

        let error = locate_old_inside_scope(after, range, "a\n", None).unwrap_err();
        assert_eq!(error.code, "successor_proof_out_of_scope");
        let (old, occurrence) = locate_old_inside_scope(after, range, "new\n", None).unwrap();
        assert_eq!(old, "new\n");
        assert_eq!(occurrence, 1);
    }

    #[test]
    fn replace_with_proof_then_replay_fails() {
        let root = temp_dir("replay");
        let path = root.join("a.txt");
        fs::write(&path, "keep\nselect me\ntail\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let proof = mint_successor_proof(
            &path,
            None,
            LineRange::new(2, 2).unwrap(),
            "select me\n",
            &loaded.profile,
        )
        .unwrap();
        let payload = replace_with_successor_proof(loaded, None, &proof, "changed\n").unwrap();
        let object = payload.as_object().unwrap();
        assert_eq!(object["changed"], json!(true));
        assert!(object.get("successor_proof").and_then(Value::as_str).is_some());
        assert!(object.get("changed_range").is_some());

        let reloaded = profile::load_file(&path, None).unwrap();
        let error = replace_with_successor_proof(reloaded, None, &proof, "again\n").unwrap_err();
        assert_eq!(error.code, "successor_proof_replay");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn full_file_scope_mint_and_attach_round_trip() {
        // ADR-0060 E4.4: full-file prior_scope may be emitted when in budget.
        let root = temp_dir("full-scope");
        let path = root.join("a.txt");
        fs::write(&path, "alpha\nbeta\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let scoped = loaded.text.clone();
        let line_count = read::text_line_spans(&scoped).len() as i64;
        let proof = mint_successor_proof(
            &path,
            None,
            LineRange::new(1, line_count).unwrap(),
            &scoped,
            &loaded.profile,
        )
        .unwrap();
        assert!(proof.len() <= MAX_SUCCESSOR_PROOF_BYTES);
        let decoded = decode_successor_proof(&proof).unwrap();
        assert_eq!(decoded.line_start, 1);
        assert_eq!(decoded.line_end, line_count);

        let mut prepared = crate::candidate::prepare_text_candidate(
            loaded,
            "ALPHA\nBETA\n".to_string(),
            0,
            1,
            "alpha\nbeta\n".to_string(),
        )
        .unwrap();
        prepared.prior_scope = Some(LineRange::new(1, line_count).unwrap());
        let published = crate::publication::publish_prepared(&prepared).unwrap();
        assert_eq!(published["changed"], json!(true));
        assert!(published.get("successor_proof").and_then(Value::as_str).is_some());
        let emitted = published["successor_proof"].as_str().unwrap();
        let decoded = decode_successor_proof(emitted).unwrap();
        let after = profile::load_file(&path, None).unwrap();
        let after_lines = read::text_line_spans(&after.text).len() as i64;
        assert_eq!(decoded.line_start, 1);
        assert_eq!(decoded.line_end, after_lines);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mint_fails_closed_when_path_makes_proof_too_large() {
        // Oversized emission stays fail-closed (ADR-0060 E4.4).
        // Inflate the bound path via nested dirs (Windows filename component limit).
        let root = temp_dir("too-large");
        let mut path = root.clone();
        for i in 0..12 {
            path = path.join(format!("seg{i:02}-{}", "n".repeat(24)));
            fs::create_dir_all(&path).unwrap();
        }
        path = path.join("x.txt");
        fs::write(&path, "x\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let error = mint_successor_proof(
            &path,
            None,
            LineRange::new(1, 1).unwrap(),
            "x\n",
            &loaded.profile,
        )
        .unwrap_err();
        assert_eq!(error.code, "successor_proof_too_large");
        let _ = fs::remove_dir_all(&root);
    }
}
