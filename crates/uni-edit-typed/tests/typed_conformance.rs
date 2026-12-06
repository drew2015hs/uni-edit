//! Typed transport conformance (ADR-0056/ADR-0058) and selection token gates (ADR-0057).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use uni_edit_typed::{ContentMode, Settings, handle_line, handle_line_with};

/// This suite asserts on `structuredContent`, so it pins the `summary`
/// content mode instead of the process environment (ADR-0074).
const SUMMARY: Settings = Settings {
    content: ContentMode::Summary,
    max_content_bytes: None,
};

static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let serial = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-typed-{label}-{serial}"));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        Self { path }
    }

    fn call(&self, name: &str, arguments: Value) -> (Value, bool) {
        let request = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        });
        self.raw_call(&request)
    }

    fn raw_call(&self, request: &Value) -> (Value, bool) {
        let line = handle_line_with(&request.to_string(), &SUMMARY).expect("request must answer");
        let response: Value = serde_json::from_str(&line).unwrap();
        let result = response.get("result").expect("tools/call result");
        let payload = result
            .get("structuredContent")
            .cloned()
            .expect("structured content");
        (
            payload,
            result.get("isError").and_then(Value::as_bool) == Some(true),
        )
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn wp(workspace: &Workspace, name: &str) -> String {
    workspace.path.join(name).to_str().unwrap().to_string()
}

fn strip_typed_advisory(mut payload: Value) -> Value {
    if let Some(object) = payload.as_object_mut() {
        object.remove("selection_token");
        object.remove("resolved_path");
    }
    payload
}

fn assert_resolved_path(payload: &Value, expected: &str) {
    let resolved = payload
        .get("resolved_path")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing resolved_path in {payload}"));
    assert!(
        Path::new(resolved).is_absolute(),
        "resolved_path must be absolute: {resolved}"
    );
    let left = std::fs::canonicalize(resolved).unwrap_or_else(|_| PathBuf::from(resolved));
    let right = std::fs::canonicalize(expected).unwrap_or_else(|_| PathBuf::from(expected));
    assert_eq!(
        left, right,
        "resolved_path mismatch: {resolved} vs {expected}"
    );
}

fn cli_binary() -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(profile_dir) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        candidates.push(profile_dir.join("uni-edit-rs.exe"));
        candidates.push(profile_dir.join("uni-edit-rs"));
    }
    if let Ok(target_dir) = std::env::var("CARGO_TARGET_DIR") {
        let root = PathBuf::from(&target_dir);
        if root.is_absolute() {
            candidates.push(root.join("debug").join("uni-edit-rs.exe"));
            candidates.push(root.join("debug").join("uni-edit-rs"));
        }
        // A relative CARGO_TARGET_DIR is resolved by cargo against its
        // invocation directory, which the test process cannot observe; try
        // every workspace ancestor so the active build dir wins over a
        // stale default target/ that may be locked by a running server.
        for dir in Path::new(env!("CARGO_MANIFEST_DIR")).ancestors() {
            candidates.push(dir.join(&target_dir).join("debug").join("uni-edit-rs.exe"));
            candidates.push(dir.join(&target_dir).join("debug").join("uni-edit-rs"));
        }
    }
    for dir in Path::new(env!("CARGO_MANIFEST_DIR")).ancestors() {
        candidates.push(dir.join("target").join("debug").join("uni-edit-rs.exe"));
        candidates.push(dir.join("target").join("debug").join("uni-edit-rs"));
    }
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .expect("uni-edit-rs binary built in the workspace target directory")
}

