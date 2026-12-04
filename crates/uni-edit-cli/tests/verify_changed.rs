use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use uni_edit_rs::process::RealProcessRunner;
use uni_edit_rs::verify_changed;

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct GitWorkspace {
    path: PathBuf,
}

impl GitWorkspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-verify-changed-{}-{serial}",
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

fn run(workspace: &GitWorkspace, all_files: bool) -> serde_json::Map<String, Value> {
    verify_changed::verify_changed(&workspace.path, None, all_files, &RealProcessRunner).unwrap()
}

fn issues(file: &Value) -> Vec<&str> {
    file["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue.as_str().unwrap())
        .collect()
}

#[test]
fn untracked_files_are_skipped_without_policy_and_included_with_all_files() {
    let workspace = GitWorkspace::new();
    workspace.write("sample.txt", b"hello\n");

    let managed_only = run(&workspace, false);
    let all_files = run(&workspace, true);

    assert_eq!(managed_only["ok"], true);
    assert_eq!(managed_only["changed_count"], 1);
    assert_eq!(managed_only["count"], 0);
    assert_eq!(managed_only["skipped_unmanaged"], 1);
    assert_eq!(all_files["ok"], true);
    assert_eq!(all_files["count"], 1);
    assert_eq!(all_files["files"][0]["relative_path"], "sample.txt");
}

#[test]
fn staged_rename_uses_the_original_head_path_and_detects_encoding_change() {
    let workspace = GitWorkspace::new();
    workspace.managed_config("auto");
    let original_text = ("stable ascii line\n".repeat(20)) + "中文内容\n";
    workspace.write("legacy.txt", original_text.as_bytes());
    let legacy = workspace.path.join("legacy.txt");
    fs::write(&legacy, original_text.as_bytes()).unwrap();
    let (legacy_gbk, _, had_errors) = encoding_rs::GBK.encode(&original_text);
    assert!(!had_errors);
    fs::write(&legacy, legacy_gbk.as_ref()).unwrap();
    workspace.commit_all();

    workspace.git(&["mv", "legacy.txt", "renamed.txt"]);
    fs::write(workspace.path.join("renamed.txt"), original_text.as_bytes()).unwrap();
    workspace.git(&["add", "--all"]);

    let result = run(&workspace, false);
    assert_eq!(result["ok"], false);
    assert_eq!(result["changed_count"], 1);
    assert_eq!(result["baseline_count"], 1);
    let file = &result["files"][0];
    assert_eq!(file["relative_path"], "renamed.txt");
    assert_eq!(file["baseline"]["source"], "HEAD");
    assert_eq!(file["baseline"]["relative_path"], "legacy.txt");
    assert!(issues(file).contains(&"Git baseline (HEAD) encoding changed: gbk -> utf-8"));
}

#[test]
fn newly_staged_file_uses_the_index_baseline() {
    let workspace = GitWorkspace::new();
    workspace.managed_config("utf-8");
    workspace.commit_all();

    let path = workspace.write("new.txt", b"alpha\r\n");
    workspace.git(&["add", "--", "new.txt"]);
    fs::write(path, b"alpha").unwrap();

    let result = run(&workspace, false);
    assert_eq!(result["ok"], false);
    assert_eq!(result["changed_count"], 1);
    assert_eq!(result["baseline_count"], 1);
    let file = &result["files"][0];
    assert_eq!(file["baseline"]["source"], "index");
    assert!(issues(file).contains(&"Git baseline (index) trailing newline changed: crlf -> none"));
}

#[test]
fn filtered_baseline_and_nul_delimited_non_ascii_path_preserve_worktree_semantics() {
    let workspace = GitWorkspace::new();
    workspace.managed_config("utf-8");
    workspace.write(".gitattributes", b"*.txt text eol=crlf\n");
    #[cfg(unix)]
    let relative = "line\nquote-中文.txt";
    #[cfg(windows)]
    let relative = "quote-中文.txt";
    let path = workspace.write(relative, b"before\r\n");
    workspace.commit_all();
    let object = format!("HEAD:{relative}");
    assert_eq!(workspace.git(&["show", &object]), b"before\n");

    fs::write(path, b"after\r\n").unwrap();
    let result = run(&workspace, false);

    assert_eq!(result["ok"], true);
    assert_eq!(result["changed_count"], 1);
    assert_eq!(result["count"], 1);
    let file = &result["files"][0];
    assert_eq!(file["relative_path"], relative);
    assert_eq!(file["baseline"]["profile"]["newline"], "crlf");
    assert_eq!(file["baseline"]["profile"]["trailing_newline"], "crlf");
}

#[test]
fn managed_filtering_is_independent_from_git_change_collection() {
    let workspace = GitWorkspace::new();
    workspace.write(
        ".uni-edit.toml",
        b"[defaults]\nmanaged = false\nencoding = \"auto\"\nnewline = \"preserve\"\n\n[[rules]]\nglob = \"managed/**\"\nmanaged = true\nencoding = \"utf-8\"\n",
    );
    let managed = workspace.write("managed/sample.txt", b"before\n");
    let unmanaged = workspace.write("generated/cache.bin", b"\0before");
    workspace.commit_all();

    fs::write(managed, b"after\n").unwrap();
    fs::write(unmanaged, b"\0after").unwrap();
    let managed_only = run(&workspace, false);
    let all_files = run(&workspace, true);

    assert_eq!(managed_only["ok"], true);
    assert_eq!(managed_only["changed_count"], 2);
    assert_eq!(managed_only["count"], 1);
    assert_eq!(managed_only["skipped_unmanaged"], 1);
    assert_eq!(managed_only["baseline_count"], 1);
    assert_eq!(all_files["count"], 2);
    assert_eq!(all_files["skipped_unmanaged"], 0);
    assert_eq!(all_files["baseline_count"], 2);
}

#[test]
fn agent_cli_projects_changed_verification_to_summary_and_failures() {
    let workspace = GitWorkspace::new();
    workspace.managed_config("utf-8");
    let path = workspace.write("sample.txt", b"before\r\n");
    workspace.commit_all();
    fs::write(path, b"after").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["verify", "--changed", "--agent"])
        .arg(&workspace.path)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["summary"]["changed"], 1);
    assert_eq!(payload["summary"]["checked"], 1);
    assert_eq!(payload["summary"]["skipped"], 0);
    assert_eq!(payload["summary"]["baselines"], 1);
    assert_eq!(payload["failures"].as_array().unwrap().len(), 1);
    assert_eq!(payload["failures"][0]["path"], "sample.txt");
    assert!(payload["failures"][0].get("profile").is_none());

    let output = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(["verify", "--changed", "--json"])
        .arg(&workspace.path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["changed_count"], 1);
    assert_eq!(payload["files"][0]["baseline"]["source"], "HEAD");
    assert_eq!(payload["files"][0]["profile"]["newline"], "none");
}

