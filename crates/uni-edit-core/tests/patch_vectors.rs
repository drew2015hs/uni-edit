use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use uni_edit_rs::unified_diff;

#[test]
fn patch_vectors_match_the_language_independent_contract() {
    let vectors = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|dir| dir.join("corpus").join("vectors"))
        .find(|dir| dir.is_dir())
        .unwrap();
    let path = vectors.join("patch.json");
    let document: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(document["version"], 1);
    assert_eq!(document["kind"], "unified_patch");

    for case in document["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let result = unified_diff::parse_and_apply_unified_diff(
            case["text"].as_str().unwrap(),
            case["patch"].as_str().unwrap(),
            case["addition_newline"].as_str().unwrap(),
        );
        if let Some(expected_error) = case.get("error").and_then(Value::as_str) {
            assert_eq!(
                result
                    .expect_err("error vector unexpectedly succeeded")
                    .code,
                expected_error,
                "vector {name} error"
            );
            continue;
        }

        let outcome = result.expect("success vector unexpectedly failed");
        assert_eq!(outcome.text, case["result"], "vector {name} text");
        assert_eq!(outcome.hunk_count, case["hunks"].as_u64().unwrap() as usize);
        assert_eq!(
            outcome.added_lines,
            case["added"].as_u64().unwrap() as usize
        );
        assert_eq!(
            outcome.removed_lines,
            case["removed"].as_u64().unwrap() as usize
        );
        assert_eq!(
            outcome.context_lines,
            case["context"].as_u64().unwrap() as usize
        );
    }
}
