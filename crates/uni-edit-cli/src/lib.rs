//! Library surface of the uni-edit CLI: one presentation layer shared by
//! the `uni-edit-rs` binary and the typed transport (ADR-0056).

pub mod apply_cli;
pub mod create_cli;
pub mod diagnostic_cli;
pub mod diff_cli;
pub mod doctor_cli;
pub mod entry;
pub mod hook_cli;
pub mod init_cli;
pub mod patch_cli;
pub mod replace_cli;

pub use entry::{emit_payload, python_display};

use serde_json::Value;

/// A non-printing command result: whichever presentation the invocation
/// requested, plus its exit code. The typed transport consumes the agent
/// projection; the binary renders and exits.
pub struct CommandOutput {
    pub agent: Option<Value>,
    pub json: Option<Value>,
    pub plain: Option<String>,
    pub exit: u8,
}

impl CommandOutput {
    pub fn agent(payload: Value, exit: u8) -> Self {
        Self {
            agent: Some(payload),
            json: None,
            plain: None,
            exit,
        }
    }

    pub fn json(payload: Value, exit: u8) -> Self {
        Self {
            agent: None,
            json: Some(payload),
            plain: None,
            exit,
        }
    }

    pub fn plain(text: String, exit: u8) -> Self {
        Self {
            agent: None,
            json: None,
            plain: Some(text),
            exit,
        }
    }

    pub fn emit(&self) {
        if let Some(payload) = &self.agent {
            emit_payload(payload, true, false);
        } else if let Some(payload) = &self.json {
            emit_payload(payload, false, true);
        } else if let Some(text) = &self.plain {
            println!("{text}");
        }
    }
}
