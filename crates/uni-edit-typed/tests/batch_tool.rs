//! `uni_edit_batch` integration tests (A83, ADR-0068).
//!
//! Drives the real `uni-edit-mcp` child process, mirroring
//! `telemetry_tap.rs`: the happy credential-threading chain, minted-proof
//! hand-off to the existing replace tool, fail-closed stop semantics,
//! invalid specs that execute nothing, the one-call telemetry signature,
//! and the typed result budget preflight.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Map, Value, json};

struct Server {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    calls: usize,
}

impl Server {
    fn spawn() -> Self {
        Self::spawn_with_env(None)
    }

    fn spawn_with_env(telemetry_dir: Option<String>) -> Self {
        let telemetry = telemetry_dir.map(|dir| ("UNI_EDIT_TELEMETRY", format!("ndjson:{dir}")));
        Self::spawn_with_envs(telemetry.as_ref().map(|(key, value)| (*key, value.clone())))
    }

    /// Extra environment pairs for the child server (review issue 1 needs
    /// UNI_EDIT_TYPED_LEGACY_TEXT=1 in addition to, or instead of,
    /// telemetry).
    fn spawn_with_envs(extra: Option<(&str, String)>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_uni-edit-mcp"));
        // The suite asserts on structuredContent, so it pins the `summary`
        // content mode (ADR-0074). A test that sets the legacy variable or
        // a mode of its own replaces the pin.
        command
            .env("UNI_EDIT_TYPED_CONTENT", "summary")
            .env_remove("UNI_EDIT_TYPED_LEGACY_TEXT")
            .env_remove("UNI_EDIT_TYPED_MAX_CONTENT_BYTES");
        if let Some((key, value)) = extra {
            if key == "UNI_EDIT_TYPED_LEGACY_TEXT" {
                command.env_remove("UNI_EDIT_TYPED_CONTENT");
            }
            command.env(key, value);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("spawn uni-edit-mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            calls: 0,
        }
    }

    fn initialize(&mut self) {
        self.send_raw(
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"batch-tool-test","version":"9.9.0"}}}"#,
        );
        let response = self.read_raw_response().expect("initialize response");
        assert_eq!(response["result"]["serverInfo"]["name"], "uni-edit");
    }

    fn send_raw(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").expect("write raw line");
        self.stdin.flush().expect("flush raw line");
    }

    fn read_raw_response(&mut self) -> Option<Value> {
        let mut line = String::new();
        let read = self.reader.read_line(&mut line).expect("read raw response");
        if read == 0 {
            return None;
        }
        serde_json::from_str(line.trim()).ok()
    }

    fn call(&mut self, name: &str, arguments: Value) -> (Value, bool) {
        self.calls += 1;
        let request = json!({
            "jsonrpc": "2.0",
            "id": self.calls,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        });
        writeln!(self.stdin, "{request}").expect("write request");
        self.stdin.flush().expect("flush request");
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("read response");
        let response: Value = serde_json::from_str(line.trim()).expect("valid JSON");
        let result = response.get("result").expect("result");
        let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
        (
            result.get("structuredContent").cloned().expect("payload"),
            is_error,
        )
    }

    fn shut_down(mut self) {
        drop(self.stdin);
        let exited = self.child.wait().expect("server exits after stdin closes");
        assert!(exited.success(), "clean exit, got {exited}");
    }
}

fn workspace(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "uni-edit-batch-tool-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
    )
    .unwrap();
    path
}

