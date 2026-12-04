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
/// Largest produced span echoed back through `changed_range.text`
/// (ADR-0073). Larger spans report line numbers only.
pub const MAX_CHANGED_RANGE_ECHO_BYTES: usize = 2048;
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
            return Err(stale_proof(
                "successor scope line range is empty or invalid",
            ));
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
    URL_SAFE_NO_PAD
        .decode(value)
        .is_ok_and(|bytes| bytes.len() == 32 && URL_SAFE_NO_PAD.encode(&bytes) == value)
}

/// Prefer a config-root-relative POSIX path so the 512-byte budget survives
/// Windows verbatim absolute prefixes; fall back to display_path when the
/// target is outside the discovered root.
fn bound_proof_path(path: &Path, config: &crate::config::Config) -> String {
    let resolved = crate::config::resolve_lexical(path);
    let root = crate::config::resolve_lexical(&config.root_dir);
    if let Ok(relative) = resolved.strip_prefix(&root) {
        let text = relative.to_string_lossy().replace('\\', "/");
        if !text.is_empty()
            && !text
                .split('/')
                .any(|component| component.is_empty() || component == "." || component == "..")
        {
            return text;
        }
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
pub fn line_range_for_byte_span(
    text: &str,
    byte_start: usize,
    byte_end: usize,
) -> UeResult<LineRange> {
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
        if byte_end > *start && (byte_end <= *end || start_line.is_some()) {
            end_line = Some(line);
        }
    }
    match (start_line, end_line) {
        (Some(start), Some(end)) => LineRange::new(start, end),
        _ => Err(stale_proof(
            "produced byte span does not map onto file lines",
        )),
    }
}

/// Locate the replaced snapshot span and the produced post-write span for one
/// contiguous replacement of the nth non-overlapping `old` occurrence.
/// Returns `(old_start, old_end, produced_start, produced_end)`.
pub fn locate_replace_spans(
    before: &str,
    after: &str,
    old: &str,
    occurrence: usize,
) -> UeResult<(usize, usize, usize, usize)> {
    if old.is_empty() || occurrence == 0 {
        return Err(stale_proof(
            "cannot derive produced span without an active old text",
        ));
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
    let old_start = old_start
        .ok_or_else(|| stale_proof("active old text was not found while deriving produced span"))?;
    let old_end = old_start + old.len();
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
        return Err(stale_proof(
            "produced span extends past the post-write text",
        ));
    }
    // Sanity: prefix and suffix around the edit must match.
    if before[..old_start] != after[..new_start] {
        return Err(stale_proof("produced span prefix drifted"));
    }
    if before[old_end..] != after[new_end..] {
        return Err(stale_proof("produced span suffix drifted"));
    }
    Ok((old_start, old_end, new_start, new_end))
}

/// Locate the produced replacement span in `after` given the pre-image `old`
/// text that was replaced (nth non-overlapping occurrence, 1-based).
pub fn produced_byte_span_after_replace(
    before: &str,
    after: &str,
    old: &str,
    occurrence: usize,
) -> UeResult<(usize, usize)> {
    let (_, _, new_start, new_end) = locate_replace_spans(before, after, old, occurrence)?;
    Ok((new_start, new_end))
}

/// Slice inclusive line range text (terminators included) from decoded text.
pub fn slice_line_range(text: &str, range: LineRange) -> UeResult<&str> {
    let spans = read::text_line_spans(text);
    if range.end as usize > spans.len() {
        return Err(stale_proof(
            "successor scope extends past the end of the file",
        ));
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
///
/// The replacement is spliced at the exact validated scope byte span; the
/// scope is never re-located by a full-text search, which cannot represent
/// overlapping repeated selections (ADR-0059 amendment).
pub fn replace_with_successor_proof(
    loaded: LoadedFile,
    config_path: Option<&PathBuf>,
    proof_text: &str,
    new_text: &str,
    result_budget: Option<usize>,
) -> UeResult<Value> {
    let validated = validate_successor_proof_against_loaded(&loaded, config_path, proof_text)?;
    let (_, target_newline) = crate::verify::parse_newline_policy(
        &loaded.rule.newline,
        &loaded.profile.dominant_newline,
    )?;
    let normalized_new = crate::structured_edit::normalize_newlines(new_text, &target_newline)?;
    let mut updated = String::with_capacity(
        loaded.text.len() - validated.scoped_text.len() + normalized_new.len(),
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
        validated.scoped_text.clone(),
    )?;
    prepared.active_occurrence = validated.occurrence as usize;
    prepared.prior_scope = Some(validated.prior_scope);
    prepared.edit_spans = vec![crate::candidate::EditSpan {
        old_start: validated.byte_start,
        old_end: validated.byte_end,
        new_len: normalized_new.len(),
        prior_scope: Some(validated.prior_scope),
        // The proof digest binds the exact scoped post-observation lines.
        scope_observed: true,
    }];
    Ok(Value::Object(
        crate::publication::publish_prepared_optionally_budgeted(&prepared, result_budget)?,
    ))
}

/// Build additive `changed_range` + `successor_proof` fields after a verified write.
///
/// The emitted scope maps digest-verified observed scopes onto the post-write
/// revision through the exact compiled edit spans; pre-write line numbers are
/// never unioned with post-write produced line numbers (ADR-0059 amendment).
/// The produced span is returned in full through `changed_range`, so its
/// containing lines are observed evidence; a pure deletion produces no bytes
/// and therefore no proof. Emission that would overflow the proof envelope or
/// cannot be represented as one contiguous observed line range is omitted
/// explicitly via `successor_proof_omitted` instead of widening scope.
pub fn attach_successor_fields(
    payload: &mut Map<String, Value>,
    candidate: &crate::candidate::PreparedCandidate,
    refreshed: &LoadedFile,
    config_path: Option<&PathBuf>,
) -> UeResult<()> {
    if !candidate.changed() {
        return Ok(());
    }
    let (newline_mode, _) = crate::verify::parse_newline_policy(
        &candidate.loaded.rule.newline,
        &candidate.loaded.profile.dominant_newline,
    )?;
    // Migrate policies rewrite the whole decoded text, so byte-span mapping
    // cannot prove correspondences; emission stays omitted (prior behavior).
    if newline_mode == "migrate" {
        return Ok(());
    }
    let refreshed_lines = read::text_line_spans(&refreshed.text);
    if refreshed_lines.is_empty() {
        return Ok(());
    }

    // Resolve the replaced snapshot region, the produced post-write region,
    // and the digest-verified scopes that may be mapped onto this revision.
    let (old_region, produced_region, spans, observed_scopes) = if !candidate.edit_spans.is_empty()
    {
        let mut compiled: Vec<(usize, usize, usize)> = candidate
            .edit_spans
            .iter()
            .map(|span| (span.old_start, span.old_end, span.new_len))
            .collect();
        compiled.sort_by_key(|span| (span.0, span.1));
        let old_start = compiled.first().map(|span| span.0).unwrap_or(0);
        let old_end = compiled.last().map(|span| span.1).unwrap_or(0);
        let produced_start = old_start;
        let produced_end = mapped_region_start(&compiled, old_end);
        let scopes: Vec<LineRange> = candidate
            .edit_spans
            .iter()
            .filter(|span| span.scope_observed)
            .filter_map(|span| span.prior_scope)
            .collect();
        (
            (old_start, old_end),
            (produced_start, produced_end),
            compiled,
            scopes,
        )
    } else {
        if candidate.last_active_old.is_empty() {
            return Ok(());
        }
        let Ok((old_start, old_end, produced_start, produced_end)) = locate_replace_spans(
            &candidate.loaded.text,
            &refreshed.text,
            &candidate.last_active_old,
            candidate.active_occurrence,
        ) else {
            return Ok(());
        };
        let scopes: Vec<LineRange> = candidate.prior_scope.into_iter().collect();
        (
            (old_start, old_end),
            (produced_start, produced_end),
            Vec::new(),
            scopes,
        )
    };

    // Observed post-write byte regions: the produced span (returned in full
    // via changed_range) plus mapped digest-verified scope regions.
    let mut observed: Vec<(usize, usize)> = Vec::new();
    if produced_region.1 > produced_region.0 {
        observed.push(produced_region);
    }
    let snapshot_lines = read::text_line_spans(&candidate.loaded.text);
    for scope in &observed_scopes {
        if scope.start < 1 || scope.end as usize > snapshot_lines.len() {
            continue;
        }
        let scope_start = snapshot_lines[(scope.start - 1) as usize].0;
        let scope_end = snapshot_lines[(scope.end - 1) as usize].1;
        if scope_start < old_region.0 {
            let mapped = mapped_region_start(&spans, scope_start);
            let boundary = mapped_region_start(&spans, old_region.0.min(scope_end));
            if boundary > mapped {
                observed.push((mapped, boundary));
            }
        }
        if scope_end > old_region.1 {
            let mapped = mapped_region_start(&spans, scope_end);
            let boundary = mapped_region_start(&spans, old_region.1.max(scope_start));
            if mapped > boundary {
                observed.push((boundary, mapped));
            }
        }
    }
    observed.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for &(start, end) in &observed {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }

    // changed_range: the produced line span, exact post-write text included.
    // A pure deletion produces no bytes; report the boundary with empty text
    // instead of attributing an unobserved neighboring line's content.
    let mut changed_range = Map::new();
    if produced_region.1 > produced_region.0 {
        let Ok(produced) =
            line_range_for_byte_span(&refreshed.text, produced_region.0, produced_region.1)
        else {
            return Ok(());
        };
        let Ok(produced_text) = slice_line_range(&refreshed.text, produced) else {
            return Ok(());
        };
        changed_range.insert("line_start".to_string(), json!(produced.start));
        changed_range.insert("line_end".to_string(), json!(produced.end));
        if produced_text.len() > MAX_CHANGED_RANGE_ECHO_BYTES {
            // ADR-0073: a large produced span - one big replacement, or the
            // hull between scattered edits - is reported by line numbers
            // only. Without the echoed text there is no observed evidence
            // for a successor scope, so the proof is omitted explicitly.
            changed_range.insert("text_omitted".to_string(), json!(true));
            payload.insert("changed_range".to_string(), Value::Object(changed_range));
            if spans.len() > 1 {
                payload.insert(
                    "changed_ranges".to_string(),
                    Value::Array(produced_line_ranges(&refreshed.text, &spans)),
                );
            }
            payload.insert(
                "successor_proof_omitted".to_string(),
                json!({
                    "reason": "changed_range_not_echoed",
                    "message": "the changed range is too large to echo back; continue with expect_hash set to the returned revision",
                }),
            );
            return Ok(());
        }
        changed_range.insert("text".to_string(), json!(produced_text));
    } else {
        let boundary_line = if produced_region.0 == 0 {
            1
        } else {
            match refreshed_lines
                .iter()
                .position(|&(start, end)| produced_region.0 > start && produced_region.0 <= end)
            {
                Some(index) => index as i64 + 1,
                None => refreshed_lines.len() as i64,
            }
        };
        changed_range.insert("line_start".to_string(), json!(boundary_line));
        changed_range.insert("line_end".to_string(), json!(boundary_line));
        changed_range.insert("text".to_string(), json!(""));
    }
    payload.insert("changed_range".to_string(), Value::Object(changed_range));

    // Successor proof: exactly one contiguous observed line range, else an
    // explicit omission. Never widen scope across unobserved gaps.
    let scope = match merged.as_slice() {
        [(start, end)] if end > start => {
            match line_range_for_byte_span(&refreshed.text, *start, *end) {
                Ok(range) => {
                    let aligned_start = refreshed_lines[(range.start - 1) as usize].0 == *start;
                    let aligned_end = refreshed_lines[(range.end - 1) as usize].1 == *end;
                    if !aligned_start && !aligned_end {
                        payload.insert(
                            "successor_proof_omitted".to_string(),
                            json!({
                                "reason": "non_line_aligned_observed_scope",
                                "message": "continue with expect_hash set to the returned revision; a successor proof is not available for this edit shape",
                            }),
                        );
                        return Ok(());
                    }
                    range
                }
                Err(_) => {
                    payload.insert(
                        "successor_proof_omitted".to_string(),
                        json!({
                            "reason": "observed_scope_unmapped",
                            "message": "observed region does not map onto post-write lines; re-read to continue editing",
                        }),
                    );
                    return Ok(());
                }
            }
        }
        _ => {
            payload.insert(
                "successor_proof_omitted".to_string(),
                json!({
                    "reason": "non_contiguous_observed_scope",
                    "message": "observed post-write content is not contiguous; re-read to continue editing",
                }),
            );
            return Ok(());
        }
    };
    let Ok(scoped_text) = slice_line_range(&refreshed.text, scope) else {
        return Ok(());
    };
    match mint_successor_proof(
        &refreshed.path,
        config_path,
        scope,
        scoped_text,
        &refreshed.profile,
    ) {
        Ok(proof) => {
            payload.insert("successor_proof".to_string(), json!(proof));
            Ok(())
        }
        // Fail-closed mint with an explicit, actionable omission reason; a
        // verified write is never reclassified as unverified or recovery.
        Err(error) => {
            payload.insert(
                "successor_proof_omitted".to_string(),
                json!({
                    "reason": error.code,
                    "message": error.message,
                    "scope": {"line_start": scope.start, "line_end": scope.end},
                }),
            );
            Ok(())
        }
    }
}

/// Map a snapshot byte offset to the post-write text offset given compiled
/// spans `(old_start, old_end, new_len)` sorted by `old_start`. The offset
/// must lie outside every span; observed scope line boundaries do.
/// Post-write line range of every compiled edit span, in file order
/// (ADR-0073). A pure deletion reports the line now at its boundary.
fn produced_line_ranges(text: &str, spans: &[(usize, usize, usize)]) -> Vec<Value> {
    let mut delta: i64 = 0;
    let mut ranges = Vec::with_capacity(spans.len());
    for &(old_start, old_end, new_len) in spans {
        let start = (old_start as i64 + delta).max(0) as usize;
        delta += new_len as i64 - (old_end - old_start) as i64;
        let end = if new_len > 0 {
            start + new_len
        } else {
            (start + 1).min(text.len())
        };
        if end <= start {
            continue;
        }
        if let Ok(range) = line_range_for_byte_span(text, start, end) {
            ranges.push(json!({"line_start": range.start, "line_end": range.end}));
        }
    }
    ranges
}

fn mapped_region_start(spans: &[(usize, usize, usize)], offset: usize) -> usize {
    // Signed arithmetic: a replacement may shrink the text, so the cumulative
    // delta can be negative before later offsets are mapped.
    let mut mapped = offset as i64;
    for &(old_start, old_end, new_len) in spans {
        if old_end <= offset {
            mapped += new_len as i64 - (old_end - old_start) as i64;
        } else {
            break;
        }
    }
    mapped.max(0) as usize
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
        let proof = mint_successor_proof(
            &path,
            None,
            LineRange::new(1, 1).unwrap(),
            "one\n",
            &loaded.profile,
        )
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
        let payload =
            replace_with_successor_proof(loaded, None, &proof, "changed\n", None).unwrap();
        let object = payload.as_object().unwrap();
        assert_eq!(object["changed"], json!(true));
        assert!(
            object
                .get("successor_proof")
                .and_then(Value::as_str)
                .is_some()
        );
        assert!(object.get("changed_range").is_some());

        let reloaded = profile::load_file(&path, None).unwrap();
        let error =
            replace_with_successor_proof(reloaded, None, &proof, "again\n", None).unwrap_err();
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
        assert!(
            published
                .get("successor_proof")
                .and_then(Value::as_str)
                .is_some()
        );
        let emitted = published["successor_proof"].as_str().unwrap();
        let decoded = decode_successor_proof(emitted).unwrap();
        let after = profile::load_file(&path, None).unwrap();
        let after_lines = read::text_line_spans(&after.text).len() as i64;
        assert_eq!(decoded.line_start, 1);
        assert_eq!(decoded.line_end, after_lines);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f04_selection_shrink_keeps_unobserved_content_out_of_scope() {
        // F04 regression: observing lines 1-3 and replacing them with one line
        // must mint a proof over the produced line only. The pre-fix bounding
        // union granted authority over the never-observed UNSEEN lines.
        let root = temp_dir("f04-shrink");
        let path = root.join("a.txt");
        fs::write(
            &path,
            "a
b
c
UNSEEN4
UNSEEN5
",
        )
        .unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let token = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            3,
            "a
b
c
",
            &loaded.profile,
        )
        .unwrap();
        let payload = crate::selection_token::replace_with_selection_token(
            loaded, None, &token, "x
", None,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "x
UNSEEN4
UNSEEN5
"
        );
        assert_eq!(payload["changed_range"]["line_start"], json!(1));
        assert_eq!(payload["changed_range"]["line_end"], json!(1));
        assert_eq!(
            payload["changed_range"]["text"],
            json!(
                "x
"
            )
        );
        let proof_text = payload["successor_proof"].as_str().unwrap();
        let decoded = decode_successor_proof(proof_text).unwrap();
        assert_eq!(decoded.line_start, 1);
        assert_eq!(decoded.line_end, 1);

        // The proof edits exactly its produced line; the unobserved successor
        // lines survive untouched.
        let reloaded = profile::load_file(&path, None).unwrap();
        let second = replace_with_successor_proof(
            reloaded, None, proof_text, "y
", None,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "y
UNSEEN4
UNSEEN5
"
        );
        assert_eq!(
            second["changed_range"]["text"],
            json!(
                "y
"
            )
        );
        // Replaying the consumed proof against the newer revision fails closed.
        let replayed = profile::load_file(&path, None).unwrap();
        let error = replace_with_successor_proof(
            replayed, None, proof_text, "z
", None,
        )
        .unwrap_err();
        assert_eq!(error.code, "successor_proof_replay");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f04_non_contiguous_edits_do_not_unlock_unobserved_middle() {
        // Two token edits separated by an unobserved line must not mint a
        // proof spanning the gap: the middle line is not observed content,
        // so the proof is explicitly omitted instead of widened over it.
        let root = temp_dir("f04-non-contiguous");
        let path = root.join("a.txt");
        fs::write(&path, "a\nb\nc\nUNSEEN4\nUNSEEN5\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let first = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            1,
            "a\n",
            &loaded.profile,
        )
        .unwrap();
        let third = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            3,
            3,
            "c\n",
            &loaded.profile,
        )
        .unwrap();
        let edits = vec![
            crate::transactional_apply::TxEdit::SelectionToken {
                token: first,
                text: "x\n".into(),
            },
            crate::transactional_apply::TxEdit::SelectionToken {
                token: third,
                text: "z\n".into(),
            },
        ];
        let payload = crate::transactional_apply::publish_transactional(
            profile::load_file(&path, None).unwrap(),
            None,
            &edits,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "x\nb\nz\nUNSEEN4\nUNSEEN5\n"
        );
        // changed_range returns the full post-write text of lines 1-3 (the
        // middle line included), which is the only basis for post-write
        // observation: the proof may cover exactly that returned range.
        assert_eq!(payload["changed_range"]["line_start"], json!(1));
        assert_eq!(payload["changed_range"]["line_end"], json!(3));
        assert_eq!(payload["changed_range"]["text"], json!("x\nb\nz\n"));
        let decoded = decode_successor_proof(payload["successor_proof"].as_str().unwrap()).unwrap();
        assert_eq!(decoded.line_start, 1);
        assert_eq!(decoded.line_end, 3);

        // Unobserved subsequent content stays outside every returned scope:
        // consuming the proof must leave UNSEEN4/UNSEEN5 untouched.
        let reloaded = profile::load_file(&path, None).unwrap();
        let second = replace_with_successor_proof(
            reloaded,
            None,
            payload["successor_proof"].as_str().unwrap(),
            "y\n",
            None,
        )
        .unwrap();
        assert_eq!(second["changed_range"]["line_start"], json!(1));
        assert_eq!(second["changed_range"]["line_end"], json!(1));
        assert_eq!(fs::read_to_string(&path).unwrap(), "y\nUNSEEN4\nUNSEEN5\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn r01_caret_insertion_never_unlocks_neighboring_lines() {
        // R01 regression: a zero-width caret proves only the insertion
        // offset. Neither the middle caret nor the EOF caret may mint a
        // successor scope covering a line that was never returned.
        let root = temp_dir("r01-caret");
        // Middle caret before line 2: the read returns only line 1 context.
        let path = root.join("mid.txt");
        fs::write(&path, "OBSERVED1\nUNSEEN2\nUNSEEN3\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let caret = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            2,
            2,
            "",
            &loaded.profile,
        )
        .unwrap();
        let payload = crate::selection_token::replace_with_selection_token(
            profile::load_file(&path, None).unwrap(),
            None,
            &caret,
            "INSERT\n",
            None,
        )
        .unwrap();
        assert_eq!(payload["changed_range"]["line_start"], json!(2));
        assert_eq!(payload["changed_range"]["line_end"], json!(2));
        assert_eq!(payload["changed_range"]["text"], json!("INSERT\n"));
        let decoded = decode_successor_proof(payload["successor_proof"].as_str().unwrap()).unwrap();
        assert_eq!(decoded.line_start, 2);
        assert_eq!(decoded.line_end, 2);
        // Consuming the proof can only touch the inserted line: UNSEEN2 and
        // UNSEEN3 survive byte-exact.
        let reloaded = profile::load_file(&path, None).unwrap();
        replace_with_successor_proof(
            reloaded,
            None,
            payload["successor_proof"].as_str().unwrap(),
            "SECOND\n",
            None,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "OBSERVED1\nSECOND\nUNSEEN2\nUNSEEN3\n"
        );
        // EOF caret (one line past the final terminator): same boundary.
        let path = root.join("eof.txt");
        fs::write(&path, "OBSERVED1\nUNSEEN2\nUNSEEN3\n").unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let caret = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            4,
            4,
            "",
            &loaded.profile,
        )
        .unwrap();
        let payload = crate::selection_token::replace_with_selection_token(
            profile::load_file(&path, None).unwrap(),
            None,
            &caret,
            "TAIL\n",
            None,
        )
        .unwrap();
        let decoded = decode_successor_proof(payload["successor_proof"].as_str().unwrap()).unwrap();
        assert_eq!(decoded.line_start, 4);
        assert_eq!(decoded.line_end, 4);
        let reloaded = profile::load_file(&path, None).unwrap();
        replace_with_successor_proof(
            reloaded,
            None,
            payload["successor_proof"].as_str().unwrap(),
            "RETAIL\n",
            None,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "OBSERVED1\nUNSEEN2\nUNSEEN3\nRETAIL\n"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f04_mapped_scope_covers_unchanged_observed_prefix_and_suffix() {
        // An edit strictly inside the observed region keeps the observed
        // prefix/suffix lines mapped exactly onto the new revision.
        let root = temp_dir("f04-prefix-suffix");
        let path = root.join("a.txt");
        fs::write(
            &path,
            "head
middle
tail
",
        )
        .unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let token = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            3,
            "head
middle
tail
",
            &loaded.profile,
        )
        .unwrap();
        let payload = crate::selection_token::replace_with_selection_token(
            loaded, None, &token, "MID
", None,
        )
        .unwrap();
        let decoded = decode_successor_proof(payload["successor_proof"].as_str().unwrap()).unwrap();
        assert_eq!(decoded.line_start, 1);
        assert_eq!(decoded.line_end, 1);
        assert_eq!(
            payload["changed_range"]["text"],
            json!(
                "MID
"
            )
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f04_pure_deletion_emits_no_proof_and_no_neighbor_text() {
        // Deleting the whole observed selection produces no bytes: the
        // changed_range reports the boundary with empty text, and no proof is
        // minted over an unobserved neighboring line.
        let root = temp_dir("f04-delete");
        let path = root.join("a.txt");
        fs::write(
            &path,
            "a
UNSEEN
",
        )
        .unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let token = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            1,
            "a
",
            &loaded.profile,
        )
        .unwrap();
        let payload =
            crate::selection_token::replace_with_selection_token(loaded, None, &token, "", None)
                .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "UNSEEN
"
        );
        assert_eq!(payload["changed_range"]["text"], json!(""));
        assert!(payload.get("successor_proof").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn f08_long_path_write_succeeds_with_explicit_proof_omission() {
        // F08 regression: a proof that cannot fit the envelope must not
        // reclassify a verified write as committed_unverified recovery. The
        // write succeeds and the omission is explicit and actionable.
        let root = temp_dir("f08-long-path");
        let mut path = root.clone();
        for _ in 0..3 {
            path = path.join(format!("segment-{}", "x".repeat(120)));
        }
        fs::create_dir_all(&path).unwrap();
        let path = path.join("a.txt");
        fs::write(
            &path, "old
",
        )
        .unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let token = crate::selection_token::mint_selection_token(
            &loaded.path,
            None,
            1,
            1,
            "old
",
            &loaded.profile,
        )
        .unwrap();
        let payload = crate::selection_token::replace_with_selection_token(
            loaded, None, &token, "new
", None,
        )
        .unwrap();
        assert_eq!(payload["changed"], json!(true));
        assert_eq!(payload["verified"]["ok"], json!(true));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "new
"
        );
        let omitted = payload
            .get("successor_proof_omitted")
            .expect("explicit omission field");
        assert_eq!(omitted["reason"], json!("successor_proof_too_large"));
        assert!(payload.get("successor_proof").is_none());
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
