//! Typed MCP stdio transport integration tests (ADR-0056).
//!
//! Every test drives the real `uni-edit-mcp` child process over newline-
//! delimited JSON-RPC, counting actual tool calls, so transport framing,
//! error resilience, call-count budgets, and pre-write refusal behavior are
//! exercised end to end.

use std::io::{BufRead, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

struct Server {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    calls: usize,
    max_call_ms: u128,
    max_response_bytes: usize,
}

impl Server {
    fn spawn() -> Self {
        Self::spawn_with_env(&[])
    }

    fn spawn_with_env(extra_env: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_uni-edit-mcp"));
        // The suite asserts on structuredContent, so it pins the `summary`
        // content mode (ADR-0074). A test that sets the legacy variable or
        // a mode of its own replaces the pin.
        command
            .env("UNI_EDIT_TYPED_CONTENT", "summary")
            .env_remove("UNI_EDIT_TYPED_LEGACY_TEXT")
            .env_remove("UNI_EDIT_TYPED_MAX_CONTENT_BYTES");
        for (key, value) in extra_env {
            if *key == "UNI_EDIT_TYPED_LEGACY_TEXT" {
                command.env_remove("UNI_EDIT_TYPED_CONTENT");
            }
            command.env(key, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn uni-edit-mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            calls: 0,
            max_call_ms: 0,
            max_response_bytes: 0,
        }
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.calls += 1;
        let id = self.calls;
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        });
        let call_start = std::time::Instant::now();
        writeln!(self.stdin, "{request}").expect("write request");
        self.stdin.flush().expect("flush request");
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .expect("read response line");
        let response: Value = serde_json::from_str(line.trim()).expect("response is valid JSON");
        assert_eq!(response["id"], json!(id), "response id must match request");
        self.max_call_ms = self.max_call_ms.max(call_start.elapsed().as_millis());
        self.max_response_bytes = self.max_response_bytes.max(line.len());
        response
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

    fn result_of(&mut self, name: &str, arguments: Value) -> (Value, bool) {
        let response = self.call(name, arguments);
        let result = response
            .get("result")
            .unwrap_or_else(|| panic!("missing result: {response}"));
        let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
        let structured = result
            .get("structuredContent")
            .cloned()
            .expect("structuredContent");
        (structured, is_error)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Workspace(PathBuf);

impl Workspace {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "uni-edit-typed-stdio-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn abs(&self, name: &str) -> String {
        self.file(name).to_string_lossy().to_string()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read_revision(payload: &Value) -> String {
    payload
        .get("revision")
        .and_then(Value::as_str)
        .expect("read revision")
        .to_string()
}

#[test]
fn parse_error_is_answered_and_the_next_request_still_succeeds() {
    let mut server = Server::spawn();
    server.send_raw("{not json");
    let first = server.read_raw_response().expect("parse error response");
    assert_eq!(first["error"]["code"], json!(-32700));

    let workspace = Workspace::new("framing");
    std::fs::write(workspace.file("a.txt"), "body\n").unwrap();
    let (payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "lines": "1-1"}),
    );
    assert!(!is_error);
    assert!(payload["revision"].is_string());
    assert_eq!(server.calls, 1);
}

#[test]
fn stale_multibyte_candidate_token_is_structured_and_service_survives() {
    // F06: multibyte-adjacent spans and malformed tokens must produce
    // structured errors over real stdio, never a panic that kills the server
    // before the next request.
    let mut server = Server::spawn();
    let workspace = Workspace::new("f06-cjk");
    std::fs::write(workspace.file("a.txt"), "中\n中\n").unwrap();
    let (payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "find": "中"}),
    );
    assert!(is_error, "repeated anchor read is an ambiguity error");
    let candidates = payload["candidates"]
        .as_array()
        .expect("candidates array on ambiguity");
    assert_eq!(candidates.len(), 2);
    let token = candidates[1]["candidate_token"].as_str().expect("token");

    // The token selects exactly the second candidate.
    let (payload, is_error) = server.result_of(
        "uni_edit_replace",
        json!({
            "file": workspace.abs("a.txt"),
            "candidate_token": token,
            "text": "X",
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(
        std::fs::read_to_string(workspace.file("a.txt")).unwrap(),
        "中\nX\n"
    );

    // A malformed token on the same service returns a structured error and
    // the next request still succeeds.
    let (payload, is_error) = server.result_of(
        "uni_edit_replace",
        json!({
            "file": workspace.abs("a.txt"),
            "candidate_token": "uect1.bogus.bogus",
            "text": "Y",
        }),
    );
    assert!(is_error);
    assert_eq!(payload["ok"], json!(false));
    assert!(payload["error"].is_string());
    let (payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "lines": "1-2"}),
    );
    assert!(!is_error);
    assert!(payload["revision"].is_string());
}

#[test]
fn continuation_read_mints_a_token_that_edits_without_re_path() {
    // F13: a continuation observation carries no file/config arguments and
    // must still mint a selection token bound from the continuation itself.
    let mut server = Server::spawn();
    let workspace = Workspace::new("f13-continuation");
    let body: String = (1..=200)
        .map(|line| format!("line{line:04} payload\n"))
        .collect();
    std::fs::write(workspace.file("a.txt"), &body).unwrap();

    let (first, is_error) = server.result_of(
        "uni_edit_read",
        // ADR-0074: max_bytes bounds the whole serialized result, including
        // the selection token the continuation page is asked to mint.
        json!({"file": workspace.abs("a.txt"), "max_bytes": 3000}),
    );
    assert!(!is_error, "{first}");
    assert_eq!(first["truncated"], json!(true));
    let continuation = first["continuation"]
        .as_str()
        .expect("continuation token")
        .to_string();

    let (second, is_error) = server.result_of(
        "uni_edit_read",
        json!({"continuation": continuation, "mint_token": true}),
    );
    assert!(!is_error, "{second}");
    let token = second["selection_token"]
        .as_str()
        .expect("continuation observation must mint a selection token")
        .to_string();
    assert!(
        token.starts_with("uest1."),
        "token must be a selection token: {token}"
    );

    // The token's covered lines match the returned lines exactly.
    let lines = second["lines"].as_array().expect("lines array");
    let first_line = lines.first().unwrap()["number"].as_i64().unwrap();
    let last_line = lines.last().unwrap()["number"].as_i64().unwrap();
    let (payload, is_error) = server.result_of(
        "uni_edit_replace",
        json!({
            "file": workspace.abs("a.txt"),
            "selection_token": token,
            "text": "REPLACED\n",
        }),
    );
    assert!(!is_error, "{payload}");
    let after = std::fs::read_to_string(workspace.file("a.txt")).unwrap();
    let mut expected = String::new();
    for line in 1..=200 {
        if line == first_line {
            // The token's whole returned span collapses into the new text.
            expected.push_str(
                "REPLACED
",
            );
        } else if !(first_line..=last_line).contains(&line) {
            expected.push_str(&format!(
                "line{line:04} payload
"
            ));
        }
    }
    assert_eq!(after, expected);
}

#[test]
fn large_replacement_is_written_and_reported_without_echo() {
    // F10, amended by ADR-0073: the pre-write budget guard measures the
    // projected typed result, and a produced span above the echo cap is
    // reported by line numbers, so a large replacement is a legal write
    // with a small response instead of a `response_too_large` refusal.
    let mut server = Server::spawn();
    let workspace = Workspace::new("f10-budget");
    std::fs::write(workspace.file("a.txt"), "old\n").unwrap();

    let (read_payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "lines": "1-1"}),
    );
    assert!(!is_error);
    let revision = read_revision(&read_payload);

    let huge_new = "x".repeat(70_000);
    let (payload, is_error) = server.result_of(
        "uni_edit_apply",
        json!({
            "file": workspace.abs("a.txt"),
            "edits": [{"old": "old", "new": huge_new}],
            "expect_hash": revision,
        }),
    );
    assert!(!is_error, "a large replacement must be written: {payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["changed_range"]["text_omitted"], json!(true));
    assert!(payload["changed_range"].get("text").is_none());
    assert_eq!(
        payload["successor_proof_omitted"]["reason"],
        json!("changed_range_not_echoed")
    );
    assert_eq!(
        std::fs::read_to_string(workspace.file("a.txt"))
            .unwrap()
            .len(),
        70_001
    );
}

