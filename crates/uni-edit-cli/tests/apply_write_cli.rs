use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use uni_edit_rs::profile;

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-apply-write-cli-{}-{serial}",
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

fn parse_stdout(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn single_apply_publishes_through_agent_json_and_plain_presentations() {
    for presentation in ["agent", "json", "plain"] {
        let workspace = Workspace::new();
        workspace.write("sample.txt", b"alpha\nbefore\nomega\n");
        let spec = serde_json::to_vec(&json!({
            "version": 1,
            "file": "sample.txt",
            "expect_hash": workspace.revision("sample.txt"),
            "edits": [
                {"old": "before", "new": "after"},
                {"type": "insert_after", "anchor": "after", "text": "!"}
            ]
        }))
        .unwrap();
        let args = match presentation {
            "agent" => vec!["apply", "-", "--agent"],
            "json" => vec!["apply", "-", "--json"],
            _ => vec!["apply", "-"],
        };

        let output = workspace.run(&args, Some(&spec));

        assert!(
            output.status.success(),
            "{presentation}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(workspace.path.join("sample.txt")).unwrap(),
            b"alpha\nafter!\nomega\n"
        );
        if presentation == "agent" {
            let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(payload["ok"], true);
            assert_eq!(payload["changed"], true);
            assert_eq!(payload["matches"], 2);
            assert!(payload.get("preview").is_none());
            assert_eq!(payload["revision"], workspace.revision("sample.txt"));
        } else if presentation == "json" {
            let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(payload["changed"], true);
            assert_eq!(payload["match_count"], 2);
            assert_eq!(payload["verified"]["ok"], true);
            assert_eq!(payload["after_sha256"], workspace.revision("sample.txt"));
        } else {
            let plain = String::from_utf8(output.stdout).unwrap();
            assert!(plain.contains("changed: True\n"));
            assert!(plain.contains("match_count: 2\n"));
            assert!(plain.contains("verified.ok: True\n"));
        }
    }
}

#[test]
fn version_two_agent_apply_commits_all_files_without_preview_fields() {
    let workspace = Workspace::new();
    workspace.write("first.txt", b"first before\n");
    workspace.write("second.txt", b"second before\n");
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

    let payload = parse_stdout(&workspace.run(&["apply", "-", "--agent"], Some(&spec)));

    assert_eq!(payload["ok"], true);
    assert_eq!(payload["batch"], true);
    assert_eq!(payload["status"], "committed");
    assert_eq!(payload["preview"], false);
    assert_eq!(payload["atomic_visibility"], "per_file_only");
    assert_eq!(payload["count"], 2);
    assert_eq!(payload["changed"], 2);
    assert_eq!(payload["files"][0]["path"], "first.txt");
    assert_eq!(payload["files"][0]["status"], "committed");
    assert!(payload["files"][0].get("diff").is_none());
    assert_eq!(payload["files"][1]["status"], "committed");
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first after\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"second after\n"
    );
}

#[test]
fn version_two_detailed_and_plain_results_report_committed_state() {
    for presentation in ["json", "plain"] {
        let workspace = Workspace::new();
        workspace.write("first.txt", b"first before\n");
        workspace.write("second.txt", b"second before\n");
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
        let args = if presentation == "json" {
            vec!["apply", "-", "--json"]
        } else {
            vec!["apply", "-"]
        };

        let output = workspace.run(&args, Some(&spec));

        assert!(output.status.success());
        if presentation == "json" {
            let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(payload["ok"], true);
            assert_eq!(payload["status"], "committed");
            assert_eq!(payload["verified"]["ok"], true);
            assert_eq!(payload["files"][0]["profile"]["encoding"], "utf-8");
        } else {
            let plain = String::from_utf8(output.stdout).unwrap();
            assert!(plain.contains("ok: True\nstatus: committed\n"));
            assert!(plain.contains("file: first.txt status=committed changed=True"));
            assert!(plain.contains("file: second.txt status=committed changed=True"));
        }
    }
}

#[test]
fn late_batch_stale_revision_exits_nonzero_before_any_write() {
    let workspace = Workspace::new();
    workspace.write("first.txt", b"first before\n");
    workspace.write("second.txt", b"second before\n");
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
                "expect_hash": "0000000000000000000000000000000000000000000000000000000000000000",
                "edits": [{"old": "before", "new": "after"}]
            }
        ]
    }))
    .unwrap();

    let output = workspace.run(&["apply", "-", "--agent"], Some(&spec));

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"], "hash_mismatch");
    assert_eq!(
        fs::read(workspace.path.join("first.txt")).unwrap(),
        b"first before\n"
    );
    assert_eq!(
        fs::read(workspace.path.join("second.txt")).unwrap(),
        b"second before\n"
    );
}

#[test]
fn file_backed_apply_resolves_targets_from_the_spec_directory() {
    let workspace = Workspace::new();
    workspace.write("target.txt", b"before\n");
    fs::create_dir(workspace.path.join("specs")).unwrap();
    fs::write(
        workspace.path.join("specs/change.json"),
        serde_json::to_vec(&json!({
            "file": "../target.txt",
            "expect_hash": workspace.revision("target.txt"),
            "edits": [{"old": "before", "new": "after"}]
        }))
        .unwrap(),
    )
    .unwrap();

    let output = workspace.run(&["apply", "specs/change.json", "--agent"], None);

    let payload = parse_stdout(&output);
    assert_eq!(payload["ok"], true);
    assert_eq!(
        fs::read(workspace.path.join("target.txt")).unwrap(),
        b"after\n"
    );
}

/// A92 field defect (found 2026-12-05 while editing this repository's own
/// Chinese documentation): a multi-edit apply on multi-byte text committed
/// the write and then panicked while deriving the response, because the
/// single-replacement span arithmetic sliced the new text inside a
/// character. The write must report its result.
#[test]
fn multi_edit_apply_on_multibyte_text_reports_its_committed_write() {
    let workspace = Workspace::new();
    let original = "甲乙丙丁\n中间一行\n戊己庚辛\n";
    workspace.write("cjk.md", original.as_bytes());
    let spec = json!({
        "file": "cjk.md",
        "expect_hash": workspace.revision("cjk.md"),
        "edits": [
            {"type": "replace", "old": "丙丁\n", "new": "丙丁x\n"},
            {"type": "replace", "old": "辛", "new": "壬"},
        ],
    });
    let output = workspace.run(
        &["apply", "-", "--agent"],
        Some(spec.to_string().as_bytes()),
    );
    let payload = parse_stdout(&output);
    assert_eq!(payload["ok"], json!(true), "{payload}");
    assert_eq!(payload["changed"], json!(true));
    assert_eq!(
        fs::read_to_string(workspace.path.join("cjk.md")).unwrap(),
        "甲乙丙丁x\n中间一行\n戊己庚壬\n"
    );
    assert_eq!(payload["revision"], json!(workspace.revision("cjk.md")));
}
