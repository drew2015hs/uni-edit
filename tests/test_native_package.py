from __future__ import annotations

import hashlib
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

from scripts import native_archive_smoke, package_native
from scripts.native_archive_smoke import ArchiveSmokeError


ROOT = Path(__file__).resolve().parents[1]


class NativePackageTests(unittest.TestCase):
    def test_supported_target_contract_is_explicit(self) -> None:
        self.assertEqual(
            set(package_native.SUPPORTED_TARGETS),
            {
                "x86_64-unknown-linux-gnu",
                "aarch64-apple-darwin",
                "x86_64-apple-darwin",
                "x86_64-pc-windows-msvc",
            },
        )

    def test_all_native_archives_are_deterministic_and_self_validating(self) -> None:
        version = package_native.repository_version(ROOT)
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-package-") as temp_dir:
            root = Path(temp_dir)
            fake_unix = root / "native"
            fake_windows = root / "native.exe"
            fake_unix.write_bytes(b"native-binary-fixture\n")
            fake_windows.write_bytes(b"native-binary-fixture\n")
            fake_unix.chmod(0o755)
            (root / "uni-edit-mcp").write_bytes(b"typed-server-fixture\n")
            (root / "uni-edit-mcp.exe").write_bytes(b"typed-server-fixture\n")

            for target, contract in package_native.SUPPORTED_TARGETS.items():
                with self.subTest(target=target):
                    binary = fake_windows if contract.executable_suffix else fake_unix
                    first_dir = root / f"{target}-first"
                    second_dir = root / f"{target}-second"
                    with mock.patch.object(package_native, "validate_binary"):
                        first, first_checksum = package_native.build_archive(
                            binary,
                            target=target,
                            output_dir=first_dir,
                            root=ROOT,
                            epoch=1_700_000_000,
                        )
                        second, second_checksum = package_native.build_archive(
                            binary,
                            target=target,
                            output_dir=second_dir,
                            root=ROOT,
                            epoch=1_700_000_000,
                        )

                    self.assertEqual(first.read_bytes(), second.read_bytes())
                    self.assertEqual(
                        first_checksum.read_text(encoding="ascii"),
                        second_checksum.read_text(encoding="ascii"),
                    )
                    summary = package_native.validate_archive(
                        first,
                        version=version,
                        target=target,
                    )
                    digest = hashlib.sha256(first.read_bytes()).hexdigest()
                    self.assertEqual(summary["sha256"], digest)
                    self.assertEqual(
                        first_checksum.read_text(encoding="ascii"),
                        f"{digest}  {first.name}\n",
                    )

    def test_archive_certification_launches_the_absolute_installed_binary(
        self,
    ) -> None:
        version = package_native.repository_version(ROOT)
        target = "x86_64-pc-windows-msvc"
        with tempfile.TemporaryDirectory(prefix="uni-edit-archive-command-") as temp_dir:
            root = Path(temp_dir)
            archive = root / package_native.archive_filename(version, target)
            archive.write_bytes(b"archive fixture\n")
            installed = root / "installed" / "uni-edit.exe"
            installed.parent.mkdir()
            installed.write_bytes(b"native binary fixture\n")
            completed = subprocess.CompletedProcess([], 0, b"", b"")

            with (
                mock.patch.object(
                    package_native,
                    "validate_archive",
                    return_value={"archive": archive.name},
                ),
                mock.patch.object(native_archive_smoke, "validate_sidecar"),
                mock.patch.object(
                    native_archive_smoke,
                    "extract_archive",
                    return_value=root / "extracted",
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "windows_tool_path",
                    return_value=str(root / "tools"),
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "posix_tools",
                    return_value=root / "tools",
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "installer_environment",
                    return_value={"PATH": str(root / "tools")},
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "run_installer",
                    return_value=completed,
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "installed_binary",
                    return_value=installed,
                ),
                mock.patch.object(native_archive_smoke, "assert_python_unavailable"),
                mock.patch.object(
                    native_archive_smoke.native_smoke,
                    "certify_functional",
                    return_value={},
                ) as functional,
                mock.patch.object(
                    native_archive_smoke,
                    "adapter_doctor_smoke",
                    return_value=[],
                ) as adapters,
                mock.patch.object(native_archive_smoke, "native_hook_smoke"),
                mock.patch.object(
                    native_archive_smoke, "typed_server_smoke"
                ) as typed_server,
                mock.patch.object(
                    native_archive_smoke.native_smoke,
                    "certify_performance",
                    return_value={},
                ) as performance,
            ):
                evidence = native_archive_smoke.certify_archive(
                    archive,
                    performance=True,
                )
            typed_server.assert_called_once()

            command = str(installed.resolve())
            self.assertEqual(functional.call_args.args[0], command)
            self.assertEqual(adapters.call_args.args[0], command)
            self.assertEqual(performance.call_args.args[0], command)
            self.assertEqual(evidence["installed_path"], command)

    def test_archive_certification_fails_when_typed_server_missing(self) -> None:
        # R04: a certification sandbox whose installer does not publish the
        # typed server must fail closed instead of passing silently.
        version = package_native.repository_version(ROOT)
        target = "x86_64-pc-windows-msvc"
        with tempfile.TemporaryDirectory(prefix="uni-edit-archive-nomcp-") as temp_dir:
            root = Path(temp_dir)
            archive = root / package_native.archive_filename(version, target)
            archive.write_bytes(b"archive fixture\n")
            installed = root / "installed" / "uni-edit.exe"
            installed.parent.mkdir()
            installed.write_bytes(b"native binary fixture\n")
            completed = subprocess.CompletedProcess([], 0, b"", b"")
            with (
                mock.patch.object(
                    package_native,
                    "validate_archive",
                    return_value={"archive": archive.name},
                ),
                mock.patch.object(native_archive_smoke, "validate_sidecar"),
                mock.patch.object(
                    native_archive_smoke,
                    "extract_archive",
                    return_value=root / "extracted",
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "windows_tool_path",
                    return_value=str(root / "tools"),
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "posix_tools",
                    return_value=root / "tools",
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "installer_environment",
                    return_value={"PATH": str(root / "tools")},
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "run_installer",
                    return_value=completed,
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "installed_binary",
                    return_value=installed,
                ),
                mock.patch.object(native_archive_smoke, "assert_python_unavailable"),
                mock.patch.object(
                    native_archive_smoke.native_smoke,
                    "certify_functional",
                    return_value={},
                ),
                mock.patch.object(
                    native_archive_smoke,
                    "adapter_doctor_smoke",
                    return_value=[],
                ),
                mock.patch.object(native_archive_smoke, "native_hook_smoke"),
            ):
                with self.assertRaises(ArchiveSmokeError) as caught:
                    native_archive_smoke.certify_archive(
                        archive,
                        performance=False,
                    )
            self.assertIn("typed server", str(caught.exception))

    def test_archive_validation_rejects_wrong_name_and_unknown_target(self) -> None:
        version = package_native.repository_version(ROOT)
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-invalid-") as temp_dir:
            wrong = Path(temp_dir) / "wrong.tar.gz"
            wrong.write_bytes(b"not an archive")
            with self.assertRaises(package_native.NativePackageError):
                package_native.validate_archive(
                    wrong,
                    version=version,
                    target="x86_64-unknown-linux-gnu",
                )
            with self.assertRaises(package_native.NativePackageError):
                package_native.target_contract("aarch64-pc-windows-msvc")

    def test_binary_version_is_a_packaging_gate(self) -> None:
        version = package_native.repository_version(ROOT)
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-version-") as temp_dir:
            binary = Path(temp_dir) / "uni-edit"
            binary.write_text("#!/bin/sh\nprintf 'uni-edit 9.9.9\\n'\n", encoding="ascii")
            binary.chmod(0o755)
            with self.assertRaises(package_native.NativePackageError):
                package_native.validate_binary(
                    binary,
                    version,
                    "x86_64-unknown-linux-gnu",
                )


