//! Boundary-tap telemetry integration tests (ADR-0067).
//!
//! Drives the real `uni-edit-mcp` child process with
//! `UNI_EDIT_TELEMETRY=ndjson:<dir>` enabled, performs a representative
//! managed-edit conversation (initialize, create, read, hash-bound
//! replace, proof-chained replace, stale rejection), exits the server
//! cleanly, and asserts the emitted NDJSON: envelope shape, client
//! identity, credential modes, proof digest lifecycle, error codes, and
//! the content-free guarantee (no file text ever reaches the log).

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Map, Value, json};

struct Server {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    calls: usize,
}

impl Server {
    fn spawn(telemetry_dir: &str) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_uni-edit-mcp"));
        // The suite asserts on structuredContent, so it pins the `summary`
        // content mode (ADR-0074).
        command
            .env("UNI_EDIT_TELEMETRY", format!("ndjson:{telemetry_dir}"))
            .env("UNI_EDIT_TYPED_CONTENT", "summary")
            .env_remove("UNI_EDIT_TYPED_LEGACY_TEXT")
            .env_remove("UNI_EDIT_TYPED_MAX_CONTENT_BYTES")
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
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"telemetry-tap-test","version":"9.9.0"}}}"#,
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
}

fn workspace(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "uni-edit-telemetry-tap-{label}-{}",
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

#[test]
fn boundary_tap_records_the_full_conversation_content_free() {
    let work = workspace("main");
    let logs = std::env::temp_dir().join(format!("uni-edit-telemetry-logs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&logs);
    let target = work.join("sample.txt");
    let target_arg = target.to_string_lossy().to_string();

    let mut server = Server::spawn(logs.to_string_lossy().as_ref());
    server.initialize();
    let (created, error) = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "alpha-marker\nbeta-marker\n"}),
    );
    assert!(!error, "create must succeed: {created}");

    let (read, error) = server.call(
        "uni_edit_read",
        json!({"file": target_arg, "lines": "1-2", "mint_token": true}),
    );
    assert!(!error, "read must succeed: {read}");
    let revision = read["revision"].as_str().expect("revision").to_string();
    assert!(
        read["selection_token"].is_string(),
        "selection token minted"
    );

    let (replaced, error) = server.call(
        "uni_edit_replace",
        json!({
            "file": target_arg,
            "old": "alpha-marker",
            "new": "alpha-prime",
            "expect_hash": revision,
        }),
    );
    assert!(!error, "hash replace must succeed: {replaced}");
    let proof = replaced["successor_proof"]
        .as_str()
        .expect("proof")
        .to_string();

    let (chained, error) = server.call(
        "uni_edit_replace",
        json!({
            "file": target_arg,
            "text": "delta-marker",
            "successor_proof": proof,
        }),
    );
    assert!(!error, "proof-chained replace must succeed: {chained}");
    let chained_revision = chained["revision"]
        .as_str()
        .expect("chained revision")
        .to_string();

    // An inline fragment (neither end on a line boundary) succeeds but
    // mints no successor proof; the omission reason is the metric.
    let (inline, error) = server.call(
        "uni_edit_replace",
        json!({
            "file": target_arg,
            "old": "lta-mar",
            "new": "lta-prim",
            "expect_hash": chained_revision,
        }),
    );
    assert!(!error, "inline replace must succeed: {inline}");
    assert_eq!(
        inline["successor_proof_omitted"]["reason"],
        "non_line_aligned_observed_scope"
    );

    let (stale, error) = server.call(
        "uni_edit_replace",
        json!({
            "file": target_arg,
            "old": "delta-marker",
            "new": "ignored",
            "expect_hash": revision,
        }),
    );
    assert!(error, "stale replace must fail");
    assert_eq!(stale["error"], "hash_mismatch");

    // Doctor surfaces the side-channel state as a status object.
    let (doctor_payload, error) = server.call("uni_edit_doctor", json!({"file": target_arg}));
    assert!(!error, "doctor runs: {doctor_payload}");
    assert_eq!(doctor_payload["telemetry"]["active"], true);
    assert!(
        doctor_payload["telemetry"]["events"].as_u64().unwrap() >= 6,
        "events counted so far"
    );
    assert!(doctor_payload["telemetry"]["dir"].is_string());

    // Clean exit so session_end lands and the buffer flushes.
    drop(server.stdin);
    let exited = server
        .child
        .wait()
        .expect("server exits after stdin closes");
    assert!(exited.success(), "clean exit, got {exited}");

    let log_files: Vec<PathBuf> = std::fs::read_dir(&logs)
        .expect("log dir")
        .map(|entry| entry.expect("entry").path())
        .collect();
    assert_eq!(log_files.len(), 1, "one per-process log file");
    assert!(
        log_files[0]
            .file_name()
            .expect("name")
            .to_string_lossy()
            .starts_with("mcp-")
    );
    let raw = std::fs::read_to_string(&log_files[0]).expect("read log");
    assert!(
        !raw.contains("alpha-marker") && !raw.contains("delta-marker") && !raw.contains("lta-prim"),
        "file text must never reach the telemetry log"
    );
    let events: Vec<Map<String, Value>> = raw
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is NDJSON"))
        .collect();
    let kinds: Vec<&str> = events.iter().map(|e| e["ev"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        vec![
            "session_start",
            "call",
            "call",
            "call",
            "call",
            "call",
            "call",
            "call",
            "session_end"
        ]
    );
    for event in &events {
        assert_eq!(event["v"], 1, "schema version");
        assert!(event["ts"].as_u64().is_some());
        assert!(event["seq"].as_u64().is_some());
        assert!(event["pid"].as_u64().is_some());
    }
    assert_eq!(events[0]["surface"], "mcp");
    assert_eq!(events[0]["client"]["name"], "telemetry-tap-test");
    assert_eq!(events[0]["client"]["version"], "9.9.0");

    let calls = &events[1..8];
    let tools: Vec<&str> = calls.iter().map(|e| e["tool"].as_str().unwrap()).collect();
    assert_eq!(
        tools,
        vec![
            "uni_edit_create",
            "uni_edit_read",
            "uni_edit_replace",
            "uni_edit_replace",
            "uni_edit_replace",
            "uni_edit_replace",
            "uni_edit_doctor",
        ]
    );
    let oks: Vec<bool> = calls.iter().map(|e| e["ok"].as_bool().unwrap()).collect();
    assert_eq!(oks, vec![true, true, true, true, true, false, true]);
    let credentials: Vec<&str> = calls
        .iter()
        .map(|e| e["credential"].as_str().unwrap())
        .collect();
    assert_eq!(
        credentials,
        vec![
            "none",
            "none",
            "hash",
            "successor_proof",
            "hash",
            "hash",
            "none",
        ]
    );
    assert_eq!(calls[5]["error_code"], "hash_mismatch");
    // A95 (ADR-0078): a failed call logs the same path spelling as the
    // successful ones, so recovery can be matched offline.
    assert_eq!(calls[5]["path"], calls[4]["path"], "one spelling per file");
    for call in calls {
        assert!(call["resp_bytes"].as_u64().unwrap() > 0);
        assert!(call["dur_ms"].as_u64().is_some());
        // The wire size is at least the logical payload, and the content
        // mode of the server process is recorded.
        assert!(call["wire_bytes"].as_u64().unwrap() >= call["resp_bytes"].as_u64().unwrap());
        assert_eq!(call["content"], "summary");
    }
    for call in &calls[..6] {
        assert!(call["path"].is_string(), "resolved path on success");
    }
    assert!(
        calls[4]["proof_omitted"] == "non_line_aligned_observed_scope",
        "inline omission reason recorded"
    );
    assert!(
        calls[2].get("proof_omitted").is_none(),
        "proof-minting write has no omission reason"
    );
    // A95 (ADR-0078): an error event resolves the requested path the way a
    // success reports it, instead of logging the raw argument.
    assert_eq!(
        std::fs::canonicalize(calls[5]["path"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&target).unwrap(),
        "error events log the resolved requested path"
    );
    // Proof lifecycle: the digest emitted by the hash-bound write is the
    // digest the chained write presented.
    let emitted = calls[2]["proof_emitted"].as_str().expect("emitted digest");
    let consumed = calls[3]["proof_consumed"]
        .as_str()
        .expect("consumed digest");
    assert_eq!(emitted, consumed);
    assert_eq!(emitted.len(), 12);
    assert!(
        calls[2]["proof_bytes"].as_u64().unwrap() > 200,
        "successor proof byte length recorded"
    );
    assert!(calls[1]["proof_emitted"].is_string(), "read token digest");
    assert!(calls[1]["proof_bytes"].as_u64().unwrap() > 0);
    assert!(calls[2]["rev"].is_string(), "revision recorded");

    let _ = std::fs::remove_dir_all(&logs);
    let _ = std::fs::remove_dir_all(&work);
}

/// Review issue 4: a find read with multiple matches emits one candidate
/// token per match; the telemetry event must carry every digest and the
/// summed bytes, a later candidate-token replace records its consumption,
/// and no raw token ever reaches the log.
#[test]
fn candidate_tokens_are_counted_as_emitted_credentials() {
    let work = workspace("candidates");
    let logs = std::env::temp_dir().join(format!(
        "uni-edit-telemetry-candidates-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&logs);
    let target = work.join("c.txt");
    let target_arg = target.to_string_lossy().to_string();

    let mut server = Server::spawn(&logs.to_string_lossy());
    server.initialize();
    let _ = server.call(
        "uni_edit_create",
        json!({"file": target_arg, "content": "one target two target three\n"}),
    );
    let (read, error) = server.call(
        "uni_edit_read",
        json!({"file": target_arg, "find": "target"}),
    );
    // The ambiguous-match result is framed as an error yet carries the
    // candidate tokens that resolve it; emission extraction is
    // payload-based, so the telemetry must still count them.
    assert!(error, "ambiguous find is error-framed: {read}");
    let candidates = read["candidates"].as_array().unwrap().clone();
    assert_eq!(candidates.len(), 2, "two matches, two candidate tokens");
    let first_token = candidates[0]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();

    let (replaced, error) = server.call(
        "uni_edit_replace",
        json!({"file": target_arg, "candidate_token": first_token,
               "text": "one TARGET two target three\n"}),
    );
    assert!(!error, "candidate replace must succeed: {replaced}");

    drop(server.stdin);
    let exited = server.child.wait().expect("server exits");
    assert!(exited.success(), "clean exit, got {exited}");

    let log_files: Vec<PathBuf> = std::fs::read_dir(&logs)
        .expect("log dir")
        .map(|entry| entry.expect("entry").path())
        .collect();
    assert_eq!(log_files.len(), 1);
    let raw = std::fs::read_to_string(&log_files[0]).expect("read log");
    assert!(
        !raw.contains(&first_token),
        "raw candidate tokens must never reach the telemetry log"
    );
    let events: Vec<Map<String, Value>> = raw
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is NDJSON"))
        .collect();
    let read_event = events
        .iter()
        .find(|event| event.get("tool") == Some(&json!("uni_edit_read")))
        .expect("read event")
        .clone();
    let digests = read_event["proof_digests"].as_array().unwrap().clone();
    assert_eq!(digests.len(), 2, "both candidate digests recorded");
    assert_eq!(read_event["proof_emitted_count"], json!(2));
    assert!(
        read_event["proof_bytes"].as_u64().unwrap() > 0,
        "summed candidate token bytes recorded"
    );
    let replace_event = events
        .iter()
        .find(|event| event.get("tool") == Some(&json!("uni_edit_replace")))
        .expect("replace event")
        .clone();
    let consumed = replace_event["proof_consumed"].as_str().unwrap();
    assert!(
        digests.iter().any(|digest| *digest == json!(consumed)),
        "consumed digest must match one of the emitted digests"
    );
    let _ = std::fs::remove_dir_all(&logs);
    let _ = std::fs::remove_dir_all(&work);
}