fn path_argument(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// T1: a read/replace/replace/verify chain threads revisions in process; the
/// response carries only step summaries and the FINAL per-file revision.
#[test]
fn t1_happy_chain_threads_credentials_without_leaking_revisions() {
    let work = workspace("t1");
    let target = work.join("sample.txt");
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (created, error) = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "alpha-one\nbeta-two\ngamma-three\n"}),
    );
    assert!(!error, "create must succeed: {created}");

    // The pre-batch revision is the only intermediate credential available to
    // the model; it must never appear in the batch response.
    let (before, error) = server.call("uni_edit_read", json!({"file": target_arg, "lines": "1-1"}));
    assert!(!error, "read must succeed: {before}");
    let revision_before = before["revision"].as_str().expect("revision").to_string();

    let (batch, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r1", "read": {"file": target_arg, "lines": "1-2"}},
            {"id": "w1", "replace": {"file": target_arg, "old": "alpha-one\n",
             "new": "alpha-uno\nbeta-dos\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target_arg, "old": "beta-dos\n",
             "new": "beta-due\n", "revision_of": "w1"}},
            {"id": "v1", "verify": {"file": target_arg}},
        ]}),
    );
    assert!(!error, "batch must succeed: {batch}");
    assert_eq!(batch["ok"], json!(true));
    assert_eq!(batch["changed"], json!(true));
    let steps = batch["steps"].as_array().expect("step summaries");
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[0]["id"], json!("r1"));
    assert_eq!(steps[0]["kind"], json!("read"));
    assert_eq!(steps[0]["ok"], json!(true));
    assert_eq!(steps[0]["lines"], json!(2));
    assert_eq!(steps[1]["kind"], json!("replace"));
    assert_eq!(steps[1]["changed_span"], json!({"start": 1, "end": 2}));
    assert_eq!(steps[2]["kind"], json!("replace"));
    assert_eq!(steps[2]["changed_span"], json!({"start": 2, "end": 2}));
    assert_eq!(steps[3]["kind"], json!("verify"));
    assert_eq!(steps[3]["ok"], json!(true));
    for entry in steps {
        assert!(entry.get("revision").is_none(), "no revision per step");
        assert!(entry.get("successor_proof").is_none(), "no token per step");
        assert!(entry.get("text").is_none(), "no text per step");
    }

    // No intermediate revision string appears anywhere in the envelope.
    let raw = serde_json::to_string(&batch).expect("serialize envelope");
    assert!(
        !raw.contains(&revision_before),
        "intermediate revision leaked"
    );

    // The files map carries the FINAL revision, equal to a follow-up read.
    let files = batch["files"].as_object().expect("files map");
    assert_eq!(files.len(), 1);
    let entry = files.values().next().expect("file entry");
    assert_eq!(entry["changed"], json!(true));
    let final_revision = entry["revision"].as_str().expect("final revision");
    let (after, error) = server.call("uni_edit_read", json!({"file": target_arg, "lines": "1-1"}));
    assert!(!error, "follow-up read must succeed: {after}");
    assert_eq!(after["revision"], json!(final_revision));

    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "alpha-uno\nbeta-due\nbeta-two\ngamma-three\n"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T2: mint_proof emits one successor proof for the last write, and that
