"""Freeze current uni-edit behavior into golden corpus cases.

Executes scenario steps against a reference CLI and records exit codes,
masked streams, and final file bytes as corpus cases. Recording imports
only runner helpers; validation (runner.py) never imports this module or
uni_edit itself.

Usage: python3 corpus/generate.py --cli ./uni-edit [--only NAME]
"""

from __future__ import annotations

import argparse
import base64
import copy
import json
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from runner import (  # noqa: E402
    mask_workspace,
    normalized_workspace,
    substitute_references,
)

MASKED_KEYS = {"continuation"}


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def mask_dynamic(value: object) -> object:
    if isinstance(value, dict):
        return {
            key: "__ANY__" if key in MASKED_KEYS else mask_dynamic(item)
            for key, item in value.items()
        }
    if isinstance(value, list):
        return [mask_dynamic(item) for item in value]
    return value


def config(text: str) -> dict[str, bytes]:
    return {".uni-edit.toml": text.encode("utf-8")}


UTF8_CFG = config('[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n')
AUTO_CFG = config('[defaults]\nencoding = "auto"\nnewline = "preserve"\nmanaged = true\n')
GBK_CFG = config(
    '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n\n'
    '[[rules]]\nglob = "*.cpp"\nencoding = "gbk"\nnewline = "preserve"\nmanaged = true\n'
)
REQUIRE_CRLF_CFG = config(
    '[defaults]\nencoding = "utf-8"\nnewline = "require-crlf"\nmanaged = true\n'
)
MIGRATE_LF_CFG = config(
    '[defaults]\nencoding = "utf-8"\nnewline = "migrate-lf"\nmanaged = true\n'
)
UTF16LE_CFG = config(
    '[defaults]\nencoding = "utf-8"\nmanaged = true\n\n'
    '[[rules]]\nglob = "*.u16"\nencoding = "utf-16-le"\nmanaged = true\n'
)
UTF16BE_CFG = config(
    '[defaults]\nencoding = "utf-8"\nmanaged = true\n\n'
    '[[rules]]\nglob = "*.u16"\nencoding = "utf-16-be"\nmanaged = true\n'
)
SIG_CFG = config(
    '[defaults]\nencoding = "utf-8"\nmanaged = true\n\n'
    '[[rules]]\nglob = "*.sig"\nencoding = "utf-8-sig"\nmanaged = true\n'
)

GBK_BYTES = "// \u914d\u7f6e\u6a21\u5757\r\nint value = 1;\r\nint other = 2;\r\n".encode("gbk")
ASCII_LF = b"alpha\nbeta\ngamma\n"
BIG_ASCII = "".join(
    f"line {index:05d} " + "x" * 60 + "\n" for index in range(3200)
).encode("utf-8")


