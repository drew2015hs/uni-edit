//! Opt-in field telemetry side channel (ADR-0067).
//!
//! The typed MCP surface taps its own JSON boundary (`initialize` and
//! `tools_call`) and appends content-free NDJSON events to a log file the
//! user opted into via `UNI_EDIT_TELEMETRY=ndjson:<dir>`. No core read,
//! write, or publication path touches this module; the tap is downstream
//! of dispatch and fire-and-forget. Every failure mode - unset env,
//! unwritable directory, full cap, poisoned lock - degrades to a no-op so
//! telemetry can never fail or delay an edit.
//!
//! Events never carry file text, anchors, raw token envelopes, or error
//! message strings; tokens are logged as SHA-256 digest prefixes so the
//! offline analyzer can still match emitted proofs against consumed ones.
//!
//! The schema is versioned additively: `v:1` consumers must tolerate
//! unknown fields, and new fields must be optional.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// Activation env var: `ndjson:<dir>` enables the side channel.
pub const ENV_ACTIVATION: &str = "UNI_EDIT_TELEMETRY";
/// Optional label hosts or users set when `clientInfo` cannot distinguish
/// the model behind a client.
pub const ENV_AGENT_LABEL: &str = "UNI_EDIT_AGENT_ID";
/// Per-process log cap; the writer self-disables once exceeded.
const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;
/// Additive schema version for every emitted line.
pub const SCHEMA_VERSION: u32 = 1;

/// Credential authorization mode observed on a tool call, derived from
/// which proof argument the caller supplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Credential {
    #[default]
    None,
    Hash,
    SelectionToken,
    CandidateToken,
    SuccessorProof,
}

impl Credential {
    fn as_str(self) -> &'static str {
        match self {
            Credential::None => "none",
            Credential::Hash => "hash",
            Credential::SelectionToken => "selection_token",
            Credential::CandidateToken => "candidate_token",
            Credential::SuccessorProof => "successor_proof",
        }
    }
}

/// Whitelisted, content-free facts about one tool call. The typed surface
/// owns extraction; this struct only accepts values that are safe to log.
#[derive(Debug, Default)]
pub struct ToolCallEvent<'a> {
    pub tool: &'a str,
    pub ok: bool,
    pub error_code: Option<&'a str>,
    pub duration_ms: u128,
    pub path: Option<&'a str>,
    pub revision: Option<&'a str>,
    pub credential: Credential,
    /// Raw proof token presented by the caller; digested before logging.
    pub proof_consumed: Option<&'a str>,
    /// Every raw proof token published in the response - the successor or
    /// selection token plus each candidate token; digested and summed
    /// before logging, never recorded raw (review issue 4).
    pub emitted_proofs: &'a [String],
    /// Reason a verified write minted no successor proof (the
    /// `successor_proof_omitted.reason` code, never its message).
    pub proof_omitted_reason: Option<&'a str>,
    pub changed_span: Option<(u32, u32)>,
    pub truncated: bool,
    pub continuation: bool,
    pub response_bytes: usize,
    pub risks: &'a [String],
    /// Step count for batch tool calls (A83); logged as `steps` when present.
    pub step_count: Option<usize>,
    /// Write-step count (replace/patch/create) inside a batch call, so the
    /// offline analyzer can count batch writes and server-side chaining.
    pub write_steps: Option<usize>,
    /// Bytes of the serialized tool result as sent to the host (A95,
    /// ADR-0078); `response_bytes` stays the logical payload size.
    pub wire_bytes: Option<usize>,
    /// Result content mode of the server process: text, json, or summary.
    pub content_mode: Option<&'a str>,
    /// Commit status of a failed batch: not_committed or partial_commit.
    pub batch_status: Option<&'a str>,
}

/// One open telemetry log file: append-only NDJSON with a byte cap.
pub struct TelemetryLog {
    writer: BufWriter<File>,
    pub path: PathBuf,
    bytes_written: u64,
    seq: u64,
}

