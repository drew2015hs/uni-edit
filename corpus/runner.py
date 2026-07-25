"""Language-agnostic golden corpus runner for any uni-edit CLI binary.

Runs every corpus case against a CLI given only its executable path. It
deliberately never imports uni_edit: correct behavior is defined purely by
input bytes, argv, stdin, exit codes, streams, and output bytes
(ADR-0034 Stage B / ADR-0036).

Case schema (corpus/cases/*.json):

{
  "name": "case-id",
  "files": {"relative/path": "<base64 input bytes>"},
  "steps": [
    {
      "argv": ["read", "file.txt", "--agent"],
      "stdin_b64": "<optional base64 stdin>",
      "exit": 0,
      "stdout": {"json": {...}} | "<exact text>",
      "stderr": {"json": {...}} | "<exact text>"
    }
  ],
  "expect_files": {"relative/path": "<base64 final bytes>"}
}

Matching rules:
- The workspace absolute path is replaced by "__WS__" in both streams
  before comparison, so cases stay machine-independent.
- Inside a {"json": ...} expectation the string "__ANY__" matches any
  value at that position (used for continuation tokens).
- "{stepN.field}" inside argv or stdin text is replaced by the top-level
  string field of step N's actual parsed stdout JSON, enabling
  read -> patch revision chains and continuation flows.
"""

from __future__ import annotations

import argparse
import base64
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ANY_SENTINEL = "__ANY__"
WS_SENTINEL = "__WS__"
STEP_REFERENCE = re.compile(r"\{step(\d+)\.([A-Za-z0-9_]+)\}")
FIXED_WORKSPACE_LENGTH = 96


def normalized_workspace(temp_dir: str) -> Path:
    """Pad the workspace path to a fixed length.

    Continuation tokens embed the canonical file path, and the compact
    envelope budget measures the final stdout including that token, so
    pagination boundaries depend on path length. A fixed-length workspace
    keeps recorded page splits identical on every machine and OS user.
    """
    padding = max(0, FIXED_WORKSPACE_LENGTH - len(temp_dir) - 1)
    workspace = Path(temp_dir) / ("w" + "x" * padding)
    workspace.mkdir(exist_ok=True)
    return workspace


def mask_workspace(text: str, workspace: Path) -> str:
    plain = str(workspace)
    resolved = str(workspace.resolve())
    for candidate in dict.fromkeys(
        (resolved, "/private" + resolved, plain, "/private" + plain)
    ):
        text = text.replace(candidate, WS_SENTINEL)
    return text


def json_matches(expected: object, actual: object) -> bool:
    if expected == ANY_SENTINEL:
        return True
    if isinstance(expected, dict) and isinstance(actual, dict):
        if set(expected) != set(actual):
            return False
        return all(json_matches(expected[key], actual[key]) for key in expected)
    if isinstance(expected, list) and isinstance(actual, list):
        if len(expected) != len(actual):
            return False
        return all(
            json_matches(left, right) for left, right in zip(expected, actual)
        )
    return type(expected) is type(actual) and expected == actual


def substitute_references(value: str, step_outputs: list[dict[str, object]]) -> str:
    def replace(match: re.Match[str]) -> str:
        payload = step_outputs[int(match.group(1))]
        field = payload[match.group(2)]
        if not isinstance(field, str):
            raise KeyError(match.group(0))
        return field

    return STEP_REFERENCE.sub(replace, value)


def compare_stream(
    label: str,
    expectation: object,
    actual_text: str,
    workspace: Path,
    failures: list[str],
) -> None:
    masked = mask_workspace(actual_text, workspace)
    if isinstance(expectation, dict) and "json" in expectation:
        try:
            actual_payload = json.loads(masked)
        except ValueError:
            failures.append(f"{label}: expected JSON, got: {masked[:200]!r}")
            return
        if not json_matches(expectation["json"], actual_payload):
            failures.append(
                f"{label}: JSON mismatch\n  expected: "
                f"{json.dumps(expectation['json'], ensure_ascii=False)}\n"
                f"  actual:   {json.dumps(actual_payload, ensure_ascii=False)}"
            )
        return
    expected_text = expectation if isinstance(expectation, str) else ""
    if masked != expected_text:
        failures.append(
            f"{label}: text mismatch\n  expected: {expected_text!r}\n"
            f"  actual:   {masked!r}"
        )