fn cli_agent(workspace: &Workspace, args: &[&str]) -> Value {
    let output = Command::new(cli_binary())
        .current_dir(&workspace.path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cli {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    match serde_json::from_slice(&output.stdout) {
        Ok(value) => value,
        Err(error) => panic!(
            "cli {:?} stdout not json: {error}; stdout={:?} stderr={}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

#[test]
fn handshake_tools_list_and_error_framing_follow_jsonrpc() {
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    let response: Value = serde_json::from_str(&handle_line(&init.to_string()).unwrap()).unwrap();
    assert_eq!(response["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(response["result"]["serverInfo"]["name"], "uni-edit");

    let notification = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert!(handle_line(&notification.to_string()).is_none());

    let listing = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    let response: Value =
        serde_json::from_str(&handle_line(&listing.to_string()).unwrap()).unwrap();
    let names: Vec<&str> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 12);
    assert!(names.contains(&"uni_edit_read"));
    assert!(names.contains(&"uni_edit_batch"));
    assert!(names.contains(&"uni_edit_replace"));
    assert!(names.contains(&"uni_edit_resolve_patch"));

    let unknown = json!({"jsonrpc":"2.0","id":3,"method":"resources/list"});
    let response: Value =
        serde_json::from_str(&handle_line(&unknown.to_string()).unwrap()).unwrap();
    assert_eq!(response["error"]["code"], -32601);

    assert!(handle_line("not json {").is_some(), "parse error answered");
}

#[test]
fn tools_list_array_schemas_declare_items() {
    // VS Code compiles tool schemas strictly: one array-typed parameter
    // without items aborts every chat request while the server itself stays
    // healthy (ADR-0066). Guard the whole listing, not past offenders.
    let listing = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    let response: Value =
        serde_json::from_str(&handle_line(&listing.to_string()).unwrap()).unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    fn assert_arrays_have_items(node: &Value, path: &str) {
        if let Some(object) = node.as_object() {
            if object.get("type").and_then(Value::as_str) == Some("array") {
                assert!(
                    object.contains_key("items"),
                    "array schema without items at {path}"
                );
            }
            for (key, value) in object {
                assert_arrays_have_items(value, &format!("{path}.{key}"));
            }
        } else if let Some(items) = node.as_array() {
            for (index, value) in items.iter().enumerate() {
                assert_arrays_have_items(value, &format!("{path}[{index}]"));
            }
        }
    }
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(tool["inputSchema"]["type"], "object", "{name} top level");
        assert_arrays_have_items(&tool["inputSchema"], name);
    }
}

fn listed_tools(settings: &Settings) -> Vec<Value> {
    let listing = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    let response: Value =
        serde_json::from_str(&handle_line_with(&listing.to_string(), settings).unwrap()).unwrap();
    response["result"]["tools"].as_array().unwrap().clone()
}

/// A90 (ADR-0075): one host shows about the first 9,700 characters of the
/// pretty-printed listing, which used to end before `uni_edit_batch`. The
/// six tools of the normal edit path come first and fit with room to spare.
#[test]
fn tools_list_puts_the_edit_path_first_and_within_a_cut_listing() {
    let tools = listed_tools(&SUMMARY);
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        &names[..6],
        &[
            "uni_edit_read",
            "uni_edit_replace",
            "uni_edit_patch",
            "uni_edit_apply",
            "uni_edit_batch",
            "uni_edit_create",
        ]
    );
    let rendered =
        serde_json::to_string_pretty(&json!([{"server_name": "uni-edit", "tools": tools}]))
            .unwrap();
    let seventh = rendered
        .find(&format!("\"name\": \"{}\"", names[6]))
        .expect("seventh tool");
    assert!(
        seventh <= 9000,
        "the six edit-path tools take {seventh} characters of the pretty listing"
    );
    assert!(
        rendered.len() <= 13_500,
        "the whole pretty listing is {} characters",
        rendered.len()
    );
}

/// A90: the listing is written for the agent that reads it. Internal
/// work-item labels stay out, and every parameter of the edit-path tools is
/// explained by its own description or named in the tool description.
#[test]
fn tools_list_text_is_self_describing() {
    let tools = listed_tools(&SUMMARY);
    let text = serde_json::to_string(&tools).unwrap();
    for label in ["ADR-", "E4", "E5", "E6", "E7", "uect1", "A80", "A83"] {
        assert!(
            !text.contains(label),
            "internal label {label} in the listing"
        );
    }
    for tool in &tools[..6] {
        let name = tool["name"].as_str().unwrap();
        let description = tool["description"].as_str().unwrap();
        for (property, schema) in tool["inputSchema"]["properties"].as_object().unwrap() {
            let explained = schema.get("description").is_some()
                || description.contains(property.as_str())
                || matches!(
                    property.as_str(),
                    "config" | "max_tokens" | "max_diff_lines"
                );
            assert!(explained, "{name}.{property} is not explained");
        }
    }
    // The batch step shapes are spelled out, field names included.
    let batch = tools
        .iter()
        .find(|tool| tool["name"] == "uni_edit_batch")
        .unwrap();
    let steps = batch["inputSchema"]["properties"]["steps"]["description"]
        .as_str()
        .unwrap();
    for field in [
        "\"read\"",
        "\"replace\"",
        "\"patch\"",
        "\"diff\"",
        "\"create\"",
        "\"verify\"",
        "revision_of",
        "expect_hash",
        "\"old\"",
        "\"new\"",
    ] {
        assert!(steps.contains(field), "steps description omits {field}");
    }
    // The read description states the output format of the active mode.
    let read_text = listed_tools(&Settings {
        content: ContentMode::Text,
        max_content_bytes: None,
    });
    assert!(
        read_text[0]["description"]
            .as_str()
            .unwrap()
            .contains("NUMBER|text")
    );
    assert!(
        !tools[0]["description"]
            .as_str()
            .unwrap()
            .contains("NUMBER|text")
    );
}

/// A90: hosts that surface server instructions show the workflow in every
/// session, even where no skill is loaded.
#[test]
fn initialize_returns_short_workflow_instructions() {
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    let response: Value = serde_json::from_str(&handle_line(&init.to_string()).unwrap()).unwrap();
    let instructions = response["result"]["instructions"]
        .as_str()
        .expect("instructions");
    assert!(instructions.len() <= 1000, "{} bytes", instructions.len());
    for needle in [
        "uni_edit_read",
        "expect_hash",
        "uni_edit_replace",
        "uni_edit_patch",
        "uni_edit_apply",
        "uni_edit_create",
        "uni_edit_batch",
        "continuation",
        "absolute",
    ] {
        assert!(instructions.contains(needle), "instructions omit {needle}");
    }
}

#[test]
fn read_create_replace_patch_apply_match_cli_presentations() {
    let workspace = Workspace::new("parity");
    std::fs::write(
        workspace.path.join("a.txt"),
        "alpha line
beta line
gamma line
",
    )
    .unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "lines": "2-3"}),
    );
    assert!(!is_error, "{payload}");
    assert_resolved_path(&payload, &wp(&workspace, "a.txt"));
    assert_eq!(
        strip_typed_advisory(payload.clone()),
        cli_agent(&workspace, &["read", "a.txt", "--lines", "2-3", "--agent"])
    );

    let (payload, is_error) = workspace.call(
        "uni_edit_create",
        json!({"file": wp(&workspace, "typed-new.txt"), "content": "created via typed\n"}),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(
        strip_typed_advisory(payload.clone()),
        cli_agent(
            &workspace,
            &[
                "create",
                "cli-new.txt",
                "--content",
                "created via typed\n",
                "--agent"
            ]
        )
    );

    std::fs::write(
        workspace.path.join("typed-r.txt"),
        "alpha line\nbeta line\n",
    )
    .unwrap();
    std::fs::write(workspace.path.join("cli-r.txt"), "alpha line\nbeta line\n").unwrap();
    let revision = cli_agent(
        &workspace,
        &["read", "cli-r.txt", "--lines", "1-2", "--agent"],
    )["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "typed-r.txt"), "old": "beta line", "new": "BETA line", "expect_hash": revision}),
    );
    assert!(!is_error, "{payload}");
    let cli_revision = cli_agent(
        &workspace,
        &["read", "cli-r.txt", "--lines", "1-2", "--agent"],
    )["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let mut typed_replace = strip_typed_advisory(payload.clone());
    let mut cli_replace = cli_agent(
        &workspace,
        &[
            "replace",
            "cli-r.txt",
            "--old",
            "beta line",
            "--new",
            "BETA line",
            "--expect-hash",
            &cli_revision,
            "--agent",
        ],
    );
    // Successor proofs bind path/policy identity; scrub before parity compare.
    for value in [&mut typed_replace, &mut cli_replace] {
        if let Some(object) = value.as_object_mut() {
            object.remove("successor_proof");
        }
    }
    assert_eq!(typed_replace, cli_replace);

    std::fs::write(workspace.path.join("typed-p.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(workspace.path.join("cli-p.txt"), "one\ntwo\nthree\n").unwrap();
    let diff = "--- a/typed-p.txt\n+++ b/typed-p.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n";
    let revision = cli_agent(&workspace, &["read", "typed-p.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let (payload, is_error) = workspace.call(
        "uni_edit_patch",
        json!({"file": wp(&workspace, "typed-p.txt"), "diff": diff, "expect_hash": revision}),
    );
    assert!(!is_error, "{payload}");
    let cli_revision = cli_agent(&workspace, &["read", "cli-p.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let cli_diff = "--- a/cli-p.txt\n+++ b/cli-p.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n";

    std::fs::write(workspace.path.join("cli-diff.patch"), cli_diff).unwrap();
    assert_eq!(
        strip_typed_advisory(payload.clone()),
        cli_agent(
            &workspace,
            &[
                "patch",
                "cli-p.txt",
                "cli-diff.patch",
                "--expect-hash",
                &cli_revision,
                "--agent"
            ]
        )
    );
    assert_eq!(
        std::fs::read(workspace.path.join("typed-p.txt")).unwrap(),
        std::fs::read(workspace.path.join("cli-p.txt")).unwrap()
    );
    let _ = cli_diff;

    std::fs::write(workspace.path.join("typed-a.txt"), "k1\nk2\n").unwrap();
    std::fs::write(workspace.path.join("cli-a.txt"), "k1\nk2\n").unwrap();
    let spec_for = |file: &str, revision: &str| {
        json!({"file": file, "expect_hash": revision,
               "edits": [{"type": "replace", "old": "k1\n", "new": "K1\n"}]})
        .to_string()
    };
    let revision = cli_agent(&workspace, &["read", "typed-a.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({"spec": spec_for(&wp(&workspace, "typed-a.txt"), &revision)}),
    );
    assert!(!is_error, "{payload}");
    let cli_revision = cli_agent(&workspace, &["read", "cli-a.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(
        workspace.path.join("cli-spec.json"),
        spec_for("cli-a.txt", &cli_revision),
    )
    .unwrap();
    let mut typed_apply = strip_typed_advisory(payload.clone());
    let mut cli_apply = cli_agent(&workspace, &["apply", "cli-spec.json", "--agent"]);
    // Successor proofs bind path/policy identity; scrub before parity compare.
    for value in [&mut typed_apply, &mut cli_apply] {
        if let Some(object) = value.as_object_mut() {
            object.remove("successor_proof");
        }
    }
    assert_eq!(typed_apply, cli_apply);

    std::fs::write(
        workspace.path.join("typed-v.txt"),
        "k1
k2
",
    )
    .unwrap();
    std::fs::write(
        workspace.path.join("cli-v.txt"),
        "k1
k2
",
    )
    .unwrap();
    let preview_revision = cli_agent(&workspace, &["read", "typed-v.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let (mut payload, is_error) = workspace.call(
        "uni_edit_preview",
        json!({"spec": spec_for(&wp(&workspace, "typed-v.txt"), &preview_revision), "dry_run": true}),
    );
    assert!(!is_error, "{payload}");
    let cli_revision = cli_agent(&workspace, &["read", "cli-v.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(
        workspace.path.join("cli-preview.json"),
        spec_for("cli-v.txt", &cli_revision),
    )
    .unwrap();
    let mut cli_preview = cli_agent(&workspace, &["preview", "cli-preview.json", "--agent"]);
    // Diff headers embed each file's own path; scrub the differing labels.
    for (value, label) in [(&mut payload, "typed-v"), (&mut cli_preview, "cli-v")] {
        let diff = value["diff"].as_str().unwrap().replace(label, "parity-v");
        value["diff"] = json!(diff);
    }
    assert_eq!(strip_typed_advisory(payload.clone()), cli_preview);

    let (payload, is_error) =
        workspace.call("uni_edit_explain", json!({"file": wp(&workspace, "a.txt")}));
    assert!(!is_error, "{payload}");
    assert_eq!(
        strip_typed_advisory(payload.clone()),
        cli_agent(&workspace, &["explain", "a.txt", "--agent"])
    );
}

fn read_token(workspace: &Workspace, file: &str, lines: &str) -> (String, String) {
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(workspace, file), "lines": lines, "mint_token": true}),
    );
    assert!(!is_error, "{payload}");
    let token = payload["selection_token"]
        .as_str()
        .expect("token emitted")
        .to_string();
    let revision = payload["revision"].as_str().expect("revision").to_string();
    (token, revision)
}

#[test]
fn selection_token_replaces_exactly_without_copying_text() {
    let workspace = Workspace::new("token-ok");
    std::fs::write(
        workspace.path.join("a.txt"),
        "keep A\nchange ME please\nkeep B\n",
    )
    .unwrap();
    let (token, _revision) = read_token(&workspace, "a.txt", "2-2");
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": token, "text": "changed line\n"}),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"keep A\nchanged line\nkeep B\n"
    );
}

#[test]
fn selection_tokens_fail_closed_on_every_drift() {
    let workspace = Workspace::new("token-faults");
    std::fs::write(workspace.path.join("a.txt"), "dup\ndup\ntail\n").unwrap();
    let (token, _revision) = read_token(&workspace, "a.txt", "2-2");

    // Tampered payload: flip one payload character, keep the framing.
    let parts: Vec<&str> = token.split('.').collect();
    let mut payload = base64url_decode(parts[1]);
    payload[0] ^= 0x01;
    let tampered = format!("{}.{}.{}", parts[0], base64url_encode(&payload), parts[2]);
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": tampered, "text": "x\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("invalid_selection_token"));

    // Malformed: truncated token.
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": &token[..token.len() / 2], "text": "x\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("invalid_selection_token"));

    // Cross-path: same bytes at another path cannot satisfy the bound path.
    std::fs::copy(workspace.path.join("a.txt"), workspace.path.join("b.txt")).unwrap();
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "b.txt"), "selection_token": token, "text": "x\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("selection_token_stale"));

    // Replay after a verified write: the revision moved on.
    let (fresh_token, _revision) = read_token(&workspace, "a.txt", "2-2");
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": fresh_token, "text": "replaced\n"}),
    );
    assert!(!is_error, "{payload_value}");
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": fresh_token, "text": "replayed\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("selection_token_stale"));

    // Policy drift: changing the effective rule invalidates the token on the
    // same path (do not cross-contaminate with another workspace path).
    let workspace2 = Workspace::new("token-policy");
    std::fs::write(
        workspace2.path.join("a.txt"),
        "first
second
",
    )
    .unwrap();
    let (token, _revision) = read_token(&workspace2, "a.txt", "1-1");
    std::fs::write(
        workspace2.path.join(".uni-edit.toml"),
        "[defaults]
encoding = \"utf-8\"
newline = \"crlf\"
managed = true
",
    )
    .unwrap();
    let (payload_value, is_error) = workspace2.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace2, "a.txt"), "selection_token": token, "text": "changed
"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("selection_token_stale"));

    // Oversized token fails closed without writing.
    let oversized = format!("uest1.{}.{}", "A".repeat(4096), "B".repeat(44));
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": oversized, "text": "x
"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("selection_token_too_large"));
}

#[test]
fn replace_modes_fail_closed_on_mistyped_or_mixed_arguments() {
    // R03: mode dispatch must validate argument types and exclusivity before
    // any operation; a caller-supplied condition may never be silently
    // dropped so a request the caller expected to be refused still writes.
    let workspace = Workspace::new("replace-arg-modes");
    std::fs::write(workspace.path.join("a.txt"), "old\n").unwrap();
    let (token, revision) = read_token(&workspace, "a.txt", "1-1");
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();

    // A selection token excludes every other edit mode, even a hash that
    // currently matches the file: mixing is refused, not reconciled.
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "selection_token": token,
            "text": "new\n",
            "expect_hash": revision,
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_arguments"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);

    // ... and a stray successor proof.
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "selection_token": token,
            "text": "new\n",
            "successor_proof": "uesp1.invalid.invalid",
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_arguments"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);

    // A non-string config must fail closed instead of reading as absent and
    // falling back to discovery.
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "old",
            "new": "new",
            "expect_hash": revision,
            "config": 42,
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_arguments"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);

    // A non-string candidate token must fail closed instead of falling into
    // the ordinary old/new replace.
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "old",
            "new": "new",
            "expect_hash": revision,
            "candidate_token": 42,
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_arguments"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);

    // The unchanged file still accepts the plain revision-bound replace.
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "old",
            "new": "new",
            "expect_hash": revision,
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"new\n"
    );
}

#[test]
fn relative_paths_are_rejected_on_typed_surface() {
    let workspace = Workspace::new("absolute-only");
    std::fs::write(
        workspace.path.join("a.txt"),
        "alpha
",
    )
    .unwrap();

    let (payload, is_error) =
        workspace.call("uni_edit_read", json!({"file": "a.txt", "lines": "1-1"}));
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("relative_path_rejected"));
    assert!(
        payload["next_action"]
            .as_str()
            .unwrap_or("")
            .contains("absolute"),
        "{payload}"
    );

    let (payload, is_error) = workspace.call(
        "uni_edit_create",
        json!({"file": "rel-new.txt", "content": "nope
"}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("relative_path_rejected"));
    assert!(!workspace.path.join("rel-new.txt").exists());

    let revision = cli_agent(&workspace, &["read", "a.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": "a.txt",
            "old": "alpha
        ",
            "new": "beta
        ",
            "expect_hash": revision
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("relative_path_rejected"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "alpha
"
    );

    let abs = wp(&workspace, "a.txt");
    let revision = cli_agent(&workspace, &["read", "a.txt", "--agent"])["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let relative_spec = json!({
        "file": "a.txt",
        "expect_hash": revision,
        "edits": [{"type": "replace", "old": "alpha
", "new": "gamma
"}]
    })
    .to_string();
    let (payload, is_error) = workspace.call("uni_edit_apply", json!({"spec": relative_spec}));
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("relative_path_rejected"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "alpha
"
    );

    // Absolute path still works and echoes resolved_path.
    let (payload, is_error) = workspace.call("uni_edit_read", json!({"file": abs, "lines": "1-1"}));
    assert!(!is_error, "{payload}");
    assert_resolved_path(&payload, &abs);
}

#[test]
fn successor_proof_write_then_write_without_middle_read() {
    let workspace = Workspace::new("uesp1-ok");
    std::fs::write(
        workspace.path.join("a.txt"),
        "keep A\nchange ME please\nkeep B\n",
    )
    .unwrap();
    let (token, _revision) = read_token(&workspace, "a.txt", "2-2");
    let (first, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": token, "text": "changed line\n"}),
    );
    assert!(!is_error, "{first}");
    assert_eq!(first["ok"], json!(true));
    let proof = first["successor_proof"]
        .as_str()
        .expect("successor_proof emitted")
        .to_string();
    assert!(proof.starts_with("uesp1."));
    assert!(proof.len() <= 512);
    assert_eq!(first["changed_range"]["text"], json!("changed line\n"));
    assert_eq!(first["changed_range"]["line_start"], json!(2));
    assert_eq!(first["changed_range"]["line_end"], json!(2));

    let (second, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "successor_proof": proof, "text": "final line\n"}),
    );
    assert!(!is_error, "{second}");
    assert_eq!(second["ok"], json!(true));
    assert!(
        second
            .get("successor_proof")
            .and_then(Value::as_str)
            .is_some()
    );
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"keep A\nfinal line\nkeep B\n"
    );
}

#[test]
fn successor_proofs_fail_closed_on_every_drift() {
    let workspace = Workspace::new("uesp1-faults");
    std::fs::write(workspace.path.join("a.txt"), "keep\nselect me\ntail\n").unwrap();
    let (token, _revision) = read_token(&workspace, "a.txt", "2-2");
    let (first, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": token, "text": "changed\n"}),
    );
    assert!(!is_error, "{first}");
    let proof = first["successor_proof"]
        .as_str()
        .expect("successor_proof")
        .to_string();

    // Tampered payload checksum fails closed.
    let parts: Vec<&str> = proof.split('.').collect();
    let mut payload = base64url_decode(parts[1]);
    payload[0] ^= 0x01;
    let tampered = format!("{}.{}.{}", parts[0], base64url_encode(&payload), parts[2]);
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "successor_proof": tampered, "text": "x\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("invalid_successor_proof"));

    // Truncated proof fails closed.
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "successor_proof": &proof[..proof.len() / 2], "text": "x\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("invalid_successor_proof"));

    // Cross-path: bound path identity rejects another file.
    std::fs::copy(workspace.path.join("a.txt"), workspace.path.join("b.txt")).unwrap();
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "b.txt"), "successor_proof": &proof, "text": "x\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("successor_proof_stale"));

    // External mutate under the bound revision fails closed as replay.
    std::fs::write(workspace.path.join("a.txt"), "keep\nmutated\ntail\n").unwrap();
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "successor_proof": &proof, "text": "x\n"}),
    );
    assert!(is_error);
    assert!(
        payload_value["error"] == json!("successor_proof_replay")
            || payload_value["error"] == json!("successor_proof_stale"),
        "{payload_value}"
    );
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"keep\nmutated\ntail\n"
    );

    // Replay after a verified successor write fails closed.
    std::fs::write(workspace.path.join("a.txt"), "keep\nselect me\ntail\n").unwrap();
    let (token, _revision) = read_token(&workspace, "a.txt", "2-2");
    let (first, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": token, "text": "changed\n"}),
    );
    assert!(!is_error, "{first}");
    let fresh_proof = first["successor_proof"].as_str().unwrap().to_string();
    let (second, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "successor_proof": &fresh_proof, "text": "again\n"}),
    );
    assert!(!is_error, "{second}");
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "successor_proof": &fresh_proof, "text": "replayed\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("successor_proof_replay"));

    // Policy drift invalidates an otherwise intact proof.
    let workspace2 = Workspace::new("uesp1-policy");
    std::fs::write(workspace2.path.join("a.txt"), "first\nsecond\n").unwrap();
    let (token, _revision) = read_token(&workspace2, "a.txt", "1-1");
    let (first, is_error) = workspace2.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace2, "a.txt"), "selection_token": token, "text": "changed\n"}),
    );
    assert!(!is_error, "{first}");
    let proof = first["successor_proof"].as_str().unwrap().to_string();
    std::fs::write(
        workspace2.path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"crlf\"\nmanaged = true\n",
    )
    .unwrap();
    let (payload_value, is_error) = workspace2.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace2, "a.txt"), "successor_proof": proof, "text": "later\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("successor_proof_stale"));

    // Oversized proof fails closed without writing.
    let oversized = format!("uesp1.{}.{}", "A".repeat(512), "B".repeat(44));
    let (payload_value, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "successor_proof": oversized, "text": "x\n"}),
    );
    assert!(is_error);
    assert_eq!(payload_value["error"], json!("successor_proof_too_large"));
}

