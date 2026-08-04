from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UNI_EDIT = ROOT / "uni-edit-reference"


def reference_cli_command(*args: str) -> list[str]:
    if os.name == "nt":
        return [sys.executable, str(UNI_EDIT), *args]
    return [str(UNI_EDIT), *args]


class CliEntryTests(unittest.TestCase):
    def run_cli(
        self,
        *args: str,
        cwd: Path | None = None,
        input_text: str | None = None,
    ) -> subprocess.CompletedProcess[str]:
        input_bytes = input_text.encode("utf-8") if input_text is not None else None
        completed = subprocess.run(
            reference_cli_command(*args),
            cwd=cwd or ROOT,
            capture_output=True,
            input=input_bytes,
        )
        return subprocess.CompletedProcess(
            completed.args,
            completed.returncode,
            completed.stdout.decode("utf-8"),
            completed.stderr.decode("utf-8"),
        )

    def init_git_repository(self, root: Path) -> None:
        for args in (
            ["git", "init"],
            ["git", "config", "user.email", "uni-edit-tests@example.invalid"],
            ["git", "config", "user.name", "Uni Edit Tests"],
            ["git", "config", "core.autocrlf", "false"],
        ):
            subprocess.run(
                args,
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )

    def commit_all(self, root: Path) -> None:
        subprocess.run(
            ["git", "add", "--", "."],
            cwd=root,
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        subprocess.run(
            ["git", "commit", "-m", "baseline"],
            cwd=root,
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )

    def test_cli_inspect_json_outputs_profile(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"hello\n")

            result = self.run_cli("inspect", str(path), "--json")

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["encoding"], "ascii")
            self.assertEqual(payload["newline"], "lf")
            self.assertEqual(payload["trailing_newline"], "lf")
            self.assertIn("sha256", payload)

    def test_cli_surfaces_utf16_evidence_and_requires_explicit_rule(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "utf16.txt"
            path.write_bytes("hello\n".encode("utf-16-le"))

            inspect_result = self.run_cli("inspect", str(path), "--agent")
            read_result = self.run_cli("read", str(path), "--agent")

            self.assertEqual(inspect_result.returncode, 0, inspect_result.stderr)
            self.assertEqual(read_result.returncode, 0, read_result.stderr)
            inspect_payload = json.loads(inspect_result.stdout)
            read_payload = json.loads(read_result.stdout)
            encoding = inspect_payload["encoding"]
            self.assertEqual(encoding["selected"], "utf-16-le")
            self.assertEqual(encoding["confidence"], "probable")
            self.assertTrue(encoding["requires_rule"])
            self.assertEqual(
                encoding["evidence"]["method"],
                "utf16-nul-pattern",
            )
            self.assertIn("uncertain_encoding", read_payload["risks"])
            self.assertEqual(read_payload["text"], "hello\n")

            replace_result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "hello\n",
                "--new",
                "world\n",
                "--expect-hash",
                read_payload["revision"],
                "--agent",
            )

            self.assertEqual(replace_result.returncode, 1)
            error = json.loads(replace_result.stderr)
            self.assertEqual(error["error"], "uncertain_encoding")
            self.assertIn("explicit encoding rule", error["next_action"])

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_cli_plain_renderers_handle_nested_payloads(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "lf"\nmanaged = true\n',
                encoding="utf-8",
            )
            path = root / "sample.txt"
            path.write_bytes(b"before\n")
            self.init_git_repository(root)

            inspect_result = self.run_cli("inspect", str(path), cwd=root)
            revision = json.loads(
                self.run_cli("read", str(path), "--agent", cwd=root).stdout
            )["revision"]
            write_result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "before\n",
                "--new",
                "after\n",
                "--expect-hash",
                revision,
                cwd=root,
            )
            verify_result = self.run_cli("verify", str(path), cwd=root)
            self.commit_all(root)
            path.write_bytes(b"after again\n")
            changed_result = self.run_cli("verify", "--changed", cwd=root)

            self.assertEqual(inspect_result.returncode, 0, inspect_result.stderr)
            self.assertIn("newline_counts: crlf=0 lf=1 cr=0", inspect_result.stdout)
            self.assertEqual(write_result.returncode, 0, write_result.stderr)
            self.assertIn(f"path: {path.resolve()}", write_result.stdout)
            self.assertIn("verified.ok: True", write_result.stdout)
            self.assertEqual(verify_result.returncode, 0, verify_result.stderr)
            self.assertIn(f"path: {path.resolve()}", verify_result.stdout)
            self.assertEqual(changed_result.returncode, 0, changed_result.stderr)
            self.assertIn("file: sample.txt ok=True", changed_result.stdout)

    def test_cli_read_plain_stdout(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes("你好\n".encode("gbk"))

            result = self.run_cli("read", str(path))

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, "你好\n")

    def test_cli_read_json_includes_text_and_profile(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"alpha\n")

            result = self.run_cli("read", str(path), "--json")

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["text"], "alpha\n")
            self.assertEqual(payload["encoding"], "ascii")

    def test_cli_small_agent_read_keeps_the_compact_shape(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"alpha\n")

            result = self.run_cli("read", str(path), "--agent")

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(set(payload), {"revision", "risks", "text"})
            self.assertEqual(payload["text"], "alpha\n")

    def test_cli_agent_read_defaults_are_bounded_and_resumable(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "large.txt"
            path.write_bytes(b"line\n" * 9000)

            result = self.run_cli("read", str(path), "--agent")

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertTrue(payload["truncated"])
            self.assertEqual(payload["limited_by"], ["max_tokens"])
            self.assertEqual(payload["limits"]["max_bytes"], 64 * 1024)
            self.assertEqual(payload["limits"]["max_tokens"], 8192)
            result_bytes = result.stdout.encode("utf-8")
            self.assertLessEqual(len(result_bytes), 64 * 1024)
            self.assertLessEqual(
                max(1, (3 * len(result_bytes) - len(result.stdout) + 7) // 8),
                8192,
            )
            self.assertEqual(payload["total"]["lines"], 9000)
            self.assertEqual(payload["next_line"], payload["returned"]["lines"] + 1)
            self.assertTrue(payload["text"].endswith("\n"))
            self.assertIn("continuation", payload)
            self.assertEqual(
                payload["next_action"],
                "Continue with read --continue CONTINUATION --agent.",
            )
            self.assertNotIn(payload["continuation"], payload["next_action"])

            detailed = self.run_cli("read", str(path), "--json")
            detailed_payload = json.loads(detailed.stdout)
            self.assertEqual(detailed.returncode, 0, detailed.stderr)
            self.assertEqual(detailed_payload["text"], "line\n" * 9000)
            self.assertNotIn("truncated", detailed_payload)

            expected_line = payload["next_line"]
            token = payload["continuation"]
            page_count = 1
            last_payload = payload
            while token is not None:
                follow_up = self.run_cli(
                    "read",
                    "--continue",
                    token,
                    "--agent",
                )
                self.assertEqual(follow_up.returncode, 0, follow_up.stderr)
                follow_up_bytes = follow_up.stdout.encode("utf-8")
                self.assertLessEqual(len(follow_up_bytes), 64 * 1024)
                self.assertLessEqual(
                    max(1, (3 * len(follow_up_bytes) - len(follow_up.stdout) + 7) // 8),
                    8192,
                )
                follow_up_payload = json.loads(follow_up.stdout)
                self.assertEqual(follow_up_payload["lines"][0]["number"], expected_line)
                expected_line = follow_up_payload["lines"][-1]["number"] + 1
                token = follow_up_payload.get("continuation")
                last_payload = follow_up_payload
                page_count += 1
                self.assertLess(page_count, 10)

            self.assertEqual(expected_line, 9001)
            self.assertNotIn("truncated", last_payload)

    def test_cli_read_limits_are_configurable_in_structured_output(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"one\ntwo\nthree\n")

            result = self.run_cli(
                "read",
                str(path),
                "--json",
                "--max-bytes",
                "8",
                "--max-tokens",
                "100",
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["text"], "one\ntwo\n")
            self.assertTrue(payload["truncated"])
            self.assertEqual(payload["read_limit"]["next_line"], 3)

            oversized = self.run_cli(
                "read",
                str(path),
                "--agent",
                "--max-bytes",
                "3",
                "--max-tokens",
                "10000",
            )
            self.assertEqual(oversized.returncode, 1)
            self.assertEqual(oversized.stdout, "")
            oversized_payload = json.loads(oversized.stderr)
            self.assertEqual(oversized_payload["error"], "read_budget_exceeded")
            self.assertEqual(oversized_payload["limited_by"], ["max_bytes"])
            self.assertGreater(oversized_payload["required_output"]["bytes"], 3)
            self.assertIn("same ordinary read", oversized_payload["next_action"])

            plain = self.run_cli("read", str(path), "--max-bytes", "8")
            self.assertEqual(plain.returncode, 1)
            self.assertIn("require --agent or --json", plain.stderr)

            invalid = self.run_cli("read", str(path), "--max-tokens", "0", "--agent")
            self.assertEqual(invalid.returncode, 1)
            error = json.loads(invalid.stderr)
            self.assertEqual(error["error"], "invalid_arguments")
            self.assertIn("positive", error["message"])

    def test_cli_agent_read_is_compact_and_does_not_duplicate_selected_text(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            first_line = '你好 "quoted" \\\\ tab\t nul\x00\r\n'
            path.write_bytes((first_line + "第二行\r\n").encode("gbk"))

            arguments = ("read", str(path), "--lines", "1-1", "--agent")
            result = self.run_cli(*arguments)

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(set(payload), {"revision", "risks", "lines"})
            self.assertEqual(payload["lines"], [{"number": 1, "text": first_line}])
            self.assertIn("encoding:gbk", payload["risks"])
            self.assertIn("newline:crlf", payload["risks"])
            self.assertNotIn("text", payload)

            raw = subprocess.run(
                reference_cli_command(*arguments),
                cwd=ROOT,
                capture_output=True,
            )
            self.assertEqual(raw.returncode, 0, raw.stderr)
            self.assertEqual(raw.stdout, result.stdout.encode("utf-8"))
            self.assertEqual(raw.stdout[-1:], b"\n")
            self.assertEqual(raw.stdout.count(b"\n"), 1)
            self.assertFalse(raw.stdout.endswith(b"\r\n"))
            raw_text = raw.stdout.decode("utf-8")
            estimated_tokens = max(1, (3 * len(raw.stdout) - len(raw_text) + 7) // 8)
            self.assertLessEqual(len(raw.stdout), 64 * 1024)
            self.assertLessEqual(estimated_tokens, 8192)

    def test_cli_read_continuation_is_direct_bounded_and_fail_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            line_texts = [f"{number}" * 400 + "\n" for number in range(1, 5)]
            original = "".join(line_texts).encode("utf-8")
            path.write_bytes(original)

            first = None
            first_payload = None
            budget = None
            for candidate_budget in range(700, 1801, 100):
                candidate = self.run_cli(
                    "read",
                    str(path),
                    "--lines",
                    "1-4",
                    "--max-bytes",
                    str(candidate_budget),
                    "--max-tokens",
                    "10000",
                    "--agent",
                )
                if candidate.returncode != 0:
                    continue
                candidate_payload = json.loads(candidate.stdout)
                if candidate_payload.get("truncated") and len(candidate_payload["lines"]) == 1:
                    first = candidate
                    first_payload = candidate_payload
                    budget = candidate_budget
                    break

            self.assertIsNotNone(first)
            self.assertIsNotNone(first_payload)
            self.assertIsNotNone(budget)
            assert first is not None
            assert first_payload is not None
            assert budget is not None
            self.assertLessEqual(len(first.stdout.encode("utf-8")), budget)
            self.assertEqual(first_payload["lines"], [{"number": 1, "text": line_texts[0]}])
            self.assertEqual(
                first_payload["next_action"],
                "Continue with read --continue CONTINUATION --agent.",
            )
            self.assertNotIn(
                first_payload["continuation"],
                first_payload["next_action"],
            )

            pages = [first_payload]
            token = first_payload["continuation"]
            wrong_scope = self.run_cli(
                "read",
                "--continue",
                token,
                "--json",
            )
            self.assertEqual(wrong_scope.returncode, 1)
            wrong_scope_payload = json.loads(wrong_scope.stderr)
            self.assertEqual(
                wrong_scope_payload["error"],
                "continuation_scope_mismatch",
            )
            self.assertEqual(wrong_scope_payload["token_scope"], "compact")
            self.assertEqual(wrong_scope_payload["requested_scope"], "content")
            while token is not None:
                resumed = self.run_cli(
                    "read",
                    "--continue",
                    token,
                    "--agent",
                    cwd=Path(temp_dir).parent,
                )
                self.assertEqual(resumed.returncode, 0, resumed.stderr)
                self.assertLessEqual(len(resumed.stdout.encode("utf-8")), budget)
                resumed_payload = json.loads(resumed.stdout)
                pages.append(resumed_payload)
                token = resumed_payload.get("continuation")

            self.assertEqual(
                [entry for page in pages for entry in page["lines"]],
                [
                    {"number": number, "text": text}
                    for number, text in enumerate(line_texts, start=1)
                ],
            )
            self.assertNotIn("truncated", pages[-1])
            self.assertEqual(path.read_bytes(), original)

            detailed = self.run_cli(
                "read",
                str(path),
                "--lines",
                "1-4",
                "--max-bytes",
                "401",
                "--json",
            )
            detailed_payload = json.loads(detailed.stdout)
            detailed_token = detailed_payload["read_limit"]["continuation"]
            wrong_detailed_scope = self.run_cli(
                "read",
                "--continue",
                detailed_token,
                "--agent",
            )
            self.assertEqual(wrong_detailed_scope.returncode, 1)
            wrong_detailed_payload = json.loads(wrong_detailed_scope.stderr)
            self.assertEqual(
                wrong_detailed_payload["error"],
                "continuation_scope_mismatch",
            )
            self.assertEqual(wrong_detailed_payload["token_scope"], "content")
            self.assertEqual(wrong_detailed_payload["requested_scope"], "compact")
            detailed_resumed = self.run_cli(
                "read",
                "--continue",
                detailed_token,
                "--json",
            )
            self.assertEqual(detailed_resumed.returncode, 0, detailed_resumed.stderr)
            self.assertEqual(
                json.loads(detailed_resumed.stdout)["lines"],
                [{"number": 2, "text": line_texts[1]}],
            )

            conflicts = (
                (str(path), "--continue", first_payload["continuation"], "--agent"),
                ("--continue", first_payload["continuation"], "--config", "x", "--agent"),
                ("--continue", first_payload["continuation"], "--lines", "2", "--agent"),
                ("--continue", first_payload["continuation"], "--find", "2", "--agent"),
                ("--continue", first_payload["continuation"], "--context", "1", "--agent"),
                ("--continue", first_payload["continuation"], "--occurrence", "1", "--agent"),
                ("--continue", first_payload["continuation"], "--max-bytes", "3", "--agent"),
                ("--continue", first_payload["continuation"], "--max-tokens", "3", "--agent"),
            )
            for arguments in conflicts:
                with self.subTest(arguments=arguments):
                    invalid = self.run_cli("read", *arguments)
                    self.assertEqual(invalid.returncode, 1)
                    self.assertEqual(json.loads(invalid.stderr)["error"], "invalid_arguments")
                    self.assertEqual(path.read_bytes(), original)

            plain = self.run_cli(
                "read",
                "--continue",
                first_payload["continuation"],
            )
            self.assertEqual(plain.returncode, 1)
            self.assertIn("requires --agent or --json", plain.stderr)

            missing = self.run_cli("read", "--agent")
            self.assertEqual(missing.returncode, 1)
            self.assertEqual(json.loads(missing.stderr)["error"], "invalid_arguments")

            malformed = self.run_cli(
                "read",
                "--continue",
                "uec2.invalid.invalid",
                "--agent",
            )
            self.assertEqual(malformed.returncode, 1)
            malformed_payload = json.loads(malformed.stderr)
            self.assertEqual(malformed_payload["error"], "invalid_continuation")
            self.assertNotIn("uec2.invalid.invalid", malformed.stderr)

            path.write_bytes(b"1\nchanged\n3\n4\n")
            stale = self.run_cli(
                "read",
                "--continue",
                first_payload["continuation"],
                "--agent",
            )
            self.assertEqual(stale.returncode, 1)
            self.assertEqual(json.loads(stale.stderr)["error"], "stale_continuation")
            self.assertEqual(path.read_bytes(), b"1\nchanged\n3\n4\n")

    def test_cli_read_find_is_deterministic_compact_and_actionable(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            original = b"head\ndup\ndup\ntail"
            path.write_bytes(original)
            revision = hashlib.sha256(original).hexdigest()

            ambiguous = self.run_cli("read", str(path), "--find", "dup", "--agent")
            self.assertEqual(ambiguous.returncode, 1)
            self.assertEqual(ambiguous.stdout, "")
            self.assertEqual(len(ambiguous.stderr.splitlines()), 1)
            ambiguous_payload = json.loads(ambiguous.stderr)
            self.assertEqual(ambiguous_payload["error"], "ambiguous_match")
            self.assertEqual(ambiguous_payload["revision"], revision)
            self.assertEqual(ambiguous_payload["matches"], 2)
            self.assertEqual(len(ambiguous_payload["locations"]), 2)
            self.assertIn("--occurrence", ambiguous_payload["next_action"])
            self.assertEqual(path.read_bytes(), original)

            selected = self.run_cli(
                "read",
                str(path),
                "--find",
                "dup",
                "--occurrence",
                "2",
                "--context",
                "1",
                "--agent",
            )
            self.assertEqual(selected.returncode, 0, selected.stderr)
            self.assertEqual(len(selected.stdout.splitlines()), 1)
            selected_payload = json.loads(selected.stdout)
            self.assertEqual(
                set(selected_payload),
                {"revision", "risks", "matches", "selected", "context", "lines"},
            )
            self.assertEqual(selected_payload["revision"], revision)
            self.assertEqual(selected_payload["matches"], 2)
            self.assertEqual(selected_payload["selected"]["occurrence"], 2)
            self.assertEqual(selected_payload["selected"]["line"], 3)
            self.assertEqual(
                selected_payload["lines"],
                [
                    {"number": 2, "text": "dup\n"},
                    {"number": 3, "text": "dup\n"},
                    {"number": 4, "text": "tail"},
                ],
            )
            self.assertNotIn("text", selected_payload)

            plain = self.run_cli(
                "read",
                str(path),
                "--find",
                "tail",
                "--context",
                "0",
            )
            self.assertEqual(plain.returncode, 0, plain.stderr)
            self.assertEqual(plain.stdout, "4:tail\n")

            detailed = self.run_cli(
                "read",
                str(path),
                "--find",
                "tail",
                "--context",
                "0",
                "--json",
            )
            detailed_payload = json.loads(detailed.stdout)
            self.assertEqual(detailed.returncode, 0, detailed.stderr)
            self.assertEqual(detailed_payload["text"], "tail")
            self.assertEqual(
                detailed_payload["lines"],
                [{"number": 4, "text": "tail"}],
            )

            oversized = self.run_cli(
                "read",
                str(path),
                "--find",
                "tail",
                "--context",
                "0",
                "--max-bytes",
                "3",
                "--agent",
            )
            self.assertEqual(oversized.returncode, 1)
            oversized_payload = json.loads(oversized.stderr)
            self.assertEqual(oversized_payload["error"], "read_budget_exceeded")
            self.assertEqual(oversized_payload["revision"], revision)
            self.assertEqual(oversized_payload["required"]["bytes"], 4)
            self.assertEqual(path.read_bytes(), original)

            invalid_commands = (
                ("--context", "1", "--agent"),
                ("--occurrence", "1", "--agent"),
                ("--find", "dup", "--lines", "1", "--agent"),
                ("--find", "", "--agent"),
                ("--find", "dup", "--context", "-1", "--agent"),
                ("--find", "dup", "--occurrence", "0", "--agent"),
            )
            for arguments in invalid_commands:
                with self.subTest(arguments=arguments):
                    invalid = self.run_cli("read", str(path), *arguments)
                    self.assertEqual(invalid.returncode, 1)
                    self.assertEqual(json.loads(invalid.stderr)["error"], "invalid_arguments")
                    self.assertNotIn("Traceback", invalid.stderr)
                    self.assertEqual(path.read_bytes(), original)

    def test_cli_read_find_accepts_multiline_and_option_like_literals(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            original = b"head\nalpha\nbeta\n-literal\n"
            path.write_bytes(original)

            multiline = self.run_cli(
                "read",
                str(path),
                "--find",
                "alpha\nbeta",
                "--context",
                "0",
                "--agent",
            )
            self.assertEqual(multiline.returncode, 0, multiline.stderr)
            multiline_payload = json.loads(multiline.stdout)
            self.assertEqual(
                multiline_payload["selected"],
                {
                    "occurrence": 1,
                    "line": 2,
                    "column": 1,
                    "end_line": 3,
                    "end_column": 4,
                },
            )
            self.assertEqual(
                multiline_payload["lines"],
                [
                    {"number": 2, "text": "alpha\n"},
                    {"number": 3, "text": "beta\n"},
                ],
            )

            option_like = self.run_cli(
                "read",
                str(path),
                "--find=-literal",
                "--context",
                "0",
                "--agent",
            )
            self.assertEqual(option_like.returncode, 0, option_like.stderr)
            option_payload = json.loads(option_like.stdout)
            self.assertEqual(option_payload["selected"]["line"], 4)
            self.assertEqual(
                option_payload["lines"],
                [{"number": 4, "text": "-literal\n"}],
            )
            self.assertEqual(path.read_bytes(), original)

    def test_cli_agent_two_call_find_patch_is_verified_and_under_budget(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "large.txt"
            path.write_text(
                ("filler\n" * 1_000) + "before\n" + ("tail\n" * 1_000),
                encoding="utf-8",
            )

            read_result = self.run_cli(
                "read",
                str(path),
                "--find",
                "before",
                "--context",
                "0",
                "--agent",
            )
            self.assertEqual(read_result.returncode, 0, read_result.stderr)
            read_payload = json.loads(read_result.stdout)
            line_number = read_payload["selected"]["line"]
            patch_result = self.run_cli(
                "patch",
                str(path),
                "-",
                "--expect-hash",
                read_payload["revision"],
                "--agent",
                input_text=(
                    f"@@ -{line_number} +{line_number} @@\n"
                    "-before\n"
                    "+after\n"
                ),
            )

            self.assertEqual(patch_result.returncode, 0, patch_result.stderr)
            self.assertTrue(json.loads(patch_result.stdout)["ok"])
            self.assertIn("\nafter\ntail\n", path.read_text(encoding="utf-8"))
            total_bytes = len(read_result.stdout.encode()) + len(
                patch_result.stdout.encode()
            )
            self.assertLess(total_bytes, 700)

    def test_cli_agent_two_call_edit_is_verified_and_under_budget(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("before\n", encoding="utf-8")

            read_result = self.run_cli("read", str(path), "--lines", "1", "--agent")
            read_payload = json.loads(read_result.stdout)
            revision = read_payload["revision"]
            write_result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "before\n",
                "--new",
                "after\n",
                "--expect-hash",
                revision,
                "--agent",
            )

            self.assertEqual(read_result.returncode, 0, read_result.stderr)
            self.assertEqual(write_result.returncode, 0, write_result.stderr)
            self.assertNotIn("encoding:ascii", read_payload["risks"])
            payload = json.loads(write_result.stdout)
            self.assertEqual(set(payload), {"ok", "changed", "revision", "matches"})
            self.assertTrue(payload["ok"])
            self.assertTrue(payload["changed"])
            self.assertNotIn("next_action", payload)
            self.assertEqual(payload["matches"], 1)
            self.assertEqual(path.read_text(encoding="utf-8"), "after\n")
            total_bytes = len(read_result.stdout.encode()) + len(write_result.stdout.encode())
            self.assertLess(total_bytes, 1000)

    def test_cli_agent_two_call_patch_is_verified_and_under_500_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"first\nbefore\nlast\n")

            read_result = self.run_cli(
                "read",
                str(path),
                "--lines",
                "2",
                "--agent",
            )
            revision = json.loads(read_result.stdout)["revision"]
            patch_result = self.run_cli(
                "patch",
                str(path),
                "-",
                "--expect-hash",
                revision,
                "--agent",
                input_text="@@ -2 +2 @@\n-before\n+after\n",
            )

            self.assertEqual(read_result.returncode, 0, read_result.stderr)
            self.assertEqual(patch_result.returncode, 0, patch_result.stderr)
            self.assertEqual(
                set(json.loads(patch_result.stdout)),
                {"ok", "changed", "revision", "hunks"},
            )
            self.assertEqual(path.read_bytes(), b"first\nafter\nlast\n")
            total_bytes = len(read_result.stdout.encode()) + len(
                patch_result.stdout.encode()
            )
            self.assertLess(total_bytes, 500)

    def test_cli_replace_json_success(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("before\n", encoding="utf-8")

            inspect_result = self.run_cli("inspect", str(path), "--json")
            sha256 = json.loads(inspect_result.stdout)["sha256"]

            result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "before\n",
                "--new",
                "after\n",
                "--expect-hash",
                sha256,
                "--json",
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertTrue(payload["changed"])
            self.assertEqual(path.read_text(encoding="utf-8"), "after\n")

    def test_cli_plain_write_verifies_by_default(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("before\n", encoding="utf-8")
            revision = json.loads(
                self.run_cli("read", str(path), "--lines", "1", "--agent").stdout
            )["revision"]

            result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "before\n",
                "--new",
                "after\n",
                "--expect-hash",
                revision,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("verified.ok: True", result.stdout)

    def test_cli_replace_ambiguous_match_emits_error_json(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("dup\ndup\n", encoding="utf-8")

            inspect_result = self.run_cli("inspect", str(path), "--json")
            sha256 = json.loads(inspect_result.stdout)["sha256"]

            result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "dup\n",
                "--new",
                "x\n",
                "--expect-hash",
                sha256,
                "--json",
            )

            self.assertEqual(result.returncode, 1)
            payload = json.loads(result.stderr)
            self.assertEqual(payload["error"], "ambiguous_match")
            self.assertEqual(
                payload["next_action"],
                "Read a wider focused range with --agent, make the anchor unique, and retry.",
            )

    def test_cli_verify_failure_exit_code(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                '[defaults]\nencoding = "utf-8-sig"\nnewline = "lf"\n',
                encoding="utf-8",
            )
            path = root / "sample.txt"
            path.write_text("hello\n", encoding="utf-8")

            result = self.run_cli("verify", str(path), "--json", cwd=root)

            self.assertEqual(result.returncode, 1, result.stdout)
            payload = json.loads(result.stdout)
            self.assertFalse(payload["ok"])

    def test_cli_error_emits_json_on_stderr(self) -> None:
        result = self.run_cli("verify", "--json")

        self.assertEqual(result.returncode, 1)
        payload = json.loads(result.stderr)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["error"], "invalid_arguments")

    def test_cli_agent_error_is_compact_json(self) -> None:
        result = self.run_cli("verify", "--agent")

        self.assertEqual(result.returncode, 1)
        payload = json.loads(result.stderr)
        self.assertEqual(payload["error"], "invalid_arguments")
        self.assertIn("next_action", payload)
        self.assertIn("--help", payload["next_action"])
        self.assertEqual(result.stderr.count("\n"), 1)

    def test_cli_all_files_requires_changed(self) -> None:
        result = self.run_cli("verify", "--all-files", "--json")

        self.assertEqual(result.returncode, 1)
        payload = json.loads(result.stderr)
        self.assertEqual(payload["error"], "invalid_arguments")
        self.assertEqual(payload["message"], "--all-files requires --changed")

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_cli_verify_changed_all_files_includes_unmanaged_path(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            subprocess.run(
                ["git", "init"],
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            (root / "sample.txt").write_text("hello\n", encoding="utf-8")

            result = self.run_cli(
                "verify",
                "--changed",
                "--all-files",
                "--json",
                cwd=root,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertTrue(payload["all_files"])
            self.assertEqual(payload["changed_count"], 1)
            self.assertEqual(payload["count"], 1)
            self.assertEqual(payload["skipped_unmanaged"], 0)

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_cli_agent_verify_changed_emits_summary_without_profiles(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            subprocess.run(
                ["git", "init"],
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            (root / ".uni-edit.toml").write_bytes(
                b'[defaults]\nencoding = "utf-8"\nnewline = "lf"\nmanaged = true\n'
            )
            (root / "sample.txt").write_bytes(b"hello\n")

            result = self.run_cli("verify", "--changed", "--agent", cwd=root)

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["summary"]["changed"], 2)
            self.assertEqual(payload["summary"]["checked"], 2)
            self.assertEqual(payload["failures"], [])
            self.assertNotIn("profile", result.stdout)

    def test_cli_apply_from_spec(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            spec_path = root / "edit.json"
            path.write_text("one\ntwo\n", encoding="utf-8")

            inspect_result = self.run_cli("inspect", str(path), "--json")
            sha256 = json.loads(inspect_result.stdout)["sha256"]
            spec_path.write_text(
                json.dumps(
                    {
                        "file": str(path),
                        "expect_hash": sha256,
                        "edits": [
                            {
                                "type": "replace",
                                "old": "two\n",
                                "new": "2\n",
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )

            result = self.run_cli("apply", str(spec_path), "--json")

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(path.read_text(encoding="utf-8"), "one\n2\n")

    def test_cli_apply_from_stdin(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("one\ntwo\n", encoding="utf-8")

            inspect_result = self.run_cli("inspect", str(path), "--json", cwd=root)
            sha256 = json.loads(inspect_result.stdout)["sha256"]
            spec = json.dumps(
                {
                    "file": str(path),
                    "expect_hash": sha256,
                    "edits": [
                        {
                            "type": "replace",
                            "old": "two\n",
                            "new": "2\n",
                        }
                    ],
                }
            )

            result = subprocess.run(
                reference_cli_command("apply", "-", "--json"),
                cwd=root,
                input=spec.encode("utf-8"),
                capture_output=True,
            )
            result = subprocess.CompletedProcess(
                result.args,
                result.returncode,
                result.stdout.decode("utf-8"),
                result.stderr.decode("utf-8"),
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(path.read_text(encoding="utf-8"), "one\n2\n")
    def test_cli_batch_apply_agent_json_and_plain_outputs(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            first = root / "first.txt"
            second = root / "second.txt"
            spec_path = root / "batch.json"

            def reset_spec() -> dict[str, object]:
                first.write_bytes(b"first before\n")
                second.write_bytes(b"second before\n")
                spec: dict[str, object] = {
                    "version": 2,
                    "files": [
                        {
                            "file": path.name,
                            "expect_hash": hashlib.sha256(path.read_bytes()).hexdigest(),
                            "edits": [{"old": "before", "new": "after"}],
                        }
                        for path in (first, second)
                    ],
                }
                spec_path.write_text(json.dumps(spec), encoding="utf-8")
                return spec

            stdin_spec = reset_spec()
            preview = self.run_cli(
                "preview",
                "-",
                "--agent",
                cwd=root,
                input_text=json.dumps(stdin_spec),
            )

            self.assertEqual(preview.returncode, 0, preview.stderr)
            preview_payload = json.loads(preview.stdout)
            self.assertTrue(preview_payload["batch"])
            self.assertEqual(preview_payload["status"], "preflighted")
            self.assertEqual(
                preview_payload["atomic_visibility"],
                "per_file_only",
            )
            self.assertEqual(preview_payload["changed"], 2)
            self.assertEqual(len(preview_payload["files"]), 2)
            self.assertIn("diff", preview_payload["files"][0])
            self.assertNotIn("profile", preview.stdout)
            self.assertEqual(preview.stdout.count("\n"), 1)
            self.assertEqual(first.read_bytes(), b"first before\n")
            self.assertEqual(second.read_bytes(), b"second before\n")

            reset_spec()
            detailed = self.run_cli("apply", str(spec_path), "--json", cwd=root)

            self.assertEqual(detailed.returncode, 0, detailed.stderr)
            detailed_payload = json.loads(detailed.stdout)
            self.assertTrue(detailed_payload["ok"])
            self.assertEqual(detailed_payload["status"], "committed")
            self.assertEqual(detailed_payload["changed_count"], 2)
            self.assertIn("profile", detailed_payload["files"][0])
            self.assertTrue(detailed_payload["verified"]["ok"])
            self.assertEqual(first.read_bytes(), b"first after\n")
            self.assertEqual(second.read_bytes(), b"second after\n")

            reset_spec()
            plain = self.run_cli("apply", str(spec_path), cwd=root)

            self.assertEqual(plain.returncode, 0, plain.stderr)
            self.assertIn("status: committed", plain.stdout)
            self.assertIn("atomic_visibility: per_file_only", plain.stdout)
            self.assertIn("file: first.txt status=committed", plain.stdout)
            self.assertIn("file: second.txt status=committed", plain.stdout)

    def test_cli_inspect_field_sha256(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("hello\n", encoding="utf-8")

            full = self.run_cli("inspect", str(path), "--json")
            sha256 = json.loads(full.stdout)["sha256"]

            result = self.run_cli("inspect", str(path), "--field", "sha256")

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), sha256)

    def test_cli_read_lines_range(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"one\ntwo\nthree\n")

            result = self.run_cli("read", str(path), "--lines", "2-2")

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, "2:two\n")

            payload = json.loads(self.run_cli("read", str(path), "--lines", "2-3", "--json").stdout)
            self.assertEqual(payload["text"], "two\nthree\n")
            self.assertEqual(payload["lines"], [
                {"number": 2, "text": "two\n"},
                {"number": 3, "text": "three\n"},
            ])
            self.assertEqual(payload["line_start"], 2)
            self.assertEqual(payload["line_end"], 3)

    def test_cli_replace_requires_hash_by_default(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("before\n", encoding="utf-8")

            result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "before\n",
                "--new",
                "after\n",
                "--json",
            )

            self.assertEqual(result.returncode, 1)
            payload = json.loads(result.stderr)
            self.assertEqual(payload["error"], "hash_required")

    def test_cli_replace_json_includes_verified(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("before\n", encoding="utf-8")
            sha256 = json.loads(self.run_cli("read", str(path), "--json").stdout)["sha256"]

            result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "before\n",
                "--new",
                "after\n",
                "--expect-hash",
                sha256,
                "--json",
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertTrue(payload["verified"]["ok"])

    def test_cli_candidate_failure_is_nonzero_and_keeps_original_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "lf"\n',
                encoding="utf-8",
            )
            path = root / "mixed.txt"
            before = b"first\r\nsecond\n"
            path.write_bytes(before)
            sha256 = json.loads(
                self.run_cli("read", str(path), "--json", cwd=root).stdout
            )["sha256"]

            result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "second\n",
                "--new",
                "updated\n",
                "--expect-hash",
                sha256,
                "--json",
                cwd=root,
            )

            self.assertEqual(result.returncode, 1)
            payload = json.loads(result.stderr)
            self.assertEqual(payload["error"], "candidate_verification_failed")
            self.assertEqual(path.read_bytes(), before)

    def test_cli_policy_classifies_missing_path_without_reading_bytes(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )

            result = self.run_cli("policy", str(root / "future.txt"), "--json", cwd=root)

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["state"], "managed")
            self.assertFalse(payload["exists"])
            self.assertEqual(payload["relative_path"], "future.txt")

    def test_cli_policy_reports_invalid_config_as_policy_error(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nmanaged = "yes"\n',
                encoding="utf-8",
            )

            result = self.run_cli("policy", str(root / "future.txt"), "--json", cwd=root)

            self.assertEqual(result.returncode, 1)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["state"], "policy_error")
            self.assertEqual(payload["error"], "invalid_config")

    def test_cli_config_check_reports_first_match_reachability(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config = root / ".uni-edit.toml"
            config.write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = false",
                        "",
                        "[[rules]]",
                        'glob = "**"',
                        "managed = true",
                        "",
                        "[[rules]]",
                        'glob = "legacy/**"',
                        "managed = true",
                        "",
                    ]
                ),
                encoding="utf-8",
            )

            result = self.run_cli("config", "check", str(root), "--agent", cwd=root)

            self.assertEqual(result.returncode, 1)
            payload = json.loads(result.stdout)
            self.assertFalse(payload["ok"])
            self.assertEqual(payload["issues"][0]["code"], "unreachable_rule")
            self.assertIn("next_action", payload)

    def test_cli_explain_recommends_utf8_for_ascii_auto_policy(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "sample.txt"
            target.write_text("plain ascii\n", encoding="ascii")

            result = self.run_cli("explain", str(target), "--json", cwd=root)

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["state"], "managed")
            self.assertEqual(payload["profile"]["encoding"], "ascii")
            recommendation = next(
                item
                for item in payload["recommendations"]
                if item["code"] == "ascii_unicode_upgrade"
            )
            self.assertIn('encoding = "utf-8"', recommendation["action"])

    def test_cli_doctor_reports_claude_enforcement_capability(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = false",
                        "",
                        "[[rules]]",
                        'glob = "legacy/**"',
                        "managed = true",
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            subprocess.run(
                ["git", "init"],
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )

            result = self.run_cli(
                "doctor",
                str(root),
                "--adapter",
                "claude",
                "--agent",
                cwd=root,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertTrue(payload["ok"])
            self.assertEqual(payload["adapter"]["name"], "claude")
            self.assertEqual(payload["adapter"]["enforcement"], "hard_guardrail")
            self.assertTrue(payload["adapter"]["bootstrap_available"])
            self.assertTrue(payload["adapter"]["skill_available"])
            self.assertTrue(payload["adapter"]["hooks_available"])
            self.assertTrue(payload["adapter"]["write_guard_available"])
            self.assertTrue(payload["adapter"]["post_write_verify_available"])
            self.assertEqual(payload["adapter"]["runtime"], "bash")
            self.assertTrue(payload["adapter"]["runtime_available"])
            self.assertNotIn("next_action", payload)

            standalone = self.run_cli(
                "doctor",
                str(root),
                "--adapter",
                "standalone",
                "--agent",
                cwd=root,
            )

            self.assertEqual(standalone.returncode, 0, standalone.stderr)
            standalone_payload = json.loads(standalone.stdout)
            self.assertEqual(
                standalone_payload["adapter"]["enforcement"],
                "guidance_only",
            )
            self.assertFalse(standalone_payload["adapter"]["bootstrap_available"])
            self.assertFalse(standalone_payload["adapter"]["hooks_available"])
            self.assertFalse(standalone_payload["adapter"]["write_guard_available"])
            self.assertIsNone(standalone_payload["adapter"]["runtime_available"])
            self.assertIn("adapter", standalone_payload["warnings"])
            self.assertIn("native write tools", standalone_payload["adapter"]["action"])

            opencode = self.run_cli(
                "doctor",
                str(root),
                "--adapter",
                "opencode",
                "--agent",
                cwd=root,
            )

            self.assertEqual(opencode.returncode, 0, opencode.stderr)
            opencode_payload = json.loads(opencode.stdout)
            self.assertEqual(
                opencode_payload["adapter"]["enforcement"],
                "guidance_only",
            )
            self.assertTrue(opencode_payload["adapter"]["bootstrap_available"])
            self.assertTrue(opencode_payload["adapter"]["skill_available"])
            self.assertFalse(opencode_payload["adapter"]["hooks_available"])
            self.assertFalse(opencode_payload["adapter"]["write_guard_available"])
            self.assertFalse(
                opencode_payload["adapter"]["post_write_verify_available"]
            )
            self.assertEqual(opencode_payload["adapter"]["runtime"], "host_managed")
            self.assertIsNone(opencode_payload["adapter"]["runtime_available"])
            self.assertIn("does not block", opencode_payload["adapter"]["action"])

    def test_cli_init_scan_writes_narrow_non_overwriting_proposal(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / "clean.txt").write_bytes(b"clean\n")
            (root / "legacy.txt").write_bytes("中文\r\n".encode("gbk"))

            result = self.run_cli("init", str(root), "--scan", "--agent", cwd=root)

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertTrue(payload["ok"])
            self.assertEqual(payload["proposed"], 1)
            proposal = root / ".uni-edit.proposed.toml"
            proposal_text = proposal.read_text(encoding="utf-8")
            self.assertIn("managed = false", proposal_text)
            self.assertIn('glob = "legacy.txt"', proposal_text)
            self.assertIn('encoding = "gbk"', proposal_text)
            self.assertNotIn('glob = "clean.txt"', proposal_text)

            checked = self.run_cli(
                "config",
                "check",
                str(root),
                "--config",
                str(proposal),
                "--agent",
                cwd=root,
            )
            self.assertEqual(checked.returncode, 0, checked.stderr)
            self.assertTrue(json.loads(checked.stdout)["ok"])

            repeated = self.run_cli("init", str(root), "--scan", "--agent", cwd=root)
            self.assertEqual(repeated.returncode, 1)
            error = json.loads(repeated.stderr)
            self.assertEqual(error["error"], "proposal_exists")
            self.assertIn("next_action", error)

    def test_cli_missing_fragment_and_parser_failures_are_structured(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "sample.txt"
            target.write_text("before\n", encoding="utf-8")
            revision = json.loads(
                self.run_cli("read", str(target), "--lines", "1", "--agent").stdout
            )["revision"]

            missing_fragment = self.run_cli(
                "replace",
                str(target),
                "--old-file",
                str(root / "missing.txt"),
                "--new",
                "after\n",
                "--expect-hash",
                revision,
                "--agent",
            )
            parser_failure = self.run_cli("replace", "--agent")

            self.assertEqual(missing_fragment.returncode, 1)
            self.assertEqual(
                json.loads(missing_fragment.stderr)["error"],
                "input_file_error",
            )
            self.assertEqual(parser_failure.returncode, 1)
            self.assertEqual(
                json.loads(parser_failure.stderr)["error"],
                "invalid_arguments",
            )

    def test_cli_apply_resolves_relative_target_from_spec_directory(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            spec_dir = root / "specs"
            spec_dir.mkdir()
            target = spec_dir / "target.txt"
            target.write_text("before\n", encoding="utf-8")
            revision = json.loads(
                self.run_cli("read", str(target), "--lines", "1", "--agent").stdout
            )["revision"]
            spec = spec_dir / "edit.json"
            spec.write_text(
                json.dumps(
                    {
                        "file": "target.txt",
                        "expect_hash": revision,
                        "edits": [
                            {
                                "old": "before\n",
                                "new": "after\n",
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )

            result = self.run_cli("apply", str(spec), "--agent", cwd=root)

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(target.read_text(encoding="utf-8"), "after\n")

    def test_cli_preview_and_apply_dry_run_do_not_write(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "target.txt"
            before = "\n".join(f"before-{index}" for index in range(12)) + "\n"
            after = "\n".join(f"after-{index}" for index in range(12)) + "\n"
            target.write_text(before, encoding="utf-8")
            read_result = self.run_cli("read", str(target), "--agent", cwd=root)
            revision = json.loads(read_result.stdout)["revision"]
            spec = root / "edit.json"
            spec.write_text(
                json.dumps(
                    {
                        "file": "target.txt",
                        "expect_hash": revision,
                        "edits": [{"old": before, "new": after}],
                    }
                ),
                encoding="utf-8",
            )

            preview = self.run_cli(
                "preview",
                str(spec),
                "--max-diff-lines",
                "6",
                "--agent",
                cwd=root,
            )
            dry_run = self.run_cli(
                "apply",
                str(spec),
                "--dry-run",
                "--max-diff-lines",
                "6",
                "--agent",
                cwd=root,
            )

            self.assertEqual(preview.returncode, 0, preview.stderr)
            self.assertEqual(dry_run.returncode, 0, dry_run.stderr)
            payload = json.loads(preview.stdout)
            dry_payload = json.loads(dry_run.stdout)
            self.assertTrue(payload["preview"])
            self.assertTrue(payload["changed"])
            self.assertTrue(payload["truncated"])
            self.assertEqual(payload["diff_lines"], dry_payload["diff_lines"])
            self.assertLessEqual(len(payload["diff"].splitlines()), 6)
            self.assertEqual(target.read_text(encoding="utf-8"), before)

    def test_cli_diff_decodes_legacy_text_against_git_baseline(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self.init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "utf-8"',
                        'newline = "preserve"',
                        "managed = false",
                        "",
                        "[[rules]]",
                        'glob = "legacy.txt"',
                        'encoding = "gbk"',
                        'newline = "preserve"',
                        "managed = true",
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            target = root / "legacy.txt"
            target.write_bytes("旧内容\r\n".encode("gbk"))
            self.commit_all(root)
            target.write_bytes("新内容\r\n".encode("gbk"))

            result = self.run_cli("diff", str(target), "--agent", cwd=root)

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertTrue(payload["changed"])
            self.assertTrue(payload["semantic_changed"])
            self.assertEqual(payload["baseline"], "HEAD")
            self.assertIn("-旧内容", payload["diff"])
            self.assertIn("+新内容", payload["diff"])
            self.assertNotIn("\ufffd", payload["diff"])

            target.write_bytes("旧内容\n".encode("gbk"))
            newline_only = self.run_cli("diff", str(target), "--agent", cwd=root)

            self.assertEqual(newline_only.returncode, 0, newline_only.stderr)
            newline_payload = json.loads(newline_only.stdout)
            self.assertTrue(newline_payload["changed"])
            self.assertFalse(newline_payload["semantic_changed"])
            self.assertEqual(newline_payload["diff"], "")
            newline_change = next(
                item
                for item in newline_payload["profile_changes"]
                if item["field"] == "newline"
            )
            self.assertEqual(newline_change["before"], "crlf")
            self.assertEqual(newline_change["after"], "lf")

    def test_consumer_template_defaults_to_narrow_scope(self) -> None:
        template = ROOT / "docs" / "consumer-uni-edit.toml"

        result = self.run_cli(
            "config",
            "check",
            str(ROOT),
            "--config",
            str(template),
            "--json",
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        payload = json.loads(result.stdout)
        self.assertFalse(payload["defaults"]["managed"])
        self.assertEqual(payload["issues"], [])

    def test_cli_no_require_hash_cannot_override_managed_policy(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            path = root / "sample.txt"
            path.write_text("before\n", encoding="utf-8")

            result = self.run_cli(
                "replace",
                str(path),
                "--old",
                "before\n",
                "--new",
                "after\n",
                "--no-require-hash",
                "--json",
                cwd=root,
            )

            self.assertEqual(result.returncode, 1)
            payload = json.loads(result.stderr)
            self.assertEqual(payload["error"], "hash_required")
            self.assertIn("cannot be disabled", payload["message"])
            self.assertEqual(path.read_text(encoding="utf-8"), "before\n")

    def test_cli_create_from_stdin_is_one_verified_compact_call(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "lf"\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "created.txt"

            result = self.run_cli(
                "create",
                str(target),
                "--content-file",
                "-",
                "--agent",
                cwd=root,
                input_text="first\r\nsecond\r\n",
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stderr, "")
            self.assertEqual(result.stdout.count("\n"), 1)
            payload = json.loads(result.stdout)
            self.assertEqual(
                set(payload),
                {"ok", "created", "revision", "encoding", "bom", "newline"},
            )
            self.assertTrue(payload["ok"])
            self.assertTrue(payload["created"])
            self.assertEqual(payload["encoding"], "utf-8")
            self.assertEqual(payload["bom"], "none")
            self.assertEqual(payload["newline"], "lf")
            self.assertEqual(target.read_bytes(), b"first\nsecond\n")

            collision = self.run_cli(
                "create",
                str(target),
                "--content",
                "replacement",
                "--agent",
                cwd=root,
            )

            self.assertEqual(collision.returncode, 1)
            self.assertEqual(collision.stdout, "")
            self.assertEqual(collision.stderr.count("\n"), 1)
            error = json.loads(collision.stderr)
            self.assertEqual(error["error"], "path_exists")
            self.assertIn("absent path", error["next_action"])
            self.assertEqual(target.read_bytes(), b"first\nsecond\n")

            inline_target = root / "inline.txt"
            inline = self.run_cli(
                "create",
                str(inline_target),
                "--content",
                "inline content",
                "--agent",
                cwd=root,
            )
            self.assertEqual(inline.returncode, 0, inline.stderr)
            self.assertTrue(json.loads(inline.stdout)["ok"])
            self.assertEqual(inline_target.read_bytes(), b"inline content")

            missing_content = self.run_cli(
                "create",
                str(root / "missing-content.txt"),
                "--agent",
                cwd=root,
            )
            self.assertEqual(missing_content.returncode, 1)
            self.assertNotIn("Traceback", missing_content.stderr)
            self.assertEqual(
                json.loads(missing_content.stderr)["error"],
                "invalid_arguments",
            )

    def test_cli_create_stdin_preserves_mixed_newlines(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "created.txt"
            content = "first\r\nsecond\rthird\nno-trailing"

            result = self.run_cli(
                "create",
                str(target),
                "--content-file",
                "-",
                "--agent",
                cwd=root,
                input_text=content,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(json.loads(result.stdout)["ok"])
            self.assertEqual(target.read_bytes(), content.encode("utf-8"))

    def test_cli_create_content_file_preserves_mixed_newlines(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            source = root / "content.txt"
            content = b"first\r\nsecond\rthird\nno-trailing"
            source.write_bytes(content)
            target = root / "created.txt"

            result = self.run_cli(
                "create",
                str(target),
                "--content-file",
                str(source),
                "--agent",
                cwd=root,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(json.loads(result.stdout)["ok"])
            self.assertEqual(target.read_bytes(), content)

    def test_cli_create_rejects_invalid_utf8_and_input_bom(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8-sig"\nnewline = "lf"\nmanaged = true\n',
                encoding="utf-8",
            )
            invalid_source = root / "invalid.bin"
            invalid_source.write_bytes(b"\xff")
            invalid_target = root / "invalid.txt"

            invalid = self.run_cli(
                "create",
                str(invalid_target),
                "--content-file",
                str(invalid_source),
                "--agent",
                cwd=root,
            )

            self.assertEqual(invalid.returncode, 1)
            self.assertEqual(json.loads(invalid.stderr)["error"], "content_read_failed")
            self.assertFalse(invalid_target.exists())

            bom_source = root / "bom-content.txt"
            bom_source.write_bytes(b"\xef\xbb\xbfhello\n")
            bom_target = root / "bom-target.txt"
            duplicate = self.run_cli(
                "create",
                str(bom_target),
                "--content-file",
                str(bom_source),
                "--agent",
                cwd=root,
            )

            self.assertEqual(duplicate.returncode, 1)
            self.assertEqual(
                json.loads(duplicate.stderr)["error"],
                "input_bom_not_allowed",
            )
            self.assertFalse(bom_target.exists())

    def test_cli_patch_stdin_hunk_only_emits_compact_verified_json(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "sample.txt"
            target.write_bytes(b"first\nbefore\nlast\n")
            revision = hashlib.sha256(target.read_bytes()).hexdigest()
            patch_text = (
                "@@ -2 +2 @@\n"
                "-before\n"
                "+after\n"
            )

            result = self.run_cli(
                "patch",
                str(target),
                "-",
                "--expect-hash",
                revision,
                "--agent",
                cwd=root,
                input_text=patch_text,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(len(result.stdout.splitlines()), 1)
            payload = json.loads(result.stdout)
            self.assertEqual(
                set(payload),
                {"ok", "changed", "revision", "hunks"},
            )
            self.assertTrue(payload["ok"])
            self.assertTrue(payload["changed"])
            self.assertEqual(payload["hunks"], 1)
            self.assertEqual(
                payload["revision"],
                hashlib.sha256(b"first\nafter\nlast\n").hexdigest(),
            )
            self.assertEqual(target.read_bytes(), b"first\nafter\nlast\n")

    def test_cli_patch_file_uses_cli_target_not_header_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "selected.txt"
            decoy = root / "header-target.txt"
            patch_source = root / "change.diff"
            target.write_bytes(b"before\n")
            decoy.write_bytes(b"decoy\n")
            patch_source.write_text(
                (
                    "diff --git a/header-target.txt b/header-target.txt\n"
                    "index 1111111..2222222 100644\n"
                    "--- a/header-target.txt\n"
                    "+++ b/header-target.txt\n"
                    "@@ -1 +1 @@\n"
                    "-before\n"
                    "+after\n"
                ),
                encoding="utf-8",
            )
            revision = hashlib.sha256(target.read_bytes()).hexdigest()

            result = self.run_cli(
                "patch",
                str(target),
                str(patch_source),
                "--expect-hash",
                revision,
                "--agent",
                cwd=root,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(json.loads(result.stdout)["ok"])
            self.assertEqual(target.read_bytes(), b"after\n")
            self.assertEqual(decoy.read_bytes(), b"decoy\n")

    def test_cli_patch_dry_run_previews_without_writing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "sample.txt"
            patch_source = root / "change.diff"
            original = b"before\n"
            target.write_bytes(original)
            patch_source.write_text(
                "@@ -1 +1 @@\n-before\n+after\n",
                encoding="utf-8",
            )
            revision = hashlib.sha256(original).hexdigest()

            result = self.run_cli(
                "patch",
                str(target),
                str(patch_source),
                "--expect-hash",
                revision,
                "--dry-run",
                "--agent",
                cwd=root,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(len(result.stdout.splitlines()), 1)
            payload = json.loads(result.stdout)
            self.assertEqual(
                set(payload),
                {
                    "ok",
                    "preview",
                    "changed",
                    "revision",
                    "candidate_revision",
                    "hunks",
                    "semantic_changed",
                    "profile_changes",
                    "diff",
                    "diff_lines",
                    "truncated",
                },
            )
            self.assertTrue(payload["ok"])
            self.assertTrue(payload["preview"])
            self.assertEqual(payload["revision"], revision)
            self.assertEqual(payload["hunks"], 1)
            self.assertIn("+after", payload["diff"])
            self.assertEqual(target.read_bytes(), original)

    def test_cli_patch_plain_json_and_help_use_patch_vocabulary(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "sample.txt"
            patch_source = root / "change.diff"
            original = b"before\n"
            target.write_bytes(original)
            patch_source.write_text(
                "@@ -1 +1 @@\n-before\n+after\n",
                encoding="utf-8",
            )
            revision = hashlib.sha256(original).hexdigest()

            plain = self.run_cli(
                "patch",
                str(target),
                str(patch_source),
                "--expect-hash",
                revision,
                "--dry-run",
                cwd=root,
            )
            self.assertEqual(plain.returncode, 0, plain.stderr)
            self.assertIn("hunk_count: 1", plain.stdout)
            self.assertNotIn("match_count", plain.stdout)
            self.assertEqual(target.read_bytes(), original)

            detailed = self.run_cli(
                "patch",
                str(target),
                str(patch_source),
                "--expect-hash",
                revision,
                "--json",
                cwd=root,
            )
            self.assertEqual(detailed.returncode, 0, detailed.stderr)
            payload = json.loads(detailed.stdout)
            self.assertEqual(payload["hunk_count"], 1)
            self.assertNotIn("match_count", payload)
            self.assertNotIn("matched_text", payload)
            self.assertTrue(payload["verified"]["ok"])

        help_result = self.run_cli("patch", "--help")
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        self.assertIn("FILE is authoritative", help_result.stdout)
        self.assertIn("no offset, fuzz", help_result.stdout)

    def test_cli_patch_requires_hash_and_rejects_invalid_utf8_source(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "sample.txt"
            patch_source = root / "change.diff"
            target.write_bytes(b"before\n")
            original = target.read_bytes()
            patch_source.write_text(
                "@@ -1 +1 @@\n-before\n+after\n",
                encoding="utf-8",
            )

            missing_source = self.run_cli(
                "patch",
                str(target),
                str(root / "missing.diff"),
                "--agent",
                cwd=root,
            )
            self.assertEqual(missing_source.returncode, 1)
            self.assertEqual(
                json.loads(missing_source.stderr)["error"],
                "hash_required",
            )

            missing_hash = self.run_cli(
                "patch",
                str(target),
                str(patch_source),
                "--agent",
                cwd=root,
            )

            self.assertEqual(missing_hash.returncode, 1)
            self.assertNotIn("Traceback", missing_hash.stderr)
            self.assertEqual(
                json.loads(missing_hash.stderr)["error"],
                "hash_required",
            )
            self.assertEqual(target.read_bytes(), original)

            patch_source.write_bytes(b"\xff")
            invalid_utf8 = self.run_cli(
                "patch",
                str(target),
                str(patch_source),
                "--expect-hash",
                hashlib.sha256(original).hexdigest(),
                "--agent",
                cwd=root,
            )

            self.assertEqual(invalid_utf8.returncode, 1)
            self.assertNotIn("Traceback", invalid_utf8.stderr)
            self.assertEqual(
                json.loads(invalid_utf8.stderr)["error"],
                "patch_read_failed",
            )
            self.assertEqual(target.read_bytes(), original)

    def test_cli_patch_rejects_malformed_and_multifile_input_compactly(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "sample.txt"
            target.write_bytes(b"before\n")
            original = target.read_bytes()
            revision = hashlib.sha256(original).hexdigest()
            cases = (
                (
                    "@@ -1 +1 @@\n?before\n",
                    "invalid_patch",
                ),
                (
                    "--- a/one.txt\n"
                    "+++ b/one.txt\n"
                    "@@ -1 +1 @@\n"
                    "-before\n"
                    "+after\n"
                    "--- a/two.txt\n"
                    "+++ b/two.txt\n"
                    "@@ -1 +1 @@\n"
                    "-two\n"
                    "+TWO\n",
                    "unsupported_patch_operation",
                ),
                (
                    "@@ -1 +1 @@\n-before\n+before\n",
                    "patch_no_change",
                ),
                (
                    f"@@ -{'9' * 5_000},0 +0,0 @@\n",
                    "invalid_patch",
                ),
            )

            for patch_text, expected_code in cases:
                with self.subTest(expected_code=expected_code):
                    result = self.run_cli(
                        "patch",
                        str(target),
                        "-",
                        "--expect-hash",
                        revision,
                        "--agent",
                        cwd=root,
                        input_text=patch_text,
                    )

                    self.assertEqual(result.returncode, 1)
                    self.assertEqual(result.stdout, "")
                    self.assertNotIn("Traceback", result.stderr)
                    self.assertEqual(len(result.stderr.splitlines()), 1)
                    payload = json.loads(result.stderr)
                    self.assertEqual(payload["error"], expected_code)
                    self.assertIn("next_action", payload)
                    self.assertEqual(target.read_bytes(), original)



if __name__ == "__main__":
    unittest.main()
