from __future__ import annotations

import base64
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

from corpus import runner


def b64(value: bytes) -> str:
    return base64.b64encode(value).decode("ascii")


class CorpusRunnerV2Tests(unittest.TestCase):
    def test_raw_stdin_preserves_non_utf8_bytes(self) -> None:
        raw = b"\xff\x00\x80"
        self.assertEqual(
            runner.step_stdin({"stdin_raw_b64": b64(raw)}, []),
            raw,
        )
        with self.assertRaisesRegex(ValueError, "use stdin_raw_b64"):
            runner.step_stdin({"stdin_b64": b64(raw)}, [])

    def test_stdin_forms_are_mutually_exclusive(self) -> None:
        with self.assertRaisesRegex(ValueError, "mutually exclusive"):
            runner.step_stdin(
                {
                    "stdin_text": "text",
                    "stdin_raw_b64": b64(b"raw"),
                },
                [],
            )

    def test_complete_tree_detects_extra_paths_and_byte_drift(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir)
            original = b"before\n"
            case: dict[str, object] = {
                "files": {"a.txt": b64(original)},
                "expect_tree": {
                    "a.txt": {
                        "type": "file",
                        "bytes_b64": b64(original),
                    }
                },
            }
            runner.setup_workspace(workspace, case)

            failures: list[str] = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertEqual(failures, [])

            (workspace / "unexpected.tmp").write_bytes(b"artifact")
            failures = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertIn("tree unexpected.tmp: unexpected", failures)

            (workspace / "unexpected.tmp").unlink()
            (workspace / "a.txt").write_bytes(b"after\n")
            failures = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertTrue(
                any("tree a.txt: bytes mismatch" in item for item in failures),
                failures,
            )

    def test_mask_workspace_normalizes_windows_verbatim_and_json_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir) / "workspace"
            workspace.mkdir()
            plain = str(workspace.resolve())
            verbatim = "\\\\?\\" + plain
            raw_text = f"path: {verbatim}\\file.txt\n"
            json_text = json.dumps({"path": verbatim + "\\file.txt"})

            with mock.patch.object(runner.os, "name", "nt"):
                self.assertEqual(
                    runner.mask_workspace(raw_text, workspace),
                    "path: __WS__/file.txt\n",
                )
                masked_json = runner.mask_workspace(json_text, workspace)

            self.assertEqual(json.loads(masked_json), {"path": "__WS__/file.txt"})

    @unittest.skipUnless(
        os.name == "posix" and hasattr(os, "link"),
        "POSIX mode and hardlink support required",
    )
    def test_setup_and_expect_hardlink_mode_and_identity(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir)
            case: dict[str, object] = {
                "setup": [
                    {
                        "path": "target.txt",
                        "type": "file",
                        "bytes_b64": b64(b"same\n"),
                        "mode": 0o640,
                    },
                    {
                        "path": "alias.txt",
                        "type": "hardlink",
                        "target": "target.txt",
                    },
                ],
                "expect_tree": {
                    "alias.txt": {
                        "type": "file",
                        "bytes_b64": b64(b"same\n"),
                        "link_count": 2,
                        "same_file_as": "target.txt",
                    },
                    "target.txt": {
                        "type": "file",
                        "bytes_b64": b64(b"same\n"),
                        "mode": 0o640,
                        "link_count": 2,
                    },
                },
            }
            runner.setup_workspace(workspace, case)
            failures: list[str] = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertEqual(failures, [])

            os.chmod(workspace / "target.txt", 0o600)
            failures = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertIn("tree target.txt: mode 0o600 != 0o640", failures)

    @unittest.skipUnless(
        hasattr(os, "symlink") and os.name != "nt",
        "symlink support required",
    )
    def test_dangling_symlink_is_a_real_directory_entry(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir)
            case: dict[str, object] = {
                "setup": [
                    {
                        "path": "dangling",
                        "type": "symlink",
                        "target": "missing.txt",
                    }
                ],
                "expect_tree": {
                    "dangling": {
                        "type": "symlink",
                        "target": "missing.txt",
                    }
                },
            }
            runner.setup_workspace(workspace, case)
            failures: list[str] = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertEqual(failures, [])

            case["expect_missing"] = ["dangling"]
            failures = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertIn("file dangling: unexpectedly exists", failures)

    @unittest.skipUnless(
        all(hasattr(os, name) for name in ("getxattr", "listxattr", "setxattr")),
        "xattr support required",
    )
    def test_selected_xattr_is_checked(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir)
            attribute = (
                "user.uni_edit_corpus_test"
                if sys_platform_linux()
                else "com.uni-edit.corpus-test"
            )
            case: dict[str, object] = {
                "requires": ["xattr"],
                "setup": [
                    {
                        "path": "a.txt",
                        "type": "file",
                        "bytes_b64": b64(b"x\n"),
                        "xattrs_b64": {attribute: b64(b"preserve")},
                    }
                ],
                "expect_tree": {
                    "a.txt": {
                        "type": "file",
                        "bytes_b64": b64(b"x\n"),
                        "xattrs_b64": {attribute: b64(b"preserve")},
                    }
                },
            }
            try:
                runner.setup_workspace(workspace, case)
            except OSError as error:
                self.skipTest(f"filesystem xattrs unavailable: {error}")
            failures: list[str] = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertEqual(failures, [])

            setxattr = getattr(os, "setxattr")
            setxattr(
                workspace / "a.txt",
                attribute,
                b"drift",
                follow_symlinks=False,
            )
            failures = []
            runner.compare_filesystem_expectations(case, workspace, failures)
            self.assertIn(f"tree a.txt: xattr {attribute!r} mismatch", failures)

    def test_glob_absence_detects_staging_artifact(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir)
            (workspace / ".a.txt.123.tmp").write_bytes(b"staged")
            failures: list[str] = []
            runner.compare_filesystem_expectations(
                {"expect_no_globs": [".*.tmp"]},
                workspace,
                failures,
            )
            self.assertTrue(
                any("unexpected matches" in item for item in failures),
                failures,
            )

    def test_paths_cannot_escape_workspace(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir)
            with self.assertRaisesRegex(ValueError, "must stay inside"):
                runner.relative_target(workspace, "../outside", "test.path")

    def test_unknown_capability_is_rejected(self) -> None:
        with self.assertRaisesRegex(ValueError, "unknown corpus capabilities"):
            runner.missing_capabilities({"requires": ["telepathy"]})


def sys_platform_linux() -> bool:
    return sys.platform.startswith("linux")


if __name__ == "__main__":
    unittest.main()