#[test]
fn transactional_apply_three_selection_tokens_one_commit() {
    let workspace = Workspace::new("e40-ok");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nbeta\ngamma\n").unwrap();
    let (t1, _) = read_token(&workspace, "a.txt", "1-1");
    let (t2, _) = read_token(&workspace, "a.txt", "2-2");
    let (t3, _) = read_token(&workspace, "a.txt", "3-3");
    let (preview, is_error) = workspace.call(
        "uni_edit_preview",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [
                {"selection_token": t1, "text": "ALPHA\n"},
                {"selection_token": t2, "text": "BETA\n"},
                {"selection_token": t3, "text": "GAMMA\n"}
            ]
        }),
    );
    assert!(!is_error, "{preview}");
    assert_eq!(preview["preview"], json!(true));
    assert_eq!(preview["changed"], json!(true));
    let candidate_revision = preview["candidate_revision"].as_str().unwrap().to_string();

    let (t1, _) = read_token(&workspace, "a.txt", "1-1");
    let (t2, _) = read_token(&workspace, "a.txt", "2-2");
    let (t3, _) = read_token(&workspace, "a.txt", "3-3");
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [
                {"selection_token": t1, "text": "ALPHA\n"},
                {"selection_token": t2, "text": "BETA\n"},
                {"selection_token": t3, "text": "GAMMA\n"}
            ]
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["revision"], json!(candidate_revision));
    assert!(
        payload
            .get("successor_proof")
            .and_then(Value::as_str)
            .is_some(),
        "{payload}"
    );
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"ALPHA\nBETA\nGAMMA\n"
    );

    let proof = payload["successor_proof"].as_str().unwrap().to_string();
    let (follow, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "successor_proof": proof,
            "text": "DONE\n"
        }),
    );
    assert!(!is_error, "{follow}");
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"DONE\n"
    );
}