@unittest.skipIf(os.name == "nt", "POSIX installer contract")
class PosixInstallerTests(unittest.TestCase):
    def make_payload(
        self,
        root: Path,
        *,
        version: str,
        target: str = "x86_64-unknown-linux-gnu",
    ) -> Path:
        payload = root / f"archive-{version}"
        (payload / "bin").mkdir(parents=True)
        (payload / "share" / "uni-edit").mkdir(parents=True)
        shutil.copy2(ROOT / "packaging" / "install.sh", payload / "install.sh")
        (payload / "install.sh").chmod(0o755)
        (payload / "VERSION").write_text(f"{version}\n", encoding="ascii")
        (payload / "TARGET").write_text(f"{target}\n", encoding="ascii")
        binary = payload / "bin" / "uni-edit"
        binary.write_text(
            f"#!/bin/sh\nprintf 'payload {version}\\n'\n",
            encoding="ascii",
        )
        binary.chmod(0o755)
        mcp = payload / "bin" / "uni-edit-mcp"
        mcp.write_text(
            f"#!/bin/sh\nprintf 'mcp {version}\n'\n",
            encoding="ascii",
        )
        mcp.chmod(0o755)
        (payload / "share" / "uni-edit" / "MARKER").write_text(
            f"{version}\n",
            encoding="ascii",
        )
        return payload

    def run_installer(
        self,
        payload: Path,
        prefix: Path,
        *arguments: str,
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["/bin/sh", str(payload / "install.sh"), *arguments, "--prefix", str(prefix)],
            check=False,
            capture_output=True,
            text=True,
        )

    def test_install_upgrade_list_and_offline_rollback(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-posix-install-") as temp_dir:
            root = Path(temp_dir)
            prefix = root / "prefix"
            first = self.make_payload(root, version="1.0.0")
            second = self.make_payload(root, version="1.1.0")

            installed = self.run_installer(first, prefix)
            self.assertEqual(installed.returncode, 0, installed.stderr)
            stable = prefix / "bin" / "uni-edit"
            self.assertTrue(stable.is_symlink())
            self.assertEqual(
                subprocess.check_output([str(stable)], text=True),
                "payload 1.0.0\n",
            )
            self.assertEqual(
                (prefix / "share" / "uni-edit" / "MARKER").read_text(encoding="ascii"),
                "1.0.0\n",
            )

            upgraded = self.run_installer(second, prefix)
            self.assertEqual(upgraded.returncode, 0, upgraded.stderr)
            self.assertEqual(
                subprocess.check_output([str(stable)], text=True),
                "payload 1.1.0\n",
            )
            listed = self.run_installer(second, prefix, "--list")
            self.assertEqual(listed.returncode, 0, listed.stderr)
            self.assertIn("  1.0.0-x86_64-unknown-linux-gnu", listed.stdout)
            self.assertIn("* 1.1.0-x86_64-unknown-linux-gnu", listed.stdout)

            rolled_back = self.run_installer(
                second,
                prefix,
                "--rollback",
                "1.0.0-x86_64-unknown-linux-gnu",
            )
            self.assertEqual(rolled_back.returncode, 0, rolled_back.stderr)
            self.assertEqual(
                subprocess.check_output([str(stable)], text=True),
                "payload 1.0.0\n",
            )
            self.assertEqual(
                (prefix / "share" / "uni-edit" / "MARKER").read_text(encoding="ascii"),
                "1.0.0\n",
            )
            reinstalled = self.run_installer(first, prefix)
            self.assertEqual(reinstalled.returncode, 0, reinstalled.stderr)

    def test_unrelated_stable_path_and_incomplete_rollback_are_rejected(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-posix-collision-") as temp_dir:
            root = Path(temp_dir)
            prefix = root / "prefix"
            payload = self.make_payload(root, version="1.0.0")
            (prefix / "bin").mkdir(parents=True)
            stable = prefix / "bin" / "uni-edit"
            stable.write_text("unrelated\n", encoding="ascii")

            collision = self.run_installer(payload, prefix)
            self.assertNotEqual(collision.returncode, 0)
            self.assertIn("refusing to replace unrelated path", collision.stderr)
            self.assertEqual(stable.read_text(encoding="ascii"), "unrelated\n")

            incomplete_id = "0.9.0-x86_64-unknown-linux-gnu"
            (prefix / "lib" / "uni-edit" / incomplete_id).mkdir(parents=True)
            rollback = self.run_installer(
                payload,
                prefix,
                "--rollback",
                incomplete_id,
            )
            self.assertNotEqual(rollback.returncode, 0)
            self.assertIn("incomplete", rollback.stderr)


@unittest.skipUnless(shutil.which("pwsh"), "PowerShell is not installed")
class PowerShellInstallerTests(unittest.TestCase):
    def make_payload(self, root: Path, *, version: str) -> Path:
        payload = root / f"windows-{version}"
        (payload / "bin").mkdir(parents=True)
        (payload / "share" / "uni-edit").mkdir(parents=True)
        shutil.copy2(ROOT / "packaging" / "install.ps1", payload / "install.ps1")
        (payload / "VERSION").write_text(f"{version}\n", encoding="ascii")
        (payload / "TARGET").write_text(
            "x86_64-pc-windows-msvc\n",
            encoding="ascii",
        )
        (payload / "bin" / "uni-edit.exe").write_bytes(f"binary-{version}\n".encode())
        (payload / "bin" / "uni-edit-mcp.exe").write_bytes(f"mcp-{version}\n".encode())
        (payload / "share" / "uni-edit" / "MARKER").write_text(
            f"{version}\n",
            encoding="ascii",
        )
        return payload

    def run_installer(
        self,
        payload: Path,
        prefix: Path,
        *arguments: str,
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [
                shutil.which("pwsh") or "pwsh",
                "-NoProfile",
                "-File",
                str(payload / "install.ps1"),
                "-Prefix",
                str(prefix),
                *arguments,
            ],
            check=False,
            capture_output=True,
            text=True,
        )

    def test_staged_copy_upgrade_and_rollback(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-powershell-install-") as temp_dir:
            root = Path(temp_dir)
            prefix = root / "prefix"
            first = self.make_payload(root, version="1.0.0")
            second = self.make_payload(root, version="1.1.0")

            installed = self.run_installer(first, prefix)
            self.assertEqual(installed.returncode, 0, installed.stderr)
            stable = prefix / "bin" / "uni-edit.exe"
            self.assertEqual(stable.read_bytes(), b"binary-1.0.0\n")

            upgraded = self.run_installer(second, prefix)
            self.assertEqual(upgraded.returncode, 0, upgraded.stderr)
            self.assertEqual(stable.read_bytes(), b"binary-1.1.0\n")

            rolled_back = self.run_installer(
                second,
                prefix,
                "-Rollback",
                "1.0.0-x86_64-pc-windows-msvc",
            )
            self.assertEqual(rolled_back.returncode, 0, rolled_back.stderr)
            self.assertEqual(stable.read_bytes(), b"binary-1.0.0\n")
            self.assertEqual(
                (prefix / "share" / "uni-edit" / "MARKER").read_text(encoding="ascii"),
                "1.0.0\n",
            )


if __name__ == "__main__":
    unittest.main()
