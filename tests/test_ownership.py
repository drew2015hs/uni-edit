import tempfile
import unittest
from pathlib import Path

from scripts.ownership_checks import ownership_failures

# A minimal sandbox layout that passes all structural checks, so individual
# product files can be probed for reference dependency in isolation.
SANDBOX_FILES = {
    "crates/uni-edit-core/Cargo.toml": "[package]\nname = \"uni-edit-core\"\n",
    "crates/uni-edit-cli/Cargo.toml": "[package]\nname = \"uni-edit-cli\"\n",
    "reference/python/pyproject.toml": "[project]\n",
    "reference/python/src/uni_edit/__init__.py": "",
    ".github/workflows/ci.yml": (
        "jobs:\n"
        "  native-product:\n"
        "    runs-on: windows-latest\n"
        "  reference-package:\n"
        "    runs-on: ubuntu-latest\n"
    ),
    "scripts/package_native.py": (
        "EXCLUDED = \"/reference/python/\"\n"
    ),
}


def make_sandbox(root: Path) -> None:
    for relative, content in SANDBOX_FILES.items():
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")


class OwnershipCheckTests(unittest.TestCase):
    def test_product_and_reference_ownership_is_machine_enforced(self) -> None:
        self.assertEqual(ownership_failures(), [])

    def test_sandbox_baseline_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            self.assertEqual(ownership_failures(root), [])

    def test_rust_reference_execution_probe_fails(self) -> None:
        # The audited evasion probe: a real child-process invocation of the
        # reference CLI that the old name-only scan did not detect.
        probe = (
            "fn main() {\n"
            "    std::process::Command::new(\"python3\")\n"
            "        .arg(\"reference/python/src/uni_edit/cli.py\")\n"
            "        .status()\n"
            "        .unwrap();\n"
            "}\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            src = root / "crates/uni-edit-cli/src"
            src.mkdir(parents=True, exist_ok=True)
            (src / "main.rs").write_text(probe, encoding="utf-8")
            failures = ownership_failures(root)
            self.assertTrue(
                any("reference/python tree" in failure for failure in failures),
                failures,
            )

    def test_python_import_probe_fails(self) -> None:
        probe = "import sys\nsys.path.insert(0, 'reference/python/src')\nimport uni_edit\n"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            hook = root / "hooks"
            hook.mkdir(parents=True, exist_ok=True)
            (hook / "guard.py").write_text(probe, encoding="utf-8")
            failures = ownership_failures(root)
            self.assertTrue(
                any("import the reference uni_edit module" in failure for failure in failures),
                failures,
            )

    def test_dotted_submodule_import_probe_fails(self) -> None:
        # R08: dotted submodule imports (from uni_edit.cli import ...) must be
        # flagged exactly like the plain module import.
        probe = "from uni_edit.cli import main\nmain()\n"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            hook = root / "hooks"
            hook.mkdir(parents=True, exist_ok=True)
            (hook / "guard.py").write_text(probe, encoding="utf-8")
            failures = ownership_failures(root)
            self.assertTrue(
                any("import the reference uni_edit module" in failure for failure in failures),
                failures,
            )

    def test_target_prefixed_build_dirs_excluded_but_real_dirs_scanned(self) -> None:
        # R08: build directories (target, target-<suffix>) stay excluded, but
        # product directories whose names merely start with "target" must be
        # scanned like any other product wiring.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            probe = 'CLI = "reference/python/src/uni_edit/cli.py"\n'
            scanned = root / "crates" / "uni-edit-cli" / "src" / "targets"
            scanned.mkdir(parents=True, exist_ok=True)
            (scanned / "real.rs").write_text(probe, encoding="utf-8")
            failures = ownership_failures(root)
            self.assertTrue(
                any("reference/python tree" in failure for failure in failures),
                failures,
            )
            excluded = root / "crates" / "uni-edit-cli" / "src" / "target-e9"
            excluded.mkdir(parents=True, exist_ok=True)
            (excluded / "cache.rs").write_text(probe, encoding="utf-8")
            failures = ownership_failures(root)
            self.assertFalse(
                any("cache.rs" in failure for failure in failures),
                failures,
            )

    def test_reference_distribution_name_probe_fails(self) -> None:
        probe = "pip install ./reference/python && uni-edit-reference --version\n"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            (root / "package.json").write_text(probe, encoding="utf-8")
            failures = ownership_failures(root)
            self.assertTrue(
                any("uni-edit-reference" in failure for failure in failures),
                failures,
            )

    def test_provenance_comments_are_not_wiring(self) -> None:
        probe = "// Mirrors reference/python/uni_edit/config.py diagnostics.\nfn main() {}\n"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            src = root / "crates/uni-edit-core/src"
            src.mkdir(parents=True, exist_ok=True)
            (src / "lib.rs").write_text(probe, encoding="utf-8")
            self.assertEqual(ownership_failures(root), [])

    def test_packaging_exclusion_and_ci_roles_stay_exempt(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            make_sandbox(root)
            # package_native.py legitimately carries the archive exclusion and
            # ci.yml the role-distinct reference builds; neither is wiring.
            self.assertEqual(ownership_failures(root), [])


if __name__ == "__main__":
    unittest.main()
