use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use uni_edit_rs::{explain, verify};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-verify-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    fn write(&self, relative: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, raw).unwrap();
        path
    }

    fn config(&self, encoding: &str, newline: &str) {
        self.write(
            ".uni-edit.toml",
            format!(
                "[defaults]\nencoding = \"{encoding}\"\nnewline = \"{newline}\"\nmanaged = true\n"
            )
            .as_bytes(),
        );
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

fn issues(payload: &serde_json::Map<String, Value>) -> Vec<String> {
    payload["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn verify_reports_required_mixed_newlines() {
    let workspace = Workspace::new();
    workspace.config("utf-8", "lf");
    let path = workspace.write("mixed.txt", b"first\r\nsecond\n");

    let payload = verify::verify_file(&path, None).unwrap();
    assert_eq!(payload["ok"], Value::Bool(false));
    assert_eq!(
        issues(&payload),
        vec!["required newline lf, got mixed (dominant crlf)"]
    );
}

#[test]
fn verify_reports_unsafe_controls_once() {
    let workspace = Workspace::new();
    workspace.config("utf-8", "preserve");
    let path = workspace.write("unsafe.txt", b"a\x01\n");

    let payload = verify::verify_file(&path, None).unwrap();
    assert_eq!(
        issues(&payload),
        vec!["file contains binary or unsafe control characters"]
    );
}

#[test]
fn verify_utf8_sig_requires_and_roundtrips_the_bom() {
    let workspace = Workspace::new();
    workspace.config("utf-8-sig", "preserve");
    let path = workspace.write("missing-bom.txt", b"plain\n");

    let payload = verify::verify_file(&path, None).unwrap();
    assert_eq!(
        issues(&payload),
        vec![
            "decode/encode roundtrip changed bytes",
            "expected BOM utf-8, got none",
        ]
    );
}

#[test]
fn explain_recommends_an_explicit_utf8_rule_for_ascii_auto() {
    let workspace = Workspace::new();
    workspace.config("auto", "preserve");
    let path = workspace.write("plain.txt", b"plain ascii\n");

    let payload = explain::explain_file(&path, None).unwrap();
    let recommendations = payload["recommendations"].as_array().unwrap();
    assert_eq!(recommendations[0]["code"], "ascii_unicode_upgrade");
    assert!(
        recommendations[0]["action"]
            .as_str()
            .unwrap()
            .contains("encoding = \"utf-8\"")
    );
}

#[test]
fn explain_a_missing_managed_path_without_reading_bytes() {
    let workspace = Workspace::new();
    workspace.config("utf-8", "preserve");
    let path = workspace.path.join("future.txt");

    let payload = explain::explain_file(Path::new(&path), None).unwrap();
    assert_eq!(payload["exists"], Value::Bool(false));
    assert_eq!(payload["state"], "managed");
    assert_eq!(payload["profile"], Value::Null);
    assert_eq!(payload["verification_ok"], Value::Null);
}
