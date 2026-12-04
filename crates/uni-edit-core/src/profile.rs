// File loading, encoding detection, byte profile, and risk flags.
// Mirrors reference/python/uni_edit/core.py detection and diagnostics.profile_risk_flags.

use crate::config::{self, Config, Rule};
use crate::fs_safety::{self, MetadataSnapshot};
use crate::{UeResult, UniEditError};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const BOM_UTF8: &[u8] = b"\xef\xbb\xbf";
pub const BOM_UTF16_LE: &[u8] = b"\xff\xfe";
pub const BOM_UTF16_BE: &[u8] = b"\xfe\xff";

pub struct Detection {
    pub encoding: String,
    pub bom: String,
    pub source: String,
    pub candidates: Vec<String>,
    pub confidence: String,
    pub requires_rule: bool,
    pub evidence: Value,
}

#[derive(Clone)]
pub struct FileProfile {
    pub path: String,
    pub sha256: String,
    pub size: usize,
    pub encoding: String,
    pub encoding_source: String,
    pub bom: String,
    pub newline: String,
    pub dominant_newline: String,
    pub trailing_newline: String,
    pub mixed_newlines: bool,
    pub newline_counts: (usize, usize, usize),
    pub text_like: bool,
    pub config_path: Option<String>,
    pub matched_rule: String,
    pub managed: bool,
    pub encoding_candidates: Vec<String>,
    pub ambiguous_encoding: bool,
    pub encoding_confidence: String,
    pub encoding_requires_rule: bool,
    pub encoding_evidence: Value,
    /// U+FFFD characters in the decoded text (A94, ADR-0077). A file that
    /// holds them was almost always saved once through the wrong encoding.
    /// Reported as a risk flag only; not part of the serialized profile.
    pub replacement_chars: usize,
}

impl FileProfile {
    pub fn to_map(&self) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("path".to_string(), json!(self.path));
        map.insert("sha256".to_string(), json!(self.sha256));
        map.insert("size".to_string(), json!(self.size));
        map.insert("encoding".to_string(), json!(self.encoding));
        map.insert("encoding_source".to_string(), json!(self.encoding_source));
        map.insert("bom".to_string(), json!(self.bom));
        map.insert("newline".to_string(), json!(self.newline));
        map.insert("dominant_newline".to_string(), json!(self.dominant_newline));
        map.insert("trailing_newline".to_string(), json!(self.trailing_newline));
        map.insert("mixed_newlines".to_string(), json!(self.mixed_newlines));
        map.insert(
            "newline_counts".to_string(),
            json!({
                "crlf": self.newline_counts.0,
                "lf": self.newline_counts.1,
                "cr": self.newline_counts.2,
            }),
        );
        map.insert("text_like".to_string(), json!(self.text_like));
        map.insert("config_path".to_string(), json!(self.config_path));
        map.insert("matched_rule".to_string(), json!(self.matched_rule));
        map.insert("managed".to_string(), json!(self.managed));
        map.insert(
            "encoding_candidates".to_string(),
            json!(self.encoding_candidates),
        );
        map.insert(
            "ambiguous_encoding".to_string(),
            json!(self.ambiguous_encoding),
        );
        map.insert(
            "encoding_confidence".to_string(),
            json!(self.encoding_confidence),
        );
        map.insert(
            "encoding_requires_rule".to_string(),
            json!(self.encoding_requires_rule),
        );
        map.insert(
            "encoding_evidence".to_string(),
            self.encoding_evidence.clone(),
        );
        map
    }
}

#[derive(Clone)]
pub struct LoadedFile {
    pub path: PathBuf,
    pub raw: Vec<u8>,
    pub metadata: Option<MetadataSnapshot>,
    pub text: String,
    pub profile: FileProfile,
    pub config: Config,
    pub rule: Rule,
}

