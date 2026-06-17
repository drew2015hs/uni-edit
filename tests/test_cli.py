from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

from uni_edit.core import (
    UniEditError,
    apply_spec,
    inspect_file,
    read_file,
    replace_in_file,
    verify_changed,
    verify_file,
)


class UniEditTests(unittest.TestCase):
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
            path.write_text("hello\n", encoding="utf-8")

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
            path.write_text("one\n", encoding="utf-8")
            os.chmod(path, 0o755)
            read_before = read_file(path)

            replace_in_file(
                path,
                old_text="one\n",
                new_text="two\n",
                expect_hash=read_before["sha256"],
            )

            self.assertEqual(os.stat(path).st_mode & 0o777, 0o755)


    def test_ambiguous_auto_encoding_verifies_but_refuses_write(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            path = root / "sample.txt"
            path.write_bytes("héllo\n".encode("utf-8"))

            profile = inspect_file(path)
            verify_before = verify_file(path)
            read_before = read_file(path)

            self.assertTrue(profile.ambiguous_encoding)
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
            subprocess.run(["git", "init"], cwd=root, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            path = root / "sample.txt"
            path.write_text("hello\n", encoding="utf-8")

            result = verify_changed(root)

            self.assertTrue(result["ok"])
            self.assertEqual(result["count"], 1)
            self.assertEqual(result["files"][0]["relative_path"], "sample.txt")


if __name__ == "__main__":
    unittest.main()
