use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use uni_edit_rs::{help, profile};

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-preview-cli-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join(".uni-edit.toml"),
            b"[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        Self { path }
    }

    fn write(&self, relative: &str, raw: &[u8]) -> PathBuf {
        let path = self.path.join(relative);
        fs::write(&path, raw).unwrap();
        path
    }

    fn revision(&self, relative: &str) -> String {
        profile::load_file(&self.path.join(relative), None)
            .unwrap()
            .profile
            .sha256
    }

    fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"));
        command.current_dir(&self.path).args(args);
        if stdin.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(stdin) = stdin {
            write_stdin_tolerating_early_exit(&mut child, stdin);
        }
        child.wait_with_output().unwrap()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

fn write_stdin_tolerating_early_exit(child: &mut std::process::Child, bytes: &[u8]) {
    if let Err(error) = child.stdin.take().unwrap().write_all(bytes) {
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe,
            "writing the child's stdin failed: {error}"
        );
    }
}

fn stdout_json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn apply_and_preview_help_match_the_reference_surface() {
    for (command, expected) in [("apply", help::APPLY), ("preview", help::PREVIEW)] {
        let output = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
            .args([command, "--help"])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn preview_and_apply_dry_run_share_the_exact_agent_candidate_without_writing() {
    let workspace = Workspace::new();
    let target = workspace.write("a.txt", b"alpha\nbeta\ngamma\n");
    let before = fs::read(&target).unwrap();
    let spec = serde_json::to_vec(&json!({
        "file": "a.txt",
        "expect_hash": workspace.revision("a.txt"),
        "edits": [{"old": "beta", "new": "BETA"}]
    }))
    .unwrap();

    let preview = stdout_json(&workspace.run(&["preview", "-", "--agent"], Some(&spec)));
    let dry_run = stdout_json(&workspace.run(&["apply", "-", "--dry-run", "--agent"], Some(&spec)));
    assert_eq!(preview, dry_run);
    assert_eq!(preview["ok"], true);
    assert_eq!(preview["preview"], true);
    assert_eq!(preview["changed"], true);
    assert_eq!(preview["matches"], 1);
    assert_eq!(preview["diff_lines"], 7);
    assert!(preview["diff"].as_str().unwrap().contains("+BETA"));
    assert_eq!(fs::read(target).unwrap(), before);
}

#[test]
fn detailed_and_plain_preview_render_the_same_bounded_diff() {
    let workspace = Workspace::new();
    workspace.write("a.txt", b"before-0\nbefore-1\nbefore-2\nbefore-3\n");
    let spec = json!({
        "file": "a.txt",
        "expect_hash": workspace.revision("a.txt"),
        "edits": [{
            "old": "before-0\nbefore-1\nbefore-2\nbefore-3\n",
            "new": "after-0\nafter-1\nafter-2\nafter-3\n"
        }]
    });
    workspace.write(
        "edit.json",
        serde_json::to_string(&spec).unwrap().as_bytes(),
    );

    let detailed = stdout_json(&workspace.run(
        &["preview", "edit.json", "--max-diff-lines", "4", "--json"],
        None,
    ));
    assert_eq!(detailed["shown_diff_lines"], 4);
    assert_eq!(detailed["truncated"], true);
    assert!(detailed.get("before_profile").is_some());
    assert!(detailed.get("profile").is_some());

    let plain = workspace.run(&["preview", "edit.json", "--max-diff-lines=4"], None);
    assert!(plain.status.success());
    let plain = String::from_utf8(plain.stdout).unwrap();
    assert!(plain.starts_with("preview: true (no bytes written)\nchanged: True\n"));
    assert!(plain.contains("diff truncated: showing 4 of"));
    assert_eq!(
        fs::read(workspace.path.join("a.txt")).unwrap(),
        b"before-0\nbefore-1\nbefore-2\nbefore-3\n"
    );
}

#[test]
fn batch_agent_preview_reports_each_preflighted_candidate() {
    let workspace = Workspace::new();
    let first = workspace.write("first.txt", b"first before\n");
    let second = workspace.write("second.txt", b"second before\n");
    let spec = serde_json::to_vec(&json!({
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
                "edits": [{"old": "before", "new": "after"}]
            }
        ]
    }))
    .unwrap();

    let payload = stdout_json(&workspace.run(&["preview", "-", "--agent"], Some(&spec)));
    assert_eq!(payload["batch"], true);
    assert_eq!(payload["status"], "preflighted");
    assert_eq!(payload["preview"], true);
    assert_eq!(payload["atomic_visibility"], "per_file_only");
    assert_eq!(payload["count"], 2);
    assert_eq!(payload["changed"], 2);
    assert_eq!(payload["files"][0]["path"], "first.txt");
    assert_eq!(payload["files"][1]["status"], "preflighted");
    assert_eq!(fs::read(first).unwrap(), b"first before\n");
    assert_eq!(fs::read(second).unwrap(), b"second before\n");
}

#[test]
fn argument_and_stdin_failures_are_structured_and_leave_files_untouched() {
    let workspace = Workspace::new();
    let target = workspace.write("a.txt", b"before\n");

    let conflict = workspace.run(&["preview", "-", "--json", "--agent"], Some(b"{}"));
    assert!(!conflict.status.success());
    let error: Value = serde_json::from_slice(&conflict.stderr).unwrap();
    assert_eq!(error["error"], "invalid_arguments");

    let invalid_utf8 = workspace.run(&["preview", "-", "--agent"], Some(b"{\xff}"));
    assert!(!invalid_utf8.status.success());
    let error: Value = serde_json::from_slice(&invalid_utf8.stderr).unwrap();
    assert_eq!(error["error"], "invalid_spec");

    let non_positive = workspace.run(
        &["preview", "-", "--max-diff-lines", "0", "--agent"],
        Some(b"{}"),
    );
    assert!(!non_positive.status.success());
    let error: Value = serde_json::from_slice(&non_positive.stderr).unwrap();
    assert_eq!(error["error"], "invalid_arguments");
    assert_eq!(fs::read(target).unwrap(), b"before\n");
}
