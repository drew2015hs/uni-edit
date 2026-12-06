"""Run the golden corpus against both CLI cores (ADR-0034 Stage B/C)."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import unittest
from pathlib import Path

from corpus.runner import missing_capabilities

ROOT = Path(__file__).resolve().parent.parent
RUST_WORKSPACE_DIR = ROOT / "crates"
RUST_BINARY = RUST_WORKSPACE_DIR / "target" / "release" / (
    "uni-edit-rs.exe" if os.name == "nt" else "uni-edit-rs"
)

# Permanent corpus gate for every native surface whose state machine has landed.
RUST_NATIVE_CASES = [
    "apply-presentations",
    "apply-stale-hash-rejected",
    "apply-unknown-schema-rejected",
    "apply-v1-replace-and-insert",
    "apply-v2-batch-two-files",
    "apply-v2-late-stale-preflight-is-atomic",
    "apply-v2-mixed-encodings",
    "cli-help-read-only",
    "cli-help-write-surface",
    "create-crlf-newline-flag",
    "create-dangling-symlink-rejected",
    "create-directory-collision-rejected",
    "create-gbk-crlf",
    "create-invalid-utf8-stdin-rejected",
    "create-parent-missing",
    "create-path-exists",
    "create-presentations",
    "create-preserves-mixed-newlines",
    "create-utf8-sig-bom-policy",
    "create-utf8-stdin",
    "config-check-invalid",
    "config-check-valid",
    "config-presentations",
    "init-existing-proposal-is-not-overwritten",
    "init-scan-proposes-rules",
    "inspect-ascii",
    "inspect-gbk-auto-detect",
    "inspect-gbk-crlf",
    "inspect-presentations",
    "inspect-python-gbk-boundary",
    "inspect-utf16-be",
    "inspect-utf16-le",
    "inspect-utf8-bom",
    "inspect-utf8-multibyte",
    "migrate-lf-normalizes-crlf",
    "patch-context-mismatch",
    "patch-dry-run",
    "patch-file-backed-source",
    "patch-gbk-unencodable-rejected",
    "patch-multi-hunk-utf16",
    "patch-multiple-file-sections-rejected",
    "patch-no-final-newline-marker",
    "patch-presentations",
    "patch-single-hunk-gbk",
    "patch-target-is-authoritative",
    "policy-presentations",
    "policy-and-explain",
    "preview-command-does-not-write",
    "preview-does-not-write",
    "preserve-keeps-mixed-newlines",
    "read-explicit-limit-budget-exceeded",
    "read-find-ambiguous",
    "read-find-attached-dash",
    "read-find-not-found",
    "read-find-occurrence",
    "read-find-unique-default-context",
    "read-full-agent",
    "read-full-json",
    "read-lines-agent",
    "read-missing-file",
    "read-multiline-find",
    "read-plain",
    "read-truncation-and-continue",
    "require-crlf-rejects-lf-file",
    "replace-ambiguous-rejected",
    "replace-file-backed-fragments",
    "replace-gbk-unencodable-rejected",
    "replace-hardlink-rejected",
    "replace-hashless-unmanaged",
    "replace-idempotent-noop",
    "replace-inline-gbk-crlf",
    "replace-occurrence-two",
    "replace-presentations",
    "replace-preserves-posix-mode",
    "replace-requires-hash",
    "replace-stale-hash",
    "replace-utf16be-bom-preserved",
    "replace-utf8-bom-preserved",
    "verify-clean-file",
    "verify-presentations",
]


# Product-only additive surfaces (E3 successor fields, E5 quick_replace
# configuration, E7 candidates/previews) are intentionally absent from the
# Python reference oracle (ADR-0055); it validates the shared legacy CLI
# contract. Cases whose recorded streams carry those fields are excluded here
# and are exercised against the native binary by the Rust corpus gate.
REFERENCE_PRODUCT_ONLY_MARKERS = (
    "successor_proof",
    "changed_range",
    "successor_proof_omitted",
    "quick_replace",
    "candidate_token",
    "preview",
)


def case_is_reference_compatible(case_path: Path) -> bool:
    text = case_path.read_text(encoding="utf-8")
    return not any(marker in text for marker in REFERENCE_PRODUCT_ONLY_MARKERS)


class CorpusTests(unittest.TestCase):
    def test_corpus_passes_against_local_cli(self) -> None:
        cases_dir = ROOT / "corpus" / "cases"
        reference_cases = [
            f"{path.stem}"
            for path in sorted(cases_dir.glob("*.json"))
            if case_is_reference_compatible(path)
        ]
        command = [
            sys.executable,
            str(ROOT / "corpus" / "runner.py"),
            "--cli",
            str(ROOT / "uni-edit-reference"),
        ]
        for case_name in reference_cases:
            command.extend(["--only", case_name])
        result = subprocess.run(
            command,
            capture_output=True,
            text=True,
            timeout=600,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("corpus cases passed", result.stdout)


class RustCorpusTests(unittest.TestCase):
    def test_rust_core_matches_native_corpus(self) -> None:
        explicit = os.environ.get("UNI_EDIT_NATIVE_BIN")
        binary = Path(explicit).resolve() if explicit else RUST_BINARY
        if explicit and not binary.is_file():
            self.fail(f"UNI_EDIT_NATIVE_BIN does not exist: {binary}")
        if not binary.exists():
            if shutil.which("cargo") is None:
                if os.environ.get("UNI_EDIT_REQUIRE_RUST") == "1":
                    self.fail("Rust corpus gate requires cargo or a prebuilt release binary")
                self.skipTest("rust core binary missing and cargo unavailable")
            build = subprocess.run(
                ["cargo", "build", "--release", "--locked"],
                cwd=RUST_WORKSPACE_DIR,
                capture_output=True,
                text=True,
                timeout=600,
            )
            self.assertEqual(build.returncode, 0, build.stdout + build.stderr)
        command = [
            sys.executable,
            str(ROOT / "corpus" / "runner.py"),
            "--cli",
            str(binary),
        ]
        for case_name in RUST_NATIVE_CASES:
            command.extend(["--only", case_name])
        result = subprocess.run(
            command,
            capture_output=True,
            text=True,
            timeout=600,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        unavailable: list[tuple[str, list[str]]] = []
        for case_name in RUST_NATIVE_CASES:
            case_path = ROOT / "corpus" / "cases" / f"{case_name}.json"
            case = json.loads(case_path.read_text(encoding="utf-8"))
            missing = missing_capabilities(case)
            if missing:
                unavailable.append((case_name, missing))
        runnable = len(RUST_NATIVE_CASES) - len(unavailable)
        self.assertIn(f"{runnable}/{runnable} corpus cases passed", result.stdout)
        if unavailable:
            self.assertIn(f"; {len(unavailable)} skipped", result.stdout)
            for case_name, missing in unavailable:
                self.assertIn(
                    f"skip {case_name}: unavailable capabilities {', '.join(missing)}",
                    result.stdout,
                )
        else:
            self.assertNotIn(" skipped", result.stdout)


if __name__ == "__main__":
    unittest.main()