#[test]
fn transactional_apply_rejects_overlap_and_mixed_modes() {
    let workspace = Workspace::new("e40-faults");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let (t_overlap_a, _) = read_token(&workspace, "a.txt", "1-2");
    let (t_overlap_b, _) = read_token(&workspace, "a.txt", "2-3");
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [
                {"selection_token": t_overlap_a, "text": "A\nB\n"},
                {"selection_token": t_overlap_b, "text": "B\nC\n"}
            ]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("overlapping_edit"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );

    let (t1, revision) = read_token(&workspace, "a.txt", "1-1");
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "spec": json!({
                "file": wp(&workspace, "a.txt"),
                "expect_hash": revision,
                "edits": [{"type":"replace","old":"one\n","new":"ONE\n"}]
            }).to_string(),
            "file": wp(&workspace, "a.txt"),
            "edits": [{"selection_token": t1, "text": "ONE\n"}]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_arguments"));
}

#[test]
fn transactional_apply_consumes_successor_proof_without_middle_read() {
    let workspace = Workspace::new("e41-ok");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nbeta\ngamma\n").unwrap();
    let (t1, _) = read_token(&workspace, "a.txt", "1-1");
    let (t2, _) = read_token(&workspace, "a.txt", "2-2");
    let (t3, _) = read_token(&workspace, "a.txt", "3-3");
    let (first, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [
                {"selection_token": t1, "text": "ALPHA\n"},
                {"selection_token": t2, "text": "BETA\n"},
                {"selection_token": t3, "text": "GAMMA\n"}
            ]
        }),
    );
    assert!(!is_error, "{first}");
    let proof = first["successor_proof"].as_str().unwrap().to_string();

    let (preview, is_error) = workspace.call(
        "uni_edit_preview",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{"successor_proof": &proof, "text": "DONE\n"}]
        }),
    );
    assert!(!is_error, "{preview}");
    assert_eq!(preview["preview"], json!(true));
    assert!(preview.get("successor_proof").is_none());
    let candidate_revision = preview["candidate_revision"].as_str().unwrap().to_string();

    let (second, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{"successor_proof": &proof, "text": "DONE\n"}]
        }),
    );
    assert!(!is_error, "{second}");
    assert_eq!(second["ok"], json!(true));
    assert_eq!(second["revision"], json!(candidate_revision));
    assert!(
        second
            .get("successor_proof")
            .and_then(Value::as_str)
            .is_some(),
        "{second}"
    );
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"DONE\n"
    );

    let (replay, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{"successor_proof": proof, "text": "REPLAY\n"}]
        }),
    );
    assert!(is_error, "{replay}");
    assert_eq!(replay["error"], json!("successor_proof_replay"));
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        b"DONE\n"
    );
}

#[test]
fn transactional_apply_rejects_mixed_proof_token_shape() {
    let workspace = Workspace::new("e41-mix");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\n").unwrap();
    let (token, _) = read_token(&workspace, "a.txt", "1-1");
    let (first, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": token, "text": "ONE\n"}),
    );
    assert!(!is_error, "{first}");
    let proof = first["successor_proof"].as_str().unwrap().to_string();
    let (token2, _) = read_token(&workspace, "a.txt", "2-2");
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{
                "successor_proof": proof,
                "selection_token": token2,
                "text": "nope\n"
            }]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_edit"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "ONE\ntwo\n"
    );
}

