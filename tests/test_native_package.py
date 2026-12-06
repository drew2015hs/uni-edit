from __future__ import annotations

import hashlib
from pathlib import Path
import os
import platform
import shutil
import subprocess
import tarfile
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
                "x86_64-unknown-linux-musl",
                "aarch64-unknown-linux-musl",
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
                    target="x86_64-unknown-linux-musl",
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
                    "x86_64-unknown-linux-musl",
                )


@unittest.skipIf(os.name == "nt", "POSIX installer contract")
class PosixInstallerTests(unittest.TestCase):
    def make_payload(
        self,
        root: Path,
        *,
        version: str,
        target: str = "x86_64-unknown-linux-musl",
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
            self.assertIn("  1.0.0-x86_64-unknown-linux-musl", listed.stdout)
            self.assertIn("* 1.1.0-x86_64-unknown-linux-musl", listed.stdout)

            rolled_back = self.run_installer(
                second,
                prefix,
                "--rollback",
                "1.0.0-x86_64-unknown-linux-musl",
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

            incomplete_id = "0.9.0-x86_64-unknown-linux-musl"
            (prefix / "lib" / "uni-edit" / incomplete_id).mkdir(parents=True)
            rollback = self.run_installer(
                payload,
                prefix,
                "--rollback",
                incomplete_id,
            )
            self.assertNotEqual(rollback.returncode, 0)
            self.assertIn("incomplete", rollback.stderr)


@unittest.skipIf(os.name == "nt", "POSIX bootstrap contract")
@unittest.skipUnless(shutil.which("curl"), "curl reads the file:// mirror")
class PosixBootstrapTests(unittest.TestCase):
    VERSION = "9.9.9"

    def host_target(self) -> str:
        kernel = {"Linux": "-linux-", "Darwin": "-apple-darwin"}.get(platform.system())
        arch = {
            "x86_64": "x86_64",
            "amd64": "x86_64",
            "arm64": "aarch64",
            "aarch64": "aarch64",
        }.get(platform.machine().lower())
        targets = [
            target
            for target in package_native.SUPPORTED_TARGETS
            if kernel and arch and target.startswith(f"{arch}-") and kernel in target
        ]
        if len(targets) != 1:
            raise unittest.SkipTest(
                f"no native archive for {platform.system()}/{platform.machine()}"
            )
        return targets[0]

    def make_mirror(
        self,
        root: Path,
        *,
        version: str = VERSION,
        published_target: str | None = None,
    ) -> Path:
        if published_target is None:
            target = self.host_target()
            stem = package_native.archive_stem(version, target)
            name = package_native.archive_filename(version, target)
        else:
            target = published_target
            stem = f"uni-edit-{version}-{target}"
            name = f"{stem}.tar.gz"
        payload = PosixInstallerTests.make_payload(self, root, version=version, target=target)
        mirror = root / "mirror"
        mirror.mkdir()
        archive = mirror / name
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.add(payload, arcname=stem)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        (mirror / f"{archive.name}.sha256").write_text(
            f"{digest}  {archive.name}\n",
            encoding="ascii",
        )
        return mirror

    def run_bootstrap(
        self,
        root: Path,
        *arguments: str,
        version: str = VERSION,
    ) -> subprocess.CompletedProcess[str]:
        home = root / "home"
        home.mkdir(exist_ok=True)
        environment = {
            **os.environ,
            "HOME": str(home),
            "SHELL": "/bin/bash",
            "TMPDIR": str(root),
            "UNI_EDIT_BASE_URL": (root / "mirror").as_uri(),
        }
        for name in ("UNI_EDIT_VERSION", "UNI_EDIT_PREFIX", "UNI_EDIT_REPO"):
            environment.pop(name, None)
        return subprocess.run(
            [
                "/bin/sh",
                str(ROOT / "packaging" / "bootstrap.sh"),
                "--version",
                f"v{version}",
                "--prefix",
                str(root / "prefix"),
                *arguments,
            ],
            check=False,
            capture_output=True,
            text=True,
            stdin=subprocess.DEVNULL,
            start_new_session=True,
            env=environment,
        )

    def test_install_without_a_terminal_succeeds_and_leaves_the_profile_alone(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-posix-bootstrap-") as temp_dir:
            root = Path(temp_dir)
            self.make_mirror(root)

            completed = self.run_bootstrap(root)

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertNotIn("/dev/tty", completed.stderr)
            self.assertIn("Checksum verified.", completed.stdout)
            self.assertIn("PATH was not modified.", completed.stdout)
            self.assertIn(f"uni-edit installed: payload {self.VERSION}", completed.stdout)
            self.assertEqual(list((root / "home").iterdir()), [])

    def test_yes_adds_the_bin_directory_to_the_profile_once(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-posix-bootstrap-") as temp_dir:
            root = Path(temp_dir)
            self.make_mirror(root)

            first = self.run_bootstrap(root, "--yes")
            second = self.run_bootstrap(root, "--yes")

            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertEqual(second.returncode, 0, second.stderr)
            self.assertIn("PATH updated in", first.stdout)
            export_line = f'export PATH="{root / "prefix" / "bin"}:$PATH"'
            profile = (root / "home" / ".bashrc").read_text(encoding="utf-8")
            self.assertEqual(profile.count(export_line), 1)

    def test_a_download_that_fails_its_checksum_is_not_installed(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-posix-bootstrap-") as temp_dir:
            root = Path(temp_dir)
            mirror = self.make_mirror(root)
            archive = next(mirror.glob("*.tar.gz"))
            archive.write_bytes(archive.read_bytes() + b"tampered")

            completed = self.run_bootstrap(root)

            self.assertNotEqual(completed.returncode, 0)
            self.assertIn("checksum verification failed", completed.stderr)
            self.assertFalse((root / "prefix").exists())

    def test_version_0_1_0_on_linux_x64_installs_the_archive_published_under_the_gnu_name(
        self,
    ) -> None:
        if self.host_target() != "x86_64-unknown-linux-musl":
            self.skipTest("only the Linux x64 archive of 0.1.0 has another name")
        with tempfile.TemporaryDirectory(prefix="uni-edit-posix-bootstrap-") as temp_dir:
            root = Path(temp_dir)
            self.make_mirror(root, version="0.1.0", published_target="x86_64-unknown-linux-gnu")

            completed = self.run_bootstrap(root, version="0.1.0")

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertIn(
                "Downloading uni-edit-0.1.0-x86_64-unknown-linux-gnu.tar.gz (v0.1.0)",
                completed.stdout,
            )
            self.assertIn("uni-edit installed: payload 0.1.0", completed.stdout)


# A97 (ADR-0051 amendment): the installer runs under PowerShell 7 and under
# Windows PowerShell 5.1, the shell a stock Windows has and the README names.
POWERSHELLS = tuple(name for name in ("pwsh", "powershell") if shutil.which(name))


@unittest.skipUnless(POWERSHELLS, "PowerShell is not installed")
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
        shell: str,
        payload: Path,
        prefix: Path,
        *arguments: str,
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [
                shutil.which(shell) or shell,
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                str(payload / "install.ps1"),
                "-Prefix",
                str(prefix),
                *arguments,
            ],
            check=False,
            capture_output=True,
            text=True,
            errors="replace",
        )

    def staged_copy_upgrade_and_rollback(self, shell: str) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-powershell-install-") as temp_dir:
            root = Path(temp_dir)
            prefix = root / "prefix"
            first = self.make_payload(root, version="1.0.0")
            second = self.make_payload(root, version="1.1.0")

            installed = self.run_installer(shell, first, prefix)
            self.assertEqual(installed.returncode, 0, installed.stderr)
            stable = prefix / "bin" / "uni-edit.exe"
            self.assertEqual(stable.read_bytes(), b"binary-1.0.0\n")

            upgraded = self.run_installer(shell, second, prefix)
            self.assertEqual(upgraded.returncode, 0, upgraded.stderr)
            self.assertEqual(stable.read_bytes(), b"binary-1.1.0\n")

            rolled_back = self.run_installer(
                shell,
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

    def test_staged_copy_upgrade_and_rollback(self) -> None:
        for shell in POWERSHELLS:
            with self.subTest(shell=shell):
                self.staged_copy_upgrade_and_rollback(shell)

    def test_relative_prefix_is_rejected_before_anything_is_written(self) -> None:
        for shell in POWERSHELLS:
            with (
                self.subTest(shell=shell),
                tempfile.TemporaryDirectory(prefix="uni-edit-powershell-prefix-") as temp_dir,
            ):
                root = Path(temp_dir)
                payload = self.make_payload(root, version="1.0.0")
                rejected = subprocess.run(
                    [
                        shutil.which(shell) or shell,
                        "-NoProfile",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-File",
                        str(payload / "install.ps1"),
                        "-Prefix",
                        "relative-prefix",
                    ],
                    check=False,
                    capture_output=True,
                    text=True,
                    errors="replace",
                    cwd=root,
                )
                self.assertNotEqual(rejected.returncode, 0)
                self.assertIn("-Prefix must be an absolute path", rejected.stderr)
                self.assertFalse((root / "relative-prefix").exists())

    def upgrade_while_the_previous_server_is_running(self, shell: str) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-powershell-running-") as temp_dir:
            root = Path(temp_dir)
            prefix = root / "prefix"
            first = self.make_payload(root, version="1.0.0")
            # A real image, so the stable server path is a running executable.
            shutil.copyfile(
                Path(os.environ["SystemRoot"]) / "System32" / "cmd.exe",
                first / "bin" / "uni-edit-mcp.exe",
            )
            second = self.make_payload(root, version="1.1.0")
            third = self.make_payload(root, version="1.2.0")
            bin_dir = prefix / "bin"
            stable_mcp = bin_dir / "uni-edit-mcp.exe"

            installed = self.run_installer(shell, first, prefix)
            self.assertEqual(installed.returncode, 0, installed.stderr)
            server = subprocess.Popen(
                [str(stable_mcp)],
                stdin=subprocess.PIPE,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                upgraded = self.run_installer(shell, second, prefix)
                output = upgraded.stdout + upgraded.stderr
                self.assertEqual(upgraded.returncode, 0, output)
                self.assertIn("uni-edit 1.1.0-x86_64-pc-windows-msvc selected", output)
                self.assertEqual(stable_mcp.read_bytes(), b"mcp-1.1.0\n")
                self.assertEqual((bin_dir / "uni-edit.exe").read_bytes(), b"binary-1.1.0\n")
                self.assertEqual(
                    (prefix / "share" / "uni-edit" / "MARKER").read_text(encoding="ascii"),
                    "1.1.0\n",
                )
                self.assertEqual(
                    (prefix / "lib" / "uni-edit" / "CURRENT").read_text(encoding="ascii").strip(),
                    "1.1.0-x86_64-pc-windows-msvc",
                )
                # Windows cannot delete the running image; only that one copy
                # stays, and the installer says why.
                left = sorted(path.name for path in bin_dir.iterdir() if path.suffix == ".backup")
                self.assertEqual(len(left), 1, left)
                self.assertTrue(left[0].startswith(".uni-edit-mcp."), left)
                self.assertIn(left[0], upgraded.stderr)
                self.assertIn("still in use", upgraded.stderr)
                self.assertIn("restart their uni-edit server", upgraded.stderr)
                self.assertEqual(
                    [path.name for path in (prefix / "share").iterdir()],
                    ["uni-edit"],
                )
            finally:
                if server.stdin is not None:
                    server.stdin.close()
                server.kill()
                server.wait(timeout=30)

            # With the old server gone, the next run removes its copy.
            again = self.run_installer(shell, third, prefix)
            self.assertEqual(again.returncode, 0, again.stdout + again.stderr)
            self.assertNotIn("still in use", again.stdout + again.stderr)
            self.assertEqual(
                sorted(path.name for path in bin_dir.iterdir()),
                ["uni-edit-mcp.exe", "uni-edit.exe"],
            )
            self.assertEqual(stable_mcp.read_bytes(), b"mcp-1.2.0\n")

    @unittest.skipUnless(os.name == "nt", "only Windows locks the file of a running image")
    def test_upgrade_completes_while_the_previous_server_is_running(self) -> None:
        for shell in POWERSHELLS:
            with self.subTest(shell=shell):
                self.upgrade_while_the_previous_server_is_running(shell)


if __name__ == "__main__":
    unittest.main()