/// proof authorizes one more replace through the existing uni_edit_replace.
#[test]
fn t2_minted_proof_authorizes_a_follow_up_replace() {
    let work = workspace("t2");
    let target = work.join("sample.txt");
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (created, error) = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "alpha-one\nbeta-two\ngamma-three\n"}),
    );
    assert!(!error, "create must succeed: {created}");

    let (batch, error) = server.call(
        "uni_edit_batch",
        json!({"mint_proof": true, "steps": [
            {"id": "r1", "read": {"file": target_arg, "lines": "1-2"}},
            {"id": "w1", "replace": {"file": target_arg, "old": "alpha-one\n",
             "new": "alpha-uno\nbeta-dos\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target_arg, "old": "beta-dos\n",
             "new": "beta-due\n", "revision_of": "w1"}},
        ]}),
    );
    assert!(!error, "batch must succeed: {batch}");
    let proof = batch["successor_proof"].as_str().expect("minted proof");
    assert!(proof.starts_with("uesp1."), "successor proof envelope");

    // Consume the proof through the existing uni_edit_replace (proof + text).
    let (replaced, error) = server.call(
        "uni_edit_replace",
        json!({"file": target_arg, "successor_proof": proof, "text": "BETA\n"}),
    );
    assert!(!error, "proof replace must succeed: {replaced}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "alpha-uno\nBETA\nbeta-two\ngamma-three\n"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T3: the first failing step aborts the remainder; completed writes stay
/// written and are reported for recovery.
#[test]
fn t3_chained_writes_reach_any_anchor_and_a_failing_step_commits_nothing() {
    let work = workspace("t3");
    let target = work.join("sample.txt");
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (created, error) = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "one\ntwo\nthree\n"}),
    );
    assert!(!error, "create must succeed: {created}");

    let (batch, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r1", "read": {"file": target_arg, "lines": "2-3"}},
            {"id": "w1", "replace": {"file": target_arg, "old": "two\n",
             "new": "TWO\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target_arg, "old": "one\n",
             "new": "ONE\n", "revision_of": "w1"}},
        ]}),
    );
    // ADR-0072: a chained write may edit any unique anchor in the file; the
    // previous step's produced span is not an authority boundary.
    assert!(
        !error,
        "chained writes anywhere in the file succeed: {batch}"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "ONE\nTWO\nthree\n"
    );

    // A failing later step commits nothing: the plan fails before any file
    // is published, so the earlier step's write is NOT on disk.
    let (batch, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r1", "read": {"file": target_arg, "lines": "2-3"}},
            {"id": "w1", "replace": {"file": target_arg, "old": "TWO\n",
             "new": "two again\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target_arg, "old": "no such anchor",
             "new": "x", "revision_of": "w1"}},
        ]}),
    );
    assert!(error, "failing batch reports isError");
    assert_eq!(batch["ok"], json!(false));
    assert_eq!(batch["error"], json!("target_not_found"));
    assert_eq!(batch["status"], json!("not_committed"));
    assert_eq!(batch["failed_step"], json!("w2"));
    assert_eq!(batch["completed_steps"], json!(["r1", "w1"]));
    assert_eq!(batch["recovery_required"], json!([]));
    assert!(
        batch["next_action"]
            .as_str()
            .expect("wording")
            .contains("no file was changed"),
        "next_action states that nothing was written"
    );
    let (after, error) = server.call("uni_edit_read", json!({"file": target_arg, "lines": "2-2"}));
    assert!(!error, "follow-up read must succeed: {after}");
    let lines = after["lines"].as_array().expect("lines");
    assert_eq!(
        lines[0]["text"],
        json!("TWO\n"),
        "step w1 must not be on disk"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T4: invalid specs are rejected with invalid_arguments and execute nothing.
#[test]
fn t4_invalid_specs_execute_nothing() {
    let work = workspace("t4");
    let target = work.join("sample.txt");
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (created, error) = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "alpha-marker\nbeta-two\n"}),
    );
    assert!(!error, "create must succeed: {created}");

    let seventeen: Vec<Value> = (0..17)
        .map(|_| json!({"verify": {"file": target_arg}}))
        .collect();
    let cases: Vec<(&str, Value)> = vec![
        (
            "duplicate id",
            json!([
                {"id": "dup", "verify": {"file": target_arg}},
                {"id": "dup", "verify": {"file": target_arg}},
            ]),
        ),
        (
            "unknown revision_of target",
            json!([
                {"id": "w1", "replace": {"file": target_arg, "old": "alpha-marker\n",
                 "new": "x\n", "revision_of": "ghost"}},
            ]),
        ),
        (
            "forward reference",
            json!([
                {"id": "w1", "replace": {"file": target_arg, "old": "alpha-marker\n",
                 "new": "x\n", "revision_of": "r1"}},
                {"id": "r1", "read": {"file": target_arg, "lines": "1-1"}},
            ]),
        ),
        ("17 steps", json!(Value::Array(seventeen))),
        ("relative path", json!([{"read": {"file": "relative.txt"}}])),
        (
            "unknown key in step",
            json!([
                {"id": "r1", "read": {"file": target_arg, "lines": "1-1", "bogus": true}},
            ]),
        ),
    ];

    for (label, steps) in cases {
        let (before, error) =
            server.call("uni_edit_read", json!({"file": target_arg, "lines": "1-1"}));
        assert!(!error, "pre-read must succeed: {before}");
        let revision = before["revision"].as_str().expect("revision").to_string();

        let (payload, error) = server.call("uni_edit_batch", json!({"steps": steps}));
        assert!(error, "{label}: spec must be rejected");
        assert_eq!(payload["error"], json!("invalid_arguments"), "{label}");
        assert_eq!(payload["ok"], json!(false), "{label}");

        let (after, error) =
            server.call("uni_edit_read", json!({"file": target_arg, "lines": "1-1"}));
        assert!(!error, "post-read must succeed: {after}");
        assert_eq!(
            after["revision"],
            json!(revision),
            "{label}: target bytes must be unchanged"
        );
    }

    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "alpha-marker\nbeta-two\n"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T5: one batch call records exactly one content-free telemetry event with