#[test]
fn transactional_apply_compiles_patch_with_expect_hash() {
    let workspace = Workspace::new("e42-patch-ok");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let (_, revision) = read_token(&workspace, "a.txt", "1-1");
    let patch = "@@ -1 +1 @@\n-one\n+ONE\n@@ -3 +3 @@\n-three\n+THREE\n";

    let (preview, is_error) = workspace.call(
        "uni_edit_preview",
        json!({
            "file": wp(&workspace, "a.txt"),
            "expect_hash": &revision,
            "edits": [{"patch": patch}]
        }),
    );
    assert!(!is_error, "{preview}");
    assert_eq!(preview["preview"], json!(true));
    assert!(preview.get("successor_proof").is_none());
    let candidate_revision = preview["candidate_revision"].as_str().unwrap().to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "expect_hash": revision,
            "edits": [{"patch": patch}]
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["revision"], json!(candidate_revision));
    assert!(
        payload
            .get("successor_proof")
            .and_then(Value::as_str)
            .is_some(),
        "{payload}"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "ONE\ntwo\nTHREE\n"
    );
}

#[test]
fn transactional_apply_mixes_patch_with_selection_token() {
    let workspace = Workspace::new("e42-patch-mix");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let (token, revision) = read_token(&workspace, "a.txt", "3-3");
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "expect_hash": revision,
            "edits": [
                {"patch": "@@ -1 +1 @@\n-one\n+ONE\n"},
                {"selection_token": token, "text": "THREE\n"}
            ]
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "ONE\ntwo\nTHREE\n"
    );
}

#[test]
fn transactional_apply_rejects_patch_without_expect_hash() {
    let workspace = Workspace::new("e42-hash-required");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{"patch": "@@ -1 +1 @@\n-one\n+ONE\n"}]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("hash_required"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
}

#[test]
fn transactional_apply_rejects_stale_patch_expect_hash() {
    let workspace = Workspace::new("e42-stale");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\n").unwrap();
    let (_, revision) = read_token(&workspace, "a.txt", "1-1");
    std::fs::write(workspace.path.join("a.txt"), "changed\ntwo\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "expect_hash": revision,
            "edits": [{"patch": "@@ -1 +1 @@\n-changed\n+CHANGED\n"}]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("hash_mismatch"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "changed\ntwo\n"
    );
}

#[test]
fn transactional_apply_rejects_overlapping_patch_and_token() {
    let workspace = Workspace::new("e42-overlap");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let (token, revision) = read_token(&workspace, "a.txt", "1-2");
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "expect_hash": revision,
            "edits": [
                {"patch": "@@ -1 +1 @@\n-one\n+ONE\n"},
                {"selection_token": token, "text": "A\nB\n"}
            ]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("overlapping_edit"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
}

fn read_caret_token(workspace: &Workspace, file: &str, insert_before: i64) -> (String, String) {
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(workspace, file), "insert_before": insert_before}),
    );
    assert!(!is_error, "{payload}");
    let token = payload["selection_token"]
        .as_str()
        .expect("caret token emitted")
        .to_string();
    let revision = payload["revision"].as_str().expect("revision").to_string();
    assert_eq!(payload["insert_before"], json!(insert_before));
    (token, revision)
}

#[test]
fn transactional_apply_insert_before_caret_and_empty_text_delete() {
    let workspace = Workspace::new("e43-caret-delete");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let (caret, _) = read_caret_token(&workspace, "a.txt", 2);
    let (delete_token, _) = read_token(&workspace, "a.txt", "3-3");

    let (preview, is_error) = workspace.call(
        "uni_edit_preview",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [
                {"selection_token": caret, "text": "IN\n"},
                {"selection_token": delete_token, "text": ""}
            ]
        }),
    );
    assert!(!is_error, "{preview}");
    assert_eq!(preview["preview"], json!(true));
    assert_eq!(preview["changed"], json!(true));
    let candidate_revision = preview["candidate_revision"].as_str().unwrap().to_string();

    let (caret, _) = read_caret_token(&workspace, "a.txt", 2);
    let (delete_token, _) = read_token(&workspace, "a.txt", "3-3");
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [
                {"selection_token": caret, "text": "IN\n"},
                {"selection_token": delete_token, "text": ""}
            ]
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["revision"], json!(candidate_revision));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "one\nIN\ntwo\n"
    );
}

#[test]
fn transactional_apply_rejects_empty_unique_old_and_insert_before_mix() {
    let workspace = Workspace::new("e43-faults");
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{"old": "", "new": "x\n"}]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_edit"));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );

    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({
            "file": wp(&workspace, "a.txt"),
            "lines": "1-1",
            "insert_before": 2
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_arguments"));

    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({
            "file": wp(&workspace, "a.txt"),
            "insert_before": 99
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("selection_token_stale"));
}

#[test]
fn e5_quick_replace_opted_in_unique_succeeds_without_hash() {
    let workspace = Workspace::new("e5-ok");
    std::fs::write(
        workspace.path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n",
    )
    .unwrap();
    std::fs::write(workspace.path.join("v.txt"), "version = \"1.0.0\"\n").unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "v.txt"), "old": "1.0.0", "new": "1.0.1"}),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["changed"], json!(true));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("v.txt")).unwrap(),
        "version = \"1.0.1\"\n"
    );
}

#[test]
fn e5_quick_replace_zero_match_fails_without_write() {
    let workspace = Workspace::new("e5-zero");
    std::fs::write(
        workspace.path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n",
    )
    .unwrap();
    std::fs::write(workspace.path.join("v.txt"), "version = \"1.0.0\"\n").unwrap();
    let before = std::fs::read(workspace.path.join("v.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "v.txt"), "old": "missing", "new": "x"}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("target_not_found"));
    assert_eq!(std::fs::read(workspace.path.join("v.txt")).unwrap(), before);
}

#[test]
fn e5_quick_replace_ambiguous_fails_without_write() {
    let workspace = Workspace::new("e5-ambig");
    std::fs::write(
        workspace.path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n",
    )
    .unwrap();
    std::fs::write(workspace.path.join("v.txt"), "aa aa\n").unwrap();
    let before = std::fs::read(workspace.path.join("v.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "v.txt"), "old": "aa", "new": "bb"}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    assert_eq!(std::fs::read(workspace.path.join("v.txt")).unwrap(), before);
}

#[test]
fn e5_quick_replace_non_opt_in_fails() {
    let workspace = Workspace::new("e5-off");
    std::fs::write(workspace.path.join("v.txt"), "version = \"1.0.0\"\n").unwrap();
    let before = std::fs::read(workspace.path.join("v.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "v.txt"), "old": "1.0.0", "new": "1.0.1"}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("quick_replace_not_allowed"));
    assert!(
        payload["message"]
            .as_str()
            .unwrap_or("")
            .contains("next_action"),
        "{payload}"
    );
    assert_eq!(std::fs::read(workspace.path.join("v.txt")).unwrap(), before);
}

#[test]
fn e5_expect_hash_path_still_works_when_opted_in() {
    let workspace = Workspace::new("e5-hash");
    std::fs::write(
        workspace.path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"require-lf\"\nmanaged = true\nquick_replace = true\n",
    )
    .unwrap();
    std::fs::write(workspace.path.join("v.txt"), "version = \"1.0.0\"\n").unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "v.txt"), "lines": "1-1"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "v.txt"),
            "old": "1.0.0",
            "new": "1.0.1",
            "expect_hash": revision
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["changed"], json!(true));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("v.txt")).unwrap(),
        "version = \"1.0.1\"\n"
    );
}

#[test]
fn e6_resolve_unique_returns_resolved_diff_without_write() {
    let workspace = Workspace::new("e6-ok");
    std::fs::write(
        workspace.path.join("a.txt"),
        "alpha\nINSERTED\nbeta\ngamma\n",
    )
    .unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-4"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -2 +2 @@\n-beta\n+BETA\n",
            "expect_hash": revision
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    let resolved = payload["resolved_diff"].as_str().unwrap();
    assert!(resolved.contains("@@ -3 +3 @@"), "{resolved}");
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn e6_resolve_ambiguous_returns_locations_without_write() {
    let workspace = Workspace::new("e6-ambig");
    std::fs::write(workspace.path.join("a.txt"), "x\ntarget\ny\ntarget\nz\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -2 +2 @@\n-target\n+TARGET\n"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    assert!(payload["locations"].as_array().unwrap().len() >= 2);
    let candidates = payload["candidates"].as_array().expect("candidates");
    assert!(candidates.len() >= 2, "{payload}");
    assert!(
        candidates
            .iter()
            .all(|c| c.get("candidate_token").and_then(Value::as_str).is_some()),
        "{payload}"
    );
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn e6_resolve_whitespace_mismatch_fails() {
    let workspace = Workspace::new("e6-ws");
    std::fs::write(workspace.path.join("a.txt"), "foo bar\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -1 +1 @@\n-foo  bar\n+foo baz\n"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("target_not_found"));
}

#[test]
fn e6_resolve_newline_mismatch_fails() {
    let workspace = Workspace::new("e6-nl");
    std::fs::write(workspace.path.join("a.txt"), "solo").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -1 +1 @@\n-solo\n+pair\n"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("target_not_found"));
}

#[test]
fn e6_resolve_stale_hash_fails() {
    let workspace = Workspace::new("e6-hash");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nbeta\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -2 +2 @@\n-beta\n+BETA\n",
            "expect_hash": "deadbeef"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("hash_mismatch"));
}

#[test]
fn e6_resolve_oversized_window_fails() {
    let workspace = Workspace::new("e6-big");
    let line = "x".repeat(2000);
    let mut body = String::new();
    for i in 0..12 {
        body.push_str(&format!("{line}{i}\n"));
    }
    body.push_str("target\n");
    for i in 0..12 {
        body.push_str(&format!("{line}b{i}\n"));
    }
    std::fs::write(workspace.path.join("a.txt"), &body).unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -13 +13 @@\n-target\n+TARGET\n"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("patch_resolve_window_exceeded"));
}

#[test]
fn e6_stale_patch_still_fails_while_resolved_would_apply() {
    let workspace = Workspace::new("e6-zerofuzz");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nINSERTED\nbeta\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-3"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let stale = "@@ -2 +2 @@\n-beta\n+BETA\n";

    let (patch_payload, patch_error) = workspace.call(
        "uni_edit_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": stale,
            "expect_hash": revision
        }),
    );
    assert!(patch_error, "{patch_payload}");
    assert_eq!(patch_payload["error"], json!("patch_context_mismatch"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);

    let (resolve_payload, resolve_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": stale,
            "expect_hash": revision
        }),
    );
    assert!(!resolve_error, "{resolve_payload}");
    let resolved = resolve_payload["resolved_diff"]
        .as_str()
        .unwrap()
        .to_string();
    let (apply_payload, apply_error) = workspace.call(
        "uni_edit_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": resolved,
            "expect_hash": revision
        }),
    );
    assert!(!apply_error, "{apply_payload}");
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "alpha\nINSERTED\nBETA\n"
    );
}