def scenarios() -> list[dict[str, object]]:
    cases: list[dict[str, object]] = []

    def case(
        name: str,
        files: dict[str, bytes],
        steps: list[dict[str, object]],
        expect_files: list[str] | None = None,
        expect_missing: list[str] | None = None,
    ) -> None:
        cases.append(
            {
                "name": name,
                "files": files,
                "steps": steps,
                "capture_files": expect_files or [],
                "expect_missing": expect_missing or [],
            }
        )

    def step(argv: list[str], stdin: str | None = None) -> dict[str, object]:
        built: dict[str, object] = {"argv": argv}
        if stdin is not None:
            built["stdin_b64"] = b64(stdin.encode("utf-8"))
        return built

    # --- inspect / policy / explain across encodings ---
    for label, files, target in (
        ("ascii", {**UTF8_CFG, "a.txt": ASCII_LF}, "a.txt"),
        ("utf8-multibyte", {**UTF8_CFG, "a.txt": "\u6c49\u5b57\n\u00e9\n".encode()}, "a.txt"),
        ("utf8-bom", {**SIG_CFG, "a.sig": b"\xef\xbb\xbfhello\n"}, "a.sig"),
        ("utf16-le", {**UTF16LE_CFG, "a.u16": "hi\r\n".encode("utf-16-le")}, "a.u16"),
        ("utf16-be", {**UTF16BE_CFG, "a.u16": "hi\n".encode("utf-16-be")}, "a.u16"),
        ("gbk-crlf", {**GBK_CFG, "a.cpp": GBK_BYTES}, "a.cpp"),
        ("gbk-auto-detect", {**AUTO_CFG, "a.txt": GBK_BYTES}, "a.txt"),
    ):
        case(f"inspect-{label}", files, [step(["inspect", target, "--json"])])
    case(
        "inspect-presentations",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(["inspect", "a.txt"]),
            step(["inspect", "a.txt", "--json"]),
            step(["inspect", "a.txt", "--agent"]),
            step(["inspect", "a.txt", "--field", "sha256"]),
            step(["inspect", "a.txt", "--field", "sha256", "--json"]),
            step(["inspect", "a.txt", "--field", "sha256", "--agent"]),
        ],
    )
    case(
        "inspect-python-gbk-boundary",
        {**AUTO_CFG, "a.txt": b"\x80\xa1\x40\n"},
        [
            step(["inspect", "a.txt", "--agent"]),
            step(["read", "a.txt", "--agent"]),
        ],
    )
    case(
        "policy-presentations",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(["policy", "a.txt"]),
            step(["policy", "a.txt", "--json"]),
            step(["policy", "a.txt", "--agent"]),
        ],
    )
    case(
        "config-presentations",
        UTF8_CFG,
        [
            step(["config", "check", "."]),
            step(["config", "check", ".", "--json"]),
            step(["config", "check", ".", "--agent"]),
        ],
    )
    case(
        "cli-help-read-only",
        {},
        [
            step(["--help"]),
            step(["read", "--help"]),
            step(["inspect", "--help"]),
            step(["policy", "--help"]),
            step(["config", "--help"]),
            step(["config", "check", "--help"]),
            step(["--version"]),
        ],
    )
    case(
        "policy-and-explain",
        {**GBK_CFG, "a.cpp": GBK_BYTES},
        [
            step(["policy", "a.cpp", "--json"]),
            step(["explain", "a.cpp", "--json"]),
        ],
    )

    # --- read ---
    read_files = {**GBK_CFG, "a.cpp": GBK_BYTES}
    case("read-lines-agent", read_files, [step(["read", "a.cpp", "--lines", "1-2", "--agent"])])
    case("read-full-agent", read_files, [step(["read", "a.cpp", "--agent"])])
    case("read-full-json", read_files, [step(["read", "a.cpp", "--json"])])
    case("read-plain", read_files, [step(["read", "a.cpp"])])
    case(
        "read-find-unique-default-context",
        read_files,
        [step(["read", "a.cpp", "--find", "int value", "--agent"])],
    )
    case(
        "read-find-ambiguous",
        read_files,
        [step(["read", "a.cpp", "--find", "int ", "--agent"])],
    )
    case(
        "read-find-occurrence",
        read_files,
        [step(["read", "a.cpp", "--find", "int ", "--occurrence", "2", "--context", "0", "--agent"])],
    )
    case(
        "read-find-not-found",
        read_files,
        [step(["read", "a.cpp", "--find", "missing", "--agent"])],
    )
    case(
        "read-find-attached-dash",
        {**UTF8_CFG, "a.txt": b"keep\n--dry-run\nend\n"},
        [step(["read", "a.txt", "--find=--dry-run", "--context", "0", "--agent"])],
    )
    case(
        "read-multiline-find",
        {**UTF8_CFG, "a.txt": b"one\ntwo\nthree\nfour\n"},
        [step(["read", "a.txt", "--find", "two\nthree", "--context", "1", "--agent"])],
    )
    case(
        "read-truncation-and-continue",
        {**UTF8_CFG, "big.txt": BIG_ASCII},
        [
            step(["read", "big.txt", "--agent"]),
            step(["read", "--continue", "{step0.continuation}", "--agent"]),
        ],
    )
    case(
        "read-explicit-limit-budget-exceeded",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [step(["read", "a.txt", "--max-bytes", "3", "--agent"])],
    )
    case(
        "read-missing-file",
        UTF8_CFG,
        [step(["read", "absent.txt", "--agent"])],
    )

    # --- replace ---
    case(
        "replace-inline-gbk-crlf",
        {**GBK_CFG, "a.cpp": GBK_BYTES},
        [
            step(["read", "a.cpp", "--lines", "2-2", "--agent"]),
            step(
                [
                    "replace", "a.cpp",
                    "--old", "int value = 1;",
                    "--new", "int value = 42;",
                    "--expect-hash", "{step0.revision}",
                    "--agent",
                ]
            ),
        ],
        expect_files=["a.cpp"],
    )
    case(
        "replace-ambiguous-rejected",
        {**UTF8_CFG, "a.txt": b"dup\ndup\n"},
        [
            step(["read", "a.txt", "--lines", "1-1", "--agent"]),
            step(
                ["replace", "a.txt", "--old", "dup", "--new", "x",
                 "--expect-hash", "{step0.revision}", "--agent"]
            ),
        ],
        expect_files=["a.txt"],
    )
    case(
        "replace-occurrence-two",
        {**UTF8_CFG, "a.txt": b"dup\ndup\n"},
        [
            step(["read", "a.txt", "--lines", "1-1", "--agent"]),
            step(
                ["replace", "a.txt", "--old", "dup", "--new", "two",
                 "--occurrence", "2",
                 "--expect-hash", "{step0.revision}", "--agent"]
            ),
        ],
        expect_files=["a.txt"],
    )
    case(
        "replace-requires-hash",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [step(["replace", "a.txt", "--old", "beta", "--new", "b", "--agent"])],
        expect_files=["a.txt"],
    )
    case(
        "replace-stale-hash",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(
                ["replace", "a.txt", "--old", "beta", "--new", "b",
                 "--expect-hash", "0" * 64, "--agent"]
            )
        ],
        expect_files=["a.txt"],
    )
    case(
        "replace-idempotent-noop",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(["read", "a.txt", "--lines", "1-1", "--agent"]),
            step(
                ["replace", "a.txt", "--old", "beta", "--new", "beta",
                 "--expect-hash", "{step0.revision}", "--agent"]
            ),
        ],
        expect_files=["a.txt"],
    )

    # --- patch ---
    case(
        "patch-single-hunk-gbk",
        {**GBK_CFG, "a.cpp": GBK_BYTES},
        [
            step(["read", "a.cpp", "--lines", "2-2", "--agent"]),
            step(
                ["patch", "a.cpp", "-", "--expect-hash", "{step0.revision}", "--agent"],
                stdin="@@ -2 +2 @@\n-int value = 1;\n+int value = 99;\n",
            ),
        ],
        expect_files=["a.cpp"],
    )
    case(
        "patch-multi-hunk-utf16",
        {**UTF16LE_CFG, "a.u16": "one\r\ntwo\r\nthree\r\n".encode("utf-16-le")},
        [
            step(["read", "a.u16", "--lines", "1-3", "--agent"]),
            step(
                ["patch", "a.u16", "-", "--expect-hash", "{step0.revision}", "--agent"],
                stdin="@@ -1 +1 @@\n-one\n+ONE\n@@ -3 +3 @@\n-three\n+THREE\n",
            ),
        ],
        expect_files=["a.u16"],
    )
    case(
        "patch-context-mismatch",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(["read", "a.txt", "--lines", "1-1", "--agent"]),
            step(
                ["patch", "a.txt", "-", "--expect-hash", "{step0.revision}", "--agent"],
                stdin="@@ -2 +2 @@\n-wrong\n+beta2\n",
            ),
        ],
        expect_files=["a.txt"],
    )
    case(
        "patch-no-final-newline-marker",
        {**UTF8_CFG, "a.txt": b"alpha\nend"},
        [
            step(["read", "a.txt", "--lines", "1-2", "--agent"]),
            step(
                ["patch", "a.txt", "-", "--expect-hash", "{step0.revision}", "--agent"],
                stdin="@@ -2 +2 @@\n-end\n\\ No newline at end of file\n+end!\n\\ No newline at end of file\n",
            ),
        ],
        expect_files=["a.txt"],
    )
    case(
        "patch-dry-run",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(["read", "a.txt", "--lines", "2-2", "--agent"]),
            step(
                ["patch", "a.txt", "-", "--expect-hash", "{step0.revision}",
                 "--dry-run", "--agent"],
                stdin="@@ -2 +2 @@\n-beta\n+BETA\n",
            ),
        ],
        expect_files=["a.txt"],
    )

    # --- create ---
    case(
        "create-utf8-stdin",
        UTF8_CFG,
        [step(["create", "fresh.txt", "--content-file", "-", "--agent"], stdin="hello\n\u6c49\u5b57\n")],
        expect_files=["fresh.txt"],
    )
    case(
        "create-parent-missing",
        UTF8_CFG,
        [step(["create", "sub/fresh.txt", "--content-file", "-", "--agent"], stdin="x\n")],
        expect_missing=["sub/fresh.txt"],
    )
    case(
        "create-path-exists",
        {**UTF8_CFG, "fresh.txt": b"old\n"},
        [step(["create", "fresh.txt", "--content-file", "-", "--agent"], stdin="new\n")],
        expect_files=["fresh.txt"],
    )
    case(
        "create-utf8-sig-bom-policy",
        SIG_CFG,
        [step(["create", "fresh.sig", "--content-file", "-", "--agent"], stdin="hello\n")],
        expect_files=["fresh.sig"],
    )
    case(
        "create-crlf-newline-flag",
        UTF8_CFG,
        [step(["create", "fresh.txt", "--content", "a\nb\n", "--newline", "crlf", "--agent"])],
        expect_files=["fresh.txt"],
    )

    # --- apply ---
    case(
        "apply-v1-replace-and-insert",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(["read", "a.txt", "--lines", "1-3", "--agent"]),
            step(
                ["apply", "-", "--agent"],
                stdin=json.dumps(
                    {
                        "file": "a.txt",
                        "expect_hash": "{step0.revision}",
                        "edits": [
                            {"type": "replace", "old": "beta\n", "new": "BETA\n"},
                            {"type": "insert_after", "anchor": "BETA\n", "text": "inserted\n"},
                        ],
                    }
                ),
            ),
        ],
        expect_files=["a.txt"],
    )
    case(
        "apply-v2-batch-two-files",
        {**UTF8_CFG, "one.txt": b"first\n", "two.txt": b"second\n"},
        [
            step(["read", "one.txt", "--lines", "1-1", "--agent"]),
            step(["read", "two.txt", "--lines", "1-1", "--agent"]),
            step(
                ["apply", "-", "--agent"],
                stdin=json.dumps(
                    {
                        "version": 2,
                        "files": [
                            {
                                "file": "one.txt",
                                "expect_hash": "{step0.revision}",
                                "edits": [{"old": "first", "new": "FIRST"}],
                            },
                            {
                                "file": "two.txt",
                                "expect_hash": "{step1.revision}",
                                "edits": [{"old": "second", "new": "SECOND"}],
                            },
                        ],
                    }
                ),
            ),
        ],
        expect_files=["one.txt", "two.txt"],
    )
    case(
        "apply-stale-hash-rejected",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(
                ["apply", "-", "--agent"],
                stdin=json.dumps(
                    {
                        "file": "a.txt",
                        "expect_hash": "0" * 64,
                        "edits": [{"type": "replace", "old": "beta\n", "new": "b\n"}],
                    }
                ),
            )
        ],
        expect_files=["a.txt"],
    )
    case(
        "preview-does-not-write",
        {**UTF8_CFG, "a.txt": ASCII_LF},
        [
            step(["read", "a.txt", "--lines", "2-2", "--agent"]),
            step(
                ["apply", "-", "--dry-run", "--agent"],
                stdin=json.dumps(
                    {
                        "file": "a.txt",
                        "expect_hash": "{step0.revision}",
                        "edits": [{"type": "replace", "old": "beta\n", "new": "B\n"}],
                    }
                ),
            ),
        ],
        expect_files=["a.txt"],
    )

    # --- newline policies ---
    case(
        "require-crlf-rejects-lf-file",
        {**REQUIRE_CRLF_CFG, "a.txt": b"one\ntwo\n"},
        [
            step(["read", "a.txt", "--lines", "1-1", "--agent"]),
            step(
                ["replace", "a.txt", "--old", "one", "--new", "ONE",
                 "--expect-hash", "{step0.revision}", "--agent"]
            ),
        ],
        expect_files=["a.txt"],
    )
    case(
        "migrate-lf-normalizes-crlf",
        {**MIGRATE_LF_CFG, "a.txt": b"one\r\ntwo\r\n"},
        [
            step(["read", "a.txt", "--lines", "1-1", "--agent"]),
            step(
                ["replace", "a.txt", "--old", "one", "--new", "ONE",
                 "--expect-hash", "{step0.revision}", "--agent"]
            ),
        ],
        expect_files=["a.txt"],
    )
    case(
        "preserve-keeps-mixed-newlines",
        {**UTF8_CFG, "a.txt": b"one\r\ntwo\nthree\r\n"},
        [
            step(["read", "a.txt", "--lines", "2-2", "--agent"]),
            step(
                ["replace", "a.txt", "--old", "two", "--new", "TWO",
                 "--expect-hash", "{step0.revision}", "--agent"]
            ),
        ],
        expect_files=["a.txt"],
    )

    # --- config / verify / init ---
    case(
        "config-check-valid",
        GBK_CFG,
        [step(["config", "check", "--json"])],
    )
    case(
        "config-check-invalid",
        config('[defaults]\nencoding = "nope"\n'),
        [step(["config", "check", "--json"])],
    )
    case(
        "verify-clean-file",
        {**GBK_CFG, "a.cpp": GBK_BYTES},
        [step(["verify", "a.cpp", "--json"])],
    )
    case(
        "init-scan-proposes-rules",
        {"legacy.cpp": GBK_BYTES, "bom.txt": b"\xef\xbb\xbfx\n", "plain.txt": b"ok\n"},
        [step(["init", "--scan"])],
        expect_files=[".uni-edit.proposed.toml"],
    )
    return cases


