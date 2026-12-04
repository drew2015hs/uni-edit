use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_uni-edit-rs"))
}

fn temp_dir(label: &str) -> PathBuf {
    let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "uni-edit-native-hook-{label}-{}-{serial}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create hook test directory");
    path
}

fn run_hook(kind: &str, payload: &Value, cwd: &Path) -> Output {
    let mut child = Command::new(binary())
        .arg("__hook")
        .arg(kind)
        .current_dir(cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn native hook");
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .expect("hook stdin")
            .write_all(
                serde_json::to_string(payload)
                    .expect("payload JSON")
                    .as_bytes(),
            )
            .expect("write hook payload");
    }
    child.wait_with_output().expect("wait for native hook")
}

fn hook_json(kind: &str, payload: &Value, cwd: &Path) -> Value {
    let output = run_hook(kind, payload, cwd);
    assert!(
        output.status.success(),
        "hook failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("hook response JSON")
}

fn write_config(root: &Path, body: &str) {
    fs::write(root.join(".uni-edit.toml"), body).expect("write config");
}

#[test]
fn native_pre_tool_guard_obeys_managed_and_unmanaged_policy() {
    let root = temp_dir("policy");
    write_config(
        &root,
        "[defaults]\nmanaged = true\n\n[[rules]]\nglob = \"generated/**\"\nmanaged = false\n",
    );
    let managed = root.join("managed.txt");
    fs::write(&managed, b"hello\n").expect("write managed fixture");
    let unmanaged = root.join("generated").join("future.bin");

    let denied = hook_json(
        "pre-tool-guard",
        &json!({
            "tool_name": "Edit",
            "tool_input": {"file_path": managed}
        }),
        &root,
    );
    assert_eq!(denied["hookSpecificOutput"]["permissionDecision"], "deny");

    let allowed = hook_json(
        "pre-tool-guard",
        &json!({
            "tool_name": "Write",
            "tool_input": {"file_path": unmanaged}
        }),
        &root,
    );
    assert_eq!(allowed, json!({}));
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn native_bash_guard_preserves_safe_native_workflow_and_blocks_bypasses() {
    let root = temp_dir("bash");
    write_config(&root, "[defaults]\nmanaged = true\n");
    let source = root.join("source.txt");
    let target = root.join("target.txt");
    fs::write(&source, b"source\n").expect("write source");
    fs::write(&target, b"target\n").expect("write target");

    let safe = [
        "uni-edit read target.txt --agent",
        "uni-edit read target.txt --json && uni-edit verify target.txt --json",
        "uni-edit patch target.txt - --expect-hash abc --agent <<'PATCH'\n$(touch target.txt) | > &&\nPATCH",
        "grep -R uni-edit .",
        "printf '%s\\n' 'uni-edit read target.txt --json'",
    ];
    for command in safe {
        let response = hook_json(
            "pre-tool-bash-guard",
            &json!({"tool_name": "Bash", "tool_input": {"command": command}}),
            &root,
        );
        assert_eq!(response, json!({}), "{command}");
    }

    let denied = [
        format!("cp {} {}", source.display(), target.display()),
        format!("echo x > {}", target.display()),
        format!(
            "uni-edit read {} --json && git add {}",
            target.display(),
            target.display()
        ),
        format!(
            "python3 -c 'from pathlib import Path; Path(\"{}\").write_text(\"x\")'",
            target.display()
        ),
        "uni-edit patch target.txt - --expect-hash abc --agent <<PATCH\n@@ -1 +1 @@\n-a\n+b\nPATCH"
            .to_string(),
    ];
    for command in denied {
        let response = hook_json(
            "pre-tool-bash-guard",
            &json!({"tool_name": "Bash", "tool_input": {"command": command}}),
            &root,
        );
        assert_eq!(
            response["hookSpecificOutput"]["permissionDecision"], "deny",
            "{command}"
        );
    }
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn native_post_tool_hook_reports_corrupt_managed_file() {
    let root = temp_dir("post");
    write_config(&root, "[defaults]\nmanaged = true\n");
    let target = root.join("corrupt.txt");
    fs::write(&target, b"\x80").expect("write corrupt fixture");

    let response = hook_json(
        "post-tool-verify",
        &json!({
            "tool_name": "Write",
            "tool_input": {"file_path": target}
        }),
        &root,
    );
    let context = response["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("post-hook context");
    assert!(context.contains("verify failed"));
    assert!(context.contains("next_action:"));
    assert!(context.contains("corrupt.txt"));
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn native_hook_transport_is_hidden_and_malformed_input_fails_closed() {
    let root = temp_dir("transport");
    let help = Command::new(binary())
        .arg("--help")
        .output()
        .expect("run root help");
    assert!(help.status.success());
    assert!(!String::from_utf8_lossy(&help.stdout).contains("__hook"));

    let mut child = Command::new(binary())
        .arg("__hook")
        .arg("pre-tool-guard")
        .current_dir(&root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn malformed hook");
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .expect("hook stdin")
            .write_all(b"{")
            .expect("write malformed JSON");
    }
    let output = child.wait_with_output().expect("wait for malformed hook");
    assert!(output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).expect("response JSON");
    assert_eq!(response["hookSpecificOutput"]["permissionDecision"], "deny");
    fs::remove_dir_all(root).expect("remove fixture");
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn native_post_tool_hook_deduplicates_changed_file_warning_per_session() {
    let root = temp_dir("dedupe");
    write_config(&root, "[defaults]\nmanaged = true\n");
    let target = root.join("tracked.txt");
    fs::write(&target, b"clean\n").expect("write tracked fixture");
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.email", "hooks@example.invalid"]);
    git(&root, &["config", "user.name", "Hook Tests"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "baseline"]);
    fs::write(&target, b"\x80").expect("corrupt tracked fixture");

    let payload = json!({
        "tool_name": "Bash",
        "tool_input": {"command": format!("cp source.txt {}", target.display())}
    });
    let session = format!("native-hook-dedupe-{}", std::process::id());
    let invoke = || {
        let mut child = Command::new(binary())
            .arg("__hook")
            .arg("post-tool-verify")
            .current_dir(&root)
            .env("CLAUDE_CODE_SESSION_ID", &session)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn dedupe hook");
        {
            use std::io::Write;
            child
                .stdin
                .take()
                .expect("hook stdin")
                .write_all(
                    serde_json::to_string(&payload)
                        .expect("payload JSON")
                        .as_bytes(),
                )
                .expect("write payload");
        }
        let output = child.wait_with_output().expect("wait for hook");
        assert!(output.status.success());
        serde_json::from_slice::<Value>(&output.stdout).expect("hook response")
    };

    let first = invoke();
    assert!(
        first["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|value| value.contains("managed-file issues"))
    );
    assert_eq!(invoke(), json!({}));
    fs::remove_dir_all(root).expect("remove fixture");
}

/// A94: Devin names the same tools edit / write / exec and sends the same
/// input fields, so its PostToolUse events get the same verification.
#[test]
fn native_post_tool_hook_accepts_devin_tool_names() {
    let root = temp_dir("post-devin");
    write_config(&root, "[defaults]\nmanaged = true\n");
    let target = root.join("corrupt.txt");
    fs::write(&target, b"\x80").expect("write corrupt fixture");

    for tool_name in ["write", "edit"] {
        let response = hook_json(
            "post-tool-verify",
            &json!({
                "hook_event_name": "PostToolUse",
                "tool_name": tool_name,
                "tool_input": {"file_path": target}
            }),
            &root,
        );
        let context = response["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool_name}: post-hook context"));
        assert!(context.contains("verify failed"), "{tool_name}: {context}");
        assert!(context.contains("corrupt.txt"), "{tool_name}: {context}");
    }
    fs::remove_dir_all(root).expect("remove fixture");
}