#[test]
fn e61_resolve_commit_unique_writes() {
    let workspace = Workspace::new("e61-commit");
    std::fs::write(
        workspace.path.join("a.txt"),
        "alpha\nINSERTED\nbeta\ngamma\n",
    )
    .unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-4"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -2 +2 @@\n-beta\n+BETA\n",
            "expect_hash": revision,
            "commit": true
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert!(
        payload["resolved_diff"]
            .as_str()
            .unwrap()
            .contains("@@ -3 +3 @@")
    );
    assert!(payload.get("evidence").is_some());
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "alpha\nINSERTED\nBETA\ngamma\n"
    );
}

#[test]
fn e61_resolve_dry_run_does_not_write() {
    let workspace = Workspace::new("e61-dry");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nINSERTED\nbeta\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-3"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -2 +2 @@\n-beta\n+BETA\n",
            "expect_hash": revision,
            "commit": true,
            "dry_run": true
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["preview"], json!(true));
    assert!(
        payload["resolved_diff"]
            .as_str()
            .unwrap()
            .contains("@@ -3 +3 @@")
    );
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn e61_resolve_commit_ambiguous_never_writes() {
    let workspace = Workspace::new("e61-ambig");
    std::fs::write(workspace.path.join("a.txt"), "x\ntarget\ny\ntarget\nz\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -2 +2 @@\n-target\n+TARGET\n",
            "commit": true
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    assert!(payload["locations"].as_array().unwrap().len() >= 2);
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn e61_zero_fuzz_rejects_stale_while_resolve_commit_succeeds() {
    let workspace = Workspace::new("e61-zerofuzz-commit");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nINSERTED\nbeta\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-3"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let stale = "@@ -2 +2 @@\n-beta\n+BETA\n";

    let (patch_payload, patch_error) = workspace.call(
        "uni_edit_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": stale,
            "expect_hash": revision
        }),
    );
    assert!(patch_error, "{patch_payload}");
    assert_eq!(patch_payload["error"], json!("patch_context_mismatch"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": stale,
            "expect_hash": revision,
            "commit": true
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "alpha\nINSERTED\nBETA\n"
    );
}

#[test]
fn e70_find_ambiguous_emits_candidate_tokens() {
    let workspace = Workspace::new("e70-find");
    std::fs::write(workspace.path.join("a.txt"), "x\ntarget\ny\ntarget\nz\n").unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "target"}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    assert_eq!(payload["matches"], json!(2));
    assert!(payload["locations"].as_array().unwrap().len() >= 2);
    let candidates = payload["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 2, "{payload}");
    for candidate in candidates {
        let token = candidate["candidate_token"]
            .as_str()
            .expect("candidate_token");
        assert!(token.starts_with("uect1."), "{token}");
        assert!(token.len() <= 1024, "{}", token.len());
    }
}

#[test]
fn e70_replace_with_candidate_token_updates_exact_span() {
    let workspace = Workspace::new("e70-replace");
    std::fs::write(
        workspace.path.join("a.txt"),
        "one target two target three\n",
    )
    .unwrap();

    let (ambig, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "target"}),
    );
    assert!(is_error, "{ambig}");
    let token = ambig["candidates"][0]["candidate_token"]
        .as_str()
        .expect("first candidate_token")
        .to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "candidate_token": token,
            "text": "TARGET"
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "one TARGET two target three\n"
    );
}

#[test]
fn e70_stale_candidate_token_fails_without_write() {
    let workspace = Workspace::new("e70-stale");
    std::fs::write(workspace.path.join("a.txt"), "alpha target\nbeta target\n").unwrap();
    let (ambig, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "target"}),
    );
    assert!(is_error, "{ambig}");
    let token = ambig["candidates"][0]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(workspace.path.join("a.txt"), "alpha changed\nbeta target\n").unwrap();
    let after_change = std::fs::read(workspace.path.join("a.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "candidate_token": token,
            "text": "TARGET"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("candidate_token_stale"));
    assert_eq!(
        std::fs::read(workspace.path.join("a.txt")).unwrap(),
        after_change
    );
}

#[test]
fn e70_candidate_token_exclusive_rejects_combined_fields() {
    let workspace = Workspace::new("e70-exclusive");
    std::fs::write(workspace.path.join("a.txt"), "a target\nb target\n").unwrap();
    let (ambig, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "target"}),
    );
    assert!(is_error, "{ambig}");
    let token = ambig["candidates"][0]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "candidate_token": token,
            "text": "TARGET",
            "expect_hash": ambig["revision"],
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("invalid_arguments"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn e70_occurrence_path_still_works_alongside_candidates() {
    let workspace = Workspace::new("e70-occurrence");
    std::fs::write(workspace.path.join("a.txt"), "a target\nb target\n").unwrap();
    let (read_payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({
            "file": wp(&workspace, "a.txt"),
            "find": "target",
            "occurrence": 2
        }),
    );
    assert!(!is_error, "{read_payload}");
    assert_eq!(read_payload["selected"]["occurrence"], json!(2));
    let revision = read_payload["revision"].as_str().unwrap().to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "target",
            "new": "TARGET",
            "occurrence": 2,
            "expect_hash": revision
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "a target\nb TARGET\n"
    );
}

