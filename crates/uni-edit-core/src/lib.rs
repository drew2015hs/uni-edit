// Native uni-edit product library.
//
// The binary owns command-line parsing and rendering. Reusable product logic,
// external-process boundaries, and mutation state machines live here.

pub mod apply_spec;
pub mod batch;
pub mod batch_publication;
pub mod candidate;
pub mod candidate_token;
pub mod config;
pub mod creation;
pub mod doctor;
pub mod explain;
pub mod fs_safety;
pub mod git;
pub mod help;
pub mod hook;
pub mod jsonu;
pub mod match_report;
pub mod narrowing;
pub mod onboarding;
pub mod patch_resolver;
pub mod process;
pub mod profile;
pub mod publication;
pub mod quick_replace;
pub mod read;
pub mod selection_token;
pub mod semantic_diff;
pub mod structured_edit;
pub mod successor_proof;
pub mod telemetry;
pub mod transactional_apply;
pub mod unified_diff;
pub mod verify;
pub mod verify_changed;

use serde_json::Value;

#[derive(Debug)]
pub struct UniEditError {
    pub code: String,
    pub message: String,
    pub details: Vec<(String, Value)>,
}

impl UniEditError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            details: Vec::new(),
        }
    }

    pub fn with_details(
        code: &str,
        message: impl Into<String>,
        details: Vec<(String, Value)>,
    ) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            details,
        }
    }
}

pub type UeResult<T> = Result<T, UniEditError>;

/// Measures the final output shape of a candidate read payload as
/// `(bytes, estimated tokens)`. The typed MCP surface supplies one so that
/// `max_bytes` / `max_tokens` bound what it actually returns (ADR-0074);
/// the CLI leaves it unset and meters its compact `--agent` JSON line.
pub type ReadMeter = std::sync::Arc<
    dyn Fn(&serde_json::Map<String, serde_json::Value>, &profile::FileProfile) -> (usize, usize)
        + Send
        + Sync,
>;

#[derive(Default, Clone)]
pub struct ReadArgs {
    pub file: Option<String>,
    pub config: Option<String>,
    pub lines: Option<String>,
    pub find: Option<String>,
    pub continuation: Option<String>,
    pub context: Option<i64>,
    pub occurrence: Option<i64>,
    pub max_bytes: Option<i64>,
    pub max_tokens: Option<i64>,
    /// Exact find-side narrowing (E7.1). Ignored when `find` is absent.
    pub narrowing: crate::narrowing::FindNarrowing,
    pub agent: bool,
    pub json: bool,
    /// Output-shape meter for budgeted `agent` reads; `None` meters the
    /// compact agent JSON line.
    pub meter: Option<ReadMeter>,
    /// Upper bound applied to this read's byte limit, including the limit
    /// embedded in a continuation token (ADR-0074).
    pub max_bytes_ceiling: Option<i64>,
}
