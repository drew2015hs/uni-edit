use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-rust-read-cli-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).unwrap();
    }
}

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn emitted_agent_continuation_resumes_on_the_native_host() {
    let workspace = Workspace::new();
    let path = workspace.path.join("sample.txt");
    let content = (1..=100)
        .map(|line| format!("line-{line:04}-{}\n", "x".repeat(80)))
        .collect::<String>();
    fs::write(&path, content).unwrap();
    let path_text = path.to_str().unwrap();

    let first = run(&["read", path_text, "--agent", "--max-bytes", "1200"]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_payload: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first_payload["truncated"], true);
    let continuation = first_payload["continuation"].as_str().unwrap();

    let second = run(&["read", "--continue", continuation, "--agent"]);
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    let second_payload: Value = serde_json::from_slice(&second.stdout).unwrap();
    let next = first_payload["next_line"].as_u64().unwrap();
    assert!(
        next > 1 && next <= 100,
        "the first page is partial; its size depends on the workspace path length (next={next})"
    );
    assert_eq!(second_payload["lines"][0]["number"], next);
    assert_eq!(
        second_payload["lines"][0]["text"].as_str().unwrap(),
        format!("line-{next:04}-{}\n", "x".repeat(80))
    );
}
