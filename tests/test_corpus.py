"""Run the golden corpus against the local Python CLI (ADR-0034 Stage B)."""

from __future__ import annotations

import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


class CorpusTests(unittest.TestCase):
    def test_corpus_passes_against_local_cli(self) -> None:
        result = subprocess.run(
            [
                sys.executable,
                str(ROOT / "corpus" / "runner.py"),
                "--cli",
                str(ROOT / "uni-edit"),
            ],
            capture_output=True,
            text=True,
            timeout=600,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("corpus cases passed", result.stdout)


if __name__ == "__main__":
    unittest.main()