def record(case_definition: dict[str, object], cli: Path) -> dict[str, object]:
    files = dict(case_definition["files"])  # type: ignore[arg-type]
    with tempfile.TemporaryDirectory(prefix="uec-gen-") as temp_dir:
        workspace = normalized_workspace(temp_dir)
        for relative, data in files.items():
            target = workspace / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        recorded_steps: list[dict[str, object]] = []
        step_outputs: list[dict[str, object]] = []
        for template in case_definition["steps"]:  # type: ignore[union-attr]
            argv = [
                substitute_references(argument, step_outputs)
                for argument in template["argv"]
            ]
            stdin_bytes = None
            if "stdin_b64" in template:
                raw = base64.b64decode(template["stdin_b64"]).decode("utf-8")
                stdin_bytes = substitute_references(raw, step_outputs).encode("utf-8")
            completed = subprocess.run(
                [str(cli), *argv],
                cwd=workspace,
                input=stdin_bytes,
                capture_output=True,
                timeout=120,
            )
            stdout_text = mask_workspace(
                completed.stdout.decode("utf-8", errors="replace"), workspace
            )
            stderr_text = mask_workspace(
                completed.stderr.decode("utf-8", errors="replace"), workspace
            )
            recorded: dict[str, object] = copy.deepcopy(template)
            recorded["exit"] = completed.returncode
            for stream_name, text in (("stdout", stdout_text), ("stderr", stderr_text)):
                try:
                    payload = json.loads(text)
                except ValueError:
                    recorded[stream_name] = text
                    continue
                if isinstance(payload, dict):
                    recorded[stream_name] = {"json": mask_dynamic(payload)}
                else:
                    recorded[stream_name] = text
            parsed: dict[str, object] = {}
            for text in (
                completed.stdout.decode("utf-8", errors="replace"),
                completed.stderr.decode("utf-8", errors="replace"),
            ):
                try:
                    candidate = json.loads(text)
                except ValueError:
                    continue
                if isinstance(candidate, dict):
                    parsed = candidate
                    break
            step_outputs.append(parsed)
            recorded_steps.append(recorded)
        expect_files = {
            relative: b64((workspace / relative).read_bytes())
            for relative in case_definition["capture_files"]  # type: ignore[union-attr]
        }
    return {
        "name": case_definition["name"],
        "files": {relative: b64(data) for relative, data in files.items()},
        "steps": recorded_steps,
        "expect_files": expect_files,
        "expect_missing": case_definition["expect_missing"],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True)
    parser.add_argument("--only")
    arguments = parser.parse_args()
    cli = Path(arguments.cli).resolve()
    output_dir = Path(__file__).parent / "cases"
    output_dir.mkdir(parents=True, exist_ok=True)
    count = 0
    for definition in scenarios():
        if arguments.only and arguments.only not in str(definition["name"]):
            continue
        recorded = record(definition, cli)
        target = output_dir / f"{definition['name']}.json"
        target.write_text(
            json.dumps(recorded, ensure_ascii=False, indent=1) + "\n",
            encoding="utf-8",
        )
        count += 1
        print(f"recorded {definition['name']}")
    print(f"{count} cases recorded into {output_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
