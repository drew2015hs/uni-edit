from __future__ import annotations

import gzip
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

from scripts import native_smoke, normalize_sdist, release_checks


ROOT = Path(__file__).resolve().parents[1]


def native_cli_command() -> list[str]:
    if os.name != "nt":
        return [str(ROOT / "uni-edit")]
    for profile in ("release", "debug"):
        candidate = ROOT / "rust-core" / "target" / profile / "uni-edit-rs.exe"
        if candidate.is_file():
            return [str(candidate)]
    raise RuntimeError(
        "native release tests require a built Rust CLI; run "
        "cargo build --manifest-path rust-core/Cargo.toml --locked"
    )


def reference_cli_command() -> list[str]:
    launcher = ROOT / "uni-edit-reference"
    if os.name == "nt":
        return [sys.executable, str(launcher)]
    return [str(launcher)]


class ReleaseChecksTests(unittest.TestCase):
    def test_repository_versions_and_dynamic_metadata_agree(self) -> None:
        version = release_checks.check_repository(ROOT)

        self.assertRegex(version, release_checks.STABLE_VERSION)

    def test_rust_core_version_matches_authoritative_version(self) -> None:
        self.assertEqual(
            release_checks.rust_core_version(ROOT),
            release_checks.source_version(ROOT),
        )

    def test_release_tag_must_exactly_match_version(self) -> None:
        version = release_checks.check_repository(ROOT)

        release_checks.check_tag(f"v{version}", version)
        with self.assertRaises(release_checks.ReleaseCheckError):
            release_checks.check_tag(version, version)
        with self.assertRaises(release_checks.ReleaseCheckError):
            release_checks.check_tag("v9.9.9", version)

    def test_cli_version_matches_authoritative_version(self) -> None:
        version = release_checks.check_repository(ROOT)

        result = subprocess.run(
            [*native_cli_command(), "--version"],
            capture_output=True,
            check=False,
            text=True,
        )

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), f"uni-edit {version}")

    def test_default_and_reference_launchers_are_explicitly_separated(self) -> None:
        version = release_checks.check_repository(ROOT)
        native_launcher = (ROOT / "uni-edit").read_text(encoding="ascii")
        reference_launcher = (ROOT / "uni-edit-reference").read_text(encoding="ascii")

        self.assertNotIn("python", native_launcher.lower())
        self.assertNotIn("uni-edit-reference", native_launcher)
        self.assertIn("rust-core/target/release/uni-edit-rs", native_launcher)
        self.assertTrue(reference_launcher.startswith("#!/usr/bin/env python3\n"))

        reference = subprocess.run(
            [*reference_cli_command(), "--version"],
            capture_output=True,
            check=False,
            text=True,
        )
        self.assertEqual(reference.returncode, 0, reference.stderr)
        self.assertEqual(reference.stdout.strip(), f"uni-edit {version}")

    def test_native_smoke_installs_and_launches_the_absolute_copy(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-smoke-contract-") as temp_dir:
            root = Path(temp_dir)
            source = root / ("source.exe" if os.name == "nt" else "source")
            source.write_bytes(b"native-binary-fixture\n")
            bin_dir = root / "bin"
            bin_dir.mkdir()

            installed = native_smoke.install_binary(source, bin_dir)
            environment = native_smoke.child_environment(bin_dir)

            self.assertEqual(installed, bin_dir / ("uni-edit.exe" if os.name == "nt" else "uni-edit"))
            self.assertEqual(environment["PATH"], str(bin_dir))
            for name in ("PYTHONHOME", "PYTHONPATH", "VIRTUAL_ENV", "CONDA_PREFIX"):
                self.assertNotIn(name, environment)

            with mock.patch.object(native_smoke, "binary_path", return_value=source), mock.patch.object(
                native_smoke, "cargo_version", return_value="1.2.3"
            ), mock.patch.object(native_smoke, "certify_functional", return_value={}) as functional:
                stdout = io.StringIO()
                with mock.patch("sys.argv", ["native_smoke.py", "--binary", str(source)]), mock.patch(
                    "sys.stdout", stdout
                ):
                    self.assertEqual(native_smoke.main(), 0)

            command = functional.call_args.args[0]
            self.assertTrue(Path(command).is_absolute())
            self.assertEqual(Path(command).name, installed.name)
            self.assertEqual(
                functional.call_args.kwargs["environment"]["PATH"],
                str(Path(command).parent),
            )
            payload = json.loads(stdout.getvalue())
            self.assertEqual(Path(payload["installed_path"]), Path(command))

    def test_sdist_normalization_removes_archive_metadata_drift(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            archives = [root / "first.tar.gz", root / "second.tar.gz"]
            for index, archive_path in enumerate(archives):
                with archive_path.open("wb") as raw:
                    with gzip.GzipFile(
                        filename=f"source-{index}.tar",
                        mode="wb",
                        fileobj=raw,
                        mtime=100 + index,
                    ) as compressed:
                        with tarfile.open(fileobj=compressed, mode="w") as archive:
                            member = tarfile.TarInfo("package/file.txt")
                            payload = b"same content\n"
                            member.size = len(payload)
                            member.mtime = 200 + index
                            member.uid = 500 + index
                            member.gid = 600 + index
                            member.uname = f"user-{index}"
                            member.gname = f"group-{index}"
                            archive.addfile(member, io.BytesIO(payload))

                normalize_sdist.normalize_sdist(archive_path, epoch=1_700_000_000)

            self.assertEqual(archives[0].read_bytes(), archives[1].read_bytes())
            with tarfile.open(archives[0], "r:gz") as archive:
                member = archive.getmember("package/file.txt")
                self.assertEqual(member.mtime, 1_700_000_000)
                self.assertEqual((member.uid, member.gid), (0, 0))
                self.assertEqual((member.uname, member.gname), ("", ""))