#[test]
fn legacy_spec_apply_large_replacement_is_written_with_a_small_response() {
    // R02, amended by ADR-0073: the legacy spec= apply entry plans the typed
    // response before publication like every budgeted write path. Its
    // response carries no echoed text, so a large replacement fits.
    let mut server = Server::spawn();
    let workspace = Workspace::new("r02-legacy-budget");
    std::fs::write(workspace.file("a.txt"), "old\n").unwrap();
    let (read_payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "lines": "1-1"}),
    );
    assert!(!is_error);
    let spec = json!({
        "file": workspace.abs("a.txt"),
        "expect_hash": read_revision(&read_payload),
        "edits": [{"type": "replace", "old": "old", "new": "x".repeat(70_000)}],
    });
    let (payload, is_error) = server.result_of(
        "uni_edit_apply",
        json!({"spec": serde_json::to_string(&spec).unwrap()}),
    );
    assert!(!is_error, "a large legacy apply must be written: {payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(
        std::fs::read_to_string(workspace.file("a.txt"))
            .unwrap()
            .len(),
        70_001
    );
}

#[test]
fn legacy_batch_apply_oversized_response_is_refused_before_write() {
    // R02 (batch): a legacy v2 batch whose typed response cannot fit the
    // frozen budget must be refused before any file is staged or committed.
    let mut server = Server::spawn();
    let workspace = Workspace::new("r02-legacy-batch");
    let count = 120usize;
    for index in 0..count {
        std::fs::write(workspace.file(&format!("n{index:03}.txt")), "old\n").unwrap();
    }
    let (read_payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("n000.txt"), "lines": "1-1"}),
    );
    assert!(!is_error);
    let revision = read_revision(&read_payload);
    let files: Vec<Value> = (0..count)
        .map(|index| {
            json!({
                "file": workspace.abs(&format!("n{index:03}.txt")),
                "expect_hash": revision,
                "edits": [{"type": "replace", "old": "old", "new": "new"}],
            })
        })
        .collect();
    let spec = json!({"version": 2, "files": files});
    let (payload, is_error) = server.result_of(
        "uni_edit_apply",
        json!({"spec": serde_json::to_string(&spec).unwrap()}),
    );
    assert!(is_error, "oversized batch response must be refused");
    assert_eq!(payload["error"], json!("response_too_large"));
    assert_eq!(
        std::fs::read_to_string(workspace.file("n000.txt")).unwrap(),
        "old\n",
        "the first file must be unchanged after the budget refusal"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.file(&format!("n{:03}.txt", count - 1))).unwrap(),
        "old\n",
        "the last file must be unchanged after the budget refusal"
    );
}

