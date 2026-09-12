//! Selection-token hardening coverage (A69 / E2.1).

use serde_json::{Value, json};
use std::path::PathBuf;
use uni_edit_typed::handle_line;

static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Workspace {
    path: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let serial = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("uni-edit-token-hard-{label}-{serial}"));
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
        let line = handle_line(&request.to_string()).expect("request must answer");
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

fn read_token(workspace: &Workspace, file: &str, lines: &str) -> String {
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(workspace, file), "lines": lines}),
    );
    assert!(!is_error, "{payload}");
    payload["selection_token"]
        .as_str()
        .expect("token emitted")
        .to_string()
}

#[test]
fn selection_token_emits_for_find_and_full_file() {
    let workspace = Workspace::new("emit");
    std::fs::write(
        workspace.path.join("a.txt"),
        "alpha\nunique-anchor-here\nomega\n",
    )
    .unwrap();
    let (payload, is_error) = workspace.call(
        "uni_edit_read",
        json!({"file": wp(&workspace, "a.txt"), "find": "unique-anchor-here"}),
    );
    assert!(!is_error, "{payload}");
    let token = payload["selection_token"].as_str().expect("find token");
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": token, "text": "replaced-anchor\n"}),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("a.txt")).unwrap(),
        "alpha\nreplaced-anchor\nomega\n"
    );

    let workspace = Workspace::new("full");
    std::fs::write(workspace.path.join("b.txt"), "only\n").unwrap();
    let (payload, is_error) =
        workspace.call("uni_edit_read", json!({"file": wp(&workspace, "b.txt")}));
    assert!(!is_error, "{payload}");
    let token = payload["selection_token"].as_str().expect("full-file token");
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "b.txt"), "selection_token": token, "text": "fresh\n"}),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(
        std::fs::read_to_string(workspace.path.join("b.txt")).unwrap(),
        "fresh\n"
    );
}

#[test]
fn selection_token_handles_bom_crlf_eof_and_gbk() {
    let workspace = Workspace::new("bom");
    let mut raw = vec![0xef, 0xbb, 0xbf];
    raw.extend_from_slice(b"keep\r\nchange me");
    std::fs::write(workspace.path.join("a.txt"), &raw).unwrap();
    let token = read_token(&workspace, "a.txt", "2-2");
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "a.txt"), "selection_token": token, "text": "changed"}),
    );
    assert!(!is_error, "{payload}");
    let published = std::fs::read(workspace.path.join("a.txt")).unwrap();
    assert!(published.starts_with(&[0xef, 0xbb, 0xbf]));
    assert_eq!(&published[3..], b"keep\r\nchanged");

    let workspace = Workspace::new("gbk");
    std::fs::write(
        workspace.path.join(".uni-edit.toml"),
        "[defaults]\nencoding = \"utf-8\"\nnewline = \"preserve\"\nmanaged = false\n\n[[rules]]\nglob = \"legacy.txt\"\nencoding = \"gbk\"\nnewline = \"preserve\"\nmanaged = true\n",
    )
    .unwrap();
    let (encoded, _, had_errors) = encoding_rs::GBK.encode("旧行\r\n目标行\r\n尾\r\n");
    assert!(!had_errors);
    std::fs::write(workspace.path.join("legacy.txt"), encoded.as_ref()).unwrap();
    let token = read_token(&workspace, "legacy.txt", "2-2");
    let (payload, is_error) = workspace.call(
        "uni_edit_replace",
        json!({"file": wp(&workspace, "legacy.txt"), "selection_token": token, "text": "新行\r\n"}),
    );
    assert!(!is_error, "{payload}");
    let published = std::fs::read(workspace.path.join("legacy.txt")).unwrap();
    let (expected, _, had_errors) = encoding_rs::GBK.encode("旧行\r\n新行\r\n尾\r\n");
    assert!(!had_errors);
    assert_eq!(published, expected.as_ref());
}
