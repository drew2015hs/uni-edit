//! Content modes and host-capped reads (A89, ADR-0074).
//!
//! Field audit 2026-12-04: four of six hosts forward only `content` text to
//! the model, one host cuts results near 10,000 characters, and a read in
//! the old full-copy mode failed with `response_too_large` instead of
//! paging. These tests pin the three content modes, the plain-text read
//! projection with its exact-JSON fallback, and paging under a host cap.

use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use uni_edit_typed::{ContentMode, MAX_TYPED_RESULT_BYTES, Settings, handle_line_with};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const TEXT: Settings = Settings {
    content: ContentMode::Text,
    max_content_bytes: None,
};
const JSON: Settings = Settings {
    content: ContentMode::Json,
    max_content_bytes: None,
};
const SUMMARY: Settings = Settings {
    content: ContentMode::Summary,
    max_content_bytes: None,
};

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "uni-edit-content-{label}-{}-{serial}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join(".uni-edit.toml"),
            "[defaults]\nencoding = \"auto\"\nnewline = \"preserve\"\nmanaged = true\n",
        )
        .unwrap();
        Self { path }
    }

    fn abs(&self, name: &str) -> String {
        self.path.join(name).to_string_lossy().to_string()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// One tools/call; returns the serialized response line and its `result`.
fn call(settings: &Settings, name: &str, arguments: Value) -> (String, Value) {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments}
    });
    let line = handle_line_with(&request.to_string(), settings).expect("request must answer");
    let response: Value = serde_json::from_str(&line).unwrap();
    (line, response["result"].clone())
}

fn content_text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().expect("content text")
}

/// Split text into lines that keep their terminators.
fn keep_lines(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_string).collect()
}

/// The metadata and the exact returned lines of a read result in any mode.
fn read_parts(result: &Value) -> (Value, Vec<(i64, String)>) {
    let from_payload = |payload: &Value| -> (Value, Vec<(i64, String)>) {
        let lines = match payload.get("lines").and_then(Value::as_array) {
            Some(entries) => entries
                .iter()
                .map(|entry| {
                    (
                        entry["number"].as_i64().unwrap(),
                        entry["text"].as_str().unwrap().to_string(),
                    )
                })
                .collect(),
            None => keep_lines(payload["text"].as_str().unwrap_or_default())
                .into_iter()
                .enumerate()
                .map(|(index, line)| (index as i64 + 1, line))
                .collect(),
        };
        (payload.clone(), lines)
    };
    if let Some(structured) = result.get("structuredContent") {
        return from_payload(structured);
    }
    let text = content_text(result);
    let (head, body) = match text.split_once('\n') {
        Some((head, body)) => (head, Some(body)),
        None => (text, None),
    };
    let metadata: Value = serde_json::from_str(head).expect("first line is JSON");
    if !metadata["lines"].is_string() {
        // Exact-JSON fallback: the whole text is the payload.
        return from_payload(&serde_json::from_str(text).expect("fallback is JSON"));
    }
    let terminator = match metadata["newline"].as_str() {
        Some("crlf") => "\r\n",
        Some("cr") => "\r",
        _ => "\n",
    };
    let mut lines: Vec<(i64, String)> = Vec::new();
    for row in body
        .map(|body| body.split('\n').collect::<Vec<_>>())
        .unwrap_or_default()
    {
        let (number, line) = row.split_once('|').expect("NUMBER|text row");
        lines.push((
            number.parse().expect("line number"),
            format!("{line}{terminator}"),
        ));
    }
    if metadata["final_newline"] == json!(false)
        && let Some(last) = lines.last_mut()
    {
        last.1.truncate(last.1.len() - terminator.len());
    }
    (metadata, lines)
}

/// Read a whole file page by page; returns the reassembled text, the page
/// count, and the largest serialized response line.
fn read_all(settings: &Settings, first: Value) -> (String, usize, usize) {
    let mut arguments = first;
    let mut text = String::new();
    let mut pages = 0usize;
    let mut largest = 0usize;
    let mut expected_next = None;
    loop {
        let (line, result) = call(settings, "uni_edit_read", arguments);
        assert_eq!(result["isError"], json!(false), "page {pages}: {line}");
        pages += 1;
        largest = largest.max(line.len());
        let (metadata, lines) = read_parts(&result);
        if let (Some(expected), Some((number, _))) = (expected_next, lines.first()) {
            assert_eq!(*number, expected, "pages must be contiguous");
        }
        for (_, row) in &lines {
            text.push_str(row);
        }
        match metadata.get("continuation").and_then(Value::as_str) {
            Some(token) => {
                assert_eq!(metadata["truncated"], json!(true));
                let action = metadata["next_action"].as_str().expect("next_action");
                assert!(
                    action.contains("uni_edit_read") && action.contains("continuation"),
                    "typed wording: {action}"
                );
                assert!(!action.contains("--"), "no CLI flags: {action}");
                expected_next = metadata["next_line"].as_i64();
                arguments = json!({"continuation": token});
            }
            None => break,
        }
        assert!(pages < 500, "paging must terminate");
    }
    (text, pages, largest)
}