/// A94 (ADR-0077): in a repository with no managed rule, `verify --changed`
/// used to skip every file and answer ok. Damage that only a wrong-encoding
/// save causes is now reported for unmanaged files too; ordinary edits and
/// an ASCII file gaining non-ASCII text stay quiet.
#[test]
fn unmanaged_changed_files_report_encoding_damage_and_stay_quiet_otherwise() {
    let workspace = GitWorkspace::new();
    // "// 中文注释" in GBK, CRLF.
    let gbk: &[u8] = b"int a;\r\n// \xd6\xd0\xce\xc4\xd7\xa2\xca\xcd\r\n";
    for name in ["lossy.cpp", "mixed.cpp", "transcoded.cpp", "edited.cpp"] {
        workspace.write(name, gbk);
    }
    workspace.write("plain.txt", b"plain ascii\n");
    workspace.commit_all();

    // Opened as UTF-8 and saved: every GBK byte pair became U+FFFD.
    workspace.write(
        "lossy.cpp",
        b"int a;\r\n// \xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\r\n",
    );
    // UTF-8 text appended to the GBK file.
    let mut mixed = gbk.to_vec();
    mixed.extend_from_slice("// 新增\r\n".as_bytes());
    workspace.write("mixed.cpp", &mixed);
    // Cleanly converted to UTF-8.
    workspace.write("transcoded.cpp", "int a;\r\n// 中文注释\r\n".as_bytes());
    // An ordinary edit that keeps the encoding, and ASCII gaining UTF-8.
    workspace.write(
        "edited.cpp",
        b"int b;\r\n// \xd6\xd0\xce\xc4\xd7\xa2\xca\xcd\r\n",
    );
    workspace.write("plain.txt", "plain ascii, now 中文\n".as_bytes());

    let result = run(&workspace, false);
    assert_eq!(result["ok"], false);
    assert_eq!(result["changed_count"], 5);
    assert_eq!(result["count"], 3);
    assert_eq!(result["skipped_unmanaged"], 2);
    let files = result["files"].as_array().unwrap();
    let entry = |name: &str| {
        files
            .iter()
            .find(|file| file["relative_path"] == name)
            .unwrap_or_else(|| panic!("{name} must be reported"))
    };
    for name in ["lossy.cpp", "mixed.cpp", "transcoded.cpp"] {
        assert_eq!(entry(name)["ok"], false, "{name}");
        assert_eq!(entry(name)["error"], "unmanaged_encoding_damage", "{name}");
        assert_eq!(entry(name)["managed"], false, "{name}");
    }
    let lossy = issues(entry("lossy.cpp")).join(" | ");
    assert!(lossy.contains("encoding changed: gbk -> utf-8"), "{lossy}");
    assert!(lossy.contains("4 replacement character(s)"), "{lossy}");
    assert!(issues(entry("mixed.cpp"))[0].contains("no longer decodes"));
    assert_eq!(
        issues(entry("transcoded.cpp")),
        vec!["Git baseline (HEAD) encoding changed: gbk -> utf-8"]
    );
    assert!(
        result.get("note").is_none(),
        "a note only when nothing failed"
    );
}

#[test]
fn a_run_that_verified_nothing_says_so() {
    let workspace = GitWorkspace::new();
    workspace.write("sample.txt", b"hello\n");
    workspace.commit_all();
    workspace.write("sample.txt", b"hello again\n");
    let result = run(&workspace, false);
    assert_eq!(result["ok"], true);
    assert_eq!(result["count"], 0);
    assert_eq!(result["skipped_unmanaged"], 1);
    assert!(
        result["note"]
            .as_str()
            .expect("note")
            .contains("No changed file is managed")
    );
}
