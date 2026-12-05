from __future__ import annotations

import tempfile
import unittest
from pathlib import Path
from typing import Any

from scripts import package_native, third_party_licenses


ROOT = Path(__file__).resolve().parents[1]


def package(name: str, version: str, directory: Path, license: str = "MIT") -> dict[str, Any]:
    return {
        "id": f"{name} {version}",
        "name": name,
        "version": version,
        "license": license,
        "repository": f"https://example.invalid/{name}",
        "manifest_path": str(directory / "Cargo.toml"),
    }


def dependency(name: str, kind: str | None) -> dict[str, Any]:
    return {"pkg": f"{name} 1.0.0", "dep_kinds": [{"kind": kind, "target": None}]}


class ThirdPartyLicensesTests(unittest.TestCase):
    def test_only_normal_dependencies_of_the_workspace_are_listed(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            base = Path(temp_dir)
            names = ("product", "linked", "nested", "devonly", "buildonly")
            metadata = {
                "packages": [package(name, "1.0.0", base / name) for name in names],
                "workspace_members": ["product 1.0.0"],
                "resolve": {
                    "nodes": [
                        {
                            "id": "product 1.0.0",
                            "deps": [
                                dependency("linked", None),
                                dependency("devonly", "dev"),
                                dependency("buildonly", "build"),
                            ],
                        },
                        {"id": "linked 1.0.0", "deps": [dependency("nested", None)]},
                        {"id": "nested 1.0.0", "deps": []},
                        {"id": "devonly 1.0.0", "deps": []},
                        {"id": "buildonly 1.0.0", "deps": []},
                    ]
                },
            }

            listed = third_party_licenses.linked_packages(metadata)

            self.assertEqual([entry["name"] for entry in listed], ["linked", "nested"])

    def test_identical_texts_are_printed_once_with_normalized_newlines(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            base = Path(temp_dir)
            first, second, bare = base / "first", base / "second", base / "bare"
            for directory in (first, second, bare):
                directory.mkdir()
            (first / "LICENSE-MIT").write_bytes(
                b"Copyright (c) Example\r\n\r\nPermission is granted.  \r\n"
            )
            (second / "LICENSE-MIT").write_bytes(
                b"Copyright (c) Example\n\nPermission is granted.\n"
            )
            (second / "README.md").write_bytes(b"not a license\n")
            packages = [
                package("bare", "0.1.0", bare, license="Unlicense"),
                package("first", "1.0.0", first),
                package("second", "2.0.0", second),
            ]

            rendered = third_party_licenses.render(packages)

            self.assertEqual(rendered.count("Permission is granted."), 1)
            self.assertIn(
                "    first 1.0.0 (LICENSE-MIT)\n    second 2.0.0 (LICENSE-MIT)\n", rendered
            )
            self.assertIn("Packages that ship no license file", rendered)
            self.assertIn("    bare 0.1.0\n", rendered)
            self.assertNotIn("not a license", rendered)
            self.assertNotIn("\r", rendered)
            self.assertEqual(rendered, third_party_licenses.render(packages))

    def test_native_archives_carry_the_committed_notices(self) -> None:
        notices = (ROOT / "THIRD-PARTY-LICENSES.txt").read_text(encoding="utf-8")
        self.assertTrue(notices.startswith("Third-party license notices for uni-edit\n"))
        version = package_native.repository_version(ROOT)
        for target in package_native.SUPPORTED_TARGETS:
            paths, modes = package_native.expected_paths(version, target)
            name = f"{package_native.archive_stem(version, target)}/THIRD-PARTY-LICENSES.txt"
            self.assertIn(name, paths)
            self.assertEqual(modes[name], 0o644)


if __name__ == "__main__":
    unittest.main()