impl TelemetryLog {
    /// Create the directory and open the per-process log file
    /// `mcp-<pid>-<epoch-seconds>.ndjson` inside `dir`.
    pub fn open(dir: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let file_name = format!("mcp-{}-{}.ndjson", std::process::id(), epoch().as_secs());
        let path = dir.join(file_name);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes_written = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            writer: BufWriter::new(file),
            path,
            bytes_written,
            seq: 0,
        })
    }

    /// Append one event; returns `Ok(false)` when the cap already closed
    /// the log (the event is dropped, not an error).
    pub fn write_event(&mut self, kind: &str, fields: Map<String, Value>) -> std::io::Result<bool> {
        if self.bytes_written >= MAX_LOG_BYTES {
            return Ok(false);
        }
        self.seq += 1;
        let mut event = Map::new();
        event.insert("v".to_string(), json!(SCHEMA_VERSION));
        event.insert("ev".to_string(), json!(kind));
        event.insert("ts".to_string(), json!(epoch().as_millis() as u64));
        event.insert("seq".to_string(), json!(self.seq));
        event.insert("pid".to_string(), json!(std::process::id()));
        for (key, value) in fields {
            event.insert(key, value);
        }
        let mut line =
            serde_json::to_string(&Value::Object(event)).map_err(std::io::Error::other)?;
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        // Flush per event (2026-09-24 whole-code audit round 1): tool calls
        // arrive at conversational rates, so an immediate flush costs
        // nothing and makes live observation possible while shrinking the
        // crash-loss window from one buffer to nothing.
        self.writer.flush()?;
        self.bytes_written += line.len() as u64;
        Ok(true)
    }

    pub fn flush(&mut self) {
        let _ = self.writer.flush();
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Events accepted into the log so far (the monotonic sequence).
    pub fn events_written(&self) -> u64 {
        self.seq
    }
}

fn epoch() -> std::time::Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Parse activation values. `ndjson:<dir>` targets an explicit
/// directory; bare `1`, `true`, or `ndjson` activate the platform state
/// directory so opting in never requires inventing a path. Anything else
/// disables telemetry.
pub fn parse_activation(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    if let Some(dir) = value.strip_prefix("ndjson:") {
        let dir = dir.trim();
        return (!dir.is_empty()).then(|| PathBuf::from(dir));
    }
    match value {
        "1" | "true" | "ndjson" => Some(default_state_dir()),
        _ => None,
    }
}

/// Platform state directory used by bare activation forms:
/// `%LOCALAPPDATA%\uni-edit\telemetry` on Windows, `$XDG_STATE_HOME/uni-edit`
/// or `~/.local/state/uni-edit` elsewhere.
pub fn default_state_dir() -> PathBuf {
    default_state_dir_from(
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("XDG_STATE_HOME"),
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")),
    )
}

fn default_state_dir_from(
    local_appdata: Option<std::ffi::OsString>,
    xdg_state: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> PathBuf {
    if let Some(local) = local_appdata.filter(|value| !value.is_empty()) {
        return PathBuf::from(local).join("uni-edit").join("telemetry");
    }
    if let Some(state) = xdg_state.filter(|value| !value.is_empty()) {
        return PathBuf::from(state).join("uni-edit");
    }
    if let Some(home) = home.filter(|value| !value.is_empty()) {
        return PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("uni-edit");
    }
    std::env::temp_dir().join("uni-edit-telemetry")
}

/// SHA-256 digest prefix for a token string, so proof lifecycle can be
/// matched offline without logging the token itself.
pub fn digest_prefix(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    hex[..12].to_string()
}

/// Optional manual agent label from the environment.
pub fn agent_label() -> Option<String> {
    std::env::var(ENV_AGENT_LABEL).ok().and_then(|label| {
        let trimmed = label.trim().to_string();
        (trimmed.len() <= 64).then_some(trimmed)
    })
}

static LOG: OnceLock<Mutex<Option<TelemetryLog>>> = OnceLock::new();
static CLOSED: AtomicBool = AtomicBool::new(false);

fn activation_from_env() -> Option<TelemetryLog> {
    let value = std::env::var(ENV_ACTIVATION).ok()?;
    TelemetryLog::open(&parse_activation(&value)?).ok()
}

/// Resolve the process-global log slot, initializing exactly once from
/// the environment. A missing or unparsable activation, or an unopenable
/// directory, closes the channel permanently (ADR-0067).
fn log_slot() -> &'static Mutex<Option<TelemetryLog>> {
    LOG.get_or_init(|| match activation_from_env() {
        Some(log) => Mutex::new(Some(log)),
        None => {
            CLOSED.store(true, Ordering::Relaxed);
            Mutex::new(None)
        }
    })
}

/// Whether the side channel is usable in this process. Surfaces check
/// this before doing any extraction work on tool results.
pub fn enabled() -> bool {
    let _ = log_slot();
    !CLOSED.load(Ordering::Relaxed)
}

/// Diagnostic summary for doctor: activation state, the directory events
/// are landing in, and how many this process has written. Being off is a
/// normal state and never a failure.
pub fn status_json() -> Map<String, Value> {
    let mut status = Map::new();
    status.insert("active".to_string(), json!(enabled()));
    if !enabled() {
        return status;
    }
    let guard = match log_slot().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(log) = guard.as_ref() {
        let dir = log
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| log.path.clone());
        status.insert("dir".to_string(), json!(dir.to_string_lossy()));
        status.insert("events".to_string(), json!(log.events_written()));
    }
    status
}