#[test]
fn f02_unique_replace_without_revision_is_refused_over_stdio() {
    let mut server = Server::spawn();
    let workspace = Workspace::new("f02-stdio");
    std::fs::write(workspace.file("a.txt"), "old\n").unwrap();
    let (payload, is_error) = server.result_of(
        "uni_edit_apply",
        json!({
            "file": workspace.abs("a.txt"),
            "edits": [{"old": "old", "new": "new"}],
        }),
    );
    assert!(is_error);
    assert_eq!(payload["error"], json!("hash_required"));
    assert_eq!(
        std::fs::read_to_string(workspace.file("a.txt")).unwrap(),
        "old\n"
    );

    // A dry_run preview is still a revision-bound edit: it must refuse before
    // any candidate is produced, and the file must stay untouched.
    let (payload, is_error) = server.result_of(
        "uni_edit_apply",
        json!({
            "file": workspace.abs("a.txt"),
            "edits": [{"old": "old", "new": "new"}],
            "dry_run": true,
        }),
    );
    assert!(is_error);
    assert_eq!(payload["error"], json!("hash_required"));
    assert_eq!(
        std::fs::read_to_string(workspace.file("a.txt")).unwrap(),
        "old\n"
    );
}

#[test]
fn error_responses_correlate_ids_and_classify_failures() {
    // R10: every JSON-RPC error response echoes the request id, and failure
    // classes stay distinguishable (transport errors vs tool business
    // errors carried as isError results).
    let mut server = Server::spawn();
    let workspace = Workspace::new("r10-errors");

    // A tool business failure is an isError result carrying the structured
    // error code, correlated by id.
    let response = server.call(
        "uni_edit_read",
        json!({"file": workspace.abs("missing.txt")}),
    );
    assert_eq!(response["id"], json!(server.calls));
    assert_eq!(response["result"]["isError"], json!(true));
    assert_eq!(response["result"]["structuredContent"]["ok"], json!(false));
    assert!(response["result"]["structuredContent"]["error"].is_string());

    // An unknown method is a JSON-RPC error echoing the request id.
    server.send_raw(r#"{"jsonrpc":"2.0","id":7,"method":"no_such_method","params":{}}"#);
    let response = server.read_raw_response().expect("method error response");
    assert_eq!(response["id"], json!(7));
    assert_eq!(response["error"]["code"], json!(-32601));

    // A malformed line is a parse error; per JSON-RPC its id is null, and
    // the next request still correlates correctly.
    server.send_raw("{not json");
    let response = server.read_raw_response().expect("parse error response");
    assert_eq!(response["error"]["code"], json!(-32700));
    assert!(response["id"].is_null());
    let (payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("missing.txt")}),
    );
    assert!(is_error);
    assert_eq!(payload["error"], json!("file_not_found"));
}