/// the additive step count.
#[test]
fn t5_telemetry_records_one_batch_call_with_step_count() {
    let work = workspace("t5");
    let logs = std::env::temp_dir().join(format!("uni-edit-batch-logs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&logs);
    let target = work.join("sample.txt");
    let target_arg = path_argument(&target);
    // The fixture is written directly so the log holds exactly one call event.
    std::fs::write(&target, "alpha-marker\nbeta-two\n").unwrap();

    let mut server = Server::spawn_with_env(Some(logs.to_string_lossy().to_string()));
    server.initialize();
    let (batch, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r1", "read": {"file": target_arg, "lines": "1-2"}},
            {"id": "w1", "replace": {"file": target_arg, "old": "alpha-marker\n",
             "new": "ALPHA\n", "revision_of": "r1"}},
            {"id": "v1", "verify": {"file": target_arg}},
        ]}),
    );
    assert!(!error, "batch must succeed: {batch}");
    server.shut_down();

    let log_files: Vec<PathBuf> = std::fs::read_dir(&logs)
        .expect("log dir")
        .map(|entry| entry.expect("entry").path())
        .collect();
    assert_eq!(log_files.len(), 1, "one per-process log file");
    let raw = std::fs::read_to_string(&log_files[0]).expect("read log");
    assert!(
        !raw.contains("alpha-marker") && !raw.contains("ALPHA"),
        "file marker content must never reach the telemetry log"
    );
    let events: Vec<Map<String, Value>> = raw
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is NDJSON"))
        .collect();
    let calls: Vec<&Map<String, Value>> = events
        .iter()
        .filter(|event| event["ev"] == json!("call"))
        .collect();
    assert_eq!(calls.len(), 1, "exactly one call event");
    assert_eq!(calls[0]["tool"], json!("uni_edit_batch"));
    assert_eq!(calls[0]["steps"], json!(3));
    assert_eq!(
        calls[0]["write_steps"],
        json!(1),
        "one replace step among read/replace/verify"
    );
    assert_eq!(calls[0]["ok"], json!(true));
    let _ = std::fs::remove_dir_all(&logs);
    let _ = std::fs::remove_dir_all(&work);
}

/// T6: a batch whose envelope would exceed the typed budget is rejected
/// before any write executes.
#[test]
fn t6_oversized_envelope_is_rejected_before_any_write() {
    let work = workspace("t6");
    let target = work.join("sample.txt");
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (created, error) = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "alpha-marker\nbeta-two\n"}),
    );
    assert!(
        !created["ok"].is_null() && !error,
        "create must succeed: {created}"
    );
    let (before, error) = server.call("uni_edit_read", json!({"file": target_arg, "lines": "1-1"}));
    assert!(!error, "pre-read must succeed: {before}");
    let revision = before["revision"].as_str().expect("revision").to_string();

    // Long (never-created) target paths inflate the worst-case files map the
    // preflight measures; nothing about them needs to exist because nothing
    // may execute.
    let mut deep = work.clone();
    for index in 0..20 {
        deep = deep.join(format!("seg{index:02}-{}", "s".repeat(238)));
    }
    let deep_base = path_argument(&deep);
    let long_reads: Vec<Value> = (0..8)
        .map(|index| {
            json!({
                "id": (format!("r{index}")),
                "read": {"file": (format!("{deep_base}\\t{index}.txt"))},
            })
        })
        .collect();
    let mut steps = vec![
        json!({"id": "rn", "read": {"file": target_arg, "lines": "1-2"}}),
        json!({"id": "wn", "replace": {"file": target_arg, "old": "alpha-marker\n",
         "new": "SHOULD-NOT-LAND\n", "expect_hash": revision}}),
    ];
    steps.extend(long_reads);

    let (payload, error) = server.call("uni_edit_batch", json!({"steps": (Value::Array(steps))}));
    assert!(error, "oversized batch must be rejected");
    assert_eq!(payload["error"], json!("response_too_large"));
    assert_eq!(payload["ok"], json!(false));

    let (after, error) = server.call("uni_edit_read", json!({"file": target_arg, "lines": "1-1"}));
    assert!(!error, "post-read must succeed: {after}");
    assert_eq!(after["revision"], json!(revision), "file must be unchanged");
    let _ = std::fs::remove_dir_all(&work);
}

