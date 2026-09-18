use std::fs;
use std::path::PathBuf;

use base64::Engine;
use serde_json::Value;
use uni_edit_rs::{profile, semantic_diff, structured_edit, verify};

fn vector(name: &str) -> Value {
    let vectors = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|dir| dir.join("corpus").join("vectors"))
        .find(|dir| dir.is_dir())
        .unwrap();
    let path = vectors.join(name);
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn codec_vectors_match_the_language_independent_contract() {
    let document = vector("codec.json");
    assert_eq!(document["version"], 1);
    assert_eq!(document["kind"], "codec");

    for case in document["cases"].as_array().unwrap() {
        let operation = case["operation"].as_str().unwrap();
        let encoding = case["encoding"].as_str().unwrap();
        let bom = case["bom"].as_str().unwrap();
        let expected_error = case.get("error").and_then(Value::as_str);
        match operation {
            "roundtrip" => {
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(case["bytes_b64"].as_str().unwrap())
                    .unwrap();
                let text = profile::decode_text(&raw, encoding, bom).unwrap();
                assert_eq!(text, case["text"].as_str().unwrap());
                assert_eq!(verify::encode_text(&text, encoding, bom).unwrap(), raw);
            }
            "encode_error" => {
                let error =
                    verify::encode_text(case["text"].as_str().unwrap(), encoding, bom).unwrap_err();
                assert_eq!(Some(error.code.as_str()), expected_error);
            }
            "decode_error" => {
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(case["bytes_b64"].as_str().unwrap())
                    .unwrap();
                let error = profile::decode_text(&raw, encoding, bom).unwrap_err();
                assert_eq!(Some(error.code.as_str()), expected_error);
            }
            other => panic!("unsupported codec vector operation: {other}"),
        }
    }
}

#[test]
fn semantic_diff_vectors_match_the_language_independent_contract() {
    let document = vector("semantic-diff.json");
    assert_eq!(document["version"], 1);
    assert_eq!(document["kind"], "semantic_diff");

    for case in document["cases"].as_array().unwrap() {
        let result = semantic_diff::decoded_diff(
            case["before"].as_str().unwrap(),
            case["after"].as_str().unwrap(),
            case["from_label"].as_str().unwrap(),
            case["to_label"].as_str().unwrap(),
            case["max_lines"].as_i64().unwrap(),
        )
        .unwrap();
        for field in [
            "semantic_changed",
            "diff",
            "diff_line_count",
            "shown_diff_lines",
            "truncated",
        ] {
            assert_eq!(
                result[field],
                case[field],
                "vector {} field {field}",
                case["name"].as_str().unwrap()
            );
        }
    }
}

#[test]
fn structured_edit_vectors_match_the_language_independent_contract() {
    let document = vector("edit.json");
    assert_eq!(document["version"], 1);
    assert_eq!(document["kind"], "structured_edit");

    for (case_index, case) in document["cases"].as_array().unwrap().iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let edit = case["edit"].as_object().unwrap();
        let result = structured_edit::apply_structured_edit(
            case["text"].as_str().unwrap(),
            edit,
            case_index + 1,
            case["target_newline"].as_str().unwrap(),
            case["encoding"].as_str().unwrap(),
            case["bom"].as_str().unwrap(),
            "",
        );

        if let Some(expected_error) = case.get("error").and_then(Value::as_str) {
            let error = result.expect_err("error vector unexpectedly succeeded");
            assert_eq!(
                error.code, expected_error,
                "vector {name} returned wrong error"
            );
            continue;
        }

        let outcome = result.expect("success vector unexpectedly failed");
        assert_eq!(
            outcome.text,
            case["result"].as_str().unwrap(),
            "vector {name} result"
        );
        assert_eq!(
            outcome.match_count,
            case["matches"].as_u64().unwrap() as usize,
            "vector {name} match count"
        );
        assert_eq!(
            outcome.active_old,
            case["active_old"].as_str().unwrap(),
            "vector {name} active guard"
        );
    }
}