def run_case(case_path: Path, cli: Path) -> list[str]:
    case = json.loads(case_path.read_text(encoding="utf-8"))
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="uec-") as temp_dir:
        workspace = normalized_workspace(temp_dir)
        for relative, encoded in case.get("files", {}).items():
            target = workspace / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(base64.b64decode(encoded))
        step_outputs: list[dict[str, object]] = []
        for index, step in enumerate(case["steps"]):
            argv = [
                substitute_references(argument, step_outputs)
                for argument in step["argv"]
            ]
            stdin_bytes = None
            if "stdin_b64" in step:
                stdin_text = base64.b64decode(step["stdin_b64"]).decode("utf-8")
                stdin_bytes = substitute_references(
                    stdin_text, step_outputs
                ).encode("utf-8")
            completed = subprocess.run(
                [str(cli), *argv],
                cwd=workspace,
                input=stdin_bytes,
                capture_output=True,
                timeout=120,
            )
            stdout_text = completed.stdout.decode("utf-8", errors="replace")
            stderr_text = completed.stderr.decode("utf-8", errors="replace")
            label = f"step {index}"
            if completed.returncode != step.get("exit", 0):
                failures.append(
                    f"{label}: exit {completed.returncode} != "
                    f"{step.get('exit', 0)}\n  stdout: {stdout_text[:200]!r}\n"
                    f"  stderr: {stderr_text[:200]!r}"
                )
            compare_stream(
                f"{label} stdout",
                step.get("stdout", ""),
                stdout_text,
                workspace,
                failures,
            )
            compare_stream(
                f"{label} stderr",
                step.get("stderr", ""),
                stderr_text,
                workspace,
                failures,
            )
            parsed: dict[str, object] = {}
            for stream_text in (stdout_text, stderr_text):
                try:
                    candidate = json.loads(stream_text)
                except ValueError:
                    continue
                if isinstance(candidate, dict):
                    parsed = candidate
                    break
            step_outputs.append(parsed)
        for relative, encoded in case.get("expect_files", {}).items():
            expected_bytes = base64.b64decode(encoded)
            target = workspace / relative
            if not target.exists():
                failures.append(f"file {relative}: missing")
                continue
            actual_bytes = target.read_bytes()
            if actual_bytes != expected_bytes:
                failures.append(
                    f"file {relative}: bytes mismatch\n"
                    f"  expected: {expected_bytes[:80]!r}\n"
                    f"  actual:   {actual_bytes[:80]!r}"
                )
        for relative in case.get("expect_missing", []):
            if (workspace / relative).exists():
                failures.append(f"file {relative}: unexpectedly exists")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, help="uni-edit executable path")
    parser.add_argument(
        "--corpus",
        default=str(Path(__file__).parent),
        help="corpus directory containing cases/",
    )
    parser.add_argument(
        "--only",
        action="append",
        help="run only case names containing this text; repeatable (union)",
    )
    arguments = parser.parse_args()
    cli = Path(arguments.cli).resolve()
    if not cli.exists() or shutil.which(str(cli)) is None:
        print(f"CLI not executable: {cli}", file=sys.stderr)
        return 2
    case_paths = sorted((Path(arguments.corpus) / "cases").glob("*.json"))
    if arguments.only:
        case_paths = [
            path
            for path in case_paths
            if any(needle in path.stem for needle in arguments.only)
        ]
    if not case_paths:
        print("no corpus cases found", file=sys.stderr)
        return 2
    failed = 0
    for case_path in case_paths:
        failures = run_case(case_path, cli)
        if failures:
            failed += 1
            print(f"FAIL {case_path.stem}")
            for failure in failures:
                print(f"  {failure}")
        else:
            print(f"ok   {case_path.stem}")
    print(f"{len(case_paths) - failed}/{len(case_paths)} corpus cases passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