/// Record the MCP handshake: surface, client identity, manual label.
pub fn session_start(surface: &str, client: Option<(&str, &str)>) {
    let mut fields = Map::new();
    fields.insert("surface".to_string(), json!(surface));
    if let Some((name, version)) = client {
        fields.insert(
            "client".to_string(),
            json!({"name": clip(name), "version": clip(version)}),
        );
    }
    if let Some(label) = agent_label() {
        fields.insert("agent_label".to_string(), json!(label));
    }
    record("session_start", fields);
}

/// Record the clean stdio loop exit.
pub fn session_end() {
    record("session_end", Map::new());
}

/// Record one completed tool call from the boundary tap.
pub fn tool_call(event: ToolCallEvent) {
    let mut fields = Map::new();
    fields.insert("tool".to_string(), json!(event.tool));
    fields.insert("ok".to_string(), json!(event.ok));
    if let Some(code) = event.error_code {
        fields.insert("error_code".to_string(), json!(code));
    }
    fields.insert("dur_ms".to_string(), json!(event.duration_ms as u64));
    if let Some(path) = event.path {
        fields.insert("path".to_string(), json!(path));
    }
    if let Some(revision) = event.revision {
        fields.insert("rev".to_string(), json!(revision));
    }
    fields.insert("credential".to_string(), json!(event.credential.as_str()));
    if let Some(consumed) = event.proof_consumed.map(digest_prefix) {
        fields.insert("proof_consumed".to_string(), json!(consumed));
    }
    if !event.emitted_proofs.is_empty() {
        let digests: Vec<String> = event
            .emitted_proofs
            .iter()
            .map(|token| digest_prefix(token.as_str()))
            .collect();
        let total_bytes: usize = event.emitted_proofs.iter().map(|token| token.len()).sum();
        // `proof_emitted` keeps the primary digest for single-credential
        // backward compatibility; the full set and totals serve the
        // analyzer (review issue 4).
        fields.insert("proof_emitted".to_string(), json!(digests[0]));
        fields.insert("proof_digests".to_string(), json!(digests));
        fields.insert(
            "proof_emitted_count".to_string(),
            json!(event.emitted_proofs.len()),
        );
        fields.insert("proof_bytes".to_string(), json!(total_bytes));
    }
    if let Some(reason) = event.proof_omitted_reason {
        fields.insert("proof_omitted".to_string(), json!(reason));
    }
    if let Some((start, end)) = event.changed_span {
        fields.insert(
            "changed_span".to_string(),
            json!({"start": start, "end": end}),
        );
    }
    if event.truncated {
        fields.insert("truncated".to_string(), json!(true));
    }
    if event.continuation {
        fields.insert("continuation".to_string(), json!(true));
    }
    fields.insert("resp_bytes".to_string(), json!(event.response_bytes));
    if !event.risks.is_empty() {
        fields.insert("risks".to_string(), json!(event.risks));
    }
    if let Some(steps) = event.step_count {
        fields.insert("steps".to_string(), json!(steps));
    }
    if let Some(wire_bytes) = event.wire_bytes {
        fields.insert("wire_bytes".to_string(), json!(wire_bytes));
    }
    if let Some(mode) = event.content_mode {
        fields.insert("content".to_string(), json!(mode));
    }
    if let Some(status) = event.batch_status {
        fields.insert("status".to_string(), json!(status));
    }
    if let Some(write_steps) = event.write_steps {
        fields.insert("write_steps".to_string(), json!(write_steps));
    }
    record("call", fields);
}

fn record(kind: &str, fields: Map<String, Value>) {
    if CLOSED.load(Ordering::Relaxed) {
        return;
    }
    let mut guard = match log_slot().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let Some(log) = guard.as_mut() else {
        CLOSED.store(true, Ordering::Relaxed);
        return;
    };
    match log.write_event(kind, fields) {
        Ok(true) => {}
        // The byte cap and any I/O failure close the channel permanently
        // and silently; a lost event is never an error (ADR-0067).
        Ok(false) | Err(_) => {
            *guard = None;
            CLOSED.store(true, Ordering::Relaxed);
        }
    }
}

/// Flush on clean process exit; never fails the caller.
pub fn shutdown() {
    if CLOSED.load(Ordering::Relaxed) {
        return;
    }
    let mut guard = match log_slot().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(log) = guard.as_mut() {
        log.flush();
    }
}

