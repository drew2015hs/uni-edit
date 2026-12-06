from __future__ import annotations

from pathlib import Path
import tempfile
import unittest
from unittest import mock
import urllib.request

from scripts import bootstrap_smoke


class BootstrapSmokeTests(unittest.TestCase):
    def test_mirror_serves_the_scripts_as_text_like_the_raw_file_host(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-bootstrap-mirror-") as temp_dir:
            directory = Path(temp_dir)
            (directory / "bootstrap.ps1").write_bytes(b"Write-Host hello\n")
            (directory / "bootstrap.sh").write_bytes(b"echo hello\n")
            with bootstrap_smoke.mirror(directory) as base_url:
                for name, body in (
                    ("bootstrap.ps1", b"Write-Host hello\n"),
                    ("bootstrap.sh", b"echo hello\n"),
                ):
                    with urllib.request.urlopen(f"{base_url}/{name}", timeout=10) as response:
                        self.assertEqual(response.read(), body)
                        self.assertEqual(
                            response.headers["Content-Type"], "text/plain; charset=utf-8"
                        )

    def test_install_commands_pipe_the_fetched_script_into_the_shell(self) -> None:
        base_url = "http://127.0.0.1:1"
        self.assertEqual(
            bootstrap_smoke.install_commands(base_url, windows=False),
            [("sh", ["/bin/sh", "-c", f"curl -fsSL {base_url}/bootstrap.sh | sh"])],
        )

        def only_windows_powershell(name: str) -> str | None:
            return "C:/powershell.exe" if name == "powershell" else None

        with mock.patch.object(bootstrap_smoke.shutil, "which", only_windows_powershell):
            commands = bootstrap_smoke.install_commands(base_url, windows=True)

        self.assertEqual(
            [label for label, _ in commands], ["powershell", "powershell -NonInteractive"]
        )
        for _, command in commands:
            self.assertEqual(command[-2:], ["-Command", f"irm {base_url}/bootstrap.ps1 | iex"])
        self.assertNotIn("-NonInteractive", commands[0][1])
        self.assertIn("-NonInteractive", commands[1][1])

        with (
            mock.patch.object(bootstrap_smoke.shutil, "which", return_value=None),
            self.assertRaisesRegex(bootstrap_smoke.BootstrapSmokeError, "no PowerShell"),
        ):
            bootstrap_smoke.install_commands(base_url, windows=True)

    def test_a_missing_archive_is_reported_before_anything_is_served(self) -> None:
        with tempfile.TemporaryDirectory(prefix="uni-edit-bootstrap-mirror-") as temp_dir:
            directory = Path(temp_dir)
            with self.assertRaisesRegex(bootstrap_smoke.BootstrapSmokeError, "mirror input"):
                bootstrap_smoke.stage_mirror(
                    directory,
                    dist=directory,
                    version="9.9.9",
                    target="x86_64-pc-windows-msvc",
                )


if __name__ == "__main__":
    unittest.main()
