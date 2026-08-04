use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use uni_edit_rs::apply_spec::{self, PreparedApply};
use uni_edit_rs::{profile, verify};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(config: &str) -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-apply-spec-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join(".uni-edit.toml"), config).unwrap();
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

    fn revision(&self, relative: &str) -> String {
        profile::load_file(&self.path.join(relative), None)
            .unwrap()
            .profile
            .sha256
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
fn legacy_and_v1_specs_prepare_one_candidate_relative_to_their_source() {
    let workspace = Workspace::new(UTF8_CONFIG);
    let target = workspace.write("target.txt", b"alpha\nbeta\n");
    let revision = workspace.revision("target.txt");
    let spec = json!({
        "version": 1,
        "file": "../target.txt",
        "expect_hash": revision,
        "edits": [{"old": "beta", "new": "BETA"}]
    });
    let spec_path = workspace.write(
        "specs/edit.json",
        serde_json::to_string(&spec).unwrap().as_bytes(),
    );

    let prepared = apply_spec::prepare_spec_file(&spec_path, None, true).unwrap();
    let PreparedApply::Single(prepared) = prepared else {
        panic!("v1 must prepare one candidate")
    };
    assert_eq!(prepared.output_bytes, b"alpha\nBETA\n");
    assert_eq!(prepared.match_count, 1);
    assert_eq!(fs::read(&target).unwrap(), b"alpha\nbeta\n");

    let legacy = json!({
        "file": "target.txt",
        "expect_hash": workspace.revision("target.txt"),
        "edits": [{"type": "insert_after", "anchor": "alpha\n", "text": "middle\n"}]
    });
    let prepared = apply_spec::prepare_spec_text(
        &serde_json::to_string(&legacy).unwrap(),
        None,
        true,
        Some(&workspace.path),
    )
    .unwrap();
    let PreparedApply::Single(prepared) = prepared else {
        panic!("legacy spec must prepare one candidate")
    };
    assert_eq!(prepared.output_bytes, b"alpha\nmiddle\nbeta\n");
    assert_eq!(fs::read(target).unwrap(), b"alpha\nbeta\n");
}

#[test]
fn complete_batch_schema_is_validated_before_the_first_target_is_loaded() {
    let workspace = Workspace::new(UTF8_CONFIG);
    let spec = json!({
        "version": 2,
        "files": [
            {
                "file": "missing.txt",
                "expect_hash": "0".repeat(64),
                "edits": [{"old": "a", "new": "b"}]
            },
            {
                "file": "also-missing.txt",
                "expect_hash": "1".repeat(64),
                "edits": [{"old": "a", "target": "a", "new": "b"}]
            }
        ]
    });

    let error = apply_spec::prepare_spec_text(
        &serde_json::to_string(&spec).unwrap(),
        None,
        true,
        Some(&workspace.path),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "invalid_spec");
    assert!(error.message.starts_with("batch file #2:"));
    assert!(!workspace.path.join("missing.txt").exists());
}

#[test]
fn batch_planner_preflights_mixed_profiles_and_preview_without_writes() {
    let workspace = Workspace::new(
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n\n[[rules]]\nglob = \"legacy.txt\"\nencoding = \"gbk\"\nnewline = \"require-crlf\"\n\n[[rules]]\nglob = \"utf16.txt\"\nencoding = \"utf-16-le\"\nnewline = \"require-crlf\"\n",
    );
    let utf8 = workspace.write("utf8.txt", b"before\n");
    let legacy_raw = verify::encode_text("修改前\r\n", "gbk", "none").unwrap();
    let legacy = workspace.write("legacy.txt", &legacy_raw);
    let utf16_raw = verify::encode_text("before\r\n", "utf-16-le", "utf-16-le").unwrap();
    let utf16 = workspace.write("utf16.txt", &utf16_raw);
    let originals = [
        (utf8.clone(), fs::read(&utf8).unwrap()),
        (legacy.clone(), fs::read(&legacy).unwrap()),
        (utf16.clone(), fs::read(&utf16).unwrap()),
    ];
    let spec = json!({
        "version": 2,
        "files": [
            {
                "file": "utf8.txt",
                "expect_hash": workspace.revision("utf8.txt"),
                "edits": [{"old": "before", "new": "after"}]
            },
            {
                "file": "legacy.txt",
                "expect_hash": workspace.revision("legacy.txt"),
                "edits": [{"old": "修改前", "new": "修改后"}]
            },
            {
                "file": "utf16.txt",
                "expect_hash": workspace.revision("utf16.txt"),
                "edits": [{"old": "before", "new": "after"}]
            }
        ]
    });

    let prepared = apply_spec::prepare_spec_text(
        &serde_json::to_string(&spec).unwrap(),
        None,
        true,
        Some(&workspace.path),
    )
    .unwrap();
    let PreparedApply::Batch(batch) = prepared else {
        panic!("v2 must prepare a batch")
    };
    assert_eq!(batch.candidates.len(), 3);
    assert_eq!(batch.candidates[0].output_bytes, b"after\n");
    assert_eq!(
        batch.candidates[1].output_bytes,
        verify::encode_text("修改后\r\n", "gbk", "none").unwrap()
    );
    assert_eq!(
        batch.candidates[2].output_bytes,
        verify::encode_text("after\r\n", "utf-16-le", "utf-16-le").unwrap()
    );
    let payload = batch.preview_payload(120).unwrap();
    assert_eq!(payload["status"], "preflighted");
    assert_eq!(payload["atomic_visibility"], "per_file_only");
    assert_eq!(payload["changed_count"], 3);
    assert_eq!(payload["files"][1]["relative_path"], "legacy.txt");
    assert!(
        payload["files"][1]["diff"]
            .as_str()
            .unwrap()
            .contains("+修改后")
    );
    for (path, raw) in originals {
        assert_eq!(fs::read(path).unwrap(), raw);
    }
}

#[test]
fn late_stale_or_invalid_candidate_leaves_every_batch_target_unchanged() {
    let workspace = Workspace::new(UTF8_CONFIG);
    let first = workspace.write("first.txt", b"first before\n");
    let second = workspace.write("second.txt", b"second before\n");
    let originals = [fs::read(&first).unwrap(), fs::read(&second).unwrap()];
    let base = json!({
        "version": 2,
        "files": [
            {
                "file": "first.txt",
                "expect_hash": workspace.revision("first.txt"),
                "edits": [{"old": "before", "new": "after"}]
            },
            {
                "file": "second.txt",
                "expect_hash": "0".repeat(64),
                "edits": [{"old": "before", "new": "after"}]
            }
        ]
    });
    let error = apply_spec::prepare_spec_text(
        &serde_json::to_string(&base).unwrap(),
        None,
        true,
        Some(&workspace.path),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "hash_mismatch");
    assert_eq!(fs::read(&first).unwrap(), originals[0]);
    assert_eq!(fs::read(&second).unwrap(), originals[1]);

    let invalid = json!({
        "version": 2,
        "files": [
            {
                "file": "first.txt",
                "expect_hash": workspace.revision("first.txt"),
                "edits": [{"old": "before", "new": "after"}]
            },
            {
                "file": "second.txt",
                "expect_hash": workspace.revision("second.txt"),
                "edits": [{"old": "before", "new": "\0"}]
            }
        ]
    });
    let error = apply_spec::prepare_spec_text(
        &serde_json::to_string(&invalid).unwrap(),
        None,
        true,
        Some(&workspace.path),
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "candidate_verification_failed");
    assert_eq!(fs::read(first).unwrap(), originals[0]);
    assert_eq!(fs::read(second).unwrap(), originals[1]);
}

#[test]
fn batch_rejects_duplicate_config_cross_root_and_hard_link_targets() {
    let first_root = Workspace::new(UTF8_CONFIG);
    let second_root = Workspace::new(UTF8_CONFIG);
    let first = first_root.write("first.txt", b"before\n");
    let second = second_root.write("second.txt", b"before\n");
    let entry = json!({
        "file": first,
        "expect_hash": first_root.revision("first.txt"),
        "edits": [{"old": "before", "new": "after"}]
    });
    let duplicate = json!({"version": 2, "files": [entry.clone(), entry.clone()]});
    let error = apply_spec::prepare_spec_text(
        &serde_json::to_string(&duplicate).unwrap(),
        None,
        true,
        None,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "duplicate_batch_target");

    let cross_root = json!({
        "version": 2,
        "files": [
            entry.clone(),
            {
                "file": second,
                "expect_hash": second_root.revision("second.txt"),
                "edits": [{"old": "before", "new": "after"}]
            }
        ]
    });
    let error = apply_spec::prepare_spec_text(
        &serde_json::to_string(&cross_root).unwrap(),
        None,
        true,
        None,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "batch_cross_root");

    let config_target = first_root.path.join(".uni-edit.toml");
    let config_spec = json!({
        "version": 2,
        "files": [{
            "file": config_target,
            "expect_hash": profile::sha256_hex(&fs::read(first_root.path.join(".uni-edit.toml")).unwrap()),
            "edits": [{"old": "[defaults]", "new": "[default]"}]
        }]
    });
    let error = apply_spec::prepare_spec_text(
        &serde_json::to_string(&config_spec).unwrap(),
        None,
        true,
        None,
    )
    .err()
    .unwrap();
    assert_eq!(error.code, "batch_config_target");

    #[cfg(any(unix, windows))]
    {
        let alias = first_root.path.join("alias.txt");
        fs::hard_link(first_root.path.join("first.txt"), alias).unwrap();
        let hard_link = json!({"version": 2, "files": [entry]});
        let error = apply_spec::prepare_spec_text(
            &serde_json::to_string(&hard_link).unwrap(),
            None,
            true,
            None,
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "unsupported_metadata");
    }
}

#[test]
fn version_hash_and_unknown_field_contracts_are_strict() {
    let workspace = Workspace::new(UTF8_CONFIG);
    workspace.write("target.txt", b"before\n");
    for (spec, code) in [
        (json!([]), "invalid_spec"),
        (json!({"version": true}), "invalid_spec"),
        (
            json!({"file": "target.txt", "edits": [{"old": "before", "new": "after"}], "extra": 1}),
            "invalid_spec",
        ),
        (
            json!({"version": 2, "files": [{"file": "target.txt", "expect_hash": "ABC", "edits": [{"old": "before", "new": "after"}]}]}),
            "invalid_spec",
        ),
    ] {
        let error = apply_spec::prepare_spec_text(
            &serde_json::to_string(&spec).unwrap(),
            None,
            true,
            Some(&workspace.path),
        )
        .err()
        .unwrap();
        assert_eq!(error.code, code);
    }
    assert_eq!(
        fs::read(workspace.path.join("target.txt")).unwrap(),
        b"before\n"
    );
}

#[test]
fn detailed_single_preview_exposes_exact_candidate_contract() {
    let workspace = Workspace::new(UTF8_CONFIG);
    workspace.write("target.txt", b"before\n");
    let revision = workspace.revision("target.txt");
    let spec = json!({
        "file": "target.txt",
        "expect_hash": revision,
        "edits": [{"old": "before", "new": "after"}]
    });
    let prepared = apply_spec::prepare_spec_text(
        &serde_json::to_string(&spec).unwrap(),
        None,
        true,
        Some(&workspace.path),
    )
    .unwrap();
    let PreparedApply::Single(prepared) = prepared else {
        panic!("expected single plan")
    };
    let payload = prepared.preview_payload(3).unwrap();
    assert_eq!(payload["ok"], Value::Bool(true));
    assert_eq!(payload["preview"], Value::Bool(true));
    assert_eq!(payload["before_sha256"], revision);
    assert_eq!(payload["shown_diff_lines"], 3);
    assert_eq!(payload["truncated"], Value::Bool(true));
    assert_eq!(
        fs::read(workspace.path.join("target.txt")).unwrap(),
        b"before\n"
    );
}