pub fn sha256_hex(raw: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn load_file(file_path: &Path, config_path: Option<&PathBuf>) -> UeResult<LoadedFile> {
    let path = config::resolve_lexical(file_path);
    let (loaded_config, rule) = resolve_config_rule(&path, config_path)?;
    let snapshot = fs_safety::read_path_snapshot(&path, true)?;
    let mut loaded = load_raw_file(path, snapshot.raw, loaded_config, rule)?;
    loaded.metadata = Some(snapshot.metadata);
    Ok(loaded)
}

pub fn resolve_config_rule(path: &Path, config_path: Option<&PathBuf>) -> UeResult<(Config, Rule)> {
    let loaded_config = config::discover_config(path, config_path)?;
    let rule = loaded_config.resolve_for(path)?;
    Ok((loaded_config, rule))
}

pub fn read_snapshot(path: &Path) -> UeResult<Vec<u8>> {
    fs_safety::read_path_snapshot(path, true).map(|snapshot| snapshot.raw)
}

pub fn load_raw_file(
    path: PathBuf,
    raw: Vec<u8>,
    loaded_config: Config,
    rule: Rule,
) -> UeResult<LoadedFile> {
    let detection = detect_encoding(&raw, &rule.encoding)?;
    let text = decode_text(&raw, &detection.encoding, &detection.bom)?;
    let (newline, dominant, mixed, counts) = analyze_newlines(&text);
    let profile = FileProfile {
        path: config::display_path(&path),
        sha256: sha256_hex(&raw),
        size: raw.len(),
        encoding: detection.encoding.clone(),
        encoding_source: detection.source.clone(),
        bom: detection.bom.clone(),
        newline,
        dominant_newline: dominant,
        trailing_newline: trailing_newline(&text).to_string(),
        mixed_newlines: mixed,
        newline_counts: counts,
        text_like: looks_text_like(&text),
        config_path: loaded_config
            .config_path
            .as_ref()
            .map(|value| config::display_path(value)),
        matched_rule: rule.glob.clone(),
        managed: rule.managed,
        encoding_candidates: detection.candidates,
        ambiguous_encoding: detection.confidence == "ambiguous",
        encoding_confidence: detection.confidence,
        encoding_requires_rule: detection.requires_rule,
        encoding_evidence: detection.evidence,
        replacement_chars: text.matches('\u{fffd}').count(),
    };
    Ok(LoadedFile {
        path,
        raw,
        metadata: None,
        text,
        profile,
        config: loaded_config,
        rule,
    })
}

pub fn normalize_encoding_name(value: &str) -> UeResult<String> {
    let mut normalized = value.trim().to_lowercase().replace('_', "-");
    normalized = match normalized.as_str() {
        "utf8" => "utf-8".to_string(),
        "utf8-sig" | "utf-8-bom" => "utf-8-sig".to_string(),
        "utf16-le" => "utf-16-le".to_string(),
        "utf16-be" => "utf-16-be".to_string(),
        "cp936" => "gbk".to_string(),
        other => other.to_string(),
    };
    if !config::SUPPORTED_CONFIG_ENCODINGS.contains(&normalized.as_str()) {
        return Err(UniEditError::new(
            "unsupported_encoding",
            format!("unsupported configured encoding: {value}"),
        ));
    }
    Ok(normalized)
}

pub fn detect_encoding(raw: &[u8], forced: &str) -> UeResult<Detection> {
    let normalized = normalize_encoding_name(forced)?;
    if normalized != "auto" {
        let (encoding, bom) = detect_forced(raw, &normalized)?;
        return Ok(Detection {
            encoding: encoding.clone(),
            bom,
            source: "config".to_string(),
            candidates: vec![encoding],
            confidence: "certain".to_string(),
            requires_rule: false,
            evidence: json!({
                "method": "configured",
                "configured_encoding": normalized,
            }),
        });
    }
    if let Some(bom_encoding) = detect_bom(raw) {
        let signature = match bom_encoding {
            "utf-8" => hex(BOM_UTF8),
            "utf-16-le" => hex(BOM_UTF16_LE),
            _ => hex(BOM_UTF16_BE),
        };
        return Ok(Detection {
            encoding: bom_encoding.to_string(),
            bom: bom_encoding.to_string(),
            source: "bom".to_string(),
            candidates: vec![bom_encoding.to_string()],
            confidence: "certain".to_string(),
            requires_rule: false,
            evidence: json!({
                "method": "bom",
                "signature": signature,
            }),
        });
    }
    if let Some(detection) = detect_utf16_without_bom(raw) {
        return Ok(detection);
    }
    if raw.is_ascii() {
        let compatible = vec!["ascii", "utf-8", "gbk"];
        return Ok(Detection {
            encoding: "ascii".to_string(),
            bom: "none".to_string(),
            source: "ascii".to_string(),
            candidates: compatible.iter().map(|item| item.to_string()).collect(),
            confidence: "compatible".to_string(),
            requires_rule: false,
            evidence: json!({
                "method": "ascii-compatible",
                "ascii_only": true,
                "compatible_encodings": compatible,
            }),
        });
    }
    let mut candidates: Vec<String> = Vec::new();
    if std::str::from_utf8(raw).is_ok() {
        candidates.push("utf-8".to_string());
    }
    if gbk_decode(raw).is_some() {
        candidates.push("gbk".to_string());
    }
    let selected = if candidates.iter().any(|item| item == "utf-8") {
        Some("utf-8")
    } else if candidates.iter().any(|item| item == "gbk") {
        Some("gbk")
    } else {
        None
    };
    if let Some(selection) = selected {
        let ambiguous = candidates.len() > 1;
        return Ok(Detection {
            encoding: selection.to_string(),
            bom: "none".to_string(),
            source: selection.to_string(),
            candidates: candidates.clone(),
            confidence: if ambiguous { "ambiguous" } else { "certain" }.to_string(),
            requires_rule: ambiguous,
            evidence: json!({
                "method": "decode-candidates",
                "valid_decoders": candidates,
                "selected": selection,
            }),
        });
    }
    Err(UniEditError::new(
        "encoding_detection_failed",
        "unable to detect a supported text encoding",
    ))
}

fn detect_forced(raw: &[u8], normalized: &str) -> UeResult<(String, String)> {
    if normalized == "utf-8-sig" {
        let bom = if raw.starts_with(BOM_UTF8) {
            "utf-8"
        } else {
            "none"
        };
        return Ok(("utf-8".to_string(), bom.to_string()));
    }
    let supported = ["ascii", "utf-8", "utf-16-le", "utf-16-be", "gbk"];
    if !supported.contains(&normalized) {
        return Err(UniEditError::new(
            "unsupported_encoding",
            format!("unsupported configured encoding: {normalized}"),
        ));
    }
    let mut bom = "none";
    if normalized == "utf-16-le" && raw.starts_with(BOM_UTF16_LE) {
        bom = "utf-16-le";
    } else if normalized == "utf-16-be" && raw.starts_with(BOM_UTF16_BE) {
        bom = "utf-16-be";
    } else if normalized == "utf-8" && raw.starts_with(BOM_UTF8) {
        bom = "utf-8";
    }
    Ok((normalized.to_string(), bom.to_string()))
}

fn detect_bom(raw: &[u8]) -> Option<&'static str> {
    if raw.starts_with(BOM_UTF8) {
        return Some("utf-8");
    }
    if raw.starts_with(BOM_UTF16_LE) {
        return Some("utf-16-le");
    }
    if raw.starts_with(BOM_UTF16_BE) {
        return Some("utf-16-be");
    }
    None
}

