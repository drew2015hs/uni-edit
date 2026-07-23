from __future__ import annotations

import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UNI_EDIT = ROOT / "uni-edit"


class CliEntryTests(unittest.TestCase):
    def run_cli(self, *args: str, cwd: Path | None = None) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(UNI_EDIT), *args],
            cwd=cwd or ROOT,
            capture_output=True,
            text=True,
        )

    def test_cli_inspect_json_outputs_profile(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("hello\n", encoding="utf-8")

            result = self.run_cli("inspect", str(path), "--json")

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["encoding"], "ascii")
            self.assertEqual(payload["newline"], "lf")
            self.assertEqual(payload["trailing_newline"], "lf")
            self.assertIn("sha256", payload)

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
            path.write_text("alpha\n", encoding="utf-8")

            result = self.run_cli("read", str(path), "--json")

            self.assertEqual(result.returncode, 0, result.stderr)
            payload = json.loads(result.stdout)
            self.assertEqual(payload["text"], "alpha\n")
            self.assertEqual(payload["encoding"], "ascii")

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
                [str(UNI_EDIT), "apply", "-", "--json"],
                cwd=root,
                input=spec,
                capture_output=True,
                text=True,
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(path.read_text(encoding="utf-8"), "one\n2\n")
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
            path.write_text("one\ntwo\nthree\n", encoding="utf-8")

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



if __name__ == "__main__":
    unittest.main()