#[test]
fn e4_three_edits_complete_in_two_typed_calls() {
    // E4 acceptance: one establishing read provides all evidence for three
    // non-overlapping edits, and one transactional commit completes them.
    let mut server = Server::spawn();
    let workspace = Workspace::new("e4-two-calls");
    std::fs::write(
        workspace.file("a.txt"),
        "alpha-001\nalpha-002\nalpha-003\ntail\n",
    )
    .unwrap();

    let (read_payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "lines": "1-3"}),
    );
    assert!(!is_error);
    let revision = read_revision(&read_payload);
    assert_eq!(server.calls, 1);

    let (payload, is_error) = server.result_of(
        "uni_edit_apply",
        json!({
            "file": workspace.abs("a.txt"),
            "edits": [
                {"old": "alpha-001", "new": "beta-001"},
                {"old": "alpha-002", "new": "beta-002"},
                {"old": "alpha-003", "new": "beta-003"},
            ],
            "expect_hash": revision,
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(server.calls, 2, "E4 budget: two typed calls in total");
    assert_eq!(
        std::fs::read_to_string(workspace.file("a.txt")).unwrap(),
        "beta-001\nbeta-002\nbeta-003\ntail\n"
    );
    assert!(payload["successor_proof"].is_string());
}

#[test]
fn resolver_candidates_carry_bounded_previews() {
    // E7: ambiguity candidates must be distinguishable in budget, with an
    // explicit truncation flag when clipped.
    let mut server = Server::spawn();
    let workspace = Workspace::new("e7-preview");
    let marker_line = format!("{}needle\n", "z".repeat(400));
    std::fs::write(
        workspace.file("a.txt"),
        format!("first needle\nsecond needle\n{marker_line}"),
    )
    .unwrap();
    let (payload, is_error) = server.result_of(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "find": "needle"}),
    );
    assert!(is_error, "repeated needle is an ambiguity error");
    let locations = payload["locations"].as_array().expect("locations");
    assert!(locations.len() >= 2);
    assert_eq!(locations[0]["preview"], json!("first needle"));
    assert_eq!(locations[2]["preview_truncated"], json!(true));
    let preview = locations[2]["preview"].as_str().unwrap();
    assert!(preview.starts_with("zzz"), "{preview}");
    assert!(
        preview.len() <= 240,
        "preview must stay within the frozen bound"
    );
}