#[test]
fn text_mode_read_is_a_metadata_line_and_numbered_lines() {
    let workspace = Workspace::new("text");
    let target = workspace.abs("a.txt");
    std::fs::write(&target, "alpha\r\n\tbeta \"quoted\"\r\ngamma\r\n").unwrap();

    let (_, result) = call(
        &TEXT,
        "uni_edit_read",
        json!({"file": target, "lines": "1-3"}),
    );
    assert_eq!(result["isError"], json!(false));
    assert!(
        result.get("structuredContent").is_none(),
        "text mode is one channel: {result}"
    );
    let text = content_text(&result);
    let mut rows = text.split('\n');
    let metadata: Value = serde_json::from_str(rows.next().unwrap()).unwrap();
    assert_eq!(metadata["lines"], json!("1-3"));
    assert_eq!(metadata["newline"], json!("crlf"));
    assert!(
        metadata["risks"]
            .as_array()
            .unwrap()
            .contains(&json!("newline:crlf"))
    );
    assert!(
        metadata["resolved_path"]
            .as_str()
            .unwrap()
            .ends_with("a.txt")
    );
    let revision = metadata["revision"].as_str().unwrap().to_string();
    assert_eq!(revision.len(), 64);
    assert_eq!(
        rows.collect::<Vec<_>>(),
        vec!["1|alpha", "2|\tbeta \"quoted\"", "3|gamma"],
        "lines are shown raw, without JSON escaping"
    );

    // Every other result is the compact JSON payload, still one channel.
    let (_, result) = call(
        &TEXT,
        "uni_edit_replace",
        json!({"file": target, "old": "gamma", "new": "GAMMA", "expect_hash": revision}),
    );
    assert_eq!(result["isError"], json!(false));
    assert!(result.get("structuredContent").is_none());
    let payload: Value = serde_json::from_str(content_text(&result)).unwrap();
    assert_eq!(payload["ok"], json!(true));
    assert_eq!(payload["revision"].as_str().unwrap().len(), 64);
    assert_eq!(payload["changed_range"]["text"], json!("GAMMA\r\n"));

    let (_, result) = call(
        &TEXT,
        "uni_edit_replace",
        json!({"file": target, "old": "absent", "new": "x", "expect_hash": payload["revision"]}),
    );
    assert_eq!(result["isError"], json!(true));
    let error: Value = serde_json::from_str(content_text(&result)).unwrap();
    assert_eq!(error["error"], json!("target_not_found"));
    assert!(error["next_action"].is_string());
}