fn detect_utf16_without_bom(raw: &[u8]) -> Option<Detection> {
    if raw.len() < 4 || !raw.len().is_multiple_of(2) {
        return None;
    }
    let pairs = raw.len() / 2;
    let even_nuls = raw.iter().step_by(2).filter(|byte| **byte == 0).count();
    let odd_nuls = raw
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|byte| **byte == 0)
        .count();
    let even_ratio = even_nuls as f64 / pairs as f64;
    let odd_ratio = odd_nuls as f64 / pairs as f64;
    let le_valid = utf16_decode(raw, true).is_some();
    let be_valid = utf16_decode(raw, false).is_some();
    let selected = if odd_ratio >= 0.3 && even_ratio <= 0.1 && le_valid {
        Some("utf-16-le")
    } else if even_ratio >= 0.3 && odd_ratio <= 0.1 && be_valid {
        Some("utf-16-be")
    } else {
        None
    }?;
    Some(Detection {
        encoding: selected.to_string(),
        bom: "none".to_string(),
        source: "utf16-heuristic".to_string(),
        candidates: vec![selected.to_string()],
        confidence: "probable".to_string(),
        requires_rule: true,
        evidence: json!({
            "method": "utf16-nul-pattern",
            "byte_length": raw.len(),
            "code_units": pairs,
            "even_nul_count": even_nuls,
            "odd_nul_count": odd_nuls,
            "even_nul_ratio": round6(even_ratio),
            "odd_nul_ratio": round6(odd_ratio),
            "strong_lane_min": 0.3,
            "weak_lane_max": 0.1,
            "decode_valid": {
                "utf-16-le": le_valid,
                "utf-16-be": be_valid,
            },
            "selected": selected,
        }),
    })
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn hex(raw: &[u8]) -> String {
    raw.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn decode_text(raw: &[u8], encoding: &str, bom: &str) -> UeResult<String> {
    let prefix: &[u8] = match bom {
        "utf-8" => BOM_UTF8,
        "utf-16-le" => BOM_UTF16_LE,
        "utf-16-be" => BOM_UTF16_BE,
        _ => b"",
    };
    let body = if !prefix.is_empty() && raw.starts_with(prefix) {
        &raw[prefix.len()..]
    } else {
        raw
    };
    let decoded = match encoding {
        "ascii" => {
            if body.is_ascii() {
                Some(String::from_utf8(body.to_vec()).ok()).flatten()
            } else {
                None
            }
        }
        "utf-8" => std::str::from_utf8(body).ok().map(str::to_string),
        "gbk" => gbk_decode(body),
        "utf-16-le" => utf16_decode(body, true),
        "utf-16-be" => utf16_decode(body, false),
        _ => None,
    };
    decoded.ok_or_else(|| {
        UniEditError::new("decode_failed", format!("cannot decode file as {encoding}"))
    })
}

pub fn gbk_decode(raw: &[u8]) -> Option<String> {
    if !python_gbk_compatible(raw) {
        return None;
    }
    encoding_rs::GBK
        .decode_without_bom_handling_and_without_replacement(raw)
        .map(|decoded| decoded.into_owned())
}

// encoding_rs follows the web GBK decoder, which accepts 2,407 byte sequences
// that Python's strict `gbk` (CP936) codec rejects. The Python implementation
// is the compatibility oracle for uni-edit, so validate the CP936 byte grammar
// and unassigned holes before delegating the actual mapping to encoding_rs.
const PYTHON_GBK_UNASSIGNED: &[(u16, u16)] = &[
    (0xA140, 0xA17E),
    (0xA180, 0xA1A0),
    (0xA240, 0xA27E),
    (0xA280, 0xA2A0),
    (0xA2AB, 0xA2B0),
    (0xA2E3, 0xA2E4),
    (0xA2EF, 0xA2F0),
    (0xA2FD, 0xA2FE),
    (0xA340, 0xA37E),
    (0xA380, 0xA3A0),
    (0xA440, 0xA47E),
    (0xA480, 0xA4A0),
    (0xA4F4, 0xA4FE),
    (0xA540, 0xA57E),
    (0xA580, 0xA5A0),
    (0xA5F7, 0xA5FE),
    (0xA640, 0xA67E),
    (0xA680, 0xA6A0),
    (0xA6B9, 0xA6C0),
    (0xA6D9, 0xA6DF),
    (0xA6EC, 0xA6ED),
    (0xA6F3, 0xA6F3),
    (0xA6F6, 0xA6FE),
    (0xA740, 0xA77E),
    (0xA780, 0xA7A0),
    (0xA7C2, 0xA7D0),
    (0xA7F2, 0xA7FE),
    (0xA896, 0xA8A0),
    (0xA8BC, 0xA8BC),
    (0xA8BF, 0xA8BF),
    (0xA8C1, 0xA8C4),
    (0xA8EA, 0xA8FE),
    (0xA958, 0xA958),
    (0xA95B, 0xA95B),
    (0xA95D, 0xA95F),
    (0xA989, 0xA995),
    (0xA997, 0xA9A3),
    (0xA9F0, 0xA9FE),
    (0xAAA1, 0xAAFE),
    (0xABA1, 0xABFE),
    (0xACA1, 0xACFE),
    (0xADA1, 0xADFE),
    (0xAEA1, 0xAEFE),
    (0xAFA1, 0xAFFE),
    (0xD7FA, 0xD7FE),
    (0xF8A1, 0xF8FE),
    (0xF9A1, 0xF9FE),
    (0xFAA1, 0xFAFE),
    (0xFBA1, 0xFBFE),
    (0xFCA1, 0xFCFE),
    (0xFDA1, 0xFDFE),
    (0xFE50, 0xFE7E),
    (0xFE80, 0xFEFE),
];

fn python_gbk_compatible(raw: &[u8]) -> bool {
    let mut index = 0;
    while index < raw.len() {
        let lead = raw[index];
        if lead <= 0x7F {
            index += 1;
            continue;
        }
        if !(0x81..=0xFE).contains(&lead) || index + 1 >= raw.len() {
            return false;
        }
        let trail = raw[index + 1];
        if !((0x40..=0x7E).contains(&trail) || (0x80..=0xFE).contains(&trail)) {
            return false;
        }
        let pair = u16::from_be_bytes([lead, trail]);
        if PYTHON_GBK_UNASSIGNED
            .iter()
            .any(|(start, end)| (*start..=*end).contains(&pair))
        {
            return false;
        }
        index += 2;
    }
    true
}

pub fn utf16_decode(raw: &[u8], little_endian: bool) -> Option<String> {
    if !raw.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    String::from_utf16(&units).ok()
}

pub fn analyze_newlines(text: &str) -> (String, String, bool, (usize, usize, usize)) {
    let crlf = text.matches("\r\n").count();
    let remainder = text.replace("\r\n", "");
    let lf = remainder.matches('\n').count();
    let cr = remainder.matches('\r').count();
    let counts = (crlf, lf, cr);
    let mut active: Vec<(&str, usize)> = Vec::new();
    if crlf > 0 {
        active.push(("crlf", crlf));
    }
    if lf > 0 {
        active.push(("lf", lf));
    }
    if cr > 0 {
        active.push(("cr", cr));
    }
    if active.is_empty() {
        return ("none".to_string(), "none".to_string(), false, counts);
    }
    if active.len() == 1 {
        let style = active[0].0.to_string();
        return (style.clone(), style, false, counts);
    }
    // max over ("crlf","lf","cr") keeps the first style on ties.
    let ordered = [("crlf", crlf), ("lf", lf), ("cr", cr)];
    let dominant = ordered
        .iter()
        .max_by(|left, right| left.1.cmp(&right.1))
        .map(|item| item.0)
        .unwrap_or("crlf");
    // Python max() keeps the first maximal element; emulate explicitly.
    let mut best = ordered[0];
    for candidate in &ordered[1..] {
        if candidate.1 > best.1 {
            best = *candidate;
        }
    }
    let _ = dominant;
    ("mixed".to_string(), best.0.to_string(), true, counts)
}

pub fn trailing_newline(text: &str) -> &'static str {
    if text.ends_with("\r\n") {
        "crlf"
    } else if text.ends_with('\n') {
        "lf"
    } else if text.ends_with('\r') {
        "cr"
    } else {
        "none"
    }
}

