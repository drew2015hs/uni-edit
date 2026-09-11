from __future__ import annotations

from pathlib import Path
from typing import cast
import re
import tempfile
import unittest
from unittest import mock

from scripts import native_manifest, package_native


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "ci.yml"


class NativeManifestTests(unittest.TestCase):
    def build_release_set(self, dist: Path) -> str:
        version = package_native.repository_version(ROOT)
        binary = dist.parent / "native"
        windows_binary = dist.parent / "native.exe"
        binary.write_bytes(b"native-binary-fixture\n")
        windows_binary.write_bytes(b"native-binary-fixture\n")
        binary.chmod(0o755)
        (dist.parent / "uni-edit-mcp").write_bytes(b"typed-server-fixture\n")
        (dist.parent / "uni-edit-mcp.exe").write_bytes(b"typed-server-fixture\n")

        with mock.patch.object(package_native, "validate_binary"):
            for target, contract in package_native.SUPPORTED_TARGETS.items():
                package_native.build_archive(
                    windows_binary if contract.executable_suffix else binary,
                    target=target,
                    output_dir=dist,
                    root=ROOT,
                    epoch=1_700_000_000,
                )
        return version

    def test_complete_release_set_writes_and_revalidates_central_manifest(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-manifest-") as temp_dir:
            dist = Path(temp_dir) / "dist"
            version = self.build_release_set(dist)

            written = native_manifest.assemble_native_release(
                dist,
                version=version,
                write=True,
            )
            validated = native_manifest.assemble_native_release(
                dist,
                version=version,
                write=False,
            )

            expected_lines = []
            for target in sorted(package_native.SUPPORTED_TARGETS):
                archive = dist / package_native.archive_filename(version, target)
                expected_lines.append(f"{package_native.sha256(archive)}  {archive.name}\n")
            manifest = dist / native_manifest.MANIFEST_NAME
            self.assertEqual(manifest.read_text(encoding="ascii"), "".join(sorted(expected_lines)))
            self.assertEqual(written, validated)
            self.assertEqual(
                written["targets"],
                sorted(package_native.SUPPORTED_TARGETS),
            )
            artifacts = cast(list[object], written["artifacts"])
            self.assertIsInstance(artifacts, list)
            self.assertEqual(len(artifacts), 4)

    def test_missing_or_unexpected_artifacts_are_release_blockers(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-manifest-") as temp_dir:
            dist = Path(temp_dir) / "dist"
            version = self.build_release_set(dist)
            target = next(iter(package_native.SUPPORTED_TARGETS))
            archive = dist / package_native.archive_filename(version, target)
            archive.unlink()

            with self.assertRaisesRegex(
                native_manifest.NativeManifestError,
                "artifact set mismatch",
            ):
                native_manifest.assemble_native_release(
                    dist,
                    version=version,
                    write=True,
                )

        with tempfile.TemporaryDirectory(prefix="uni-edit-native-manifest-") as temp_dir:
            dist = Path(temp_dir) / "dist"
            version = self.build_release_set(dist)
            (dist / "unexpected.txt").write_text("unexpected\n", encoding="ascii")

            with self.assertRaisesRegex(
                native_manifest.NativeManifestError,
                "unexpected",
            ):
                native_manifest.assemble_native_release(
                    dist,
                    version=version,
                    write=True,
                )

    def test_sidecars_archives_and_central_manifest_are_all_verified(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-manifest-") as temp_dir:
            dist = Path(temp_dir) / "dist"
            version = self.build_release_set(dist)
            target = next(iter(package_native.SUPPORTED_TARGETS))
            archive = dist / package_native.archive_filename(version, target)
            sidecar = dist / f"{archive.name}.sha256"
            sidecar.write_text(f"{'0' * 64}  {archive.name}\n", encoding="ascii")

            with self.assertRaisesRegex(
                native_manifest.NativeManifestError,
                "sidecar",
            ):
                native_manifest.assemble_native_release(
                    dist,
                    version=version,
                    write=True,
                )

        with tempfile.TemporaryDirectory(prefix="uni-edit-native-manifest-") as temp_dir:
            dist = Path(temp_dir) / "dist"
            version = self.build_release_set(dist)
            native_manifest.assemble_native_release(dist, version=version, write=True)
            manifest = dist / native_manifest.MANIFEST_NAME
            manifest.write_text("invalid\n", encoding="ascii")

            with self.assertRaisesRegex(
                native_manifest.NativeManifestError,
                "does not match",
            ):
                native_manifest.assemble_native_release(
                    dist,
                    version=version,
                    write=False,
                )


class NativeWorkflowContractTests(unittest.TestCase):
    def test_ci_matrix_and_release_assembly_cover_exact_supported_targets(self) -> None:
        workflow = WORKFLOW.read_text(encoding="utf-8")
        targets = set(
            re.findall(r"^\s+target: ([A-Za-z0-9_-]+)\s*$", workflow, flags=re.MULTILINE)
        )
        runners = set(
            re.findall(
                r"^\s+-?\s*runner: ([A-Za-z0-9_.-]+)\s*$", workflow, flags=re.MULTILINE
            )
        )

        self.assertEqual(targets, set(package_native.SUPPORTED_TARGETS))
        self.assertEqual(
            runners,
            {"ubuntu-24.04", "macos-15", "macos-15-intel", "windows-2025"},
        )
        self.assertNotIn("continue-on-error:", workflow)
        self.assertIn("python scripts/package_native.py", workflow)
        self.assertIn("python scripts/native_archive_smoke.py", workflow)
        self.assertIn("name: native-${{ matrix.target }}", workflow)
        self.assertIn("name: native-release-distributions", workflow)
        self.assertIn("pattern: native-*", workflow)
        self.assertIn("merge-multiple: true", workflow)
        self.assertIn("python scripts/native_manifest.py --dist dist/native --write", workflow)
        self.assertIn("python scripts/native_manifest.py --dist dist/native", workflow)
        self.assertIn("dist/native/*", workflow)
        self.assertIn("native-release:", workflow)


if __name__ == "__main__":
    unittest.main()