/// T7 (audit round 3): a write step referencing a read of a DIFFERENT file
/// fails closed on the proof's path binding; nothing is written and the
/// untouched target keeps its exact bytes.
#[test]
fn t7_cross_file_reference_fails_closed_without_writes() {
    let work = workspace("t7");
    let source = work.join("source.txt");
    let target = work.join("target.txt");
    std::fs::write(&source, "alpha-marker\nbeta-marker\n").unwrap();
    std::fs::write(&target, "other-content\n").unwrap();
    let source_arg = path_argument(&source);
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r1", "read": {"file": source_arg, "lines": "1-1"}},
            {"id": "w1", "replace": {"file": target_arg, "old": "other-content",
             "new": "crossed\n", "revision_of": "r1"}},
        ]}),
    );
    assert!(error, "cross-file reference must fail");
    assert_eq!(payload["ok"], json!(false));
    // ADR-0072: paths are known statically, so the reference is rejected
    // by validation before any step is planned.
    assert_eq!(payload["error"], json!("invalid_arguments"));
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("different file"),
        "path binding must be the reported cause: {}",
        payload["message"]
    );
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"other-content\n".to_vec(),
        "target bytes must be untouched"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T8 (ADR-0072, replacing the audit round-3 scope rule): a find read pins
/// the file state for the write that references it. Its matched span and
/// context lines are not an authority boundary - a unique anchor on a
/// context line is edited exactly like one inside the match.
#[test]
fn t8_find_context_lines_are_editable_under_revision_threading() {
    let work = workspace("t8");
    let target = work.join("t.txt");
    std::fs::write(&target, "match-here\ncontext-one\ncontext-two\n").unwrap();
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r1", "read": {"file": target_arg, "find": "match-here", "context": 2}},
            {"id": "w1", "replace": {"file": target_arg, "old": "context-two",
             "new": "edited\n", "revision_of": "r1"}},
        ]}),
    );
    // ADR-0072: the read step pins the file state; its window is not an
    // authority boundary, so a unique anchor on a context line is edited.
    assert!(!error, "context-line anchor must succeed: {payload}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "match-here\ncontext-one\nedited\n\n"
    );

    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r2", "read": {"file": target_arg, "find": "match-here", "context": 2}},
            {"id": "w2", "replace": {"file": target_arg, "old": "match-here",
             "new": "matched", "revision_of": "r2"}},
        ]}),
    );
    assert!(!error, "in-scope anchor must succeed: {payload}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "matched\ncontext-one\nedited\n\n"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// Build a layered legal long path under `root`: every component stays
/// short enough for common filesystem component limits, the parent chain
/// really exists on disk, and the total length reaches `target` bytes.
/// (Recheck: the old fixture put 900 chars in ONE component, which is not
/// a creatable path on most filesystems.)
fn layered_long_path(root: &Path, index: usize, target: usize) -> PathBuf {
    let component = "d".repeat(110);
    let mut dir = root.to_path_buf();
    let mut total = dir.to_string_lossy().len() + 1;
    while total + component.len() + 1 < target.saturating_sub(40) {
        dir = dir.join(&component);
        total += component.len() + 1;
    }
    std::fs::create_dir_all(&dir).expect("create layered parent");
    let stem = format!("f{index}-");
    let pad = target
        .saturating_sub(dir.to_string_lossy().len() + stem.len() + ".txt".len() + 1)
        .max(4);
    dir.join(format!("{stem}{}{}.txt", "x".repeat(pad), index))
}

/// T9 (review recheck issue 2): under the legacy full-copy content mode,
/// a batch of LEGAL layered long paths whose final envelope exceeds the
/// frozen budget is rejected BEFORE any step executes - nothing touches
/// the disk.
#[test]
fn t9_legacy_budget_preflight_rejects_before_any_write() {
    let work = workspace("t9");
    let targets: Vec<PathBuf> = (0..16)
        .map(|index| layered_long_path(&work, index, 998))
        .collect();
    let steps: Vec<Value> = targets
        .iter()
        .enumerate()
        .map(|(index, path)| {
            json!({"id": format!("c{index}"),
                   "create": {"file": path_argument(path), "content": "x\n"}})
        })
        .collect();

    let mut server = Server::spawn_with_envs(Some(("UNI_EDIT_TYPED_LEGACY_TEXT", "1".to_string())));
    server.initialize();
    let (payload, error) = server.call("uni_edit_batch", json!({"steps": steps}));
    assert!(error, "oversized legacy batch must be rejected");
    assert_eq!(payload["error"], json!("response_too_large"));
    assert!(
        payload["message"]
            .as_str()
            .unwrap()
            .contains("nothing was executed"),
        "the rejection must state that nothing ran: {}",
        payload["message"]
    );
    for target in &targets {
        assert!(
            !target.exists(),
            "no step may execute: {} must not exist",
            target.display()
        );
    }
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T10 (review recheck issue 2): the SAME legal layered long paths that T9
/// rejects under legacy mode must execute normally in the DEFAULT mode -
/// the core preflight now measures the true single-copy response instead
/// of the legacy escape-doubling estimate - plus the short-path shape.
#[test]
fn t10_default_mode_long_paths_execute_normally() {
    let work = workspace("t10");
    let targets: Vec<PathBuf> = (0..16)
        .map(|index| layered_long_path(&work, index, 998))
        .collect();
    let steps: Vec<Value> = targets
        .iter()
        .enumerate()
        .map(|(index, path)| {
            json!({"id": format!("c{index}"),
                   "create": {"file": path_argument(path), "content": "x\n"}})
        })
        .collect();

    let mut server = Server::spawn();
    server.initialize();
    let (payload, error) = server.call("uni_edit_batch", json!({"steps": steps}));
    assert!(
        !error,
        "default-mode legal long paths must execute (recheck issue 2): {payload}"
    );
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["files"].as_object().unwrap().len(), 16);
    for target in &targets {
        assert!(target.exists(), "{} must be created", target.display());
    }
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T10b: short paths keep working in the default mode (original T10).
#[test]
fn t10b_default_mode_short_paths_execute_normally() {
    let work = workspace("t10b");
    let steps: Vec<Value> = (0..16)
        .map(|index| {
            json!({"id": format!("c{index}"),
                   "create": {"file": path_argument(&work.join(format!("f{index}.txt"))),
                              "content": "x\n"}})
        })
        .collect();

    let mut server = Server::spawn();
    server.initialize();
    let (payload, error) = server.call("uni_edit_batch", json!({"steps": steps}));
    assert!(!error, "short-path batch must succeed: {payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["files"].as_object().unwrap().len(), 16);
    for index in 0..16 {
        assert!(work.join(format!("f{index}.txt")).exists());
    }
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T12 (review recheck issue 1): a pure-insert patch credential covers
/// ONLY the produced line - never the adjacent old line the caret was
/// mapped onto. Verified at file start, middle, and end; the unread
/// neighbor line is never writable through the minted proof.
#[test]
fn t12_pure_insert_credentials_never_cover_adjacent_old_lines() {
    let work = workspace("t12");
    let target = work.join("i.txt");
    let target_arg = path_argument(&target);
    let mut server = Server::spawn();
    server.initialize();

    let reset = |server: &mut Server| {
        let _ = std::fs::remove_file(&target);
        let _ = server.call(
            "uni_edit_create",
            json!({"file": target_arg, "content": "known\nSECRET\nlast\n"}),
        );
    };

    // Middle insert (the reviewer's exact repro): @@ -1,0 +2 @@ inserts
    // after line 1; the credential may cover the inserted line only.
    reset(&mut server);
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"mint_proof": true, "steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "1-1"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -1,0 +2 @@\n+inserted\n", "revision_of": "r"}},
        ]}),
    );
    assert!(!error, "middle insert must succeed: {payload}");
    let proof = payload["successor_proof"]
        .as_str()
        .expect("insert mints")
        .to_string();
    // Consuming the proof replaces ONLY the inserted line; SECRET survives.
    let (replaced, error) = server.call(
        "uni_edit_replace",
        json!({"file": target_arg, "text": "REPLACED\n", "successor_proof": proof}),
    );
    assert!(!error, "consuming the insert proof must work: {replaced}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "known\nREPLACED\nSECRET\nlast\n",
        "the unread SECRET line must survive (recheck issue 1)"
    );

    // Start insert: @@ -0,0 +1 @@ - neighbor line 1 must stay protected.
    reset(&mut server);
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"mint_proof": true, "steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "1-1"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -0,0 +1 @@\n+top\n", "revision_of": "r"}},
        ]}),
    );
    assert!(!error, "start insert must succeed: {payload}");
    let proof = payload["successor_proof"]
        .as_str()
        .expect("insert mints")
        .to_string();
    // The proof covers ONLY the produced line ("top"); consuming it
    // replaces that line, and the old first line ("known") survives.
    let (replaced, error) = server.call(
        "uni_edit_replace",
        json!({"file": target_arg, "text": "PWNED\n", "successor_proof": proof}),
    );
    assert!(!error, "consuming the produced line must work: {replaced}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "PWNED\nknown\nSECRET\nlast\n",
        "start-insert credential covers only the produced line; the old \
         first line survives (recheck issue 1)"
    );

    // End insert: @@ -3,0 +4 @@ - the proof covers only the produced
    // "tail" line; the old last line ("last") survives the consume.
    reset(&mut server);
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"mint_proof": true, "steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "3-3"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -3,0 +4 @@\n+tail\n", "revision_of": "r"}},
        ]}),
    );
    assert!(!error, "end insert must succeed: {payload}");
    let proof = payload["successor_proof"]
        .as_str()
        .expect("insert mints")
        .to_string();
    let (replaced, error) = server.call(
        "uni_edit_replace",
        json!({"file": target_arg, "text": "PWNED\n", "successor_proof": proof}),
    );
    assert!(!error, "consuming the produced tail must work: {replaced}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "known\nSECRET\nlast\nPWNED\n",
        "end-insert credential covers only the produced line; the old \
         last line survives (recheck issue 1)"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T13 (review recheck issue 3): a create with a huge invalid newline is
/// rejected by STATIC validation before any step executes - and even the
/// runtime failure path clamps its message so recovery fields always fit.
#[test]
fn t13_oversized_failures_stay_bounded_and_prevalidated() {
    let work = workspace("t13");
    let first = work.join("first.txt");
    let second = work.join("second.txt");

    let mut server = Server::spawn_with_envs(Some(("UNI_EDIT_TYPED_LEGACY_TEXT", "1".to_string())));
    server.initialize();
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "c1", "create": {"file": path_argument(&first), "content": "ok\n"}},
            {"id": "c2", "create": {"file": path_argument(&second), "content": "x\n",
             "newline": "z".repeat(40000)}},
        ]}),
    );
    assert!(error, "invalid newline must fail");
    assert_eq!(payload["error"], json!("invalid_arguments"));
    assert!(
        payload["message"].as_str().unwrap().len() < 600,
        "the message must stay bounded: {}",
        payload["message"].as_str().unwrap().len()
    );
    assert!(
        !first.exists() && !second.exists(),
        "static validation rejects before ANY step executes"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T11 (review issue 2, amended by ADR-0072): a patch step reports its
/// changed span like every other write, later steps chain onto it, and
/// mint_proof still mints for a patch. Chained anchors are no longer
/// limited to the patch's produced lines.
#[test]
fn t11_patch_steps_chain_and_mint() {
    let work = workspace("t11");
    let target = work.join("p.txt");
    let target_arg = path_argument(&target);
    let mut server = Server::spawn();
    server.initialize();

    let reset = |server: &mut Server| {
        let _ = std::fs::remove_file(&target);
        let _ = server.call(
            "uni_edit_create",
            json!({"file": target_arg, "content": "one\ntwo\n"}),
        );
    };

    // A: read -> patch -> replace chained onto the patch's produced line.
    reset(&mut server);
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "1-2"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -1 +1 @@\n-one\n+ONE\n", "revision_of": "r"}},
            {"id": "w", "replace": {"file": target_arg, "old": "ONE\n",
             "new": "UNO\n", "revision_of": "p"}},
        ]}),
    );
    assert!(!error, "chained replace must succeed: {payload}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "UNO\ntwo\n",
        "the full chain must land"
    );

    // B: mint_proof on a read+patch batch yields a changed span and proof.
    reset(&mut server);
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"mint_proof": true, "steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "1-2"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -1 +1 @@\n-one\n+ONE\n", "revision_of": "r"}},
        ]}),
    );
    assert!(!error, "patch batch must succeed: {payload}");
    let patch_step = payload["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["id"] == json!("p"))
        .unwrap()
        .clone();
    assert_eq!(
        patch_step["changed_span"],
        json!({"start": 1, "end": 1}),
        "patch steps must report their changed span"
    );
    assert!(
        payload
            .get("successor_proof")
            .and_then(Value::as_str)
            .is_some(),
        "mint_proof on a patch write must mint: {payload}"
    );

    // C: an anchor on an untouched line is still out of scope after patch.
    reset(&mut server);
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "1-1"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -1 +1 @@\n-one\n+ONE\n", "revision_of": "r"}},
            {"id": "w", "replace": {"file": target_arg, "old": "two",
             "new": "TWO", "revision_of": "p"}},
        ]}),
    );
    assert!(
        !error,
        "untouched-line anchor is editable (ADR-0072): {payload}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ONE\nTWO\n");

    // D: a multi-hunk patch grants exactly its produced window - the
    // untouched middle line between hunks is produced, digest-verified
    // content (the materializer rewrites the whole window), while a line
    // OUTSIDE the window stays rejected. This mirrors the existing
    // successor rule: never widen scope across unobserved gaps.
    let _ = std::fs::remove_file(&target);
    let _ = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "aa\nmid\nbb\ntail\n"}),
    );
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "1-3"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -1 +1 @@\n-aa\n+AA\n@@ -3 +3 @@\n-bb\n+BB\n",
             "revision_of": "r"}},
            {"id": "w", "replace": {"file": target_arg, "old": "mid",
             "new": "MID", "revision_of": "p"}},
        ]}),
    );
    assert!(
        !error,
        "the middle line is inside the produced window and must chain: {payload}"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "AA\nMID\nBB\ntail\n"
    );
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r", "read": {"file": target_arg, "lines": "1-3"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -1 +1 @@\n-AA\n+aa\n@@ -3 +3 @@\n-BB\n+bb\n",
             "revision_of": "r"}},
            {"id": "w", "replace": {"file": target_arg, "old": "tail",
             "new": "TAIL", "revision_of": "p"}},
        ]}),
    );
    assert!(
        !error,
        "an anchor outside the patched window chains too: {payload}"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "aa\nMID\nbb\nTAIL\n"
    );
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}