#[test]
fn e70_resolver_ambiguous_emits_candidate_tokens() {
    let workspace = Workspace::new("e70-resolve");
    std::fs::write(workspace.path.join("a.txt"), "x\ntarget\ny\ntarget\nz\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": "@@ -2 +2 @@\n-target\n+TARGET\n"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    let candidates = payload["candidates"].as_array().expect("candidates");
    assert!(candidates.len() >= 2, "{payload}");
    assert!(
        candidates.iter().all(|c| c
            .get("candidate_token")
            .and_then(Value::as_str)
            .map(|t| t.starts_with("uect1."))
            .unwrap_or(false)),
        "{payload}"
    );
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn e71_find_narrowing_unique_success() {
    let workspace = Workspace::new("e71-narrow-unique");
    std::fs::write(
        workspace.path.join("a.txt"),
        "header\nalpha target\nmid\nbeta target\nomega\n",
    )
    .unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({
            "file": wp(&workspace, "a.txt"),
            "find": "target",
            "after_anchor": "mid",
            "before_anchor": "omega"
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["selected"]["occurrence"], json!(1));
    assert!(payload["revision"].as_str().unwrap().len() == 64);
}

#[test]
fn e71_find_narrowing_still_ambiguous_emits_candidates() {
    let workspace = Workspace::new("e71-narrow-ambig");
    std::fs::write(
        workspace.path.join("a.txt"),
        "a target\nb target\nc target\n",
    )
    .unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({
            "file": wp(&workspace, "a.txt"),
            "find": "target",
            "within_lines": "1-2"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    assert_eq!(payload["matches"], json!(2));
    let candidates = payload["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 2, "{payload}");
    for candidate in candidates {
        let token = candidate["candidate_token"]
            .as_str()
            .expect("candidate_token");
        assert!(token.starts_with("uect1."), "{token}");
    }
}

#[test]
fn e71_find_narrowing_none_remaining_target_not_found() {
    let workspace = Workspace::new("e71-narrow-none");
    std::fs::write(workspace.path.join("a.txt"), "a target\nb target\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({
            "file": wp(&workspace, "a.txt"),
            "find": "target",
            "within_lines": "5-6"
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("target_not_found"));
    assert_eq!(payload["matches"], json!(0));
}

#[test]
fn e71_apply_candidate_token_multi_edit() {
    let workspace = Workspace::new("e71-apply-multi");
    std::fs::write(
        workspace.path.join("a.txt"),
        "one target two target three target\n",
    )
    .unwrap();
    let (ambig, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "target"}),
    );
    assert!(is_error, "{ambig}");
    let t0 = ambig["candidates"][0]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();
    let t2 = ambig["candidates"][2]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = ambig["revision"].as_str().unwrap().to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "expect_hash": revision,
            "edits": [
                {"candidate_token": t0, "text": "FIRST"},
                {"candidate_token": t2, "text": "THIRD"}
            ]
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "one FIRST two target three THIRD\n"
    );
}

#[test]
fn e71_preview_candidate_token_does_not_write_or_mint_successor() {
    let workspace = Workspace::new("e71-preview");
    std::fs::write(workspace.path.join("a.txt"), "x target y target z\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let (ambig, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "target"}),
    );
    assert!(is_error, "{ambig}");
    let token = ambig["candidates"][1]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();
    let (payload, is_error) = workspace.call(
        "uni_edit_preview",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{"candidate_token": token, "text": "TARGET"}]
        }),
    );
    assert!(!is_error, "{payload}");
    assert!(payload.get("successor_proof").is_none(), "{payload}");
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn e71_apply_stale_candidate_token_fails_without_write() {
    let workspace = Workspace::new("e71-apply-stale");
    std::fs::write(workspace.path.join("a.txt"), "a target\nb target\n").unwrap();
    let (ambig, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "target"}),
    );
    assert!(is_error, "{ambig}");
    let token = ambig["candidates"][0]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(workspace.path.join("a.txt"), "a changed\nb target\n").unwrap();
    let after = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [{"candidate_token": token, "text": "TARGET"}]
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("candidate_token_stale"));
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), after);
}

#[test]
fn e71_apply_overlapping_candidate_tokens_fail_closed() {
    let workspace = Workspace::new("e71-apply-overlap");
    std::fs::write(workspace.path.join("a.txt"), "xxTARGETyy\n").unwrap();
    let (read_payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "TARGET"}),
    );
    assert!(!is_error, "{read_payload}");
    // Force two candidates by minting from ambiguous file instead
    std::fs::write(workspace.path.join("a.txt"), "TARGET TARGET\n").unwrap();
    let (ambig, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "TARGET"}),
    );
    assert!(is_error, "{ambig}");
    let t0 = ambig["candidates"][0]["candidate_token"]
        .as_str()
        .unwrap()
        .to_string();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_apply",
        json!({
            "file": wp(&workspace, "a.txt"),
            "edits": [
                {"candidate_token": t0.clone(), "text": "AAAAAA"},
                {"candidate_token": t0, "text": "BBBBBB"}
            ]
        }),
    );
    assert!(is_error, "{payload}");
    assert!(
        payload["error"] == json!("overlapping_edit")
            || payload["error"] == json!("duplicate_edit_range"),
        "{payload}"
    );
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);
}

#[test]
fn create_succeeds_without_workspace_config() {
    // The report's failing entry point: uni_edit_create in a directory with
    // no .uni-edit.toml must succeed, not fail concurrent_modification.
    let serial = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!("uni-edit-typed-noconfig-{serial}"));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let workspace = Workspace { path };

    let (payload, is_error) = workspace.call(
        "uni_edit_create",
        json!({"file": wp(&workspace, "typed-new.txt"), "content": "created without config\n"}),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(
        std::fs::read(workspace.path.join("typed-new.txt")).unwrap(),
        b"created without config\n"
    );
}

#[test]
fn typed_next_action_uses_typed_wording_for_common_errors() {
    let workspace = Workspace::new("next-action");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nbeta\nalpha\n").unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-3"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(workspace.path.join("a.txt"), "changed\nbeta\nalpha\n").unwrap();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "changed",
            "new": "CHANGED",
            "expect_hash": revision
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("hash_mismatch"));
    assert_eq!(
        payload["next_action"],
        json!(
            "Call uni_edit_read on this file, then retry with expect_hash set to the returned revision."
        )
    );

    std::fs::write(workspace.path.join("a.txt"), "data\ndata\ndata\n").unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-3"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "data",
            "new": "DATA",
            "expect_hash": revision
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    assert_eq!(
        payload["next_action"],
        json!("Choose one of the reported locations and retry with occurrence set.")
    );

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "missing ",
            "new": "found",
            "expect_hash": revision
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("target_not_found"));
    assert_eq!(
        payload["next_action"],
        json!(
            "old text must match the file byte-for-byte including indentation; re-read the exact lines with uni_edit_read and copy them verbatim."
        )
    );

    // The temp workspace is not a git repository; the typed diff tool must
    // explain that with typed wording, not the generic CLI fallback.
    let (payload, is_error) =
        workspace.call("uni_edit_diff", json!({"file": wp(&workspace, "a.txt")}));
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("not_git_repository"));
    assert_eq!(
        payload["next_action"],
        json!(
            "This directory is not a git repository; diff and verify --changed are unavailable. Use uni_edit_read to confirm the current content."
        )
    );
}

#[test]
fn replace_ambiguity_locations_stay_inside_the_typed_budget() {
    // Worst case for the shared location report: more matches than the
    // cap, each on a long line, so every preview saturates.
    let workspace = Workspace::new("ambig-budget");
    let line = format!("{} data\n", "x".repeat(180));
    let body = line.repeat(9);
    std::fs::write(workspace.path.join("a.txt"), &body).unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-9"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();

    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({
            "file": wp(&workspace, "a.txt"),
            "old": "data",
            "new": "DATA",
            "expect_hash": revision
        }),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("ambiguous_match"));
    assert_eq!(payload["matches"], json!(9));
    let locations = payload["locations"].as_array().unwrap();
    assert_eq!(locations.len(), 8);
    assert_eq!(payload["locations_truncated"], json!(true));
    assert!(
        payload.get("candidate_token").is_none(),
        "replace-side ambiguity must not mint candidate tokens"
    );
}