fn clip(value: &str) -> &str {
    let mut end = value.len().min(64);
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("uni-edit-telemetry-tests")
            .join(format!("{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn parse_activation_accepts_directory_and_bare_forms() {
        assert!(parse_activation("ndjson:/tmp/logs").is_some());
        assert!(parse_activation("ndjson:C:/logs").is_some());
        assert!(parse_activation("ndjson:").is_none());
        assert!(parse_activation("/tmp/logs").is_none());
        assert!(parse_activation("").is_none());
        assert!(parse_activation("json:/tmp").is_none());
        assert!(parse_activation("yes").is_none());
    }

    #[test]
    fn bare_activation_targets_the_platform_state_dir() {
        for value in ["1", "true", "ndjson"] {
            assert_eq!(
                parse_activation(value).expect("bare forms activate"),
                default_state_dir()
            );
        }
    }

    #[test]
    fn default_state_dir_prefers_platform_conventions() {
        use std::ffi::OsString;
        let windows = default_state_dir_from(
            Some(OsString::from("C:/Users/u/AppData/Local")),
            Some(OsString::from("/xdg")),
            Some(OsString::from("/home/u")),
        );
        assert_eq!(
            windows,
            PathBuf::from("C:/Users/u/AppData/Local")
                .join("uni-edit")
                .join("telemetry")
        );
        let linux = default_state_dir_from(
            None,
            Some(OsString::from("/xdg")),
            Some(OsString::from("/home/u")),
        );
        assert_eq!(linux, PathBuf::from("/xdg").join("uni-edit"));
        let fallback = default_state_dir_from(None, None, Some(OsString::from("/home/u")));
        assert_eq!(
            fallback,
            PathBuf::from("/home/u")
                .join(".local")
                .join("state")
                .join("uni-edit")
        );
        let empty_is_ignored =
            default_state_dir_from(Some(OsString::new()), None, Some(OsString::from("/home/u")));
        assert_eq!(empty_is_ignored, fallback);
    }

    #[test]
    fn digest_prefix_is_stable_and_twelve_hex_chars() {
        assert_eq!(digest_prefix("uesp1.abc"), digest_prefix("uesp1.abc"));
        assert_ne!(digest_prefix("uesp1.abc"), digest_prefix("uesp1.abd"));
        let digest = digest_prefix("token");
        assert_eq!(digest.len(), 12);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn open_writes_enveloped_ndjson() {
        let dir = temp_dir("envelope");
        let mut fields = Map::new();
        fields.insert("tool".to_string(), json!("uni_edit_read"));
        {
            let mut log = TelemetryLog::open(&dir).expect("open");
            assert!(log.path.to_string_lossy().contains("mcp-"));
            assert!(log.write_event("call", fields.clone()).expect("write"));
            assert!(log.write_event("call", fields.clone()).expect("write"));
            log.flush();
        }
        let text = std::fs::read_to_string(
            std::fs::read_dir(&dir)
                .expect("dir")
                .flatten()
                .next()
                .expect("file")
                .path(),
        )
        .expect("read");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        for (index, line) in lines.iter().enumerate() {
            let event: Value = serde_json::from_str(line).expect("ndjson");
            assert_eq!(event["v"], 1);
            assert_eq!(event["ev"], "call");
            assert_eq!(event["seq"], index + 1);
            assert_eq!(event["tool"], "uni_edit_read");
            assert!(event["ts"].as_u64().is_some());
            assert!(event["pid"].as_u64().is_some());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cap_closes_the_log_without_error() {
        let dir = temp_dir("cap");
        let mut log = TelemetryLog::open(&dir).expect("open");
        log.bytes_written = MAX_LOG_BYTES;
        assert!(!log.write_event("call", Map::new()).expect("capped write"));
        assert_eq!(log.bytes_written(), MAX_LOG_BYTES);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_failure_is_an_error_not_a_panic() {
        // A file used as the directory cannot be created into.
        let parent = std::env::temp_dir().join("uni-edit-telemetry-tests");
        std::fs::create_dir_all(&parent).expect("parent");
        let blocker = parent.join(format!("blocker-{}", std::process::id()));
        std::fs::write(&blocker, b"x").expect("blocker");
        assert!(TelemetryLog::open(&blocker).is_err());
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn clip_stays_on_char_boundaries() {
        assert_eq!(clip("short"), "short");
        let long = "x".repeat(80);
        assert_eq!(clip(&long).len(), 64);
        let multi = "配".repeat(33);
        let clipped = clip(&multi);
        assert!(clipped.len() < 100);
        assert!(clipped.is_char_boundary(clipped.len()));
    }

    #[test]
    fn credential_modes_render() {
        assert_eq!(Credential::None.as_str(), "none");
        assert_eq!(Credential::SuccessorProof.as_str(), "successor_proof");
    }
}