#[test]
fn frozen_typed_call_budgets_are_met_by_the_eight_workflows() {
    // E0 measurement over the real typed transport: each representative
    // workflow must complete within its frozen call budget
    // (corpus/typed_contract.json `budgets`), inside the per-call latency
    // ceiling, and every response within the typed result budget.
    let budgets = [
        ("known-range-replace", 2usize),
        ("unknown-anchor-replace", 2),
        ("repeated-anchor-select", 2),
        ("stale-patch-recover", 2),
        ("three-edits-one-file", 2),
        ("write-then-write", 3),
        ("version-bump", 1),
        ("create-and-batch", 3),
    ];
    // The frozen per-call warm-latency ceiling comes from the typed contract.
    let contract: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../corpus/typed_contract.json"
        ))
        .expect("read typed contract"),
    )
    .expect("typed contract is valid JSON");
    let ceiling = contract["limits"]["latency_ceiling_ms_per_call"]
        .as_u64()
        .expect("limits.latency_ceiling_ms_per_call") as u128;
    let result_budget = contract["limits"]["typed_result_max_bytes"]
        .as_u64()
        .expect("limits.typed_result_max_bytes") as usize;
    for (workflow, budget) in budgets {
        let start = std::time::Instant::now();
        let (calls, max_call_ms, max_response_bytes) = run_workflow(workflow);
        let elapsed = start.elapsed();
        assert!(
            calls <= budget,
            "workflow {workflow} used {calls} calls, budget is {budget}"
        );
        // Every real stdio response must fit the frozen typed result budget.
        assert!(
            max_response_bytes <= result_budget,
            "workflow {workflow} response used {max_response_bytes} bytes, budget is {result_budget}"
        );
        // Warm per-call latency: each tool call must meet the frozen ceiling
        // on its own; cold server spawn and fixture setup are excluded.
        assert!(
            max_call_ms <= ceiling,
            "workflow {workflow} warm call took {max_call_ms}ms, ceiling is {ceiling}ms"
        );
        assert!(
            elapsed.as_millis() <= ceiling * calls as u128,
            "workflow {workflow} exceeded the latency ceiling: {elapsed:?}"
        );
    }
}

