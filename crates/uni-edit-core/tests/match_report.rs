//! Match-location context on replace-shaped errors (A80/P2): ambiguity and
//! miss errors from the structured replace, quick replace, and transactional
//! apply paths carry the same bounded locations, revision, and whitespace
//! hints that read --find already reports.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};
use uni_edit_rs::transactional_apply::{self, TxEdit};
use uni_edit_rs::{UniEditError, profile, quick_replace, structured_edit, verify};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(label: &str, config: &str) -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-match-report-{label}-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join(".uni-edit.toml"), config).unwrap();
        Self { path }
    }

    fn write(&self, relative: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(relative);
        fs::write(&path, raw).unwrap();
        path
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

const UTF8_CONFIG: &str =
    "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n";

const GBK_CONFIG: &str = "[defaults]\nencoding = \"gbk\"\nnewline = \"preserve\"\nmanaged = true\n";

const QUICK_CONFIG: &str = "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n";

fn detail<'a>(error: &'a UniEditError, key: &str) -> Option<&'a Value> {
    error
        .details
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn one_edit(edit: Value) -> Vec<Map<String, Value>> {
    vec![edit.as_object().expect("edit object").clone()]
}

const MIXED_CONTENT: &str = "alpha data\r\n中文 data 行\r\nbeta data\r\n";