#[test]
fn text_mode_falls_back_to_exact_json_when_plain_text_would_lose_information() {
    let workspace = Workspace::new("fallback");
    for (name, body) in [
        ("mixed.txt", "one\r\ntwo\nthree\n"),
        ("formfeed.txt", "one\n\u{000c}two\n"),
        ("separator.txt", "one\u{2028}still one\ntwo\n"),
    ] {
        let target = workspace.abs(name);
        std::fs::write(&target, body).unwrap();
        let (_, result) = call(
            &TEXT,
            "uni_edit_read",
            json!({"file": target, "lines": "1-9"}),
        );
        assert_eq!(result["isError"], json!(false), "{name}");
        let payload: Value = serde_json::from_str(content_text(&result))
            .unwrap_or_else(|_| panic!("{name}: the fallback is the JSON payload"));
        let rebuilt: String = payload["lines"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: exact line entries"))
            .iter()
            .map(|entry| entry["text"].as_str().unwrap())
            .collect();
        assert_eq!(rebuilt, body, "{name}: exact terminators and characters");
    }

    // An unterminated final line is still plain text, flagged in metadata.
    let target = workspace.abs("tail.txt");
    std::fs::write(&target, "one\ntwo").unwrap();
    let (_, result) = call(
        &TEXT,
        "uni_edit_read",
        json!({"file": target, "lines": "1-2"}),
    );
    let text = content_text(&result);
    let metadata: Value = serde_json::from_str(text.split('\n').next().unwrap()).unwrap();
    assert_eq!(metadata["final_newline"], json!(false));
    assert!(text.ends_with("\n1|one\n2|two"), "{text}");
    let (_, lines) = read_parts(&result);
    assert_eq!(lines[1].1, "two");
}

/// A GBK, CRLF source-like file with Chinese comments, created through the
/// typed surface so the bytes on disk are real GBK.
fn create_gbk_fixture(workspace: &Workspace, name: &str, line_count: usize) -> (String, String) {
    let target = workspace.abs(name);
    let mut body = String::new();
    for index in 1..=line_count {
        if index % 5 == 0 {
            body.push_str(&format!("\t// 第{index}行：只比较队列上实际存在的任务。\n"));
        } else {
            body.push_str(&format!(
                "\t\tif (entry[{index}].no != slot.no) {{ log(\"mismatch\", {index}); }}\n"
            ));
        }
    }
    let (_, result) = call(
        &SUMMARY,
        "uni_edit_create",
        json!({"file": target, "content": body, "encoding": "gbk", "newline": "crlf"}),
    );
    assert_eq!(result["isError"], json!(false), "{result}");
    (target, body.replace('\n', "\r\n"))
}

#[test]
fn a_host_cap_pages_reads_and_the_pages_reassemble_the_file() {
    let workspace = Workspace::new("cap");
    let (target, expected) = create_gbk_fixture(&workspace, "legacy.cpp", 600);
    let raw = std::fs::read(&target).unwrap();
    assert!(String::from_utf8(raw).is_err(), "the fixture is not UTF-8");

    for content in [ContentMode::Text, ContentMode::Json, ContentMode::Summary] {
        let settings = Settings {
            content,
            max_content_bytes: Some(4096),
        };
        let (text, pages, largest) = read_all(&settings, json!({"file": target}));
        assert_eq!(text, expected, "{content:?}: pages reassemble the file");
        assert!(pages > 1, "{content:?}: the cap must page");
        // The cap bounds the serialized result; the JSON-RPC wrapper adds
        // a few dozen bytes around it.
        assert!(largest <= 4096 + 64, "{content:?}: largest line {largest}");

        let (ranged, _, largest) = read_all(&settings, json!({"file": target, "lines": "101-400"}));
        let wanted: String = keep_lines(&expected)[100..400].concat();
        assert_eq!(ranged, wanted, "{content:?}: ranged pages reassemble");
        assert!(largest <= 4096 + 64, "{content:?}: largest line {largest}");
    }

    // Plain text carries about twice the lines of the JSON line entries.
    let capped = |content| Settings {
        content,
        max_content_bytes: Some(4096),
    };
    let (_, text_pages, _) = read_all(&capped(ContentMode::Text), json!({"file": target}));
    let (_, summary_pages, _) = read_all(&capped(ContentMode::Summary), json!({"file": target}));
    assert!(
        text_pages < summary_pages,
        "text {text_pages} pages vs summary {summary_pages}"
    );
}

#[test]
fn a_read_pages_instead_of_failing_with_response_too_large() {
    let workspace = Workspace::new("budget");
    let (target, expected) = create_gbk_fixture(&workspace, "wide.cpp", 3000);
    assert!(expected.len() > 150_000);
    for settings in [TEXT, JSON, SUMMARY] {
        // Limits far above the frozen result budget are clamped to it.
        let (text, pages, largest) = read_all(
            &settings,
            json!({"file": target, "max_bytes": 5_000_000, "max_tokens": 5_000_000}),
        );
        assert_eq!(text, expected, "{:?}", settings.content);
        assert!(pages > 1, "{:?}", settings.content);
        assert!(
            largest <= MAX_TYPED_RESULT_BYTES,
            "{:?}: {largest} bytes on the wire",
            settings.content
        );
        // The default limits page as well and never error.
        let (text, _, largest) = read_all(&settings, json!({"file": target}));
        assert_eq!(text, expected, "{:?}", settings.content);
        assert!(largest <= MAX_TYPED_RESULT_BYTES);
    }
}

#[test]
fn max_bytes_bounds_the_whole_serialized_result() {
    let workspace = Workspace::new("maxbytes");
    let (target, _) = create_gbk_fixture(&workspace, "m.cpp", 400);
    for settings in [TEXT, JSON, SUMMARY] {
        let (line, result) = call(
            &settings,
            "uni_edit_read",
            json!({"file": target, "max_bytes": 3000, "mint_token": true}),
        );
        assert_eq!(result["isError"], json!(false), "{line}");
        let serialized = serde_json::to_string(&result).unwrap();
        assert!(
            serialized.len() <= 3000,
            "{:?}: result is {} bytes",
            settings.content,
            serialized.len()
        );
        let (metadata, lines) = read_parts(&result);
        assert_eq!(metadata["truncated"], json!(true));
        assert_eq!(metadata["limits"]["max_bytes"], json!(3000));
        assert!(!lines.is_empty(), "{:?}: some lines fit", settings.content);
    }
}

#[test]
fn truncation_metadata_precedes_the_line_text() {
    let workspace = Workspace::new("order");
    let (target, _) = create_gbk_fixture(&workspace, "o.cpp", 400);
    for arguments in [
        json!({"file": target, "max_bytes": 3000}),
        json!({"file": target, "lines": "10-390", "max_bytes": 3000}),
    ] {
        let (_, result) = call(&SUMMARY, "uni_edit_read", arguments);
        let serialized = serde_json::to_string(&result["structuredContent"]).unwrap();
        let bulk = serialized
            .find("\"lines\":[")
            .or_else(|| serialized.find("\"text\":\""))
            .expect("line text field");
        for key in [
            "\"truncated\"",
            "\"continuation\"",
            "\"next_action\"",
            "\"resolved_path\"",
        ] {
            let position = serialized
                .find(key)
                .unwrap_or_else(|| panic!("{key} present"));
            assert!(position < bulk, "{key} must precede the line text");
        }
    }
}

/// One read against a real server process started with exactly `env`
/// (the three result-channel variables are otherwise unset).
fn spawned_read(env: &[(&str, &str)], arguments: Value) -> Value {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let mut command = Command::new(env!("CARGO_BIN_EXE_uni-edit-mcp"));
    command
        .env_remove("UNI_EDIT_TYPED_CONTENT")
        .env_remove("UNI_EDIT_TYPED_LEGACY_TEXT")
        .env_remove("UNI_EDIT_TYPED_MAX_CONTENT_BYTES")
        .env_remove("UNI_EDIT_TELEMETRY");
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn uni-edit-mcp");
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "uni_edit_read", "arguments": arguments}
    });
    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{request}").expect("write request");
    drop(stdin);
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("stdout"))
        .read_line(&mut line)
        .expect("read response");
    let _ = child.wait();
    let response: Value = serde_json::from_str(line.trim()).expect("response JSON");
    response["result"].clone()
}