fn run_workflow(workflow: &str) -> (usize, u128, usize) {
    let mut server = Server::spawn();
    let workspace = Workspace::new(workflow);
    let lines: String = (1..=40)
        .map(|line| format!("alpha-{line:03} payload\n"))
        .collect();
    match workflow {
        "known-range-replace" => {
            std::fs::write(workspace.file("a.txt"), &lines).unwrap();
            let (read, _) = server.result_of(
                "uni_edit_read",
                json!({"file": workspace.abs("a.txt"), "lines": "1-3"}),
            );
            let (payload, is_error) = server.result_of(
                "uni_edit_replace",
                json!({
                    "file": workspace.abs("a.txt"),
                    "old": "alpha-002",
                    "new": "beta-002",
                    "expect_hash": read_revision(&read),
                }),
            );
            assert!(!is_error, "{payload}");
        }
        "unknown-anchor-replace" => {
            std::fs::write(workspace.file("a.txt"), &lines).unwrap();
            let (read, _) = server.result_of(
                "uni_edit_read",
                json!({"file": workspace.abs("a.txt"), "find": "alpha-007"}),
            );
            let (payload, is_error) = server.result_of(
                "uni_edit_replace",
                json!({
                    "file": workspace.abs("a.txt"),
                    "old": "alpha-007",
                    "new": "found-007",
                    "expect_hash": read_revision(&read),
                }),
            );
            assert!(!is_error, "{payload}");
        }
        "repeated-anchor-select" => {
            std::fs::write(workspace.file("a.txt"), "dup one\ndup two\ndup three\n").unwrap();
            let (read, is_error) = server.result_of(
                "uni_edit_read",
                json!({"file": workspace.abs("a.txt"), "find": "dup"}),
            );
            assert!(is_error, "repeated anchor must return candidates");
            let token = read["candidates"][1]["candidate_token"]
                .as_str()
                .expect("second candidate token")
                .to_string();
            let (payload, is_error) = server.result_of(
                "uni_edit_replace",
                json!({
                    "file": workspace.abs("a.txt"),
                    "candidate_token": token,
                    "text": "dup TWO",
                }),
            );
            assert!(!is_error, "{payload}");
        }
        "stale-patch-recover" => {
            std::fs::write(workspace.file("a.txt"), &lines).unwrap();
            let (read, _) = server.result_of(
                "uni_edit_read",
                json!({"file": workspace.abs("a.txt"), "lines": "1-3"}),
            );
            let stale = "@@ -5,1 +5,1 @@\n-alpha-009 payload\n+recovered 009\n";
            let (payload, is_error) = server.result_of(
                "uni_edit_resolve_patch",
                json!({
                    "file": workspace.abs("a.txt"),
                    "diff": stale,
                    "expect_hash": read_revision(&read),
                }),
            );
            assert!(!is_error, "{payload}");
            assert!(payload["resolved_diff"].is_string());
        }
        "three-edits-one-file" => {
            std::fs::write(workspace.file("a.txt"), &lines).unwrap();
            let (read, _) = server.result_of(
                "uni_edit_read",
                json!({"file": workspace.abs("a.txt"), "lines": "1-3"}),
            );
            let (payload, is_error) = server.result_of(
                "uni_edit_apply",
                json!({
                    "file": workspace.abs("a.txt"),
                    "edits": [
                        {"old": "alpha-001", "new": "beta-001"},
                        {"old": "alpha-002", "new": "beta-002"},
                        {"old": "alpha-003", "new": "beta-003"},
                    ],
                    "expect_hash": read_revision(&read),
                }),
            );
            assert!(!is_error, "{payload}");
        }
        "write-then-write" => {
            std::fs::write(workspace.file("a.txt"), &lines).unwrap();
            let (read, _) = server.result_of(
                "uni_edit_read",
                json!({"file": workspace.abs("a.txt"), "lines": "1-2"}),
            );
            let revision = read_revision(&read);
            let (first, is_error) = server.result_of(
                "uni_edit_replace",
                json!({
                    "file": workspace.abs("a.txt"),
                    "old": "alpha-001",
                    "new": "gamma-001",
                    "expect_hash": revision,
                }),
            );
            assert!(!is_error, "{first}");
            let next_revision = first["revision"].as_str().expect("new revision");
            let (second, is_error) = server.result_of(
                "uni_edit_replace",
                json!({
                    "file": workspace.abs("a.txt"),
                    "old": "alpha-002",
                    "new": "gamma-002",
                    "expect_hash": next_revision,
                }),
            );
            assert!(!is_error, "{second}");
        }
        "version-bump" => {
            std::fs::write(
                workspace.0.join(".uni-edit.toml"),
                "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\nquick_replace = true\n",
            )
            .unwrap();
            std::fs::write(workspace.file("app.cfg"), "name = demo\nversion = 1\n").unwrap();
            let (payload, is_error) = server.result_of(
                "uni_edit_replace",
                json!({
                    "file": workspace.abs("app.cfg"),
                    "old": "version = 1",
                    "new": "version = 2",
                }),
            );
            assert!(!is_error, "{payload}");
        }
        "create-and-batch" => {
            std::fs::write(workspace.file("b.txt"), "shared body\n").unwrap();
            let (created, is_error) = server.result_of(
                "uni_edit_create",
                json!({"file": workspace.abs("c.txt"), "content": "created payload\n"}),
            );
            assert!(!is_error, "{created}");
            let (read, _) = server.result_of(
                "uni_edit_read",
                json!({"file": workspace.abs("b.txt"), "lines": "1-1"}),
            );
            let spec = json!({
                "file": workspace.abs("b.txt"),
                "expect_hash": read_revision(&read),
                "edits": [{"type": "replace", "old": "shared body\n", "new": "shared body edited\n"}],
            });
            let (payload, is_error) = server.result_of(
                "uni_edit_apply",
                json!({"spec": serde_json::to_string(&spec).unwrap()}),
            );
            assert!(!is_error, "{payload}");
        }
        other => panic!("unknown workflow {other}"),
    }
    (server.calls, server.max_call_ms, server.max_response_bytes)
}

