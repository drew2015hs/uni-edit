from __future__ import annotations

import errno
import base64
import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "reference" / "python" / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

from uni_edit.core import (
    UniEditError,
    apply_spec,
    apply_spec_text,
    continue_read,
    create_file,
    detect_encoding,
    inspect_file,
    patch_file,
    path_policy,
    read_file,
    replace_in_file,
    verify_changed,
    verify_file,
)
from uni_edit.cli import (
    agent_read_result,
    agent_read_result_metrics,
    compact_json_line_metrics,
    render_compact_json_line,
    write_result_exit_code,
)
from uni_edit.config import glob_matches
from uni_edit.diagnostics import diagnose_adapter


class UniEditTests(unittest.TestCase):
    def _init_git_repository(self, root: Path) -> None:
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

    def _commit_all(self, root: Path, message: str = "baseline") -> None:
        subprocess.run(
            ["git", "add", "--", "."],
            cwd=root,
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        subprocess.run(
            ["git", "commit", "-m", message],
            cwd=root,
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )

    def test_doctor_requires_the_shared_hook_library(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            for relative_path in (
                ".claude-plugin/plugin.json",
                "skills/using-uni-edit/BOOTSTRAP.md",
                "skills/using-uni-edit/SKILL.md",
                "hooks/hooks.json",
                "hooks/run-hook.cmd",
                "hooks/session-start",
                "hooks/pre-tool-guard",
                "hooks/pre-tool-bash-guard",
                "hooks/post-tool-verify",
            ):
                path = root / relative_path
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("{}\n", encoding="utf-8")
                if relative_path.startswith("hooks/") and path.suffix != ".json":
                    path.chmod(0o755)

            with mock.patch(
                "uni_edit.diagnostics.find_bash",
                return_value="/bin/bash",
            ):
                missing = diagnose_adapter("claude", root)
                lib_path = root / "hooks" / "lib.sh"
                lib_path.write_text("#!/bin/bash\n", encoding="utf-8")
                complete = diagnose_adapter("claude", root)

            self.assertEqual(missing["enforcement"], "unavailable")
            self.assertIn("missing:hooks/lib.sh", missing["hook_issues"])
            self.assertIn("missing:hooks/lib.sh", missing["artifact_issues"])
            self.assertEqual(complete["enforcement"], "hard_guardrail")
            self.assertEqual(complete["hook_issues"], [])
            self.assertEqual(complete["artifact_issues"], [])
            self.assertTrue(complete["bootstrap_available"])
            self.assertTrue(complete["write_guard_available"])
            self.assertTrue(complete["post_write_verify_available"])

    def test_inspect_utf8_bom_file(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "bom.txt"
            path.write_bytes(b"\xef\xbb\xbfhello\r\nworld\r\n")

            profile = inspect_file(path)

            self.assertEqual(profile.encoding, "utf-8")
            self.assertEqual(profile.bom, "utf-8")
            self.assertEqual(profile.newline, "crlf")
            self.assertEqual(profile.dominant_newline, "crlf")

    def test_replace_preserves_gbk_and_crlf(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "legacy.txt"
            original_text = "first line\r\n中文第二行\r\n"
            path.write_bytes(original_text.encode("gbk"))

            read_before = read_file(path)
            result = replace_in_file(
                path,
                old_text="中文第二行\n",
                new_text="中文修改后\n",
                expect_hash=read_before["sha256"],
            )
            updated_raw = path.read_bytes()

            self.assertTrue(result["changed"])
            self.assertEqual(updated_raw, "first line\r\n中文修改后\r\n".encode("gbk"))
            self.assertNotIn(b"\xef\xbb\xbf", updated_raw)

    def test_apply_spec_rejects_hash_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            spec_path = root / "edit.json"
            path.write_text("alpha\nbeta\n", encoding="utf-8")
            spec_path.write_text(
                json.dumps(
                    {
                        "file": str(path),
                        "expect_hash": "not-the-real-hash",
                        "edits": [
                            {
                                "type": "replace",
                                "old": "beta\n",
                                "new": "gamma\n",
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )

            with self.assertRaisesRegex(Exception, "hash mismatch"):
                apply_spec(spec_path)

    def test_verify_uses_config_rules(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "auto"',
                        'newline = "preserve"',
                        "",
                        "[[rules]]",
                        'glob = "legacy/*.txt"',
                        'encoding = "gbk"',
                        'newline = "crlf"',
                    ]
                ),
                encoding="utf-8",
            )
            legacy_dir = root / "legacy"
            legacy_dir.mkdir()
            path = legacy_dir / "sample.txt"
            path.write_bytes("一行\r\n二行\r\n".encode("gbk"))

            result = verify_file(path)

            self.assertTrue(result["ok"])
            self.assertEqual(result["profile"]["matched_rule"], "legacy/*.txt")

    def test_apply_spec_supports_insert_and_span_edits(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            spec_path = root / "edit.json"
            path.write_bytes(b"alpha\r\nbeta\r\nomega\r\n")
            read_before = read_file(path)
            spec_path.write_text(
                json.dumps(
                    {
                        "file": str(path),
                        "expect_hash": read_before["sha256"],
                        "edits": [
                            {
                                "type": "insert_before",
                                "anchor": "beta\n",
                                "text": "before\n",
                            },
                            {
                                "type": "insert_after",
                                "anchor": "beta\n",
                                "text": "after\n",
                            },
                            {
                                "type": "replace_span",
                                "start": 0,
                                "end": 5,
                                "old": "alpha",
                                "new": "start",
                            },
                        ],
                    }
                ),
                encoding="utf-8",
            )

            result = apply_spec(spec_path)

            self.assertTrue(result["changed"])
            self.assertEqual(path.read_bytes(), b"start\r\nbefore\r\nbeta\r\nafter\r\nomega\r\n")

    def test_apply_spec_dry_run_previews_without_writing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            spec_path = root / "edit.json"
            before = b"alpha\nbeta\n"
            path.write_bytes(before)
            read_before = read_file(path)
            spec_path.write_text(
                json.dumps(
                    {
                        "file": str(path),
                        "expect_hash": read_before["sha256"],
                        "edits": [
                            {
                                "type": "replace",
                                "old": "beta\n",
                                "new": "gamma\n",
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )

            result = apply_spec(spec_path, dry_run=True)

            self.assertTrue(result["preview"])
            self.assertTrue(result["changed"])
            self.assertTrue(result["semantic_changed"])
            self.assertIn("-beta", result["diff"])
            self.assertIn("+gamma", result["diff"])
            self.assertEqual(path.read_bytes(), before)

    def test_apply_spec_supports_byte_span_edits(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            spec_path = root / "edit.json"
            path.write_bytes(b"abc def\n")
            read_before = read_file(path)
            start = path.read_bytes().index(b"def")
            spec_path.write_text(
                json.dumps(
                    {
                        "file": str(path),
                        "expect_hash": read_before["sha256"],
                        "edits": [
                            {
                                "type": "replace_bytes",
                                "start_byte": start,
                                "end_byte": start + 3,
                                "old_hex": "646566",
                                "new": "xyz",
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )

            result = apply_spec(spec_path)

            self.assertTrue(result["changed"])
            self.assertEqual(path.read_bytes(), b"abc xyz\n")

    def test_utf8_sig_config_is_verified_and_added_on_write(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "utf-8-sig"',
                        'newline = "lf"',
                    ]
                ),
                encoding="utf-8",
            )
            path = root / "sample.txt"
            path.write_bytes(b"hello\n")

            verify_before = verify_file(path)
            read_before = read_file(path)
            result = replace_in_file(
                path,
                old_text="hello\n",
                new_text="héllo\n",
                expect_hash=read_before["sha256"],
            )
            verify_after = verify_file(path)

            self.assertFalse(verify_before["ok"])
            self.assertIn("expected BOM utf-8, got none", verify_before["issues"])
            self.assertTrue(result["changed"])
            self.assertTrue(path.read_bytes().startswith(b"\xef\xbb\xbf"))
            self.assertTrue(verify_after["ok"])

    def test_write_preserves_file_mode(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "script.txt"
            path.write_bytes(b"one\n")
            os.chmod(path, 0o755)
            original_mode = os.stat(path).st_mode & 0o777
            read_before = read_file(path)

            replace_in_file(
                path,
                old_text="one\n",
                new_text="two\n",
                expect_hash=read_before["sha256"],
            )

            self.assertEqual(os.stat(path).st_mode & 0o777, original_mode)

    def test_write_preserves_extended_attributes_when_supported(self) -> None:
        if not all(hasattr(os, name) for name in ("setxattr", "getxattr", "listxattr")):
            self.skipTest("extended attributes are not supported by this Python")

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("one\n", encoding="utf-8")
            attribute = (
                "user.uni_edit_test"
                if sys.platform.startswith("linux")
                else "com.uni-edit.test"
            )
            try:
                os.setxattr(path, attribute, b"preserve-me")
            except OSError as error:
                self.skipTest(f"filesystem does not support test xattrs: {error}")
            read_before = read_file(path)

            replace_in_file(
                path,
                old_text="one\n",
                new_text="two\n",
                expect_hash=read_before["sha256"],
            )

            self.assertEqual(os.getxattr(path, attribute), b"preserve-me")

    def test_write_rejects_hard_linked_files_without_mutating_them(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            linked = root / "linked.txt"
            path.write_text("one\n", encoding="utf-8")
            os.link(path, linked)
            before = path.read_bytes()
            read_before = read_file(path)

            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    path,
                    old_text="one\n",
                    new_text="two\n",
                    expect_hash=read_before["sha256"],
                )

            self.assertEqual(context.exception.code, "unsupported_metadata")
            self.assertEqual(path.read_bytes(), before)
            self.assertEqual(linked.read_bytes(), before)

    def test_candidate_verification_rejects_mixed_newlines_before_write(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "lf"\n',
                encoding="utf-8",
            )
            path = root / "mixed.txt"
            before = b"first\r\nsecond\n"
            path.write_bytes(before)
            read_before = read_file(path)

            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    path,
                    old_text="second\n",
                    new_text="updated\n",
                    expect_hash=read_before["sha256"],
                )

            self.assertEqual(
                context.exception.code,
                "candidate_verification_failed",
            )
            self.assertEqual(path.read_bytes(), before)

    def test_migrate_newline_policy_normalizes_the_complete_candidate(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "migrate-lf"\n',
                encoding="utf-8",
            )
            path = root / "mixed.txt"
            path.write_bytes(b"first\r\nsecond\n")
            verify_before = verify_file(path)
            read_before = read_file(path)

            result = replace_in_file(
                path,
                old_text="second\n",
                new_text="updated\n",
                expect_hash=read_before["sha256"],
            )

            self.assertFalse(verify_before["ok"])
            self.assertIn("newline migration pending", verify_before["issues"][0])
            self.assertTrue(result["changed"])
            self.assertEqual(path.read_bytes(), b"first\nupdated\n")
            self.assertTrue(verify_file(path)["ok"])

    def test_candidate_verification_rejects_inserted_control_character(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            before = b"before\n"
            path.write_bytes(before)
            read_before = read_file(path)

            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    path,
                    old_text="before\n",
                    new_text="after\x00\n",
                    expect_hash=read_before["sha256"],
                )

            self.assertEqual(
                context.exception.code,
                "candidate_verification_failed",
            )
            self.assertEqual(path.read_bytes(), before)

    def test_write_rejects_existing_sparse_control_character(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\n',
                encoding="utf-8",
            )
            path = root / "sample.txt"
            before = (("a" * 200) + "\x00\n").encode("utf-8")
            path.write_bytes(before)
            read_before = read_file(path)

            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    path,
                    old_text="a",
                    new_text="b",
                    occurrence=1,
                    expect_hash=read_before["sha256"],
                )

            self.assertEqual(context.exception.code, "unsafe_content")
            self.assertEqual(path.read_bytes(), before)

    def test_final_compare_rejects_concurrent_modification(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"before\n")
            read_before = read_file(path)
            real_write_atomic = core_module.write_atomic

            def race_write(target: Path, data: bytes, **kwargs: object) -> None:
                target.write_bytes(b"concurrent\n")
                real_write_atomic(target, data, **kwargs)

            with mock.patch.object(core_module, "write_atomic", side_effect=race_write):
                with self.assertRaises(UniEditError) as context:
                    replace_in_file(
                        path,
                        old_text="before\n",
                        new_text="after\n",
                        expect_hash=read_before["sha256"],
                    )

            self.assertEqual(context.exception.code, "concurrent_modification")
            self.assertEqual(path.read_bytes(), b"concurrent\n")


    def test_ambiguous_auto_encoding_verifies_but_refuses_write(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes("héllo\n".encode("utf-8"))

            profile = inspect_file(path)
            verify_before = verify_file(path)
            read_before = read_file(path)

            self.assertTrue(profile.ambiguous_encoding)
            self.assertEqual(profile.encoding_confidence, "ambiguous")
            self.assertTrue(profile.encoding_requires_rule)
            self.assertEqual(
                profile.encoding_evidence["valid_decoders"],
                ["utf-8", "gbk"],
            )
            self.assertFalse(verify_before["ok"])
            self.assertIn(
                "ambiguous encoding candidates (utf-8, gbk); add a config rule",
                verify_before["issues"],
            )
            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    path,
                    old_text="héllo\n",
                    new_text="hello\n",
                    expect_hash=read_before["sha256"],
                )
            self.assertEqual(context.exception.code, "ambiguous_encoding")

            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "utf-8"',
                    ]
                ),
                encoding="utf-8",
            )
            read_after_config = read_file(path)
            result = replace_in_file(
                path,
                old_text="héllo\n",
                new_text="hello\n",
                expect_hash=read_after_config["sha256"],
            )

            self.assertTrue(result["changed"])
            self.assertEqual(path.read_bytes(), b"hello\n")

    def test_invalid_config_is_reported_as_uni_edit_error(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "bogus"',
                    ]
                ),
                encoding="utf-8",
            )
            path = root / "sample.txt"
            path.write_text("hello\n", encoding="utf-8")

            with self.assertRaises(UniEditError) as context:
                verify_file(path)

            self.assertEqual(context.exception.code, "invalid_config")

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_checks_untracked_git_files(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            path = root / "sample.txt"
            path.write_text("hello\n", encoding="utf-8")

            result = verify_changed(root)
            all_files_result = verify_changed(root, all_files=True)

            self.assertTrue(result["ok"])
            self.assertEqual(result["changed_count"], 1)
            self.assertEqual(result["count"], 0)
            self.assertEqual(result["skipped_unmanaged"], 1)
            self.assertTrue(all_files_result["ok"])
            self.assertEqual(all_files_result["count"], 1)
            self.assertEqual(all_files_result["files"][0]["relative_path"], "sample.txt")

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_detects_encoding_change_against_head(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = true",
                        'encoding = "auto"',
                        'newline = "preserve"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            path = root / "legacy.txt"
            text = "中文内容\r\n"
            path.write_bytes(text.encode("gbk"))
            self._commit_all(root)

            path.write_bytes(text.encode("utf-8"))
            result = verify_changed(root)

            self.assertFalse(result["ok"])
            self.assertEqual(result["count"], 1)
            self.assertEqual(result["baseline_count"], 1)
            self.assertEqual(result["files"][0]["baseline"]["source"], "HEAD")
            self.assertTrue(
                any(
                    "Git baseline (HEAD) encoding changed: gbk -> utf-8" in issue
                    for issue in result["files"][0]["issues"]
                )
            )

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_tracks_head_baseline_across_staged_rename(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = true",
                        'encoding = "auto"',
                        'newline = "preserve"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            original = root / "legacy.txt"
            text = ("stable ascii line\n" * 20) + "中文内容\n"
            original.write_bytes(text.encode("gbk"))
            self._commit_all(root)

            renamed = root / "renamed.txt"
            subprocess.run(
                ["git", "mv", "legacy.txt", "renamed.txt"],
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            renamed.write_bytes(text.encode("utf-8"))
            subprocess.run(
                ["git", "add", "--all"],
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            result = verify_changed(root)

            self.assertFalse(result["ok"])
            self.assertEqual(result["changed_count"], 1)
            baseline = result["files"][0]["baseline"]
            self.assertEqual(baseline["source"], "HEAD")
            self.assertEqual(baseline["relative_path"], "legacy.txt")
            self.assertIn(
                "Git baseline (HEAD) encoding changed: gbk -> utf-8",
                result["files"][0]["issues"],
            )

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_uses_index_baseline_for_new_staged_file(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = true",
                        'encoding = "utf-8"',
                        'newline = "preserve"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            self._commit_all(root)

            path = root / "new.txt"
            path.write_bytes(b"alpha\r\n")
            subprocess.run(
                ["git", "add", "--", "new.txt"],
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            path.write_bytes(b"alpha")
            result = verify_changed(root)

            self.assertFalse(result["ok"])
            self.assertEqual(result["changed_count"], 1)
            self.assertEqual(result["baseline_count"], 1)
            self.assertEqual(result["files"][0]["baseline"]["source"], "index")
            self.assertIn(
                "Git baseline (index) trailing newline changed: crlf -> none",
                result["files"][0]["issues"],
            )

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_detects_newline_and_trailing_newline_changes(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = true",
                        'encoding = "utf-8"',
                        'newline = "preserve"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            path = root / "sample.txt"
            path.write_bytes(b"alpha\r\nbeta\r\n")
            self._commit_all(root)

            path.write_bytes(b"alpha\nbeta")
            result = verify_changed(root)
            issues = result["files"][0]["issues"]

            self.assertFalse(result["ok"])
            self.assertIn(
                "Git baseline (HEAD) newline profile changed: crlf -> lf",
                issues,
            )
            self.assertIn(
                "Git baseline (HEAD) trailing newline changed: crlf -> none",
                issues,
            )

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_respects_git_worktree_filters(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = true",
                        'encoding = "utf-8"',
                        'newline = "preserve"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            (root / ".gitattributes").write_text(
                "*.txt text eol=crlf\n",
                encoding="utf-8",
            )
            path = root / "sample.txt"
            path.write_bytes(b"before\r\n")
            self._commit_all(root)
            raw_blob = subprocess.run(
                ["git", "show", "HEAD:sample.txt"],
                cwd=root,
                check=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ).stdout
            self.assertEqual(raw_blob, b"before\n")

            path.write_bytes(b"after\r\n")
            result = verify_changed(root)

            self.assertTrue(result["ok"])
            self.assertEqual(result["baseline_count"], 1)
            baseline_profile = result["files"][0]["baseline"]["profile"]
            self.assertEqual(baseline_profile["newline"], "crlf")
            self.assertEqual(baseline_profile["trailing_newline"], "crlf")

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_uses_nul_delimited_non_ascii_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = true",
                        'encoding = "utf-8"',
                        'newline = "preserve"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            relative = (
                "quote-中文.txt" if os.name == "nt" else "line\nquote-中文.txt"
            )
            path = root / relative
            path.write_bytes(b"before\n")
            self._commit_all(root)

            path.write_bytes(b"after\n")
            result = verify_changed(root)

            self.assertTrue(result["ok"])
            self.assertEqual(result["changed_count"], 1)
            self.assertEqual(result["count"], 1)
            self.assertEqual(result["files"][0]["relative_path"], relative)

    @unittest.skipUnless(shutil.which("git"), "git executable is required")
    def test_verify_changed_filters_unmanaged_files_unless_requested(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            self._init_git_repository(root)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = false",
                        'encoding = "auto"',
                        'newline = "preserve"',
                        "",
                        "[[rules]]",
                        'glob = "managed/**"',
                        "managed = true",
                        'encoding = "utf-8"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            managed = root / "managed" / "sample.txt"
            unmanaged = root / "generated" / "cache.bin"
            managed.parent.mkdir()
            unmanaged.parent.mkdir()
            managed.write_text("before\n", encoding="utf-8")
            unmanaged.write_bytes(b"\x00before")
            self._commit_all(root)

            managed.write_text("after\n", encoding="utf-8")
            unmanaged.write_bytes(b"\x00after")
            result = verify_changed(root)
            all_files_result = verify_changed(root, all_files=True)

            self.assertTrue(result["ok"])
            self.assertEqual(result["changed_count"], 2)
            self.assertEqual(result["count"], 1)
            self.assertEqual(result["skipped_unmanaged"], 1)
            self.assertEqual(result["baseline_count"], 1)
            self.assertEqual(all_files_result["count"], 2)
            self.assertEqual(all_files_result["skipped_unmanaged"], 0)
            self.assertEqual(all_files_result["baseline_count"], 2)

    def test_inspect_utf16_le_with_bom(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "utf16le.txt"
            path.write_bytes(b"\xff\xfe" + "hello\r\n".encode("utf-16-le"))

            profile = inspect_file(path)

            self.assertEqual(profile.encoding, "utf-16-le")
            self.assertEqual(profile.bom, "utf-16-le")
            self.assertEqual(profile.newline, "crlf")

    def test_inspect_utf16_be_without_bom(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "utf16be.txt"
            path.write_bytes("éééé".encode("utf-16-be"))

            profile = inspect_file(path)
            read_before = read_file(path)
            verification = verify_file(path)

            self.assertEqual(profile.encoding, "utf-16-be")
            self.assertEqual(profile.bom, "none")
            self.assertEqual(profile.encoding_source, "utf16-heuristic")
            self.assertEqual(profile.encoding_confidence, "probable")
            self.assertTrue(profile.encoding_requires_rule)
            self.assertFalse(profile.ambiguous_encoding)
            self.assertEqual(
                profile.encoding_evidence["method"],
                "utf16-nul-pattern",
            )
            self.assertEqual(profile.encoding_evidence["even_nul_ratio"], 1.0)
            self.assertEqual(profile.encoding_evidence["odd_nul_ratio"], 0.0)
            self.assertFalse(verification["ok"])
            self.assertIn(
                "uncertain encoding detection "
                "(utf-16-be via utf16-heuristic, confidence probable); "
                "add a config rule",
                verification["issues"],
            )
            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    path,
                    old_text="éééé",
                    new_text="éééx",
                    expect_hash=read_before["sha256"],
                )
            self.assertEqual(context.exception.code, "uncertain_encoding")

            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-16-be"\nnewline = "preserve"\n',
                encoding="utf-8",
            )
            configured_read = read_file(path)
            result = replace_in_file(
                path,
                old_text="éééé",
                new_text="éééx",
                expect_hash=configured_read["sha256"],
            )

            self.assertTrue(result["changed"])
            self.assertEqual(path.read_bytes(), "éééx".encode("utf-16-be"))

    def test_utf16_detection_evidence_is_stable_under_seeded_fuzz(self) -> None:
        randomizer = random.Random(31)
        for encoding, expected_even, expected_odd in (
            ("utf-16-le", 0.0, 1.0),
            ("utf-16-be", 1.0, 0.0),
        ):
            for _ in range(64):
                text = "".join(
                    chr(randomizer.randint(0x20, 0x7E))
                    for _ in range(randomizer.randint(2, 80))
                )
                detection = detect_encoding(text.encode(encoding), "auto")

                self.assertEqual(detection.encoding, encoding)
                self.assertEqual(detection.confidence, "probable")
                self.assertTrue(detection.requires_rule)
                self.assertEqual(
                    detection.evidence["method"],
                    "utf16-nul-pattern",
                )
                self.assertEqual(
                    detection.evidence["even_nul_ratio"],
                    expected_even,
                )
                self.assertEqual(
                    detection.evidence["odd_nul_ratio"],
                    expected_odd,
                )

    def test_replace_preserves_utf16_le_with_bom(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "utf16le.txt"
            original = "line1\r\nline2\r\n"
            path.write_bytes(b"\xff\xfe" + original.encode("utf-16-le"))

            read_before = read_file(path)
            result = replace_in_file(
                path,
                old_text="line2\n",
                new_text="changed\n",
                expect_hash=read_before["sha256"],
            )

            updated_raw = path.read_bytes()
            self.assertTrue(result["changed"])
            self.assertTrue(updated_raw.startswith(b"\xff\xfe"))
            self.assertEqual(
                updated_raw[2:].decode("utf-16-le"),
                "line1\r\nchanged\r\n",
            )

    def test_inspect_mixed_newlines(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "mixed.txt"
            path.write_bytes(b"first\r\nsecond\nthird\r\n")

            profile = inspect_file(path)

            self.assertEqual(profile.newline, "mixed")
            self.assertEqual(profile.dominant_newline, "crlf")
            self.assertTrue(profile.mixed_newlines)
            self.assertEqual(profile.newline_counts["crlf"], 2)
            self.assertEqual(profile.newline_counts["lf"], 1)

    def test_replace_normalizes_inserted_text_to_dominant_newline(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "mixed.txt"
            path.write_bytes(b"alpha\r\nbeta\n")

            read_before = read_file(path)
            result = replace_in_file(
                path,
                old_text="beta\n",
                new_text="gamma\n",
                expect_hash=read_before["sha256"],
            )

            self.assertTrue(result["changed"])
            self.assertEqual(path.read_bytes(), b"alpha\r\ngamma\r\n")

    def test_verify_reports_mixed_newlines_when_rule_forces_lf(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "utf-8"',
                        'newline = "lf"',
                    ]
                ),
                encoding="utf-8",
            )
            path = root / "mixed.txt"
            path.write_bytes(b"first\r\nsecond\n")

            result = verify_file(path)

            self.assertFalse(result["ok"])
            self.assertTrue(
                any("mixed" in issue for issue in result["issues"]),
                result["issues"],
            )

    def test_replace_rejects_ambiguous_match_without_occurrence(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("dup\ndup\n", encoding="utf-8")
            read_before = read_file(path)

            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    path,
                    old_text="dup\n",
                    new_text="x\n",
                    expect_hash=read_before["sha256"],
                )

            self.assertEqual(context.exception.code, "ambiguous_match")

    def test_replace_with_occurrence_selects_correct_match(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("dup\ndup\n", encoding="utf-8")
            read_before = read_file(path)

            result = replace_in_file(
                path,
                old_text="dup\n",
                new_text="second\n",
                occurrence=2,
                expect_hash=read_before["sha256"],
            )

            self.assertTrue(result["changed"])
            self.assertEqual(path.read_text(encoding="utf-8"), "dup\nsecond\n")
            self.assertEqual(result["match_count"], 2)

    def test_read_returns_utf8_view_for_gbk(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "legacy.txt"
            path.write_bytes("中文内容\n".encode("gbk"))

            payload = read_file(path)

            self.assertEqual(payload["text"], "中文内容\n")
            self.assertEqual(payload["encoding"], "gbk")

    def test_read_limits_are_line_aligned_and_actionable(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes(b"one\nlonger\nthree\n")

            payload = read_file(path, max_bytes=8, max_tokens=100)

            self.assertEqual(payload["text"], "one\n")
            self.assertTrue(payload["truncated"])
            read_limit = payload["read_limit"]
            self.assertEqual(read_limit["limited_by"], ["max_bytes"])
            self.assertEqual(
                read_limit["returned"],
                {"bytes": 4, "estimated_tokens": 1, "lines": 1},
            )
            self.assertEqual(
                read_limit["total"],
                {"bytes": 17, "estimated_tokens": 5, "lines": 3},
            )
            self.assertEqual(read_limit["next_line"], 2)

            focused = read_file(
                path,
                line_start=2,
                line_end=3,
                max_bytes=7,
                max_tokens=100,
            )
            self.assertEqual(focused["text"], "longer\n")
            self.assertEqual(focused["lines"], [{"number": 2, "text": "longer\n"}])
            self.assertEqual(focused["read_limit"]["next_line"], 3)
            self.assertEqual(focused["sha256"], payload["sha256"])

    def test_read_limit_never_returns_a_partial_oversized_line(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("oversized\nnext\n", encoding="utf-8")

            payload = read_file(
                path,
                line_start=1,
                line_end=2,
                max_bytes=5,
                max_tokens=100,
            )

            self.assertEqual(payload["text"], "")
            self.assertEqual(payload["lines"], [])
            self.assertEqual(payload["read_limit"]["returned"]["lines"], 0)
            self.assertEqual(payload["read_limit"]["next_line"], 1)

    def test_read_find_returns_exact_multiline_context_and_raw_revision(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            raw = "zero\r\none\u2028needle\rthree\nlast".encode()
            path.write_bytes(raw)

            payload = read_file(
                path,
                find_literal="needle\rthree\n",
                context_lines=1,
            )

            self.assertEqual(payload["sha256"], hashlib.sha256(raw).hexdigest())
            self.assertEqual(payload["matches"], 1)
            self.assertEqual(
                payload["selected"],
                {
                    "occurrence": 1,
                    "line": 2,
                    "column": 5,
                    "end_line": 3,
                    "end_column": 6,
                },
            )
            self.assertEqual(
                payload["lines"],
                [
                    {"number": 1, "text": "zero\r\n"},
                    {"number": 2, "text": "one\u2028needle\r"},
                    {"number": 3, "text": "three\n"},
                    {"number": 4, "text": "last"},
                ],
            )
            self.assertEqual(
                payload["context"],
                {"requested": 1, "before": 1, "after": 1},
            )

    def test_read_find_reports_bounded_matches_and_selects_nonoverlapping_occurrence(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            path.write_bytes(b"dup dup\nthird dup\n")
            revision = str(read_file(path)["sha256"])

            with mock.patch(
                "uni_edit.core.split_text_lines",
                side_effect=AssertionError("ambiguous search must not split all lines"),
            ):
                with self.assertRaises(UniEditError) as ambiguous:
                    read_file(path, find_literal="dup")
            self.assertEqual(ambiguous.exception.code, "ambiguous_match")
            self.assertEqual(ambiguous.exception.details["revision"], revision)
            self.assertEqual(ambiguous.exception.details["matches"], 3)
            self.assertEqual(len(ambiguous.exception.details["locations"]), 3)

            with mock.patch(
                "uni_edit.core.split_text_lines",
                side_effect=AssertionError("selected search must not split all lines"),
            ):
                selected = read_file(
                    path,
                    find_literal="dup",
                    occurrence=3,
                    context_lines=0,
                )
            self.assertEqual(selected["matches"], 3)
            self.assertEqual(selected["selected"]["line"], 2)
            self.assertEqual(selected["selected"]["column"], 7)
            self.assertEqual(
                selected["lines"],
                [{"number": 2, "text": "third dup\n"}],
            )

            nonoverlapping = read_file(
                path,
                find_literal="dup dup",
                context_lines=0,
            )
            self.assertEqual(nonoverlapping["matches"], 1)

            overlap_policy_path = Path(temp_dir) / "overlap.txt"
            overlap_policy_path.write_bytes(b"aaa\n")
            overlap_policy = read_file(
                overlap_policy_path,
                find_literal="aa",
                context_lines=0,
            )
            self.assertEqual(overlap_policy["matches"], 1)

            many_path = Path(temp_dir) / "many.txt"
            many_path.write_bytes(b"dup\r\n" * 12)
            with self.assertRaises(UniEditError) as many:
                read_file(many_path, find_literal="dup")
            self.assertEqual(many.exception.details["matches"], 12)
            self.assertEqual(len(many.exception.details["locations"]), 8)
            self.assertTrue(many.exception.details["locations_truncated"])
            self.assertEqual(
                many.exception.details["locations"][-1],
                {"occurrence": 8, "line": 8, "column": 1},
            )

    def test_read_find_materializes_only_bounded_selected_window(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "many-lines.txt"
            path.write_text(
                ("x\n" * 20_000) + "anchor\n" + ("y\n" * 20_000),
                encoding="utf-8",
            )

            with (
                mock.patch(
                    "uni_edit.core.split_text_lines",
                    side_effect=AssertionError("search must not split the full file"),
                ),
                mock.patch(
                    "uni_edit.core.utf8_span_counts",
                    side_effect=(
                        lambda text, *, start, end: (
                            len(text[start:end].encode("utf-8")),
                            end - start,
                        )
                    ),
                ) as span_counts,
            ):
                payload = read_file(
                    path,
                    find_literal="anchor",
                    context_lines=50,
                )

            self.assertEqual(payload["selected"]["line"], 20_001)
            self.assertEqual(len(payload["lines"]), 101)
            self.assertEqual(payload["lines"][0]["number"], 19_951)
            self.assertEqual(payload["lines"][-1]["number"], 20_051)
            self.assertEqual(span_counts.call_count, 101)

    def test_read_find_zero_and_occurrence_errors_keep_revision(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            path.write_text("one\ntwo\n", encoding="utf-8")
            revision = str(read_file(path)["sha256"])

            with self.assertRaises(UniEditError) as missing:
                read_file(path, find_literal="absent")
            self.assertEqual(missing.exception.code, "target_not_found")
            self.assertEqual(
                missing.exception.details,
                {"revision": revision, "matches": 0},
            )

            with self.assertRaises(UniEditError) as out_of_range:
                read_file(path, find_literal="one", occurrence=2)
            self.assertEqual(out_of_range.exception.code, "occurrence_out_of_range")
            self.assertEqual(out_of_range.exception.details["revision"], revision)
            self.assertEqual(out_of_range.exception.details["matches"], 1)

    def test_read_find_budget_preserves_complete_match_or_fails_explicitly(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            path.write_bytes(b"very long before\nanchor\nvery long after\n")

            clipped = read_file(
                path,
                find_literal="anchor",
                context_lines=1,
                max_bytes=7,
                max_tokens=100,
            )
            self.assertEqual(
                clipped["lines"],
                [{"number": 2, "text": "anchor\n"}],
            )
            self.assertTrue(clipped["truncated"])
            self.assertEqual(
                clipped["context"],
                {"requested": 1, "before": 0, "after": 0},
            )
            self.assertEqual(clipped["read_limit"]["limited_by"], ["max_bytes"])

            with self.assertRaises(UniEditError) as oversized:
                read_file(
                    path,
                    find_literal="anchor",
                    context_lines=1,
                    max_bytes=6,
                    max_tokens=100,
                )
            self.assertEqual(oversized.exception.code, "read_budget_exceeded")
            self.assertEqual(
                oversized.exception.details["required"],
                {"bytes": 7, "estimated_tokens": 2, "lines": 1},
            )
            self.assertEqual(oversized.exception.details["limited_by"], ["max_bytes"])

            token_clipped = read_file(
                path,
                find_literal="anchor",
                context_lines=1,
                max_bytes=100,
                max_tokens=5,
            )
            self.assertEqual(
                token_clipped["lines"],
                [{"number": 2, "text": "anchor\n"}],
            )
            self.assertEqual(
                token_clipped["context"],
                {"requested": 1, "before": 0, "after": 0},
            )
            self.assertTrue(token_clipped["truncated"])
            self.assertEqual(
                token_clipped["read_limit"]["limited_by"],
                ["max_tokens"],
            )

            with self.assertRaises(UniEditError) as token_oversized:
                read_file(
                    path,
                    find_literal="anchor",
                    context_lines=1,
                    max_bytes=100,
                    max_tokens=1,
                )
            self.assertEqual(token_oversized.exception.code, "read_budget_exceeded")
            self.assertEqual(
                token_oversized.exception.details["required"],
                {"bytes": 7, "estimated_tokens": 2, "lines": 1},
            )
            self.assertEqual(
                token_oversized.exception.details["limited_by"],
                ["max_tokens"],
            )

    def test_read_find_validates_selection_arguments_before_reading(self) -> None:
        path = Path("/path/that/does/not/exist")
        cases = [
            {"context_lines": 1},
            {"occurrence": 1},
            {"find_literal": "", "context_lines": 0},
            {"find_literal": "x\x00y"},
            {"find_literal": ("é" * 8192) + "x"},
            {"find_literal": "x", "context_lines": -1},
            {"find_literal": "x", "context_lines": 51},
            {"find_literal": "x", "occurrence": 0},
            {"find_literal": "\ud800"},
            {
                "find_literal": "x",
                "line_start": 1,
                "line_end": 1,
            },
        ]
        for arguments in cases:
            with self.subTest(arguments=arguments):
                with self.assertRaises(UniEditError) as invalid:
                    read_file(path, **arguments)
                self.assertEqual(invalid.exception.code, "invalid_arguments")

    def test_read_find_accepts_exact_16k_utf8_literal(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "boundary.txt"
            literal = "é" * 8192
            path.write_text(literal, encoding="utf-8")

            payload = read_file(
                path,
                find_literal=literal,
                context_lines=0,
            )

            self.assertEqual(payload["matches"], 1)
            self.assertEqual(
                payload["selected"],
                {
                    "occurrence": 1,
                    "line": 1,
                    "column": 1,
                    "end_line": 1,
                    "end_column": 8192,
                },
            )
            self.assertEqual(payload["lines"], [{"number": 1, "text": literal}])

    def test_read_find_uses_utf16_bom_decoded_view_with_raw_revision(self) -> None:
        cases = (
            ("utf-16-le", b"\xff\xfe"),
            ("utf-16-be", b"\xfe\xff"),
        )
        with tempfile.TemporaryDirectory() as temp_dir:
            for encoding, bom in cases:
                with self.subTest(encoding=encoding):
                    path = Path(temp_dir) / f"{encoding}.txt"
                    raw = bom + "head\r\n锚点\r\ntail".encode(encoding)
                    path.write_bytes(raw)

                    payload = read_file(
                        path,
                        find_literal="锚点",
                        context_lines=0,
                    )

                    self.assertEqual(payload["encoding"], encoding)
                    self.assertEqual(payload["bom"], encoding)
                    self.assertEqual(
                        payload["sha256"],
                        hashlib.sha256(raw).hexdigest(),
                    )
                    self.assertEqual(
                        payload["selected"],
                        {
                            "occurrence": 1,
                            "line": 2,
                            "column": 1,
                            "end_line": 2,
                            "end_column": 2,
                        },
                    )
                    self.assertEqual(
                        payload["lines"],
                        [{"number": 2, "text": "锚点\r\n"}],
                    )

    def test_read_find_uses_decoded_gbk_view_with_raw_byte_revision(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "legacy.txt"
            raw = "前\r\n锚点\r后".encode("gbk")
            path.write_bytes(raw)

            payload = read_file(
                path,
                find_literal="锚点",
                context_lines=0,
            )

            self.assertEqual(payload["encoding"], "gbk")
            self.assertEqual(payload["sha256"], hashlib.sha256(raw).hexdigest())
            self.assertEqual(
                payload["lines"],
                [{"number": 2, "text": "锚点\r"}],
            )

    def test_replace_no_change_when_text_identical(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            original = b"same\n"
            path.write_bytes(original)
            read_before = read_file(path)

            result = replace_in_file(
                path,
                old_text="same\n",
                new_text="same\n",
                expect_hash=read_before["sha256"],
            )

            self.assertFalse(result["changed"])
            self.assertEqual(path.read_bytes(), original)
            self.assertEqual(result["before_sha256"], result["after_sha256"])

    def test_apply_spec_rejects_empty_edits(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            spec_path = root / "edit.json"
            path.write_text("alpha\n", encoding="utf-8")
            spec_path.write_text(
                json.dumps({"file": str(path), "edits": []}),
                encoding="utf-8",
            )

            with self.assertRaises(UniEditError) as context:
                apply_spec(spec_path)

            self.assertEqual(context.exception.code, "invalid_spec")

    def test_replace_span_mismatch_raises(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            spec_path = root / "edit.json"
            path.write_text("alpha\n", encoding="utf-8")
            read_before = read_file(path)
            spec_path.write_text(
                json.dumps(
                    {
                        "file": str(path),
                        "expect_hash": read_before["sha256"],
                        "edits": [
                            {
                                "type": "replace_span",
                                "start": 0,
                                "end": 5,
                                "old": "wrong",
                                "new": "beta",
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )

            with self.assertRaises(UniEditError) as context:
                apply_spec(spec_path)

            self.assertEqual(context.exception.code, "span_mismatch")

    def test_config_rejects_unknown_keys_at_every_level(self) -> None:
        configs = {
            "top level": "defualts = {}\n",
            "defaults": "[defaults]\nnewine = \"lf\"\n",
            "rule": "[[rules]]\nglob = \"*.txt\"\nencodng = \"utf-8\"\n",
        }
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_text("alpha\n", encoding="utf-8")

            for label, content in configs.items():
                with self.subTest(label=label):
                    config_path = root / f"{label.replace(' ', '-')}.toml"
                    config_path.write_text(content, encoding="utf-8")
                    with self.assertRaises(UniEditError) as context:
                        inspect_file(path, config_path=config_path)
                    self.assertEqual(context.exception.code, "invalid_config")
                    self.assertIn("unknown key", str(context.exception))

    def test_recursive_glob_matches_zero_one_and_many_directories(self) -> None:
        pattern = "legacy/**/*.cpp"
        self.assertTrue(glob_matches("legacy/main.cpp", pattern))
        self.assertTrue(glob_matches("legacy/src/main.cpp", pattern))
        self.assertTrue(glob_matches("legacy/src/generated/main.cpp", pattern))
        self.assertFalse(glob_matches("other/main.cpp", pattern))
        self.assertFalse(glob_matches("legacy/main.h", pattern))
        self.assertTrue(glob_matches("tests/unit/deep/test_cli.py", "tests/**"))

    def test_apply_spec_rejects_unknown_fields_and_conflicting_aliases(self) -> None:
        variants = [
            {
                "file": "missing.txt",
                "edits": [{"old": "alpha", "new": "beta"}],
                "unknown": True,
            },
            {
                "file": "missing.txt",
                "edits": [{"old": "alpha", "new": "beta", "unknown": True}],
            },
            {
                "file": "missing.txt",
                "edits": [
                    {
                        "old": "alpha",
                        "target": "alpha",
                        "new": "beta",
                    }
                ],
            },
        ]

        for spec in variants:
            with self.subTest(spec=spec):
                with self.assertRaises(UniEditError) as context:
                    apply_spec_text(json.dumps(spec))
                self.assertEqual(context.exception.code, "invalid_spec")

    def test_apply_spec_version_one_and_legacy_specs_are_supported(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)

            for label, version in (("legacy", None), ("versioned", 1)):
                with self.subTest(label=label):
                    path = root / f"{label}.txt"
                    path.write_text("alpha\n", encoding="utf-8")
                    read_before = read_file(path)
                    spec = {
                        "file": str(path),
                        "expect_hash": read_before["sha256"],
                        "edits": [{"old": "alpha", "new": "beta"}],
                    }
                    if version is not None:
                        spec["version"] = version
                    apply_spec_text(json.dumps(spec))
                    self.assertEqual(path.read_text(encoding="utf-8"), "beta\n")

            invalid_path = root / "invalid.txt"
            invalid_path.write_text("alpha\n", encoding="utf-8")
            invalid_spec = {
                "version": 2,
                "file": str(invalid_path),
                "edits": [{"old": "alpha", "new": "beta"}],
            }
            with self.assertRaises(UniEditError) as context:
                apply_spec_text(json.dumps(invalid_spec))
            self.assertEqual(context.exception.code, "invalid_spec")
            self.assertEqual(invalid_path.read_text(encoding="utf-8"), "alpha\n")

    def test_batch_apply_previews_then_commits_mixed_profiles(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "utf-8"',
                        'newline = "preserve"',
                        "managed = true",
                        "",
                        "[[rules]]",
                        'glob = "legacy.txt"',
                        'encoding = "gbk"',
                        'newline = "require-crlf"',
                        "",
                        "[[rules]]",
                        'glob = "utf16.txt"',
                        'encoding = "utf-16-le"',
                        'newline = "require-crlf"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            utf8 = root / "utf8.txt"
            legacy = root / "legacy.txt"
            utf16 = root / "utf16.txt"
            utf8.write_bytes(b"before\n")
            legacy.write_bytes("修改前\r\n".encode("gbk"))
            utf16.write_bytes(b"\xff\xfe" + "before\r\n".encode("utf-16-le"))
            utf8.chmod(0o640)
            original_utf8_mode = utf8.stat().st_mode & 0o777
            originals = {path: path.read_bytes() for path in (utf8, legacy, utf16)}
            spec = {
                "version": 2,
                "files": [
                    {
                        "file": "utf8.txt",
                        "expect_hash": read_file(utf8)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    },
                    {
                        "file": "legacy.txt",
                        "expect_hash": read_file(legacy)["sha256"],
                        "edits": [{"old": "修改前", "new": "修改后"}],
                    },
                    {
                        "file": "utf16.txt",
                        "expect_hash": read_file(utf16)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    },
                ],
            }

            preview = apply_spec_text(
                json.dumps(spec),
                base_dir=root,
                dry_run=True,
            )

            self.assertTrue(preview["ok"])
            self.assertEqual(preview["status"], "preflighted")
            self.assertTrue(preview["preview"])
            self.assertEqual(preview["atomic_visibility"], "per_file_only")
            self.assertEqual(preview["changed_count"], 3)
            self.assertTrue(all(item["diff"] for item in preview["files"]))
            self.assertEqual(
                {path: path.read_bytes() for path in originals},
                originals,
            )

            result = apply_spec_text(
                json.dumps(spec),
                base_dir=root,
                auto_verify=True,
            )

            self.assertTrue(result["ok"])
            self.assertEqual(result["status"], "committed")
            self.assertEqual(result["atomic_visibility"], "per_file_only")
            self.assertEqual(
                [item["status"] for item in result["files"]],
                ["committed", "committed", "committed"],
            )
            self.assertTrue(result["verified"]["ok"])
            self.assertEqual(utf8.read_bytes(), b"after\n")
            self.assertEqual(legacy.read_bytes(), "修改后\r\n".encode("gbk"))
            self.assertEqual(
                utf16.read_bytes(),
                b"\xff\xfe" + "after\r\n".encode("utf-16-le"),
            )
            self.assertEqual(utf8.stat().st_mode & 0o777, original_utf8_mode)
            self.assertEqual(list(root.glob(".*.tmp")), [])

    def test_batch_apply_preflight_failures_leave_every_target_unchanged(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            first = root / "first.txt"
            second = root / "second.txt"
            first.write_bytes(b"first before\n")
            second.write_bytes(b"second before\n")
            originals = {first: first.read_bytes(), second: second.read_bytes()}
            base_spec = {
                "version": 2,
                "files": [
                    {
                        "file": "first.txt",
                        "expect_hash": read_file(first)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    },
                    {
                        "file": "second.txt",
                        "expect_hash": read_file(second)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    },
                ],
            }

            stale_spec = json.loads(json.dumps(base_spec))
            stale_spec["files"][1]["expect_hash"] = "0" * 64
            with self.assertRaises(UniEditError) as stale_context:
                apply_spec_text(json.dumps(stale_spec), base_dir=root)
            self.assertEqual(stale_context.exception.code, "hash_mismatch")
            self.assertEqual(
                {path: path.read_bytes() for path in originals},
                originals,
            )

            invalid_candidate = json.loads(json.dumps(base_spec))
            invalid_candidate["files"][1]["edits"][0]["new"] = "\x00"
            with self.assertRaises(UniEditError) as candidate_context:
                apply_spec_text(json.dumps(invalid_candidate), base_dir=root)
            self.assertEqual(
                candidate_context.exception.code,
                "candidate_verification_failed",
            )
            self.assertEqual(
                {path: path.read_bytes() for path in originals},
                originals,
            )
            self.assertEqual(list(root.glob(".*.tmp")), [])

    def test_batch_apply_rejects_duplicate_scope_and_metadata_targets(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            parent = Path(temp_dir)
            first_root = parent / "first"
            second_root = parent / "second"
            first_root.mkdir()
            second_root.mkdir()
            config_text = (
                '[defaults]\nencoding = "utf-8"\n'
                'newline = "preserve"\nmanaged = true\n'
            )
            first_config = first_root / ".uni-edit.toml"
            second_config = second_root / ".uni-edit.toml"
            first_config.write_text(config_text, encoding="utf-8")
            second_config.write_text(config_text, encoding="utf-8")
            first = first_root / "first.txt"
            second = second_root / "second.txt"
            first.write_bytes(b"before\n")
            second.write_bytes(b"before\n")

            entry = {
                "file": str(first),
                "expect_hash": read_file(first)["sha256"],
                "edits": [{"old": "before", "new": "after"}],
            }
            duplicate = {"version": 2, "files": [entry, dict(entry)]}
            with self.assertRaises(UniEditError) as duplicate_context:
                apply_spec_text(json.dumps(duplicate))
            self.assertEqual(
                duplicate_context.exception.code,
                "duplicate_batch_target",
            )

            cross_root = {
                "version": 2,
                "files": [
                    entry,
                    {
                        "file": str(second),
                        "expect_hash": read_file(second)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    },
                ],
            }
            with self.assertRaises(UniEditError) as root_context:
                apply_spec_text(json.dumps(cross_root))
            self.assertEqual(root_context.exception.code, "batch_cross_root")

            config_target = {
                "version": 2,
                "files": [
                    {
                        "file": str(first_config),
                        "expect_hash": hashlib.sha256(first_config.read_bytes()).hexdigest(),
                        "edits": [{"old": "[defaults]", "new": "[default]"}],
                    }
                ],
            }
            with self.assertRaises(UniEditError) as config_context:
                apply_spec_text(json.dumps(config_target))
            self.assertEqual(config_context.exception.code, "batch_config_target")

            unmanaged_root = parent / "unconfigured"
            unmanaged_root.mkdir()
            unmanaged = unmanaged_root / "plain.txt"
            unmanaged.write_bytes(b"before\n")
            no_config = {
                "version": 2,
                "files": [
                    {
                        "file": str(unmanaged),
                        "expect_hash": hashlib.sha256(unmanaged.read_bytes()).hexdigest(),
                        "edits": [{"old": "before", "new": "after"}],
                    }
                ],
            }
            with self.assertRaises(UniEditError) as config_required:
                apply_spec_text(json.dumps(no_config))
            self.assertEqual(config_required.exception.code, "batch_config_required")

            alias = first_root / "alias.txt"
            os.link(first, alias)
            hard_link = {"version": 2, "files": [entry]}
            with self.assertRaises(UniEditError) as metadata_context:
                apply_spec_text(json.dumps(hard_link))
            self.assertEqual(metadata_context.exception.code, "unsupported_metadata")
            self.assertEqual(first.read_bytes(), b"before\n")
            self.assertEqual(second.read_bytes(), b"before\n")

    def test_batch_apply_rolls_back_a_caught_mid_commit_failure(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            first = root / "first.txt"
            second = root / "second.txt"
            first.write_bytes(b"first before\n")
            second.write_bytes(b"second before\n")
            originals = {first: first.read_bytes(), second: second.read_bytes()}
            spec = {
                "version": 2,
                "files": [
                    {
                        "file": str(path),
                        "expect_hash": read_file(path)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    }
                    for path in (first, second)
                ],
            }
            real_replace = core_module.replace_staged_batch_file
            commit_calls = 0

            def fail_second_commit(
                staged: Path,
                target: Path,
                *,
                purpose: str,
            ) -> None:
                nonlocal commit_calls
                if purpose == "commit":
                    commit_calls += 1
                    if commit_calls == 2:
                        raise UniEditError(
                            "injected second commit failure",
                            code="batch_commit_failed",
                        )
                real_replace(staged, target, purpose=purpose)

            with mock.patch.object(
                core_module,
                "replace_staged_batch_file",
                side_effect=fail_second_commit,
            ):
                result = apply_spec_text(json.dumps(spec))

            self.assertFalse(result["ok"])
            self.assertEqual(result["status"], "rolled_back")
            self.assertEqual(
                [item["status"] for item in result["files"]],
                ["rolled_back", "not_committed"],
            )
            self.assertEqual(
                {path: path.read_bytes() for path in originals},
                originals,
            )
            self.assertEqual(list(root.glob(".*.tmp")), [])

    def test_batch_rollback_refuses_to_overwrite_an_external_change(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            first = root / "first.txt"
            second = root / "second.txt"
            first.write_bytes(b"first before\n")
            second.write_bytes(b"second before\n")
            spec = {
                "version": 2,
                "files": [
                    {
                        "file": str(path),
                        "expect_hash": read_file(path)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    }
                    for path in (first, second)
                ],
            }
            real_replace = core_module.replace_staged_batch_file
            commit_calls = 0

            def inject_external_change(
                staged: Path,
                target: Path,
                *,
                purpose: str,
            ) -> None:
                nonlocal commit_calls
                if purpose == "commit":
                    commit_calls += 1
                    if commit_calls == 2:
                        first.write_bytes(b"external owner\n")
                        raise UniEditError(
                            "injected second commit failure",
                            code="batch_commit_failed",
                        )
                real_replace(staged, target, purpose=purpose)

            with mock.patch.object(
                core_module,
                "replace_staged_batch_file",
                side_effect=inject_external_change,
            ):
                result = apply_spec_text(json.dumps(spec))

            self.assertFalse(result["ok"])
            self.assertEqual(result["status"], "partial_commit")
            self.assertEqual(result["files"][0]["status"], "rollback_refused")
            self.assertEqual(result["recovery_required"], [str(first.resolve())])
            self.assertEqual(first.read_bytes(), b"external owner\n")
            self.assertEqual(second.read_bytes(), b"second before\n")
            self.assertEqual(list(root.glob(".*.tmp")), [])

    def test_batch_apply_barrier_detects_a_race_before_the_first_commit(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            first = root / "first.txt"
            second = root / "second.txt"
            first.write_bytes(b"first before\n")
            second.write_bytes(b"second before\n")
            originals = {first: first.read_bytes(), second: second.read_bytes()}
            spec = {
                "version": 2,
                "files": [
                    {
                        "file": str(path),
                        "expect_hash": read_file(path)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    }
                    for path in (first, second)
                ],
            }
            real_stage = core_module.stage_batch_temp
            real_replace = core_module.replace_staged_batch_file
            stage_calls = 0

            def race_after_staging(
                path: Path,
                data: bytes,
                expected_stat: os.stat_result | None,
                *,
                purpose: str,
            ) -> Path:
                nonlocal stage_calls
                staged = real_stage(
                    path,
                    data,
                    expected_stat,
                    purpose=purpose,
                )
                stage_calls += 1
                if stage_calls == 4:
                    current = second.stat()
                    os.utime(
                        second,
                        ns=(current.st_atime_ns, current.st_mtime_ns + 2_000_000_000),
                    )
                return staged

            with (
                mock.patch.object(
                    core_module,
                    "stage_batch_temp",
                    side_effect=race_after_staging,
                ),
                mock.patch.object(
                    core_module,
                    "replace_staged_batch_file",
                    wraps=real_replace,
                ) as replace_staged,
            ):
                result = apply_spec_text(json.dumps(spec))

            self.assertFalse(result["ok"])
            self.assertEqual(result["status"], "rolled_back")
            replace_staged.assert_not_called()
            self.assertEqual(
                {path: path.read_bytes() for path in originals},
                originals,
            )
            self.assertEqual(list(root.glob(".*.tmp")), [])

    def test_batch_apply_preserves_an_external_change_to_an_uncommitted_target(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            first = root / "first.txt"
            second = root / "second.txt"
            first.write_bytes(b"first before\n")
            second.write_bytes(b"second before\n")
            spec = {
                "version": 2,
                "files": [
                    {
                        "file": str(path),
                        "expect_hash": read_file(path)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    }
                    for path in (first, second)
                ],
            }
            real_replace = core_module.replace_staged_batch_file
            commit_calls = 0

            def change_uncommitted_target(
                staged: Path,
                target: Path,
                *,
                purpose: str,
            ) -> None:
                nonlocal commit_calls
                if purpose == "commit":
                    commit_calls += 1
                    if commit_calls == 2:
                        second.write_bytes(b"external second\n")
                        raise UniEditError(
                            "injected pre-replace failure",
                            code="batch_commit_failed",
                        )
                real_replace(staged, target, purpose=purpose)

            with mock.patch.object(
                core_module,
                "replace_staged_batch_file",
                side_effect=change_uncommitted_target,
            ):
                result = apply_spec_text(json.dumps(spec))

            self.assertFalse(result["ok"])
            self.assertEqual(result["status"], "rolled_back")
            self.assertEqual(first.read_bytes(), b"first before\n")
            self.assertEqual(second.read_bytes(), b"external second\n")
            self.assertEqual(result["files"][1]["status"], "not_committed")
            self.assertEqual(
                result["files"][1]["after_sha256"],
                hashlib.sha256(b"external second\n").hexdigest(),
            )
            self.assertNotIn("recovery_required", result)
            self.assertEqual(list(root.glob(".*.tmp")), [])

    def test_batch_post_write_verification_failure_rolls_back(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            first = root / "first.txt"
            second = root / "second.txt"
            first.write_bytes(b"first before\n")
            second.write_bytes(b"second before\n")
            spec = {
                "version": 2,
                "files": [
                    {
                        "file": str(path),
                        "expect_hash": read_file(path)["sha256"],
                        "edits": [{"old": "before", "new": "after"}],
                    }
                    for path in (first, second)
                ],
            }
            real_verify = core_module.verify_file
            verify_calls = 0

            def fail_second_verify(
                path: Path,
                config_path: Path | None = None,
            ) -> dict[str, object]:
                nonlocal verify_calls
                verify_calls += 1
                if verify_calls == 2:
                    return {"ok": False, "issues": ["injected verification failure"]}
                return real_verify(path, config_path=config_path)

            with mock.patch.object(
                core_module,
                "verify_file",
                side_effect=fail_second_verify,
            ):
                result = apply_spec_text(json.dumps(spec), auto_verify=True)

            self.assertFalse(result["ok"])
            self.assertEqual(result["status"], "rolled_back")
            self.assertEqual(result["error"], "batch_verification_failed")
            self.assertEqual(first.read_bytes(), b"first before\n")
            self.assertEqual(second.read_bytes(), b"second before\n")
            self.assertEqual(
                [item["status"] for item in result["files"]],
                ["rolled_back", "rolled_back"],
            )
            self.assertEqual(list(root.glob(".*.tmp")), [])

    def test_batch_failure_result_exits_nonzero(self) -> None:
        self.assertEqual(
            write_result_exit_code(
                {"ok": False, "batch": True, "status": "rolled_back"}
            ),
            1,
        )
        self.assertEqual(
            write_result_exit_code(
                {"ok": False, "batch": True, "status": "partial_commit"}
            ),
            1,
        )
        self.assertEqual(
            write_result_exit_code(
                {"ok": True, "batch": True, "status": "committed"}
            ),
            0,
        )

    def test_path_policy_is_byte_independent_and_supports_exclusions(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "auto"',
                        'newline = "preserve"',
                        "managed = true",
                        "",
                        "[[rules]]",
                        'glob = "generated/**"',
                        "managed = false",
                    ]
                ),
                encoding="utf-8",
            )
            corrupt = root / "corrupt.txt"
            corrupt.write_bytes(b"\x80")

            corrupt_policy = path_policy(corrupt)
            missing_policy = path_policy(root / "future.txt")
            excluded_policy = path_policy(root / "generated" / "future.bin")

            self.assertEqual(corrupt_policy["state"], "managed")
            self.assertTrue(corrupt_policy["exists"])
            self.assertEqual(missing_policy["state"], "managed")
            self.assertFalse(missing_policy["exists"])
            self.assertEqual(excluded_policy["state"], "unmanaged")
            self.assertEqual(excluded_policy["matched_rule"], "generated/**")

    def test_explicit_config_confines_target_and_symlink_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            workspace = Path(temp_dir)
            root = workspace / "project"
            root.mkdir()
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            outside = workspace / "outside.txt"
            outside.write_text("alpha\n", encoding="utf-8")

            with self.assertRaises(UniEditError) as context:
                inspect_file(outside, config_path=config_path)
            self.assertEqual(context.exception.code, "path_outside_root")

            symlink = root / "escape.txt"
            try:
                symlink.symlink_to(outside)
            except OSError:
                self.skipTest("symlinks are unavailable")
            with self.assertRaises(UniEditError) as context:
                read_file(symlink, config_path=config_path)
            self.assertEqual(context.exception.code, "path_outside_root")

            policy = path_policy(outside, config_path=config_path)
            self.assertEqual(policy["state"], "policy_error")
            self.assertEqual(policy["error"], "path_outside_root")

    def test_managed_hash_requirement_cannot_be_disabled(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "auto"',
                        'newline = "preserve"',
                        "managed = true",
                        "",
                        "[[rules]]",
                        'glob = "scratch/**"',
                        "managed = false",
                    ]
                ),
                encoding="utf-8",
            )
            managed = root / "managed.txt"
            managed.write_text("alpha\n", encoding="utf-8")

            with self.assertRaises(UniEditError) as context:
                replace_in_file(
                    managed,
                    old_text="alpha",
                    new_text="beta",
                    require_hash=False,
                )
            self.assertEqual(context.exception.code, "hash_required")
            self.assertIn("cannot be disabled", str(context.exception))
            self.assertEqual(managed.read_text(encoding="utf-8"), "alpha\n")

            scratch_dir = root / "scratch"
            scratch_dir.mkdir()
            unmanaged = scratch_dir / "note.txt"
            unmanaged.write_text("alpha\n", encoding="utf-8")
            replace_in_file(
                unmanaged,
                old_text="alpha",
                new_text="beta",
                require_hash=False,
            )
            self.assertEqual(unmanaged.read_text(encoding="utf-8"), "beta\n")

    def test_create_file_uses_explicit_gbk_crlf_rule_and_verifies(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        'encoding = "utf-8"',
                        'newline = "lf"',
                        "managed = true",
                        "",
                        "[[rules]]",
                        'glob = "legacy/**"',
                        'encoding = "gbk"',
                        'newline = "crlf"',
                        "",
                    ]
                ),
                encoding="utf-8",
            )
            legacy = root / "legacy"
            legacy.mkdir()
            target = legacy / "created.txt"

            result = create_file(target, "第一行\n第二行\n", auto_verify=True)

            self.assertTrue(result["created"])
            self.assertEqual(target.read_bytes(), "第一行\r\n第二行\r\n".encode("gbk"))
            self.assertEqual(result["profile"]["encoding"], "gbk")
            self.assertEqual(result["profile"]["newline"], "crlf")
            self.assertEqual(result["verified"], {"ok": True, "issues": []})

    def test_create_file_writes_configured_utf8_bom(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8-sig"\nnewline = "lf"\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "created.txt"

            result = create_file(target, "héllo\n", auto_verify=True)

            self.assertEqual(target.read_bytes(), b"\xef\xbb\xbfh\xc3\xa9llo\n")
            self.assertEqual(result["profile"]["encoding"], "utf-8")
            self.assertEqual(result["profile"]["bom"], "utf-8")
            self.assertEqual(result["verified"], {"ok": True, "issues": []})

            duplicate = root / "duplicate-bom.txt"
            with self.assertRaises(UniEditError) as context:
                create_file(duplicate, "\ufeffhéllo\n", auto_verify=True)
            self.assertEqual(context.exception.code, "input_bom_not_allowed")
            self.assertFalse(duplicate.exists())

    def test_create_file_preserves_mixed_newlines_and_trailing_state(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "created.txt"
            content = "first\r\nsecond\rthird\nno-trailing-newline"

            result = create_file(target, content, auto_verify=True)

            self.assertEqual(target.read_bytes(), content.encode("utf-8"))
            self.assertEqual(result["profile"]["newline"], "mixed")
            self.assertEqual(result["profile"]["trailing_newline"], "none")
            self.assertEqual(result["verified"], {"ok": True, "issues": []})

    def test_create_file_rejects_existing_path_and_dangling_symlink(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            existing = root / "existing.txt"
            existing.write_bytes(b"keep\n")

            with self.assertRaises(UniEditError) as context:
                create_file(existing, "replace\n")
            self.assertEqual(context.exception.code, "path_exists")
            self.assertEqual(existing.read_bytes(), b"keep\n")

            directory = root / "existing-directory"
            directory.mkdir()
            with self.assertRaises(UniEditError) as context:
                create_file(directory, "replace\n")
            self.assertEqual(context.exception.code, "path_exists")
            self.assertTrue(directory.is_dir())

            dangling = root / "dangling.txt"
            try:
                dangling.symlink_to(root / "missing-target.txt")
            except OSError:
                self.skipTest("symlinks are unavailable")
            with self.assertRaises(UniEditError) as context:
                create_file(dangling, "replace\n")
            self.assertEqual(context.exception.code, "path_exists")
            self.assertTrue(dangling.is_symlink())
            self.assertFalse((root / "missing-target.txt").exists())

    def test_create_file_loses_race_without_overwriting_competitor(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "created.txt"
            real_open = core_module.os.open

            def race_open(
                path: str | bytes | os.PathLike[str] | os.PathLike[bytes],
                flags: int,
                mode: int = 0o777,
            ) -> int:
                target.write_bytes(b"competitor\n")
                return real_open(path, flags, mode)

            with mock.patch.object(core_module.os, "open", side_effect=race_open):
                with self.assertRaises(UniEditError) as context:
                    create_file(target, "ours\n")

            self.assertEqual(context.exception.code, "path_exists")
            self.assertEqual(target.read_bytes(), b"competitor\n")

    def test_create_file_rejects_invalid_candidate_without_artifact(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            ambiguous = root / "ambiguous.txt"
            unsafe = root / "unsafe.txt"

            with self.assertRaises(UniEditError) as context:
                create_file(ambiguous, "héllo\n", encoding="utf-8")
            self.assertEqual(context.exception.code, "ambiguous_encoding")
            self.assertFalse(ambiguous.exists())

            with self.assertRaises(UniEditError) as context:
                create_file(unsafe, "before\x00after\n")
            self.assertEqual(context.exception.code, "unsafe_content")
            self.assertFalse(unsafe.exists())

            invalid_encoding = root / "invalid-encoding.txt"
            with self.assertRaises(UniEditError) as context:
                create_file(invalid_encoding, "hello\n", encoding="")
            self.assertEqual(context.exception.code, "unsupported_encoding")
            self.assertFalse(invalid_encoding.exists())

    def test_create_file_rejects_policy_conflict_and_missing_parent(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "gbk"\nnewline = "crlf"\nmanaged = true\n',
                encoding="utf-8",
            )
            conflict = root / "conflict.txt"

            with self.assertRaises(UniEditError) as context:
                create_file(conflict, "hello\n", encoding="utf-8")
            self.assertEqual(context.exception.code, "policy_conflict")
            self.assertFalse(conflict.exists())

            with self.assertRaises(UniEditError) as context:
                create_file(
                    root / "missing" / "created.txt",
                    "hello\n",
                    config_path=root / ".uni-edit.toml",
                )
            self.assertEqual(context.exception.code, "parent_not_found")

    def test_create_file_removes_unchanged_file_after_post_verify_failure(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "created.txt"

            def fail_verification(
                result: dict[str, object],
                file_path: Path,
                config_path: Path | None = None,
            ) -> dict[str, object]:
                result["verified"] = {"ok": False, "issues": ["injected failure"]}
                return result

            with mock.patch.object(
                core_module,
                "enrich_write_result",
                side_effect=fail_verification,
            ):
                with self.assertRaises(UniEditError) as context:
                    create_file(target, "hello\n", auto_verify=True)

            self.assertEqual(context.exception.code, "post_write_verification_failed")
            self.assertFalse(target.exists())

    def test_create_file_preserves_external_change_after_post_verify_failure(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "created.txt"

            def replace_before_failure(
                result: dict[str, object],
                file_path: Path,
                config_path: Path | None = None,
            ) -> dict[str, object]:
                file_path.write_bytes(b"external\n")
                result["verified"] = {"ok": False, "issues": ["injected failure"]}
                return result

            with mock.patch.object(
                core_module,
                "enrich_write_result",
                side_effect=replace_before_failure,
            ):
                with self.assertRaises(UniEditError) as context:
                    create_file(target, "ours\n", auto_verify=True)

            self.assertEqual(context.exception.code, "create_recovery_required")
            self.assertEqual(target.read_bytes(), b"external\n")

    def test_create_file_preserves_symlink_replacement_after_verify_failure(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "created.txt"
            moved = root / "moved.txt"

            def replace_with_symlink(
                result: dict[str, object],
                file_path: Path,
                config_path: Path | None = None,
            ) -> dict[str, object]:
                file_path.rename(moved)
                try:
                    file_path.symlink_to(moved)
                except OSError:
                    self.skipTest("symlinks are unavailable")
                result["verified"] = {"ok": False, "issues": ["injected failure"]}
                return result

            with mock.patch.object(
                core_module,
                "enrich_write_result",
                side_effect=replace_with_symlink,
            ):
                with self.assertRaises(UniEditError) as context:
                    create_file(target, "ours\n", auto_verify=True)

            self.assertEqual(context.exception.code, "create_recovery_required")
            self.assertTrue(target.is_symlink())
            self.assertEqual(moved.read_bytes(), b"ours\n")

    def test_create_file_handles_close_failure_with_conditional_cleanup(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "created.txt"
            real_close = core_module.os.close

            def close_then_fail(fd: int) -> None:
                real_close(fd)
                raise OSError(errno.EIO, "injected close failure")

            with mock.patch.object(core_module.os, "close", side_effect=close_then_fail):
                with self.assertRaises(UniEditError) as context:
                    create_file(target, "ours\n")

            self.assertEqual(context.exception.code, "write_failed")
            self.assertFalse(target.exists())

    def test_create_file_handles_fsync_failure_with_conditional_cleanup(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "created.txt"

            with mock.patch.object(
                core_module.os,
                "fsync",
                side_effect=OSError(errno.EIO, "injected fsync failure"),
            ):
                with self.assertRaises(UniEditError) as context:
                    create_file(target, "ours\n")

            self.assertEqual(context.exception.code, "write_failed")
            self.assertFalse(target.exists())

    def test_create_file_reports_recovery_when_write_cleanup_is_refused(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "created.txt"

            with (
                mock.patch.object(
                    core_module.os,
                    "fsync",
                    side_effect=OSError(errno.EIO, "injected fsync failure"),
                ),
                mock.patch.object(
                    core_module,
                    "remove_created_file_if_unchanged",
                    return_value=False,
                ),
            ):
                with self.assertRaises(UniEditError) as context:
                    create_file(target, "ours\n")

            self.assertEqual(context.exception.code, "create_recovery_required")
            self.assertEqual(target.read_bytes(), b"ours\n")

    def test_patch_file_preserves_configured_gbk_and_crlf(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                (
                    '[defaults]\nencoding = "gbk"\n'
                    'newline = "require-crlf"\nmanaged = true\n'
                ),
                encoding="utf-8",
            )
            target = root / "legacy.txt"
            target.write_bytes("第一行\r\n修改前\r\n最后一行\r\n".encode("gbk"))
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "--- a/ignored.txt\n"
                "+++ b/ignored.txt\n"
                "@@ -2 +2 @@\n"
                "-修改前\n"
                "+修改后\n"
            )

            result = patch_file(
                target,
                patch_text,
                expect_hash=revision,
                auto_verify=True,
            )

            self.assertTrue(result["changed"])
            self.assertEqual(result["hunk_count"], 1)
            self.assertNotIn("match_count", result)
            self.assertNotIn("matched_text", result)
            self.assertTrue(result["verified"]["ok"])
            self.assertEqual(
                target.read_bytes(),
                "第一行\r\n修改后\r\n最后一行\r\n".encode("gbk"),
            )

    def test_patch_file_preserves_utf16_bom(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                (
                    '[defaults]\nencoding = "utf-16-le"\n'
                    'newline = "require-crlf"\nmanaged = true\n'
                ),
                encoding="utf-8",
            )
            target = root / "utf16.txt"
            target.write_bytes(
                b"\xff\xfe" + "first\r\nbefore\r\nlast\r\n".encode("utf-16-le")
            )
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "--- old-label\n"
                "+++ new-label\n"
                "@@ -2 +2 @@\n"
                "-before\n"
                "+after\n"
            )

            result = patch_file(
                target,
                patch_text,
                expect_hash=revision,
                auto_verify=True,
            )

            self.assertTrue(result["verified"]["ok"])
            self.assertEqual(
                target.read_bytes(),
                b"\xff\xfe" + "first\r\nafter\r\nlast\r\n".encode("utf-16-le"),
            )

    def test_patch_file_preserves_untouched_mixed_newlines(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                (
                    '[defaults]\nencoding = "utf-8"\n'
                    'newline = "preserve"\nmanaged = true\n'
                ),
                encoding="utf-8",
            )
            target = root / "mixed.txt"
            target.write_bytes(b"alpha\r\nbeta\ngamma\r")
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "--- a/mixed.txt\n"
                "+++ b/mixed.txt\n"
                "@@ -2 +2 @@\n"
                "-beta\n"
                "+BETA\n"
            )

            result = patch_file(
                target,
                patch_text,
                expect_hash=revision,
                auto_verify=True,
            )

            self.assertTrue(result["verified"]["ok"])
            self.assertEqual(target.read_bytes(), b"alpha\r\nBETA\r\ngamma\r")

    def test_patch_file_applies_explicit_whole_file_newline_migration(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                (
                    '[defaults]\nencoding = "utf-8"\n'
                    'newline = "migrate-lf"\nmanaged = true\n'
                ),
                encoding="utf-8",
            )
            target = root / "migrate.txt"
            target.write_bytes(b"alpha\r\nbefore\r\nlast\r\n")
            revision = str(read_file(target)["sha256"])

            result = patch_file(
                target,
                "@@ -2 +2 @@\n-before\n+after\n",
                expect_hash=revision,
                auto_verify=True,
            )

            self.assertTrue(result["verified"]["ok"])
            self.assertEqual(target.read_bytes(), b"alpha\nafter\nlast\n")

    def test_patch_file_hunk_only_preserves_no_final_newline(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "eof.txt"
            target.write_bytes(b"first\nbefore")
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "@@ -2 +2 @@\n"
                "-before\n"
                "\\ No newline at end of file\n"
                "+after\n"
                "\\ No newline at end of file\n"
            )

            result = patch_file(
                target,
                patch_text,
                expect_hash=revision,
                auto_verify=True,
            )

            self.assertTrue(result["verified"]["ok"])
            self.assertEqual(target.read_bytes(), b"first\nafter")

    def test_patch_file_dry_run_previews_without_writing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "preview.txt"
            original = b"first\nbefore\nlast\n"
            target.write_bytes(original)
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "@@ -2 +2 @@\n"
                "-before\n"
                "+after\n"
            )

            with mock.patch("uni_edit.core.write_atomic") as write_atomic:
                result = patch_file(
                    target,
                    patch_text,
                    expect_hash=revision,
                    dry_run=True,
                )
            write_atomic.assert_not_called()

            self.assertTrue(result["ok"])
            self.assertTrue(result["preview"])
            self.assertTrue(result["changed"])
            self.assertEqual(result["before_sha256"], revision)
            self.assertNotEqual(result["after_sha256"], revision)
            self.assertEqual(result["hunk_count"], 1)
            self.assertNotIn("match_count", result)
            self.assertNotIn("matched_text", result)
            self.assertIn("-before", result["diff"])
            self.assertIn("+after", result["diff"])
            self.assertEqual(target.read_bytes(), original)

            written = patch_file(
                target,
                patch_text,
                expect_hash=revision,
                auto_verify=True,
            )
            self.assertEqual(written["after_sha256"], result["after_sha256"])

    def test_patch_file_rejects_no_change_without_writing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "same.txt"
            original = b"same\n"
            target.write_bytes(original)
            revision = str(read_file(target)["sha256"])
            patch_text = "@@ -1 +1 @@\n-same\n+same\n"

            with mock.patch("uni_edit.core.write_atomic") as write_atomic:
                with self.assertRaises(UniEditError) as context:
                    patch_file(
                        target,
                        patch_text,
                        expect_hash=revision,
                    )

            write_atomic.assert_not_called()
            self.assertEqual(context.exception.code, "patch_no_change")
            self.assertEqual(target.read_bytes(), original)

    def test_patch_file_rejects_policy_failures_without_writing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "lf"\n',
                encoding="utf-8",
            )
            target = root / "mixed.txt"
            original = b"first\r\nsecond\n"
            target.write_bytes(original)
            revision = str(read_file(target)["sha256"])

            with self.assertRaises(UniEditError) as context:
                patch_file(
                    target,
                    "@@ -2 +2 @@\n-second\n+updated\n",
                    expect_hash=revision,
                )
            self.assertEqual(context.exception.code, "candidate_verification_failed")
            self.assertEqual(target.read_bytes(), original)

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "ambiguous.txt"
            original = "héllo\n".encode("utf-8")
            target.write_bytes(original)
            revision = str(read_file(target)["sha256"])

            with self.assertRaises(UniEditError) as context:
                patch_file(
                    target,
                    "@@ -1 +1 @@\n-héllo\n+hello\n",
                    expect_hash=revision,
                )
            self.assertEqual(context.exception.code, "ambiguous_encoding")
            self.assertEqual(target.read_bytes(), original)

    def test_patch_file_uses_cli_target_not_header_paths(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            target = root / "selected.txt"
            decoy = root / "header-target.txt"
            target.write_bytes(b"before\n")
            decoy.write_bytes(b"decoy\n")
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "diff --git a/header-target.txt b/header-target.txt\n"
                "index 1111111..2222222 100644\n"
                "--- a/header-target.txt\n"
                "+++ b/header-target.txt\n"
                "@@ -1 +1 @@\n"
                "-before\n"
                "+after\n"
            )

            patch_file(
                target,
                patch_text,
                expect_hash=revision,
                auto_verify=True,
            )

            self.assertEqual(target.read_bytes(), b"after\n")
            self.assertEqual(decoy.read_bytes(), b"decoy\n")

    def test_patch_file_rejects_stale_context_and_hash_without_writing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "strict.txt"
            original = b"before\n"
            target.write_bytes(original)
            revision = str(read_file(target)["sha256"])
            stale_context = (
                "@@ -1 +1 @@\n"
                "-different\n"
                "+after\n"
            )
            valid_patch = (
                "@@ -1 +1 @@\n"
                "-before\n"
                "+after\n"
            )

            with self.assertRaises(UniEditError) as context:
                patch_file(
                    target,
                    stale_context,
                    expect_hash=revision,
                )
            self.assertEqual(context.exception.code, "patch_context_mismatch")
            self.assertEqual(target.read_bytes(), original)

            with self.assertRaises(UniEditError) as context:
                patch_file(
                    target,
                    valid_patch,
                    expect_hash="0" * 64,
                )
            self.assertEqual(context.exception.code, "hash_mismatch")
            self.assertEqual(target.read_bytes(), original)

    def test_patch_file_rejects_malformed_and_multifile_input_without_writing(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "strict.txt"
            original = b"before\n"
            target.write_bytes(original)
            revision = str(read_file(target)["sha256"])
            cases = (
                (
                    "@@ -1 +1 @@\n"
                    "?before\n",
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
            )

            for patch_text, expected_code in cases:
                with self.subTest(expected_code=expected_code):
                    with self.assertRaises(UniEditError) as context:
                        patch_file(
                            target,
                            patch_text,
                            expect_hash=revision,
                        )
                    self.assertEqual(context.exception.code, expected_code)
                    self.assertEqual(target.read_bytes(), original)

    def test_patch_file_rejects_unencodable_candidate_without_writing(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                (
                    '[defaults]\nencoding = "gbk"\n'
                    'newline = "require-lf"\nmanaged = true\n'
                ),
                encoding="utf-8",
            )
            target = root / "legacy.txt"
            original = b"before\n"
            target.write_bytes(original)
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "@@ -1 +1 @@\n"
                "-before\n"
                "+emoji \U0001f600\n"
            )

            with self.assertRaises(UniEditError) as context:
                patch_file(
                    target,
                    patch_text,
                    expect_hash=revision,
                )

            self.assertEqual(context.exception.code, "encode_failed")
            self.assertEqual(target.read_bytes(), original)

    def test_patch_file_rejects_concurrent_modification(self) -> None:
        import uni_edit.core as core_module

        with tempfile.TemporaryDirectory() as temp_dir:
            target = Path(temp_dir) / "race.txt"
            target.write_bytes(b"before\n")
            revision = str(read_file(target)["sha256"])
            patch_text = (
                "@@ -1 +1 @@\n"
                "-before\n"
                "+after\n"
            )
            real_write_atomic = core_module.write_atomic

            def race_write(path: Path, data: bytes, **kwargs: object) -> None:
                target.write_bytes(b"concurrent\n")
                real_write_atomic(path, data, **kwargs)

            with mock.patch.object(
                core_module,
                "write_atomic",
                side_effect=race_write,
            ):
                with self.assertRaises(UniEditError) as context:
                    patch_file(
                        target,
                        patch_text,
                        expect_hash=revision,
                    )

            self.assertEqual(context.exception.code, "concurrent_modification")
            self.assertEqual(target.read_bytes(), b"concurrent\n")

    def test_read_continuation_advances_deterministically_and_stops_at_range_end(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            path.write_bytes(b"1\n2\n3\n4\n")

            first = read_file(path, max_bytes=2, max_tokens=None)
            repeated = read_file(path, max_bytes=2, max_tokens=None)
            first_limit = first["read_limit"]
            self.assertEqual(first["text"], "1\n")
            self.assertEqual(first_limit["limits"], {"max_bytes": 2, "max_tokens": None})
            self.assertEqual(
                first_limit["continuation"],
                repeated["read_limit"]["continuation"],
            )
            token = str(first_limit["continuation"])
            self.assertRegex(token, r"^uec2\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$")

            second = continue_read(token)
            third = continue_read(str(second["read_limit"]["continuation"]))
            final = continue_read(str(third["read_limit"]["continuation"]))

            self.assertEqual(second["lines"], [{"number": 2, "text": "2\n"}])
            self.assertEqual(third["lines"], [{"number": 3, "text": "3\n"}])
            self.assertEqual(final["lines"], [{"number": 4, "text": "4\n"}])
            self.assertEqual(
                {first["sha256"], second["sha256"], third["sha256"], final["sha256"]},
                {first["sha256"]},
            )
            self.assertNotIn("truncated", final)
            self.assertNotIn("read_limit", final)

            focused = read_file(
                path,
                line_start=2,
                line_end=3,
                max_bytes=2,
                max_tokens=100,
            )
            focused_final = continue_read(
                str(focused["read_limit"]["continuation"])
            )
            self.assertEqual(
                focused_final["lines"],
                [{"number": 3, "text": "3\n"}],
            )
            self.assertNotIn("read_limit", focused_final)

    def test_read_continuation_fails_closed_on_stale_bytes_and_policy_drift(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            config = root / ".uni-edit.toml"
            config.write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            path = root / "sample.txt"
            original = b"1\n2\n3\n"
            path.write_bytes(original)
            first = read_file(path, max_bytes=2, max_tokens=100)
            token = str(first["read_limit"]["continuation"])

            config.write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "require-lf"\nmanaged = true\n',
                encoding="utf-8",
            )
            with self.assertRaises(UniEditError) as policy:
                continue_read(token)
            self.assertEqual(policy.exception.code, "continuation_policy_mismatch")
            self.assertEqual(path.read_bytes(), original)

            config.write_text(
                '# semantically unchanged\n'
                '[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            resumed = continue_read(token)
            self.assertEqual(resumed["lines"], [{"number": 2, "text": "2\n"}])

            path.write_bytes(b"1\nchanged\n3\n")
            with self.assertRaises(UniEditError) as stale:
                continue_read(token)
            self.assertEqual(stale.exception.code, "stale_continuation")
            self.assertEqual(path.read_bytes(), b"1\nchanged\n3\n")

    def test_read_continuation_rejects_malformed_tokens_and_avoids_no_progress_tokens(
        self,
    ) -> None:
        def encode_token(payload_bytes: bytes, prefix: str = "uec2") -> str:
            payload = base64.urlsafe_b64encode(payload_bytes).rstrip(b"=").decode()
            checksum = (
                base64.urlsafe_b64encode(hashlib.sha256(payload_bytes).digest())
                .rstrip(b"=")
                .decode()
            )
            return f"{prefix}.{payload}.{checksum}"

        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            path.write_bytes(b"oversized\nnext\n")
            zero_progress = read_file(path, max_bytes=3, max_tokens=100)
            self.assertEqual(zero_progress["read_limit"]["returned"]["lines"], 0)
            self.assertNotIn("continuation", zero_progress["read_limit"])

            exact = read_file(path, line_start=2, line_end=2, max_bytes=5, max_tokens=100)
            self.assertNotIn("read_limit", exact)

            clipped = read_file(
                path,
                find_literal="next",
                context_lines=1,
                max_bytes=5,
                max_tokens=100,
            )
            self.assertTrue(clipped["truncated"])
            self.assertNotIn("continuation", clipped["read_limit"])

            source = Path(temp_dir) / "short.txt"
            source.write_bytes(b"1\n2\n")
            valid = str(
                read_file(source, max_bytes=2, max_tokens=100)["read_limit"][
                    "continuation"
                ]
            )
            prefix, payload_text, _checksum = valid.split(".")
            payload_bytes = base64.urlsafe_b64decode(
                payload_text + ("=" * (-len(payload_text) % 4))
            )
            payload = json.loads(payload_bytes)
            bad_range = dict(payload)
            bad_range["range"] = [True, 2]
            bad_range_bytes = json.dumps(
                bad_range,
                ensure_ascii=False,
                sort_keys=True,
                separators=(",", ":"),
            ).encode()
            noncanonical_target = dict(payload)
            noncanonical_target["path"] = (
                f"{source.parent}/nested/../short.txt"
            )
            noncanonical_target_bytes = json.dumps(
                noncanonical_target,
                ensure_ascii=False,
                sort_keys=True,
                separators=(",", ":"),
            ).encode()
            noncanonical_config = dict(payload)
            noncanonical_config["config"] = (
                f"{source.parent}/nested/../.uni-edit.toml"
            )
            noncanonical_config_bytes = json.dumps(
                noncanonical_config,
                ensure_ascii=False,
                sort_keys=True,
                separators=(",", ":"),
            ).encode()
            duplicate_bytes = payload_bytes[:-1] + (
                f',"path":{json.dumps(payload["path"])}}}'
            ).encode()
            bad_scope = dict(payload)
            bad_scope["budget_scope"] = "unknown"
            bad_scope_bytes = json.dumps(
                bad_scope,
                ensure_ascii=False,
                sort_keys=True,
                separators=(",", ":"),
            ).encode()
            pretty_bytes = json.dumps(payload, indent=2).encode()
            malformed = (
                "",
                "not-a-token",
                valid[:-1] + ("A" if valid[-1] != "A" else "B"),
                encode_token(payload_bytes, prefix="uec1"),
                encode_token(payload_bytes, prefix="uec3"),
                encode_token(bad_range_bytes),
                encode_token(noncanonical_target_bytes),
                encode_token(noncanonical_config_bytes),
                encode_token(bad_scope_bytes),
                encode_token(duplicate_bytes),
                encode_token(pretty_bytes),
                "令牌",
            )
            for token in malformed:
                with self.subTest(token=token[:20]):
                    with self.assertRaises(UniEditError) as context:
                        continue_read(token)
                    self.assertIn(
                        context.exception.code,
                        {"invalid_continuation", "unsupported_continuation_version"},
                    )
            with self.assertRaises(UniEditError) as oversized:
                continue_read("a" * (16 * 1024 + 1))
            self.assertEqual(oversized.exception.code, "continuation_too_large")

            with self.assertRaises(UniEditError) as huge_limit:
                read_file(source, max_bytes=1 << 63)
            self.assertEqual(huge_limit.exception.code, "invalid_arguments")

    def test_compact_json_renderer_is_exact_utf8_and_deterministic(self) -> None:
        payload: dict[str, object] = {
            "text": "汉字 \"quoted\" \\\\ slash \x00\r\n",
            "nested": {"number": 7, "flag": True},
        }

        rendered = render_compact_json_line(payload)
        byte_count, token_count = compact_json_line_metrics(payload)

        self.assertEqual(rendered, render_compact_json_line(payload))
        self.assertEqual(rendered[-1:], b"\n")
        self.assertEqual(rendered.count(b"\n"), 1)
        self.assertFalse(rendered.endswith(b"\r\n"))
        self.assertIn("汉字".encode("utf-8"), rendered)
        self.assertEqual(byte_count, len(rendered))
        self.assertEqual(
            token_count,
            max(1, (3 * len(rendered) - len(rendered.decode("utf-8")) + 7) // 8),
        )

    def test_agent_linear_envelope_is_exact_maximal_and_resumable(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            line_texts = [
                f"{number}: \"quoted\" \\\\ tab\t 汉字 " + ("x" * 220) + "\n"
                for number in range(1, 7)
            ]
            path.write_bytes("".join(line_texts).encode("utf-8"))

            generous = read_file(
                path,
                line_start=1,
                line_end=len(line_texts),
                max_bytes=100_000,
                max_tokens=100_000,
                result_meter=agent_read_result_metrics,
            )
            generous_bytes = render_compact_json_line(agent_read_result(generous))
            exact = read_file(
                path,
                line_start=1,
                line_end=len(line_texts),
                max_bytes=len(generous_bytes),
                max_tokens=100_000,
                result_meter=agent_read_result_metrics,
            )
            self.assertNotIn("read_limit", exact)
            self.assertEqual(
                render_compact_json_line(agent_read_result(exact)),
                generous_bytes,
            )

            try:
                one_less = read_file(
                    path,
                    line_start=1,
                    line_end=len(line_texts),
                    max_bytes=len(generous_bytes) - 1,
                    max_tokens=100_000,
                    result_meter=agent_read_result_metrics,
                )
            except UniEditError as error:
                self.assertEqual(error.code, "read_budget_exceeded")
            else:
                self.assertIn("read_limit", one_less)
                self.assertLessEqual(
                    agent_read_result_metrics(one_less)[0],
                    len(generous_bytes) - 1,
                )

            full_tokens = agent_read_result_metrics(generous)[1]
            token_exact = read_file(
                path,
                line_start=1,
                line_end=len(line_texts),
                max_bytes=100_000,
                max_tokens=full_tokens,
                result_meter=agent_read_result_metrics,
            )
            self.assertNotIn("read_limit", token_exact)
            self.assertEqual(agent_read_result_metrics(token_exact)[1], full_tokens)
            try:
                token_one_less = read_file(
                    path,
                    line_start=1,
                    line_end=len(line_texts),
                    max_bytes=100_000,
                    max_tokens=full_tokens - 1,
                    result_meter=agent_read_result_metrics,
                )
            except UniEditError as error:
                self.assertEqual(error.code, "read_budget_exceeded")
            else:
                self.assertIn("read_limit", token_one_less)
                self.assertLessEqual(
                    agent_read_result_metrics(token_one_less)[1],
                    full_tokens - 1,
                )

            chosen_budget = None
            for candidate_budget in range(400, len(generous_bytes), 25):
                try:
                    candidate = read_file(
                        path,
                        line_start=1,
                        line_end=len(line_texts),
                        max_bytes=candidate_budget,
                        max_tokens=100_000,
                        result_meter=agent_read_result_metrics,
                    )
                except UniEditError as error:
                    self.assertEqual(error.code, "read_budget_exceeded")
                    continue
                read_limit = candidate.get("read_limit")
                if (
                    isinstance(read_limit, dict)
                    and int(read_limit["returned"]["lines"]) > 0
                ):
                    chosen_budget = candidate_budget
                    break
            self.assertIsNotNone(chosen_budget)
            assert chosen_budget is not None

            measurements: list[tuple[dict[str, object], tuple[int, int]]] = []

            def recording_meter(payload: dict[str, object]) -> tuple[int, int]:
                metrics = agent_read_result_metrics(payload)
                measurements.append((payload, metrics))
                return metrics

            bounded = read_file(
                path,
                line_start=1,
                line_end=len(line_texts),
                max_bytes=chosen_budget,
                max_tokens=100_000,
                result_meter=recording_meter,
            )
            bounded_limit = bounded["read_limit"]
            returned_lines = int(bounded_limit["returned"]["lines"])
            self.assertGreater(returned_lines, 0)
            self.assertLess(returned_lines, len(line_texts))
            self.assertLessEqual(agent_read_result_metrics(bounded)[0], chosen_budget)
            higher_measurements = [
                metrics
                for payload, metrics in measurements
                if isinstance(payload.get("read_limit"), dict)
                and int(payload["read_limit"]["returned"]["lines"]) > returned_lines
            ]
            self.assertTrue(higher_measurements)
            self.assertTrue(all(metrics[0] > chosen_budget for metrics in higher_measurements))

            pages = [bounded]
            token = str(bounded_limit["continuation"])
            while token:
                page = continue_read(token, result_meter=agent_read_result_metrics)
                self.assertLessEqual(agent_read_result_metrics(page)[0], chosen_budget)
                pages.append(page)
                page_limit = page.get("read_limit")
                token = (
                    str(page_limit["continuation"])
                    if isinstance(page_limit, dict)
                    else ""
                )
                self.assertLessEqual(len(pages), len(line_texts))

            self.assertEqual(
                [entry for page in pages for entry in page["lines"]],
                [
                    {"number": number, "text": text}
                    for number, text in enumerate(line_texts, start=1)
                ],
            )
            self.assertNotIn("read_limit", pages[-1])

    def test_agent_envelope_accounts_for_long_paths_config_risks_and_line_digits(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir) / ("long-" + ("p" * 180))
            root.mkdir()
            config = root / ".uni-edit.toml"
            config.write_text(
                '[defaults]\nencoding = "gbk"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            path = root / "sample.txt"
            line_texts = [
                f"{number}行" + ("前" * 200) + "\r\n"
                for number in range(1, 21)
            ]
            path.write_bytes("".join(line_texts).encode("gbk"))

            generous = read_file(
                path,
                config_path=config,
                line_start=9,
                line_end=20,
                max_bytes=100_000,
                max_tokens=100_000,
                result_meter=agent_read_result_metrics,
            )
            full_size = agent_read_result_metrics(generous)[0]
            bounded = None
            budget = None
            for candidate_budget in range(500, full_size, 25):
                try:
                    candidate = read_file(
                        path,
                        config_path=config,
                        line_start=9,
                        line_end=20,
                        max_bytes=candidate_budget,
                        max_tokens=100_000,
                        result_meter=agent_read_result_metrics,
                    )
                except UniEditError:
                    continue
                read_limit = candidate.get("read_limit")
                if (
                    isinstance(read_limit, dict)
                    and 2 <= int(read_limit["returned"]["lines"]) < 12
                ):
                    bounded = candidate
                    budget = candidate_budget
                    break

            self.assertIsNotNone(bounded)
            self.assertIsNotNone(budget)
            assert bounded is not None
            assert budget is not None
            self.assertLessEqual(agent_read_result_metrics(bounded)[0], budget)
            bounded_agent = agent_read_result(bounded)
            self.assertIn("encoding:gbk", bounded_agent["risks"])
            self.assertIn("newline:crlf", bounded_agent["risks"])
            self.assertEqual(bounded_agent["lines"][0]["number"], 9)
            self.assertEqual(bounded_agent["lines"][1]["number"], 10)

            token = str(bounded["read_limit"]["continuation"])
            _prefix, payload_text, _checksum = token.split(".")
            payload_bytes = base64.urlsafe_b64decode(
                payload_text + ("=" * (-len(payload_text) % 4))
            )
            token_payload = json.loads(payload_bytes)
            self.assertEqual(token_payload["budget_scope"], "compact")
            self.assertEqual(token_payload["path"], str(path.resolve()))
            self.assertEqual(token_payload["config"], str(config.resolve()))
            self.assertEqual(
                token_payload["range"][0],
                bounded["read_limit"]["next_line"],
            )

    def test_agent_zero_envelope_and_continuation_no_progress_fail_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "zero.txt"
            path.write_text(("x" * 2000) + "\ntail\n", encoding="utf-8")

            zero_budget = 1000
            zero_page: dict[str, object] | None = None
            for _attempt in range(8):
                zero_page = read_file(
                    path,
                    max_bytes=zero_budget,
                    max_tokens=100_000,
                    result_meter=agent_read_result_metrics,
                )
                zero_size = agent_read_result_metrics(zero_page)[0]
                if zero_size == zero_budget:
                    break
                zero_budget = zero_size
            self.assertIsNotNone(zero_page)
            assert zero_page is not None
            self.assertEqual(zero_page["read_limit"]["returned"]["lines"], 0)
            self.assertNotIn("continuation", zero_page["read_limit"])
            self.assertEqual(agent_read_result_metrics(zero_page)[0], zero_budget)

            with self.assertRaises(UniEditError) as fixed_envelope:
                read_file(
                    path,
                    max_bytes=zero_budget - 1,
                    max_tokens=100_000,
                    result_meter=agent_read_result_metrics,
                )
            self.assertEqual(fixed_envelope.exception.code, "read_budget_exceeded")
            self.assertEqual(fixed_envelope.exception.details["next_line"], 1)

            empty = root / "empty.txt"
            empty.write_text("", encoding="utf-8")
            with self.assertRaises(UniEditError) as empty_envelope:
                read_file(
                    empty,
                    max_bytes=1,
                    max_tokens=100_000,
                    result_meter=agent_read_result_metrics,
                )
            self.assertEqual(empty_envelope.exception.code, "read_budget_exceeded")
            self.assertEqual(empty_envelope.exception.details["required"]["lines"], 0)

            progress = root / "progress.txt"
            progress.write_text("ok\n" + ("y" * 3000) + "\n", encoding="utf-8")
            first = read_file(
                progress,
                max_bytes=1000,
                max_tokens=100_000,
                result_meter=agent_read_result_metrics,
            )
            self.assertEqual(first["read_limit"]["returned"]["lines"], 1)
            token = str(first["read_limit"]["continuation"])
            with self.assertRaises(UniEditError) as no_progress:
                continue_read(token, result_meter=agent_read_result_metrics)
            self.assertEqual(no_progress.exception.code, "read_budget_exceeded")
            self.assertEqual(no_progress.exception.details["next_line"], 2)
            self.assertGreater(
                no_progress.exception.details["required_output"]["bytes"],
                1000,
            )

    def test_agent_find_envelope_preserves_the_exact_mandatory_span(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            path = Path(temp_dir) / "sample.txt"
            anchor = 'anchor "汉字" \\\\\n'
            path.write_bytes(
                (
                    ("b" * 320)
                    + "\n"
                    + ("c" * 320)
                    + "\n"
                    + anchor
                    + ("d" * 320)
                    + "\n"
                    + ("e" * 320)
                    + "\n"
                ).encode("utf-8")
            )

            full = read_file(
                path,
                find_literal="anchor",
                context_lines=2,
                max_bytes=100_000,
                max_tokens=100_000,
                result_meter=agent_read_result_metrics,
            )
            full_size = agent_read_result_metrics(full)[0]
            self.assertNotIn("read_limit", full)
            self.assertEqual(
                full["context"],
                {"requested": 2, "before": 2, "after": 2},
            )
            first_fit = None
            first_fit_budget = None
            for budget in range(1, full_size):
                try:
                    candidate = read_file(
                        path,
                        find_literal="anchor",
                        context_lines=2,
                        max_bytes=budget,
                        max_tokens=100_000,
                        result_meter=agent_read_result_metrics,
                    )
                except UniEditError as error:
                    self.assertEqual(error.code, "read_budget_exceeded")
                    continue
                first_fit = candidate
                first_fit_budget = budget
                break

            self.assertIsNotNone(first_fit)
            self.assertIsNotNone(first_fit_budget)
            assert first_fit is not None
            assert first_fit_budget is not None
            self.assertTrue(first_fit["truncated"])
            self.assertEqual(first_fit["lines"], [{"number": 3, "text": anchor}])
            self.assertEqual(
                first_fit["context"],
                {"requested": 2, "before": 0, "after": 0},
            )
            self.assertNotIn("continuation", first_fit["read_limit"])
            self.assertLessEqual(
                agent_read_result_metrics(first_fit)[0],
                first_fit_budget,
            )

            with self.assertRaises(UniEditError) as one_less:
                read_file(
                    path,
                    find_literal="anchor",
                    context_lines=2,
                    max_bytes=first_fit_budget - 1,
                    max_tokens=100_000,
                    result_meter=agent_read_result_metrics,
                )
            self.assertEqual(one_less.exception.code, "read_budget_exceeded")
            self.assertGreater(
                one_less.exception.details["required_output"]["bytes"],
                first_fit_budget - 1,
            )

            optional = None
            optional_budget = None
            for budget in range(first_fit_budget + 1, full_size):
                try:
                    candidate = read_file(
                        path,
                        find_literal="anchor",
                        context_lines=2,
                        max_bytes=budget,
                        max_tokens=100_000,
                        result_meter=agent_read_result_metrics,
                    )
                except UniEditError:
                    continue
                context = candidate["context"]
                if (
                    candidate.get("truncated")
                    and int(context["before"]) + int(context["after"]) > 0
                ):
                    optional = candidate
                    optional_budget = budget
                    break
            self.assertIsNotNone(optional)
            self.assertIsNotNone(optional_budget)
            assert optional is not None
            assert optional_budget is not None
            self.assertEqual(optional["lines"][1], {"number": 3, "text": anchor})
            self.assertLessEqual(
                agent_read_result_metrics(optional)[0],
                optional_budget,
            )


if __name__ == "__main__":
    unittest.main()