pub fn looks_text_like(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let mut bad = 0usize;
    let mut total = 0usize;
    for character in text.chars() {
        total += 1;
        if matches!(character, '\t' | '\n' | '\r' | '\u{c}') {
            continue;
        }
        let code = character as u32;
        if code < 32 || code == 127 {
            bad += 1;
        }
    }
    bad == 0 || (bad as f64) / (total as f64) <= 0.01
}

pub fn profile_risk_flags(profile: &FileProfile) -> Vec<String> {
    let mut risks = Vec::new();
    if profile.encoding != "ascii" && profile.encoding != "utf-8" {
        risks.push(format!("encoding:{}", profile.encoding));
    }
    if profile.bom != "none" {
        risks.push(format!("bom:{}", profile.bom));
    }
    if profile.newline == "mixed" {
        risks.push("mixed_newlines".to_string());
    } else if profile.dominant_newline != "lf" && profile.dominant_newline != "none" {
        risks.push(format!("newline:{}", profile.dominant_newline));
    }
    if profile.trailing_newline == "none" && profile.size > 0 {
        risks.push("no_trailing_newline".to_string());
    }
    if profile.ambiguous_encoding {
        risks.push("ambiguous_encoding".to_string());
    } else if profile.encoding_requires_rule {
        risks.push("uncertain_encoding".to_string());
    }
    if profile.replacement_chars > 0 {
        risks.push("replacement_characters".to_string());
    }
    if !profile.text_like {
        risks.push("binary_like".to_string());
    }
    if !profile.managed {
        risks.push("unmanaged".to_string());
    }
    risks
}