#[test]
fn summary_mode_content_text_is_one_line_and_legacy_text_restores_the_json() {
    // A80/P4, amended by ADR-0074: in the `summary` content mode (pinned by
    // this suite; no longer the default) content[0].text is a one-line
    // summary for hosts that forward structuredContent to the model.
    // UNI_EDIT_TYPED_LEGACY_TEXT=1 still selects the full JSON copy.
    let mut server = Server::spawn();
    let workspace = Workspace::new("content-summary");
    std::fs::write(workspace.file("a.txt"), "alpha\nbeta\ngamma\n").unwrap();

    fn content_text(response: &Value) -> String {
        response["result"]["content"][0]["text"]
            .as_str()
            .expect("content text")
            .to_string()
    }
    fn assert_summary(text: &str) {
        assert!(!text.contains('{'), "summary must be brace-free: {text}");
        assert!(!text.contains('\n'), "summary must be one line: {text:?}");
        assert!(!text.contains('\r'), "summary must be one line: {text:?}");
        assert!(
            text.len() < 200,
            "summary too long ({}): {text}",
            text.len()
        );
    }

    let response = server.call(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "lines": "1-3"}),
    );
    let revision = response["result"]["structuredContent"]["revision"]
        .as_str()
        .expect("read revision")
        .to_string();
    let text = content_text(&response);
    assert_summary(&text);
    assert!(text.starts_with("ok revision="), "{text}");
    assert!(text.contains("lines=3"), "{text}");
    assert!(text.contains("path="), "{text}");
    assert!(
        !text.contains(r"\\?\"),
        "verbatim prefix must not leak: {text}"
    );

    let response = server.call(
        "uni_edit_replace",
        json!({
            "file": workspace.abs("a.txt"),
            "old": "beta",
            "new": "BETA",
            "expect_hash": revision
        }),
    );
    let text = content_text(&response);
    assert_summary(&text);
    assert!(text.contains("changed=true"), "{text}");
    assert!(text.contains("successor_proof="), "{text}");

    let response = server.call(
        "uni_edit_create",
        json!({"file": workspace.abs("summary-new.txt"), "content": "created\n"}),
    );
    let text = content_text(&response);
    assert_summary(&text);
    assert!(text.contains("revision="), "{text}");

    let revision = response["result"]["structuredContent"]["revision"]
        .as_str()
        .expect("create revision")
        .to_string();
    let response = server.call(
        "uni_edit_replace",
        json!({
            "file": workspace.abs("summary-new.txt"),
            "old": "missing",
            "new": "found",
            "expect_hash": revision
        }),
    );
    let text = content_text(&response);
    assert_summary(&text);
    assert!(text.starts_with("error=target_not_found "), "{text}");

    // Legacy opt-out: the content text is exactly the payload JSON again.
    let mut legacy = Server::spawn_with_env(&[("UNI_EDIT_TYPED_LEGACY_TEXT", "1")]);
    let response = legacy.call(
        "uni_edit_read",
        json!({"file": workspace.abs("a.txt"), "lines": "1-3"}),
    );
    let text = content_text(&response);
    let structured = response["result"]["structuredContent"].clone();
    assert_eq!(
        serde_json::from_str::<Value>(&text).expect("legacy text is the payload JSON"),
        structured
    );
}

