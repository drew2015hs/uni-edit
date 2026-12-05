use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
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
            "uni-edit-rust-cli-robustness-{}-{serial}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join(".uni-edit.toml"),
            b"[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        fs::write(path.join("target.txt"), b"before\n").unwrap();
        Self { path }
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

struct MalformedCase {
    label: &'static str,
    args: &'static [&'static str],
    stdin: Option<&'static [u8]>,
}

#[test]
fn malformed_binary_inputs_never_expose_panic_or_traceback_diagnostics() {
    let workspace = Workspace::new();
    let cases = [
        MalformedCase {
            label: "unknown command",
            args: &["unknown-command", "--agent"],
            stdin: None,
        },
        MalformedCase {
            label: "missing file",
            args: &["read", "missing.txt", "--agent"],
            stdin: None,
        },
        MalformedCase {
            label: "huge integer",
            args: &[
                "read",
                "target.txt",
                "--max-bytes=999999999999999999999999999999999999999",
                "--agent",
            ],
            stdin: None,
        },
        MalformedCase {
            label: "invalid UTF-8 apply transport",
            args: &["apply", "-", "--agent"],
            stdin: Some(b"\xff\xfe\x80"),
        },
        MalformedCase {
            label: "truncated apply JSON",
            args: &["apply", "-", "--agent"],
            stdin: Some(b"{\"version\":2,\"files\":["),
        },
        MalformedCase {
            label: "NUL patch transport",
            args: &["patch", "target.txt", "-", "--agent"],
            stdin: Some(b"@@ -1 +1 @@\n-before\n+after\x00\n"),
        },
        MalformedCase {
            label: "invalid create transport",
            args: &["create", "new.txt", "--content-file", "-", "--agent"],
            stdin: Some(b"\xf0\x28\x8c\x28"),
        },
        MalformedCase {
            label: "oversized continuation token",
            args: &[
                "read",
                "--continue",
                "uec2.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "--agent",
            ],
            stdin: None,
        },
    ];

    for case in cases {
        let mut command = Command::new(env!("CARGO_BIN_EXE_uni-edit-rs"));
        command
            .current_dir(&workspace.path)
            .args(case.args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if case.stdin.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command.spawn().unwrap();
        if let Some(stdin) = case.stdin {
            write_stdin_tolerating_early_exit(&mut child, stdin);
        }
        let output = child.wait_with_output().unwrap();

        assert!(
            !output.status.success(),
            "{} unexpectedly succeeded",
            case.label
        );
        let diagnostics = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        for forbidden in [
            "panicked at",
            "stack backtrace",
            "RUST_BACKTRACE",
            "Traceback (most recent call last)",
        ] {
            assert!(
                !diagnostics.contains(forbidden),
                "{} leaked {forbidden:?}: {diagnostics}",
                case.label
            );
        }
        assert!(
            output.stdout.is_empty(),
            "{} wrote failure output to stdout",
            case.label
        );
        let payload: Value = serde_json::from_slice(&output.stderr)
            .unwrap_or_else(|error| panic!("{} emitted invalid error JSON: {error}", case.label));
        assert_eq!(payload["ok"], false, "{}", case.label);
        assert!(payload["error"].is_string(), "{}", case.label);
        assert!(payload["message"].is_string(), "{}", case.label);
    }
}
