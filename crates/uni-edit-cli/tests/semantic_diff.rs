use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use uni_edit_rs::process::RealProcessRunner;
use uni_edit_rs::semantic_diff;

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct GitWorkspace {
    path: PathBuf,
}

impl GitWorkspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-semantic-diff-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        let workspace = Self { path };
        workspace.git(&["init", "--quiet"]);
        workspace.git(&["config", "core.autocrlf", "false"]);
        workspace
    }

    fn write(&self, relative: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, raw).unwrap();
        path
    }

    fn git(&self, args: &[&str]) -> Vec<u8> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn commit_all(&self) {
        self.git(&["add", "--all"]);
        self.git(&[
            "-c",
            "user.name=Uni Edit Tests",
            "-c",
            "user.email=tests@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ]);
    }

    fn managed_config(&self, encoding: &str) {
        self.write(
            ".uni-edit.toml",
            format!(
                "[defaults]\nmanaged = true\nencoding = \"{encoding}\"\nnewline = \"preserve\"\n"
            )
            .as_bytes(),
        );
    }
}

impl Drop for GitWorkspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

fn diff(workspace: &GitWorkspace, relative: &str, limit: i64) -> serde_json::Map<String, Value> {
    semantic_diff::semantic_diff(
        &workspace.path.join(relative),
        None,
        limit,
        &RealProcessRunner,
    )
    .unwrap()
}

fn gbk(text: &str) -> Vec<u8> {
    let (raw, _, had_errors) = encoding_rs::GBK.encode(text);
    assert!(!had_errors);
    raw.into_owned()
}

#[test]
fn legacy_text_diff_and_newline_only_change_match_the_decoded_contract() {
    let workspace = GitWorkspace::new();
    workspace.write(
        ".uni-edit.toml",
        b"[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = false\n\n[[rules]]\nglob = \"legacy.txt\"\nencoding = \"gbk\"\nnewline = \"preserve\"\nmanaged = true\n",
    );
    let path = workspace.write("legacy.txt", &gbk("旧内容\r\n"));
    workspace.commit_all();

    fs::write(&path, gbk("新内容\r\n")).unwrap();
    let changed = diff(&workspace, "legacy.txt", 120);
    assert_eq!(changed["changed"], true);
    assert_eq!(changed["semantic_changed"], true);
    assert_eq!(changed["baseline_source"], "HEAD");
    assert!(changed["diff"].as_str().unwrap().contains("-旧内容"));
    assert!(changed["diff"].as_str().unwrap().contains("+新内容"));
    assert!(!changed["diff"].as_str().unwrap().contains('\u{fffd}'));

    fs::write(path, gbk("旧内容\n")).unwrap();
    let newline_only = diff(&workspace, "legacy.txt", 120);
    assert_eq!(newline_only["changed"], true);
    assert_eq!(newline_only["semantic_changed"], false);
    assert_eq!(newline_only["diff"], "");
    let newline_change = newline_only["profile_changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|change| change["field"] == "newline")
        .unwrap();
    assert_eq!(newline_change["before"], "crlf");
    assert_eq!(newline_change["after"], "lf");
}

#[test]
fn a_tracked_file_in_a_subdirectory_is_compared_with_its_baseline() {
    let workspace = GitWorkspace::new();
    workspace.managed_config("utf-8");
    let path = workspace.write("src/nested/module.txt", b"alpha\nbeta\n");
    workspace.commit_all();

    fs::write(&path, b"alpha\nBETA\n").unwrap();
    let changed = diff(&workspace, "src/nested/module.txt", 120);
    assert_eq!(changed["baseline_source"], "HEAD");
    assert_eq!(changed["relative_path"], "src/nested/module.txt");
    assert_eq!(changed["baseline_path"], "src/nested/module.txt");
    assert_eq!(changed["profile_changes"], serde_json::json!([]));
    assert_eq!(
        changed["diff"],
        "--- a/src/nested/module.txt\n+++ b/src/nested/module.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+BETA"
    );
}

#[test]
fn untracked_index_and_staged_rename_baselines_report_true_sources() {
    let untracked = GitWorkspace::new();
    untracked.managed_config("utf-8");
    untracked.write("new.txt", b"alpha\n");
    let result = diff(&untracked, "new.txt", 120);
    assert_eq!(result["baseline_source"], "untracked");
    assert_eq!(result["baseline_path"], Value::Null);
    assert_eq!(result["baseline_revision"], Value::Null);
    assert_eq!(result["profile_changes"][0]["field"], "existence");
    assert!(
        result["diff"]
            .as_str()
            .unwrap()
            .starts_with("--- /dev/null\n")
    );

    let staged = GitWorkspace::new();
    staged.managed_config("utf-8");
    staged.commit_all();
    let staged_path = staged.write("new.txt", b"before\n");
    staged.git(&["add", "--", "new.txt"]);
    fs::write(staged_path, b"after\n").unwrap();
    let result = diff(&staged, "new.txt", 120);
    assert_eq!(result["baseline_source"], "index");
    assert_eq!(result["baseline_path"], "new.txt");
    assert!(result["diff"].as_str().unwrap().contains("-before\n+after"));

    let renamed = GitWorkspace::new();
    renamed.managed_config("utf-8");
    let original = ("stable line\n".repeat(20)) + "before\n";
    renamed.write("old.txt", original.as_bytes());
    renamed.commit_all();
    renamed.git(&["mv", "old.txt", "new.txt"]);
    let updated = ("stable line\n".repeat(20)) + "after\n";
    fs::write(renamed.path.join("new.txt"), updated.as_bytes()).unwrap();
    renamed.git(&["add", "--all"]);
    let result = diff(&renamed, "new.txt", 120);
    assert_eq!(result["baseline_source"], "HEAD");
    assert_eq!(result["baseline_path"], "old.txt");
    assert!(
        result["diff"]
            .as_str()
            .unwrap()
            .starts_with("--- a/old.txt\n+++ b/new.txt")
    );
}

#[test]
fn git_filters_materialize_the_baseline_with_worktree_newlines() {
    let workspace = GitWorkspace::new();
    workspace.managed_config("utf-8");
    workspace.write(".gitattributes", b"*.txt text eol=crlf\n");
    let path = workspace.write("sample.txt", b"before\r\n");
    workspace.commit_all();
    assert_eq!(workspace.git(&["show", "HEAD:sample.txt"]), b"before\n");

    fs::write(path, b"after\r\n").unwrap();
    let result = diff(&workspace, "sample.txt", 120);
    assert_eq!(result["before_profile"]["newline"], "crlf");
    assert_eq!(result["profile"]["newline"], "crlf");
    assert_eq!(result["profile_changes"], Value::Array(Vec::new()));
}

#[test]
fn cli_help_agent_json_plain_and_argument_errors_are_stable() {
    let help = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["diff", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert_eq!(help.stdout, uni_edit_rs::help::DIFF.as_bytes());

    let workspace = GitWorkspace::new();
    workspace.managed_config("utf-8");
    let path = workspace.write("sample.txt", b"before\n");
    workspace.commit_all();
    fs::write(&path, b"after\n").unwrap();

    let agent = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["diff"])
        .arg(&path)
        .args(["--max-diff-lines", "4", "--agent"])
        .output()
        .unwrap();
    assert!(agent.status.success());
    let payload: Value = serde_json::from_slice(&agent.stdout).unwrap();
    assert_eq!(payload["baseline"], "HEAD");
    assert_eq!(payload["diff_lines"], 5);
    assert_eq!(payload["truncated"], true);
    assert!(payload.get("profile").is_none());

    let detailed = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["diff"])
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    assert!(detailed.status.success());
    let payload: Value = serde_json::from_slice(&detailed.stdout).unwrap();
    assert_eq!(payload["baseline_source"], "HEAD");
    assert!(payload.get("before_profile").is_some());

    let plain = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["diff"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(plain.status.success());
    let plain = String::from_utf8(plain.stdout).unwrap();
    assert!(plain.starts_with("baseline: HEAD\nchanged: True\nrevision: "));
    assert!(plain.contains("\n--- a/sample.txt\n+++ b/sample.txt\n"));

    let invalid = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["diff"])
        .arg(&path)
        .args(["--max-diff-lines", "0", "--agent"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    let payload: Value = serde_json::from_slice(&invalid.stderr).unwrap();
    assert_eq!(payload["error"], "invalid_arguments");
    assert_eq!(payload["message"], "--max-diff-lines must be positive");
}

#[test]
fn unsafe_or_ambiguous_decoding_is_rejected_before_git_diffing() {
    let unsafe_workspace = GitWorkspace::new();
    unsafe_workspace.managed_config("utf-8");
    unsafe_workspace.write("unsafe.txt", b"a\x01\n");
    let error = semantic_diff::semantic_diff(
        &unsafe_workspace.path.join("unsafe.txt"),
        None,
        120,
        &RealProcessRunner,
    )
    .unwrap_err();
    assert_eq!(error.code, "unsafe_content");

    let ambiguous = GitWorkspace::new();
    ambiguous.managed_config("auto");
    ambiguous.write("ambiguous.txt", "héllo\n".as_bytes());
    let error = semantic_diff::semantic_diff(
        &ambiguous.path.join("ambiguous.txt"),
        None,
        120,
        &RealProcessRunner,
    )
    .unwrap_err();
    assert_eq!(error.code, "ambiguous_encoding");
}