#[test]
fn e61_dry_run_uses_the_agent_projection_without_full_profiles() {
    let workspace = Workspace::new("e61-projection");
    std::fs::write(workspace.path.join("a.txt"), "alpha\nINSERTED\nbeta\n").unwrap();
    let before = std::fs::read(workspace.path.join("a.txt")).unwrap();
    let revision = workspace
        .call(
            "uni_edit_read",
            json!({"file": wp(&workspace, "a.txt"), "lines": "1-3"}),
        )
        .0["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let diff = "@@ -2 +2 @@\n-beta\n+BETA\n";

    let (payload, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": diff,
            "expect_hash": revision,
            "commit": true,
            "dry_run": true
        }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["preview"], json!(true));
    assert!(payload.get("before_profile").is_none(), "{payload}");
    assert!(payload.get("profile").is_none(), "{payload}");
    assert!(payload.get("profile_changes").is_some(), "{payload}");
    assert!(payload.get("resolved_diff").is_some(), "{payload}");
    assert!(payload.get("evidence").is_some(), "{payload}");
    let candidate_revision = payload["candidate_revision"].as_str().unwrap().to_string();
    assert_eq!(std::fs::read(workspace.path.join("a.txt")).unwrap(), before);

    // Committing the same resolution lands exactly on the previewed
    // candidate revision.
    let (committed, is_error) = workspace.call(
        "uni_edit_resolve_patch",
        json!({
            "file": wp(&workspace, "a.txt"),
            "diff": diff,
            "expect_hash": revision,
            "commit": true
        }),
    );
    assert!(!is_error, "{committed}");
    assert_eq!(committed["revision"], json!(candidate_revision));
    assert!(
        committed.get("before_profile").is_none(),
        "commit projection stays lean: {committed}"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "alpha\nINSERTED\nBETA\n"
    );
}

fn base64url_encode(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

fn base64url_decode(text: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .unwrap()
}

/// A91 (ADR-0075): errors that reached agents in the field with the
/// "no automatic recovery" fallback now name the next step, and shape
/// errors list what is accepted so a wrong guess corrects itself.
#[test]
fn field_errors_name_the_next_step_and_the_accepted_fields() {
    let workspace = Workspace::new("field-errors");
    let fallback = "no automatic recovery";

    // decode_failed: the workspace rule says UTF-8, the bytes are GBK.
    std::fs::write(workspace.path.join("gbk.txt"), b"\xd6\xd0\xce\xc4\n").unwrap();
    let (payload, is_error) =
        workspace.call("uni_edit_read", json!({"file": wp(&workspace, "gbk.txt")}));
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("decode_failed"));
    let action = payload["next_action"].as_str().unwrap();
    assert!(action.contains("uni_edit_explain") && action.contains("version control"));
    assert!(!action.contains(fallback), "{action}");

    // file_not_found points at create.
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "absent.txt")}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("file_not_found"));
    assert!(
        payload["next_action"]
            .as_str()
            .unwrap()
            .contains("uni_edit_create")
    );

    // encode_failed: a GBK file cannot take an emoji.
    let plain = std::env::temp_dir().join(format!(
        "uni-edit-typed-field-errors-plain-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&plain);
    std::fs::create_dir_all(&plain).unwrap();
    let legacy = plain.join("legacy.txt").to_string_lossy().to_string();
    let (created, is_error) = workspace.call(
        "uni_edit_create",
        json!({"file": legacy, "content": "中文\n", "encoding": "gbk"}),
    );
    assert!(!is_error, "{created}");
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": legacy, "old": "中文", "new": "中文 \u{1f600}",
               "expect_hash": created["revision"]}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("encode_failed"));
    let action = payload["next_action"].as_str().unwrap();
    assert!(action.contains("encoding cannot represent") && action.contains("Nothing was written"));
    assert_eq!(
        std::fs::read(plain.join("legacy.txt")).unwrap(),
        b"\xd6\xd0\xce\xc4\n"
    );
    let _ = std::fs::remove_dir_all(&plain);

    // A successor proof presented after the file changed again.
    std::fs::write(workspace.path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    let (read, _) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "lines": "1-3"}),
    );
    let (written, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "old": "two", "new": "TWO",
               "expect_hash": read["revision"]}),
    );
    assert!(!is_error, "{written}");
    std::fs::write(workspace.path.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "text": "2\n",
               "successor_proof": written["successor_proof"]}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("successor_proof_replay"));
    let action = payload["next_action"].as_str().unwrap();
    assert!(action.contains("uni_edit_read") && action.contains("expect_hash"));
    assert!(!action.contains(fallback), "{action}");

    // Shape errors list what is accepted.
    let (payload, _) = workspace.call(
        "uni_edit_read",
        json!({"path": wp(&workspace, "a.txt"), "lines": "1-1"}),
    );
    let message = payload["message"].as_str().unwrap();
    assert!(message.contains("'path'") && message.contains("allowed arguments: file, lines"));

    let digest = "0".repeat(64);
    let (payload, _) = workspace.call(
        "uni_edit_batch",
        json!({"steps": [{"id": "p", "patch": {"file": wp(&workspace, "a.txt"),
               "patch": "@@ -1 +1 @@\n-one\n+ONE\n", "expect_hash": digest}}]}),
    );
    assert_eq!(payload["error"], json!("invalid_arguments"));
    let message = payload["message"].as_str().unwrap();
    assert!(
        message.contains("allowed fields: file, diff, revision_of, expect_hash"),
        "{message}"
    );

    let (payload, _) = workspace.call(
        "uni_edit_batch",
        json!({"steps": [{"id": "w", "replace": {}, "file": wp(&workspace, "a.txt")}]}),
    );
    let message = payload["message"].as_str().unwrap();
    assert!(
        message.contains("found 2 key(s)") && message.contains("\"read\""),
        "{message}"
    );

    let (payload, _) = workspace.call(
        "uni_edit_apply",
        json!({"file": wp(&workspace, "a.txt"), "expect_hash": digest,
               "edits": [{"old": "one", "new": "ONE", "new_string": "ONE"}]}),
    );
    let message = payload["message"].as_str().unwrap();
    assert!(
        message.contains("allowed fields:") && message.contains("old"),
        "{message}"
    );
}

/// A94 (ADR-0077): a file that does not decode says where, and a file that
/// holds replacement characters is flagged on every read.
#[test]
fn undecodable_files_say_where_and_replacement_characters_are_flagged() {
    // No config: encoding is detected, as in an unconfigured repository.
    let plain = std::env::temp_dir().join(format!("uni-edit-typed-damage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&plain);
    std::fs::create_dir_all(&plain).unwrap();
    let workspace = Workspace::new("damage-host");

    // Forty GBK lines, then one UTF-8 line written into the file.
    let mut mixed: Vec<u8> = Vec::new();
    for _ in 0..40 {
        mixed.extend_from_slice(b"// \xd6\xd0\xce\xc4\xd7\xa2\xca\xcd\r\n");
    }
    mixed.extend_from_slice("// 新增\r\n".as_bytes());
    let mixed_path = plain.join("mixed.cpp");
    std::fs::write(&mixed_path, &mixed).unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": mixed_path.to_string_lossy(), "lines": "1-2"}),
    );
    assert!(is_error, "{payload}");
    assert_eq!(payload["error"], json!("encoding_detection_failed"));
    assert_eq!(
        payload["undecodable_lines"]["gbk"],
        json!({"first": 41, "count": 1})
    );
    assert_eq!(payload["undecodable_lines"]["utf-8"]["first"], json!(1));
    let hint = payload["hint"].as_str().expect("hint");
    assert!(
        hint.contains("decodes as gbk except 1 line(s) (first: line 41)"),
        "{hint}"
    );

    // A lossy re-save left U+FFFD in otherwise valid UTF-8.
    let lossy_path = plain.join("lossy.cpp");
    std::fs::write(&lossy_path, "int a;\n// \u{fffd}\u{fffd} ok\n").unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": lossy_path.to_string_lossy(), "lines": "1-2"}),
    );
    assert!(!is_error, "{payload}");
    assert!(
        payload["risks"]
            .as_array()
            .unwrap()
            .contains(&json!("replacement_characters")),
        "{payload}"
    );
    let _ = std::fs::remove_dir_all(&plain);
}