/// For a file that does not decode: how many lines fail to decode as
/// `encoding` and the 1-based number of the first one (A94, ADR-0077). A
/// line feed byte never occurs inside a multi-byte UTF-8 or GBK sequence, so
/// lines can be tested independently. Returns `None` for other encodings.
pub fn undecodable_lines(raw: &[u8], encoding: &str) -> Option<(usize, usize)> {
    if !matches!(encoding, "utf-8" | "gbk" | "ascii") {
        return None;
    }
    let mut first = 0usize;
    let mut count = 0usize;
    for (index, line) in raw.split(|byte| *byte == b'\n').enumerate() {
        if decode_text(line, encoding, "none").is_err() {
            count += 1;
            if first == 0 {
                first = index + 1;
            }
        }
    }
    Some((first, count))
}

pub fn path_policy(
    file_path: &Path,
    config_path: Option<&PathBuf>,
) -> UeResult<Map<String, Value>> {
    let path = config::resolve_lexical(file_path);
    let mut payload = Map::new();
    let insert_common = |payload: &mut Map<String, Value>, path: &Path| {
        payload.insert("path".to_string(), json!(config::display_path(path)));
        payload.insert("exists".to_string(), json!(path.is_file()));
    };
    let loaded_config = match config::discover_config(&path, config_path) {
        Ok(loaded_config) => loaded_config,
        Err(error) => {
            payload.insert("state".to_string(), json!("policy_error"));
            payload.insert("managed".to_string(), Value::Null);
            insert_common(&mut payload, &path);
            payload.insert(
                "config_path".to_string(),
                json!(
                    config_path
                        .map(|value| { config::display_path(&config::resolve_lexical(value)) })
                ),
            );
            payload.insert(
                "root_dir".to_string(),
                json!(config_path.and_then(|value| {
                    config::resolve_lexical(value)
                        .parent()
                        .map(config::display_path)
                })),
            );
            payload.insert("relative_path".to_string(), Value::Null);
            payload.insert("matched_rule".to_string(), Value::Null);
            payload.insert("error".to_string(), json!("invalid_config"));
            payload.insert("reason".to_string(), json!(error.message));
            return Ok(payload);
        }
    };

    let Some(loaded_config_path) = loaded_config.config_path.clone() else {
        payload.insert("state".to_string(), json!("unmanaged"));
        payload.insert("managed".to_string(), json!(false));
        insert_common(&mut payload, &path);
        payload.insert("config_path".to_string(), Value::Null);
        payload.insert("root_dir".to_string(), Value::Null);
        payload.insert("relative_path".to_string(), Value::Null);
        payload.insert("matched_rule".to_string(), Value::Null);
        payload.insert("error".to_string(), Value::Null);
        payload.insert("reason".to_string(), json!("no .uni-edit.toml found"));
        return Ok(payload);
    };

    let root = config::resolve_lexical(&loaded_config.root_dir);
    match loaded_config.resolve_for(&path) {
        Ok(rule) => {
            let relative = path
                .strip_prefix(&root)
                .map(|value| value.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            payload.insert(
                "state".to_string(),
                json!(if rule.managed { "managed" } else { "unmanaged" }),
            );
            payload.insert("managed".to_string(), json!(rule.managed));
            insert_common(&mut payload, &path);
            payload.insert(
                "config_path".to_string(),
                json!(config::display_path(&loaded_config_path)),
            );
            payload.insert("root_dir".to_string(), json!(config::display_path(&root)));
            payload.insert("relative_path".to_string(), json!(relative));
            payload.insert("matched_rule".to_string(), json!(rule.glob));
            payload.insert("error".to_string(), Value::Null);
            payload.insert("reason".to_string(), json!("matched path policy"));
        }
        Err(error) => {
            payload.insert("state".to_string(), json!("policy_error"));
            payload.insert("managed".to_string(), Value::Null);
            insert_common(&mut payload, &path);
            payload.insert(
                "config_path".to_string(),
                json!(config::display_path(&loaded_config_path)),
            );
            payload.insert("root_dir".to_string(), json!(config::display_path(&root)));
            payload.insert("relative_path".to_string(), Value::Null);
            payload.insert("matched_rule".to_string(), Value::Null);
            payload.insert("error".to_string(), json!(error.code));
            payload.insert("reason".to_string(), json!(error.message));
        }
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest_case(hasher: &mut Sha256, size: u8, raw: &[u8], decoded: &str) {
        hasher.update([size]);
        hasher.update(raw);
        hasher.update((decoded.len() as u32).to_be_bytes());
        hasher.update(decoded.as_bytes());
    }

    #[test]
    fn gbk_matches_python_strict_compatibility_digest() {
        let mut hasher = Sha256::new();
        let mut accepted = 0_u32;

        for value in 0_u16..=0xFF {
            let raw = [value as u8];
            if let Some(decoded) = gbk_decode(&raw) {
                digest_case(&mut hasher, 1, &raw, &decoded);
                accepted += 1;
            }
        }
        for value in 0_u16..=u16::MAX {
            let raw = value.to_be_bytes();
            if let Some(decoded) = gbk_decode(&raw) {
                digest_case(&mut hasher, 2, &raw, &decoded);
                accepted += 1;
            }
        }

        assert_eq!(accepted, 38_303);
        assert_eq!(
            hex(&hasher.finalize()),
            "4bb7e368b6280a4e8271848e0b444f6acee8f9ae031213c5d1adde30094bd20c"
        );
    }

    #[test]
    fn gbk_rejects_web_only_sequences() {
        assert!(gbk_decode(b"\x80").is_none());
        assert!(gbk_decode(b"\xA1\x40").is_none());
        assert_eq!(gbk_decode(b"\xC5\xE4\xD6\xC3").as_deref(), Some("配置"));
    }
}
