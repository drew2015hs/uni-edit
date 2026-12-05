from __future__ import annotations

from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class GitAttributesTests(unittest.TestCase):
    """A96 (ADR-0079): Git never converts line endings in this repository."""

    def git(self, root: Path, *arguments: str) -> subprocess.CompletedProcess[bytes]:
        return subprocess.run(
            [
                "git",
                "-c",
                "user.name=Uni Edit Tests",
                "-c",
                "user.email=uni-edit-tests@example.invalid",
                "-c",
                "commit.gpgsign=false",
                *arguments,
            ],
            cwd=root,
            check=True,
            capture_output=True,
        )

    def test_the_only_rule_disables_conversion_for_every_path(self) -> None:
        rules = [
            line.split()
            for line in (ROOT / ".gitattributes").read_text(encoding="ascii").splitlines()
            if line.strip() and not line.startswith("#")
        ]
        self.assertEqual(rules, [["*", "-text"]])

    @unittest.skipUnless(shutil.which("git"), "Git is not installed")
    def test_committed_attributes_keep_exact_bytes_under_autocrlf(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-gitattributes-") as temp_dir:
            root = Path(temp_dir)
            self.git(root, "init", "--quiet")
            # The hostile host setting: Git for Windows enables it system-wide.
            self.git(root, "config", "core.autocrlf", "true")
            shutil.copyfile(ROOT / ".gitattributes", root / ".gitattributes")
            (root / "lf.rs").write_bytes(b"fn main() {}\n")
            (root / "crlf.txt").write_bytes(b"first\r\nsecond\r\n")
            self.git(root, "add", "--", ".")
            self.git(root, "commit", "--quiet", "--message", "baseline")

            (root / "lf.rs").unlink()
            (root / "crlf.txt").unlink()
            self.git(root, "checkout", "--quiet", "--", ".")

            self.assertEqual((root / "lf.rs").read_bytes(), b"fn main() {}\n")
            self.assertEqual((root / "crlf.txt").read_bytes(), b"first\r\nsecond\r\n")
            self.assertEqual(
                self.git(root, "cat-file", "blob", "HEAD:lf.rs").stdout,
                b"fn main() {}\n",
            )
            self.assertEqual(
                self.git(root, "cat-file", "blob", "HEAD:crlf.txt").stdout,
                b"first\r\nsecond\r\n",
            )


if __name__ == "__main__":
    unittest.main()