#[test]
fn doctor_verdicts_explain_themselves_in_both_channels() {
    // A84: a config-less directory only warns, the projection names the
    // checked root and each finding, and a failing verdict never
    // summarizes as a bare "ok".
    let mut server = Server::spawn();
    let bare = std::env::temp_dir().join(format!(
        "uni-edit-typed-stdio-doctor-bare-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&bare);
    std::fs::create_dir_all(&bare).unwrap();
    let arguments = json!({"file": bare.to_string_lossy(), "adapter": "standalone"});

    let response = server.call("uni_edit_doctor", arguments.clone());
    let structured = &response["result"]["structuredContent"];
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    let config = structured["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|finding| finding["name"] == "config")
        .expect("config finding");
    assert_eq!(config["status"], json!("warn"));
    assert!(config["message"].as_str().unwrap().contains("unmanaged"));
    assert!(
        structured["root"]
            .as_str()
            .is_some_and(|root| !root.is_empty())
    );
    assert!(text.contains("warnings=config"), "{text}");
    assert_eq!(
        text.starts_with("ok=false"),
        structured["ok"] == json!(false),
        "{text}"
    );

    std::fs::write(bare.join(".uni-edit.toml"), "[defaults\n").unwrap();
    let response = server.call("uni_edit_doctor", arguments);
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(response["result"]["structuredContent"]["ok"], json!(false));
    assert!(text.starts_with("ok=false failures=config"), "{text}");
    let _ = std::fs::remove_dir_all(&bare);
}

#[test]
fn batch_failure_summary_leads_with_the_commit_status() {
    let mut server = Server::spawn();
    let workspace = Workspace::new("batch-status");
    std::fs::write(workspace.file("a.txt"), "one\ntwo\nthree\n").unwrap();
    let target = workspace.abs("a.txt");
    // w2's anchor does not exist: the plan fails before anything is
    // published (ADR-0072), so the status is not_committed.
    let response = server.call(
        "uni_edit_batch",
        json!({"steps": [
            {"id": "r1", "read": {"file": target, "lines": "2-3"}},
            {"id": "w1", "replace": {"file": target, "old": "two\n", "new": "TWO\n", "revision_of": "r1"}},
            {"id": "w2", "replace": {"file": target, "old": "absent\n", "new": "ONE\n", "revision_of": "w1"}},
        ]}),
    );
    assert_eq!(
        response["result"]["structuredContent"]["status"],
        json!("not_committed")
    );
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("error=target_not_found status=not_committed "),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.file("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
}

/// A87 (ADR-0073): scattered edits and large replacements no longer echo the
/// produced text. Field failure 2026-12: two `uni_edit_apply` edits about
/// 300 lines apart returned `response_too_large` because `changed_range`
/// carried the whole hull between them.
#[test]
fn large_changed_ranges_report_line_numbers_instead_of_text() {
    let mut server = Server::spawn();
    let workspace = Workspace::new("echo-cap");
    let mut body = String::new();
    for index in 0..3000 {
        body.push_str(&format!("fixture line {index:05} with some padding text\n"));
    }
    std::fs::write(workspace.file("big.txt"), &body).unwrap();
    let target = workspace.abs("big.txt");
    let read = server.call("uni_edit_read", json!({"file": target, "lines": "1-1"}));
    let revision = read["result"]["structuredContent"]["revision"]
        .as_str()
        .unwrap()
        .to_string();

    // Two edits 2,900 lines apart: one atomic call, a small response.
    let response = server.call(
        "uni_edit_apply",
        json!({"file": target, "expect_hash": revision, "edits": [
            {"old": "fixture line 00010 with some padding text\n", "new": "first edit\n"},
            {"old": "fixture line 02910 with some padding text\n", "new": "second edit\n"},
        ]}),
    );
    assert_eq!(response["result"]["isError"], json!(false), "{response}");
    let payload = &response["result"]["structuredContent"];
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["changed_range"]["line_start"], json!(11));
    assert_eq!(payload["changed_range"]["line_end"], json!(2911));
    assert_eq!(payload["changed_range"]["text_omitted"], json!(true));
    assert!(payload["changed_range"].get("text").is_none());
    assert_eq!(
        payload["changed_ranges"],
        json!([
            {"line_start": 11, "line_end": 11},
            {"line_start": 2911, "line_end": 2911},
        ])
    );
    assert_eq!(
        payload["successor_proof_omitted"]["reason"],
        json!("changed_range_not_echoed")
    );
    let after = std::fs::read_to_string(workspace.file("big.txt")).unwrap();
    assert!(after.contains("first edit\n") && after.contains("second edit\n"));

    // One large replacement: written, not echoed.
    let next = payload["revision"].as_str().unwrap().to_string();
    let big_new: String = (0..200)
        .map(|index| format!("inserted line {index:03}\n"))
        .collect();
    let response = server.call(
        "uni_edit_replace",
        json!({"file": target, "old": "first edit\n", "new": big_new, "expect_hash": next}),
    );
    assert_eq!(response["result"]["isError"], json!(false), "{response}");
    let payload = &response["result"]["structuredContent"];
    assert_eq!(payload["changed_range"]["text_omitted"], json!(true));
    assert_eq!(payload["changed_range"]["line_start"], json!(11));
    assert_eq!(payload["changed_range"]["line_end"], json!(210));
    assert!(payload.get("changed_ranges").is_none());

    // A small edit keeps its echoed text and its successor proof.
    let next = payload["revision"].as_str().unwrap().to_string();
    let response = server.call(
        "uni_edit_replace",
        json!({"file": target, "old": "second edit\n", "new": "tiny\n", "expect_hash": next}),
    );
    let payload = &response["result"]["structuredContent"];
    assert_eq!(payload["changed_range"]["text"], json!("tiny\n"));
    assert!(payload["successor_proof"].as_str().is_some());
}
