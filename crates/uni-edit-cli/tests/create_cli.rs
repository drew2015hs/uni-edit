//! Integration coverage for `create` in workspaces without .uni-edit.toml.
//!
//! The configuration-planning and post-create verification passes both derive
//! their root from discover_config; a create target that does not exist yet
//! and the same path after creation must resolve to the same root, or every
//! config-less create fails with concurrent_modification (A80 root cause).

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

const BINARY: &str = env!("CARGO_BIN_EXE_uni-edit-rs");

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "uni-edit-create-cli-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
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

fn run(workspace: &Workspace, args: &[&str], stdin: Option<&[u8]>) -> (u8, String, String) {
    let mut command = Command::new(BINARY);
    command
        .current_dir(&workspace.path)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    if let Some(data) = stdin {
        write_stdin_tolerating_early_exit(&mut child, data);
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.code().unwrap_or(127) as u8,
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

#[test]
fn create_succeeds_in_workspace_without_config_or_git() {
    let workspace = Workspace::new("no-config");

    let (code, stdout, stderr) = run(
        &workspace,
        &["create", "new.txt", "--content-file", "-", "--agent"],
        Some(b"hello\n"),
    );
    assert_eq!(code, 0, "stdout: {stdout} stderr: {stderr}");
    let payload: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("stdout not json: {error}: {stdout}"));
    assert_eq!(payload["ok"], Value::Bool(true), "{payload}");
    assert_eq!(
        std::fs::read(workspace.path.join("new.txt")).unwrap(),
        b"hello\n"
    );
    let revision = payload["revision"].as_str().unwrap().to_string();

    let (code, stdout, stderr) = run(&workspace, &["read", "new.txt", "--agent"], None);
    assert_eq!(code, 0, "stdout: {stdout} stderr: {stderr}");
    let read_payload: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("stdout not json: {error}: {stdout}"));
    assert_eq!(
        read_payload["revision"].as_str(),
        Some(revision.as_str()),
        "{read_payload}"
    );
}
