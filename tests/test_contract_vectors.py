from __future__ import annotations

import base64
import importlib
import json
import sys
import unittest
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "reference" / "python" / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

core = importlib.import_module("uni_edit.core")
unified_diff = importlib.import_module("uni_edit.unified_diff")

UniEditError = core.UniEditError
analyze_newlines = core.analyze_newlines
apply_newline_write_policy = core.apply_newline_write_policy
apply_structured_edit = core.apply_structured_edit
decode_text = core.decode_text
decoded_diff = core.decoded_diff
detect_trailing_newline = core.detect_trailing_newline
encode_text = core.encode_text
normalize_newlines = core.normalize_newlines
UnifiedDiffError = unified_diff.UnifiedDiffError
parse_and_apply_unified_diff = unified_diff.parse_and_apply_unified_diff

VECTORS = ROOT / "corpus" / "vectors"


def load_vector(name: str) -> dict[str, Any]:
    payload = json.loads((VECTORS / name).read_text(encoding="utf-8"))
    if not isinstance(payload, dict):
        raise AssertionError(f"{name} must contain a JSON object")
    if payload.get("version") != 1:
        raise AssertionError(f"{name} has an unsupported schema version")
    return payload


class ContractVectorTests(unittest.TestCase):
    def test_codec_vectors(self) -> None:
        payload = load_vector("codec.json")
        self.assertEqual(payload["kind"], "codec")
        for case in payload["cases"]:
            with self.subTest(case=case["name"]):
                operation = case["operation"]
                raw = (
                    base64.b64decode(case["bytes_b64"], validate=True)
                    if "bytes_b64" in case
                    else b""
                )
                if operation == "roundtrip":
                    self.assertEqual(
                        encode_text(case["text"], case["encoding"], case["bom"]),
                        raw,
                    )
                    self.assertEqual(
                        decode_text(raw, case["encoding"], case["bom"]),
                        case["text"],
                    )
                elif operation == "encode_error":
                    with self.assertRaises(UniEditError) as context:
                        encode_text(case["text"], case["encoding"], case["bom"])
                    self.assertEqual(context.exception.code, case["error"])
                elif operation == "decode_error":
                    with self.assertRaises(UniEditError) as context:
                        decode_text(raw, case["encoding"], case["bom"])
                    self.assertEqual(context.exception.code, case["error"])
                else:
                    self.fail(f"unknown codec operation: {operation}")

    def test_newline_vectors(self) -> None:
        payload = load_vector("newline.json")
        self.assertEqual(payload["kind"], "newline")
        for case in payload["analyze"]:
            with self.subTest(case=case["name"]):
                profile, dominant, mixed, counts = analyze_newlines(case["text"])
                self.assertEqual(profile, case["profile"])
                self.assertEqual(dominant, case["dominant"])
                self.assertEqual(mixed, case["mixed"])
                self.assertEqual(counts, case["counts"])
                self.assertEqual(
                    detect_trailing_newline(case["text"]),
                    case["trailing"],
                )
        for case in payload["normalize"]:
            with self.subTest(case=case["name"]):
                self.assertEqual(
                    normalize_newlines(case["text"], case["style"]),
                    case["result"],
                )
        for case in payload["write_policy"]:
            with self.subTest(case=case["name"]):
                self.assertEqual(
                    apply_newline_write_policy(case["policy"], case["text"]),
                    case["result"],
                )

    def test_structured_edit_vectors(self) -> None:
        payload = load_vector("edit.json")
        self.assertEqual(payload["kind"], "structured_edit")
        for index, case in enumerate(payload["cases"], start=1):
            with self.subTest(case=case["name"]):
                if "error" in case:
                    with self.assertRaises(UniEditError) as context:
                        apply_structured_edit(
                            case["text"],
                            case["edit"],
                            index=index,
                            target_newline=case["target_newline"],
                            encoding=case["encoding"],
                            bom=case["bom"],
                        )
                    self.assertEqual(context.exception.code, case["error"])
                    continue
                result, matches, active_old = apply_structured_edit(
                    case["text"],
                    case["edit"],
                    index=index,
                    target_newline=case["target_newline"],
                    encoding=case["encoding"],
                    bom=case["bom"],
                )
                self.assertEqual(result, case["result"])
                self.assertEqual(matches, case["matches"])
                self.assertEqual(active_old, case["active_old"])

    def test_semantic_diff_vectors(self) -> None:
        payload = load_vector("semantic-diff.json")
        self.assertEqual(payload["kind"], "semantic_diff")
        for case in payload["cases"]:
            with self.subTest(case=case["name"]):
                result = decoded_diff(
                    case["before"],
                    case["after"],
                    from_label=case["from_label"],
                    to_label=case["to_label"],
                    max_lines=case["max_lines"],
                )
                expected = {
                    key: case[key]
                    for key in (
                        "semantic_changed",
                        "diff",
                        "diff_line_count",
                        "shown_diff_lines",
                        "truncated",
                    )
                }
                self.assertEqual(result, expected)

    def test_unified_patch_vectors(self) -> None:
        payload = load_vector("patch.json")
        self.assertEqual(payload["kind"], "unified_patch")
        for case in payload["cases"]:
            with self.subTest(case=case["name"]):
                if "error" in case:
                    with self.assertRaises(UnifiedDiffError) as context:
                        parse_and_apply_unified_diff(
                            case["text"],
                            case["patch"],
                            addition_newline=case["addition_newline"],
                        )
                    self.assertEqual(context.exception.code, case["error"])
                    continue
                result = parse_and_apply_unified_diff(
                    case["text"],
                    case["patch"],
                    addition_newline=case["addition_newline"],
                )
                self.assertEqual(result.text, case["result"])
                self.assertEqual(result.hunk_count, case["hunks"])
                self.assertEqual(result.added_lines, case["added"])
                self.assertEqual(result.removed_lines, case["removed"])
                self.assertEqual(result.context_lines, case["context"])


if __name__ == "__main__":
    unittest.main()
