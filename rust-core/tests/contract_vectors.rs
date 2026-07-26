use std::fs;
use std::path::PathBuf;

use base64::Engine;
use serde_json::Value;
use uni_edit_rs::{profile, semantic_diff, verify};

fn vector(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("corpus")
        .join("vectors")
        .join(name);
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