#[test]
fn the_environment_selects_the_content_mode_and_the_host_cap() {
    let workspace = Workspace::new("env");
    let (target, _) = create_gbk_fixture(&workspace, "e.cpp", 400);
    let arguments = json!({"file": target, "lines": "1-3"});

    // A host that configures nothing gets the single text channel.
    let result = spawned_read(&[], arguments.clone());
    assert!(result.get("structuredContent").is_none(), "{result}");
    assert!(content_text(&result).contains("\n1|"), "{result}");

    // The older variable keeps its meaning: both channels, JSON copy.
    let result = spawned_read(&[("UNI_EDIT_TYPED_LEGACY_TEXT", "1")], arguments.clone());
    let copy: Value = serde_json::from_str(content_text(&result)).unwrap();
    assert_eq!(copy, result["structuredContent"]);

    // An explicit mode wins over the older variable.
    let result = spawned_read(
        &[
            ("UNI_EDIT_TYPED_LEGACY_TEXT", "1"),
            ("UNI_EDIT_TYPED_CONTENT", "summary"),
        ],
        arguments.clone(),
    );
    assert!(result["structuredContent"]["revision"].is_string());
    assert!(content_text(&result).starts_with("ok revision="));

    // The host cap pages a read that would otherwise be far larger, and a
    // value below the floor is raised to it.
    for (cap, bound) in [("5000", 5000usize), ("10", 2048usize)] {
        let result = spawned_read(
            &[("UNI_EDIT_TYPED_MAX_CONTENT_BYTES", cap)],
            json!({"file": target}),
        );
        assert_eq!(result["isError"], json!(false), "{result}");
        let serialized = serde_json::to_string(&result).unwrap();
        assert!(
            serialized.len() <= bound,
            "cap {cap}: {} bytes",
            serialized.len()
        );
        let (metadata, lines) = read_parts(&result);
        assert_eq!(metadata["truncated"], json!(true));
        assert!(metadata["continuation"].is_string());
        assert!(!lines.is_empty(), "cap {cap}: some lines fit");
    }
}