#[test]
fn structured_replace_ambiguity_reports_locations_and_previews() {
    let workspace = Workspace::new("utf8", UTF8_CONFIG);
    let target = workspace.write("a.txt", MIXED_CONTENT.as_bytes());
    let loaded = profile::load_file(&target, None).unwrap();
    let before = fs::read(&target).unwrap();

    let error = structured_edit::prepare_structured_apply_text(
        &loaded,
        &one_edit(json!({"type": "replace", "old": "data", "new": "DATA"})),
    )
    .unwrap_err();
    assert_eq!(error.code, "ambiguous_match");
    assert_eq!(detail(&error, "matches"), Some(&json!(3)));
    assert_eq!(
        detail(&error, "revision"),
        Some(&json!(loaded.profile.sha256))
    );
    let locations = detail(&error, "locations").unwrap().as_array().unwrap();
    assert_eq!(locations.len(), 3);
    let lines: Vec<i64> = locations
        .iter()
        .map(|location| location["line"].as_i64().unwrap())
        .collect();
    assert_eq!(lines, vec![1, 2, 3]);
    for location in locations {
        let preview = location["preview"].as_str().unwrap();
        assert!(
            !preview.contains('\n') && !preview.contains('\r'),
            "preview must stay on one line: {preview:?}"
        );
    }
    assert!(detail(&error, "locations_truncated").is_none());
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[test]
fn gbk_replace_ambiguity_reports_the_same_lines_without_panic() {
    let workspace = Workspace::new("gbk", GBK_CONFIG);
    let raw = verify::encode_text(MIXED_CONTENT, "gbk", "none").unwrap();
    let target = workspace.write("g.txt", &raw);
    let loaded = profile::load_file(&target, None).unwrap();
    assert_eq!(loaded.profile.encoding, "gbk");

    let error = structured_edit::prepare_structured_apply_text(
        &loaded,
        &one_edit(json!({"type": "replace", "old": "data", "new": "DATA"})),
    )
    .unwrap_err();
    assert_eq!(error.code, "ambiguous_match");
    let locations = detail(&error, "locations").unwrap().as_array().unwrap();
    let lines: Vec<i64> = locations
        .iter()
        .map(|location| location["line"].as_i64().unwrap())
        .collect();
    assert_eq!(lines, vec![1, 2, 3]);
    for location in locations {
        let preview = location["preview"].as_str().unwrap();
        assert!(!preview.contains('\n') && !preview.contains('\r'));
    }
}

#[test]
fn replace_miss_reports_searched_bytes_and_whitespace_hint() {
    let workspace = Workspace::new("miss", UTF8_CONFIG);
    let target = workspace.write("m.txt", b"alpha\nbeta\n");
    let loaded = profile::load_file(&target, None).unwrap();

    let error = structured_edit::prepare_structured_apply_text(
        &loaded,
        &one_edit(json!({"type": "replace", "old": "alpha ", "new": "x"})),
    )
    .unwrap_err();
    assert_eq!(error.code, "target_not_found");
    assert_eq!(
        detail(&error, "revision"),
        Some(&json!(loaded.profile.sha256))
    );
    assert_eq!(detail(&error, "searched_bytes"), Some(&json!(11)));
    assert_eq!(
        detail(&error, "hint"),
        Some(&json!(
            "old text has leading/trailing whitespace; check indentation"
        ))
    );

    // Without surrounding whitespace the hint stays absent.
    let error = structured_edit::prepare_structured_apply_text(
        &loaded,
        &one_edit(json!({"type": "replace", "old": "gamma", "new": "x"})),
    )
    .unwrap_err();
    assert_eq!(error.code, "target_not_found");
    assert!(detail(&error, "hint").is_none());
}

#[test]
fn quick_replace_ambiguity_and_miss_carry_the_same_context() {
    let workspace = Workspace::new("quick", QUICK_CONFIG);
    let target = workspace.write("v.txt", b"aa aa\n");
    let loaded = profile::load_file(&target, None).unwrap();
    let revision = loaded.profile.sha256.clone();

    let error = quick_replace::publish_quick_replace(loaded, "aa", "bb", None).unwrap_err();
    assert_eq!(error.code, "ambiguous_match");
    assert_eq!(detail(&error, "matches"), Some(&json!(2)));
    assert_eq!(detail(&error, "revision"), Some(&json!(revision)));
    let locations = detail(&error, "locations").unwrap().as_array().unwrap();
    assert_eq!(locations.len(), 2);
    assert_eq!(locations[0]["line"], json!(1));
    assert_eq!(locations[0]["column"], json!(1));
    assert_eq!(locations[1]["line"], json!(1));
    assert_eq!(locations[1]["column"], json!(4));

    let loaded = profile::load_file(&target, None).unwrap();
    let error = quick_replace::publish_quick_replace(loaded, "missing ", "x", None).unwrap_err();
    assert_eq!(error.code, "target_not_found");
    assert_eq!(detail(&error, "searched_bytes"), Some(&json!(6)));
    assert_eq!(
        detail(&error, "hint"),
        Some(&json!(
            "old text has leading/trailing whitespace; check indentation"
        ))
    );
}

#[test]
fn transactional_apply_ambiguity_carries_locations_too() {
    let workspace = Workspace::new("tx", UTF8_CONFIG);
    let target = workspace.write("t.txt", b"x\ntarget\ny\ntarget\nz\n");
    let loaded = profile::load_file(&target, None).unwrap();
    let revision = loaded.profile.sha256.clone();

    let error = transactional_apply::prepare_transactional_candidate(
        loaded,
        None,
        &[TxEdit::UniqueReplace {
            old: "target".to_string(),
            new: "TARGET".to_string(),
            occurrence: None,
        }],
        Some(&revision),
    )
    .map(|_| ())
    .unwrap_err();
    assert_eq!(error.code, "ambiguous_match");
    assert_eq!(detail(&error, "matches"), Some(&json!(2)));
    assert_eq!(detail(&error, "revision"), Some(&json!(revision)));
    let locations = detail(&error, "locations").unwrap().as_array().unwrap();
    assert_eq!(locations.len(), 2);
    let lines: Vec<i64> = locations
        .iter()
        .map(|location| location["line"].as_i64().unwrap())
        .collect();
    assert_eq!(lines, vec![2, 4]);
    assert_eq!(fs::read(&target).unwrap(), b"x\ntarget\ny\ntarget\nz\n");
}