/// T14 (A86, ADR-0072): the two field shapes that failed on 2026-11-30 and
/// 2026-12-01. A batch-internal read is never truncated by the response
/// budget, so a full-file or wide-range read step on a large file still
/// authorizes its writes; and several writes may reference the same read.
#[test]
fn t14_large_file_reads_and_shared_references_work() {
    let work = workspace("t14");
    let target = work.join("big.txt");
    let mut body = String::new();
    for index in 0..4000 {
        body.push_str(&format!("row {index:05} of the regression fixture file\n"));
    }
    std::fs::write(&target, &body).unwrap();
    let target_arg = path_argument(&target);

    let mut server = Server::spawn();
    server.initialize();
    let (payload, error) = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "h1", "read": {"file": target_arg}},
            {"id": "h1w", "replace": {"file": target_arg,
             "old": "row 00003 of the regression fixture file\n",
             "new": "row 00003 edited\n", "revision_of": "h1"}},
            {"id": "h2w", "replace": {"file": target_arg,
             "old": "row 03990 of the regression fixture file\n",
             "new": "row 03990 edited\n", "revision_of": "h1"}},
            {"id": "r", "read": {"file": target_arg, "lines": "1000-3999"}},
            {"id": "p", "patch": {"file": target_arg,
             "diff": "@@ -3999,1 +3999,1 @@\n-row 03998 of the regression fixture file\n+row 03998 patched\n",
             "revision_of": "r"}},
        ]}),
    );
    assert!(!error, "field shapes must succeed: {payload}");
    let steps = payload["steps"].as_array().unwrap();
    assert_eq!(steps[0]["lines"], json!(4000), "full read is not truncated");
    assert_eq!(
        steps[3]["lines"],
        json!(3000),
        "wide range is not truncated"
    );
    let after = std::fs::read_to_string(&target).unwrap();
    assert!(after.contains("row 00003 edited\n"));
    assert!(after.contains("row 03990 edited\n"));
    assert!(after.contains("row 03998 patched\n"));
    server.shut_down();
    let _ = std::fs::remove_dir_all(&work);
}
