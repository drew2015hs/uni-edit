from __future__ import annotations

import importlib
from pathlib import Path
import sys
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "reference" / "python" / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

unified_diff = importlib.import_module("uni_edit.unified_diff")
MAX_PATCH_LINES = unified_diff.MAX_PATCH_LINES
NO_NEWLINE_MARKER = unified_diff.NO_NEWLINE_MARKER
UnifiedDiffError = unified_diff.UnifiedDiffError
apply_unified_patch = unified_diff.apply_unified_patch
parse_and_apply_unified_diff = unified_diff.parse_and_apply_unified_diff
parse_unified_diff = unified_diff.parse_unified_diff


class UnifiedDiffTests(unittest.TestCase):
    def test_preserves_untouched_mixed_newlines_and_uses_target_for_additions(self) -> None:
        original = "alpha\r\nbeta\nomega\r"
        patch = """\
--- a/sample.txt
+++ b/sample.txt
@@ -2 +2,2 @@
-beta
+BETTER
+added
"""

        result = parse_and_apply_unified_diff(
            original,
            patch,
            addition_newline="crlf",
        )

        self.assertEqual(result.text, "alpha\r\nBETTER\r\nadded\r\nomega\r")
        self.assertEqual(result.added_lines, 2)
        self.assertEqual(result.removed_lines, 1)

    def test_context_keeps_its_line_ending_and_no_final_newline_is_explicit(self) -> None:
        original = "a\r\nb\nc"
        patch = f"""\
--- ignored-old
+++ ignored-new
@@ -2,2 +2,2 @@
 b
-c
{NO_NEWLINE_MARKER}
+C
{NO_NEWLINE_MARKER}
"""

        result = parse_and_apply_unified_diff(original, patch, addition_newline="crlf")

        self.assertEqual(result.text, "a\r\nb\nC")
        self.assertEqual(result.context_lines, 1)

    def test_can_add_final_newline(self) -> None:
        patch = f"""\
--- a/sample
+++ b/sample
@@ -1 +1 @@
-before
{NO_NEWLINE_MARKER}
+after
"""
        result = parse_and_apply_unified_diff(
            "before",
            patch,
            addition_newline="lf",
        )
        self.assertEqual(result.text, "after\n")

    def test_can_remove_final_newline(self) -> None:
        patch = f"""\
--- a/sample
+++ b/sample
@@ -1 +1 @@
-before
+after
{NO_NEWLINE_MARKER}
"""
        result = parse_and_apply_unified_diff(
            "before\n",
            patch,
            addition_newline="lf",
        )
        self.assertEqual(result.text, "after")

    def test_empty_file_insertion_and_complete_deletion(self) -> None:
        insertion = """\
--- old
+++ new
@@ -0,0 +1 @@
+created
"""
        deletion = """\
--- old
+++ new
@@ -1 +0,0 @@
-created
"""
        inserted = parse_and_apply_unified_diff("", insertion, addition_newline="cr")
        deleted = parse_and_apply_unified_diff(
            inserted.text,
            deletion,
            addition_newline="cr",
        )
        self.assertEqual(inserted.text, "created\r")
        self.assertEqual(deleted.text, "")

    def test_headers_are_diagnostic_only(self) -> None:
        patch = """\
--- some/completely/different/path
+++ another/name
@@ -1 +1 @@
-old
+new
"""
        parsed = parse_unified_diff(patch)
        result = apply_unified_patch("old\n", parsed, addition_newline="lf")
        self.assertEqual(parsed.old_label, "some/completely/different/path")
        self.assertEqual(result.text, "new\n")

    def test_hunk_only_input_is_accepted_for_authoritative_cli_target(self) -> None:
        patch = """\
@@ -1 +1 @@
-old
+new
"""
        parsed = parse_unified_diff(patch)
        result = apply_unified_patch("old\n", parsed, addition_newline="lf")
        self.assertIsNone(parsed.old_label)
        self.assertIsNone(parsed.new_label)
        self.assertEqual(result.text, "new\n")

    def test_multiple_hunks_accept_addition_before_removal_without_fuzz(self) -> None:
        patch = """\
@@ -1 +1 @@
+A
-a
@@ -3 +3 @@
-c
+C
"""
        result = parse_and_apply_unified_diff(
            "a\nb\nc\n",
            patch,
            addition_newline="lf",
        )
        self.assertEqual(result.text, "A\nb\nC\n")
        self.assertEqual(result.hunk_count, 2)

    def test_header_like_hunk_body_lines_are_not_mistaken_for_file_headers(self) -> None:
        patch = """\
--- old
+++ new
@@ -1 +1 @@
--- dashed
+++ plus
"""
        result = parse_and_apply_unified_diff(
            "-- dashed\n",
            patch,
            addition_newline="lf",
        )
        self.assertEqual(result.text, "++ plus\n")

    def test_crlf_patch_transport_is_accepted(self) -> None:
        patch = "--- old\r\n+++ new\r\n@@ -1 +1 @@\r\n-a\r\n+b\r\n"
        result = parse_and_apply_unified_diff("a\n", patch, addition_newline="lf")
        self.assertEqual(result.text, "b\n")

    def test_safe_git_prelude_is_accepted_but_does_not_route_the_target(self) -> None:
        patch = """\
diff --git "a/not the target" "b/not the target"
index 1234abcd..5678efab 100644
--- a/not-the-target
+++ b/not-the-target
@@ -1 +1 @@
-old
+new
"""
        result = parse_and_apply_unified_diff("old\n", patch, addition_newline="lf")
        self.assertEqual(result.text, "new\n")

    def test_git_prelude_rejects_adversarial_tokens_in_bounded_time(self) -> None:
        patches = (
            "diff --git " + ("path " * 20_000),
            "diff --git " + ("x" * 1_000_000),
        )
        started = time.perf_counter()
        for patch in patches:
            with self.subTest(length=len(patch)):
                with self.assertRaises(UnifiedDiffError) as caught:
                    parse_unified_diff(patch)
                self.assertEqual(caught.exception.code, "invalid_patch")
        elapsed = time.perf_counter() - started

        self.assertLess(elapsed, 3.0)

    def test_never_searches_for_context_at_another_line(self) -> None:
        patch = """\
--- old
+++ new
@@ -2 +2 @@
-same
+changed
"""
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_and_apply_unified_diff(
                "same\nnot-it\nsame\n",
                patch,
                addition_newline="lf",
            )
        self.assertEqual(caught.exception.code, "patch_context_mismatch")

    def test_rejects_new_coordinate_that_does_not_follow_prior_output(self) -> None:
        patch = """\
--- old
+++ new
@@ -2 +3 @@
-b
+B
"""
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_and_apply_unified_diff("a\nb\n", patch, addition_newline="lf")
        self.assertEqual(caught.exception.code, "patch_coordinate_mismatch")

    def test_rejects_missing_no_newline_marker(self) -> None:
        patch = """\
--- old
+++ new
@@ -1 +1 @@
-old
+new
"""
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_and_apply_unified_diff("old", patch, addition_newline="lf")
        self.assertEqual(caught.exception.code, "patch_eof_mismatch")

    def test_rejects_no_newline_addition_before_more_output(self) -> None:
        patch = f"""\
--- old
+++ new
@@ -1 +1,2 @@
-old
+first
{NO_NEWLINE_MARKER}
+second
"""
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_and_apply_unified_diff("old\n", patch, addition_newline="lf")
        self.assertEqual(caught.exception.code, "patch_eof_mismatch")

    def test_rejects_extra_eof_marker_and_append_after_unterminated_input(self) -> None:
        extra_marker = (
            "@@ -1 +1 @@\n"
            "-old\n"
            f"{NO_NEWLINE_MARKER}\n"
            f"{NO_NEWLINE_MARKER}\n"
            "+new\n"
        )
        with self.assertRaises(UnifiedDiffError):
            parse_unified_diff(extra_marker)

        append = "@@ -1,0 +2 @@\n+new\n"
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_and_apply_unified_diff(
                "old",
                append,
                addition_newline="lf",
            )
        self.assertEqual(caught.exception.code, "patch_eof_mismatch")

    def test_rejects_overlapping_hunks_while_parsing(self) -> None:
        patch = """\
--- old
+++ new
@@ -1 +1 @@
-a
+A
@@ -1 +1 @@
-a
+B
"""
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_unified_diff(patch)
        self.assertEqual(caught.exception.code, "patch_overlap")

    def test_rejects_duplicate_zero_width_hunk_boundary(self) -> None:
        patch = """\
--- old
+++ new
@@ -1,0 +2 @@
+x
@@ -1,0 +3 @@
+y
"""
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_unified_diff(patch)
        self.assertEqual(caught.exception.code, "patch_overlap")

    def test_rejects_multiple_file_sections(self) -> None:
        patch = """\
--- a/one
+++ b/one
@@ -1 +1 @@
-one
+ONE
--- a/two
+++ b/two
@@ -1 +1 @@
-two
+TWO
"""
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_unified_diff(patch)
        self.assertEqual(caught.exception.code, "unsupported_patch_operation")

    def test_rejects_file_creation_and_deletion_headers(self) -> None:
        patches = [
            "--- /dev/null\n+++ b/new\n@@ -0,0 +1 @@\n+x\n",
            "--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n",
        ]
        for patch in patches:
            with self.subTest(patch=patch):
                with self.assertRaises(UnifiedDiffError) as caught:
                    parse_unified_diff(patch)
                self.assertEqual(caught.exception.code, "unsupported_patch_operation")

    def test_rejects_git_mode_rename_and_binary_metadata(self) -> None:
        first_lines = [
            "old mode 100644",
            "rename from a",
            "Binary files a/a and b/a differ",
            "GIT binary patch",
        ]
        for first_line in first_lines:
            with self.subTest(first_line=first_line):
                with self.assertRaises(UnifiedDiffError) as caught:
                    parse_unified_diff(
                        f"{first_line}\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-a\n+b\n"
                    )
                self.assertEqual(caught.exception.code, "unsupported_patch_operation")

    def test_rejects_context_only_hunks_and_oversized_input(self) -> None:
        context_only = "--- old\n+++ new\n@@ -1 +1 @@\n same\n"
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_unified_diff(context_only)
        self.assertEqual(caught.exception.code, "invalid_patch")

        oversized = "@@ -0,0 +1 @@\n+" + ("x" * (4 * 1024 * 1024))
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_unified_diff(oversized)
        self.assertEqual(caught.exception.code, "patch_too_large")

        too_many_lines = "x\n" * (MAX_PATCH_LINES + 1)
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_unified_diff(too_many_lines)
        self.assertEqual(caught.exception.code, "patch_too_large")

    def test_rejects_bom_nul_surrogate_and_oversized_hunk_numbers(self) -> None:
        malformed_text = (
            "\ufeff@@ -1 +1 @@\n-a\n+b\n",
            "@@ -1 +1 @@\n-a\x00\n+b\n",
            "\ud800",
        )
        for patch in malformed_text:
            with self.subTest(patch=repr(patch)):
                with self.assertRaises(UnifiedDiffError):
                    parse_unified_diff(patch)

        huge_number = "9" * 5_000
        with self.assertRaises(UnifiedDiffError) as caught:
            parse_unified_diff(f"@@ -{huge_number},0 +0,0 @@\n")
        self.assertEqual(caught.exception.code, "invalid_patch")

    def test_rejects_malformed_or_detached_git_prelude(self) -> None:
        patches = [
            "diff --git only-one-path\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-a\n+b\n",
            "diff --git a/a b/a\nindex not-a-hash\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-a\n+b\n",
            "index 1234..5678\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-a\n+b\n",
            "diff --git a/a b/a\n@@ -1 +1 @@\n-a\n+b\n",
        ]
        for patch in patches:
            with self.subTest(patch=patch):
                with self.assertRaises(UnifiedDiffError):
                    parse_unified_diff(patch)

    def test_rejects_malformed_hunk_counts_and_empty_hunk(self) -> None:
        patches = [
            "--- old\n+++ new\n@@ -1,2 +1 @@\n-a\n+b\n",
            "--- old\n+++ new\n@@ -0 +1 @@\n-a\n+b\n",
            "--- old\n+++ new\n@@ -0,0 +0,0 @@\n",
        ]
        for patch in patches:
            with self.subTest(patch=patch):
                with self.assertRaises(UnifiedDiffError):
                    parse_unified_diff(patch)

    def test_rejects_bare_cr_and_invalid_newline_setting(self) -> None:
        with self.assertRaises(UnifiedDiffError):
            parse_unified_diff("--- old\r+++ new\r")
        parsed = parse_unified_diff(
            "--- old\n+++ new\n@@ -1 +1 @@\n-a\n+b\n"
        )
        with self.assertRaises(UnifiedDiffError) as caught:
            apply_unified_patch("a\n", parsed, addition_newline="preserve")
        self.assertEqual(caught.exception.code, "invalid_arguments")


if __name__ == "__main__":
    unittest.main()
