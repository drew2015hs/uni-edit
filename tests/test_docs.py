from __future__ import annotations

from pathlib import Path
import tempfile
import unittest

from scripts import docs_checks


ROOT = Path(__file__).resolve().parents[1]


class DocumentationChecksTests(unittest.TestCase):
    def test_repository_documentation_passes(self) -> None:
        docs_checks.check_repository(ROOT)

    def test_missing_adr_status_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            directory = root / "docs" / "adr"
            directory.mkdir(parents=True)
            (directory / "0001-example.md").write_text(
                "# ADR-0001: Example\n\nNo status here.\n",
                encoding="utf-8",
            )

            errors = docs_checks.check_adr_files(root)

            self.assertTrue(
                any("missing ## Status" in error for error in errors),
                errors,
            )

    def test_broken_local_link_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            document = root / "README.md"
            document.write_text("[missing](docs/missing.md)\n", encoding="utf-8")

            errors = docs_checks.check_local_links(root, [document])

            self.assertEqual(errors, ["README.md: broken local link 'docs/missing.md'"])


if __name__ == "__main__":
    unittest.main()
