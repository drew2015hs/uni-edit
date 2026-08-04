use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use uni_edit_rs::{candidate, profile};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(config: &str) -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-candidate-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join(".uni-edit.toml"), config).unwrap();
        Self { path }
    }

    fn write(&self, name: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, raw).unwrap();
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

const UTF8_CONFIG: &str =
    "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n";

#[test]
fn prepared_preview_is_derived_from_owned_candidate_bytes() {
    let workspace = Workspace::new(UTF8_CONFIG);
    let path = workspace.write("sample.txt", b"alpha\nbeta\n");
    let loaded = profile::load_file(&path, None).unwrap();
    let original_revision = loaded.profile.sha256.clone();

    let prepared = candidate::prepare_text_candidate(
        loaded,
        "alpha\nBETA\n".to_string(),
        1,
        1,
        "beta".to_string(),
    )
    .unwrap();
    let candidate_revision = prepared.candidate.profile.sha256.clone();
    assert_eq!(prepared.output_bytes, b"alpha\nBETA\n");
    assert!(prepared.changed());

    fs::write(&path, b"external\n").unwrap();
    let payload = prepared.preview_payload(120).unwrap();
    assert_eq!(payload["before_sha256"], original_revision);
    assert_eq!(payload["after_sha256"], candidate_revision);
    assert_eq!(payload["match_count"], 1);
    assert_eq!(payload["semantic_changed"], true);
    assert!(payload["diff"].as_str().unwrap().contains("+BETA"));
    assert_eq!(fs::read(path).unwrap(), b"external\n");
}

#[test]
fn candidate_encoding_preserves_legacy_bytes_and_rejects_unencodable_text() {
    let workspace = Workspace::new(
        "[defaults]\nencoding = \"gbk\"\nnewline = \"require-crlf\"\nmanaged = true\n",
    );
    let raw = uni_edit_rs::verify::encode_text("修改前\r\n", "gbk", "none").unwrap();
    let path = workspace.write("legacy.txt", &raw);

    let loaded = profile::load_file(&path, None).unwrap();
    let prepared = candidate::prepare_text_candidate(
        loaded,
        "修改后\r\n".to_string(),
        1,
        1,
        "修改前".to_string(),
    )
    .unwrap();
    assert_eq!(
        prepared.output_bytes,
        uni_edit_rs::verify::encode_text("修改后\r\n", "gbk", "none").unwrap()
    );

    let loaded = profile::load_file(&path, None).unwrap();
    let error =
        candidate::prepare_text_candidate(loaded, "😀\r\n".to_string(), 1, 1, "修改前".to_string())
            .err()
            .unwrap();
    assert_eq!(error.code, "encode_failed");
}

#[test]
fn unsafe_candidate_and_hard_link_metadata_fail_before_any_write() {
    let workspace = Workspace::new(UTF8_CONFIG);
    let path = workspace.write("sample.txt", b"alpha\n");
    let loaded = profile::load_file(&path, None).unwrap();
    let error =
        candidate::prepare_text_candidate(loaded, "alpha\0\n".to_string(), 1, 1, String::new())
            .err()
            .unwrap();
    assert_eq!(error.code, "candidate_verification_failed");
    assert_eq!(fs::read(&path).unwrap(), b"alpha\n");

    #[cfg(any(unix, windows))]
    {
        let alias = workspace.path.join("alias.txt");
        fs::hard_link(&path, &alias).unwrap();
        let loaded = profile::load_file(&path, None).unwrap();
        let error = candidate::prepare_text_candidate(
            loaded,
            "beta\n".to_string(),
            1,
            1,
            "alpha".to_string(),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "unsupported_metadata");
        assert_eq!(fs::read(alias).unwrap(), b"alpha\n");
    }
}

#[test]
fn hash_gate_cannot_be_disabled_for_managed_paths() {
    let workspace = Workspace::new(UTF8_CONFIG);
    let path = workspace.write("sample.txt", b"alpha\n");
    let loaded = profile::load_file(&path, None).unwrap();

    let error = candidate::check_expected_hash(&loaded, None, false).unwrap_err();
    assert_eq!(error.code, "hash_required");
    assert!(error.message.contains("cannot be disabled"));

    let stale = json!("0".repeat(64));
    let error = candidate::check_expected_hash(&loaded, Some(&stale), true).unwrap_err();
    assert_eq!(error.code, "hash_mismatch");

    let current = Value::String(loaded.profile.sha256.clone());
    candidate::check_expected_hash(&loaded, Some(&current), true).unwrap();
}
