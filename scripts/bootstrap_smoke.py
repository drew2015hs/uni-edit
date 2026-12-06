"""Install a packaged archive through the bootstrap script, as the README command does.

    python scripts/bootstrap_smoke.py --dist dist/native --target TARGET

The archive, its checksum sidecar and the host's bootstrap script are served
from a local mirror. The script is fetched and piped into the shell without a
terminal, the way `curl ... | sh` and `irm ... | iex` run it, and the
installed binaries are then started.
"""

from __future__ import annotations

import argparse
from collections.abc import Iterator
from contextlib import contextmanager
import functools
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[1]
if __package__ in {None, ""}:
    sys.path.insert(0, str(ROOT))

from scripts import package_native  # noqa: E402


class BootstrapSmokeError(RuntimeError):
    """The documented install command did not install a working product."""


class QuietHandler(SimpleHTTPRequestHandler):
    extensions_map = {
        **SimpleHTTPRequestHandler.extensions_map,
        ".ps1": "text/plain; charset=utf-8",
        ".sh": "text/plain; charset=utf-8",
    }

    def log_message(self, format: str, *args: object) -> None:
        return


@contextmanager
def mirror(directory: Path) -> Iterator[str]:
    handler = functools.partial(QuietHandler, directory=str(directory))
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_address[1]}"
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def stage_mirror(directory: Path, *, dist: Path, version: str, target: str) -> None:
    archive = dist / package_native.archive_filename(version, target)
    for source in (
        archive,
        archive.with_name(f"{archive.name}.sha256"),
        ROOT / "packaging" / "bootstrap.sh",
        ROOT / "packaging" / "bootstrap.ps1",
    ):
        if not source.is_file():
            raise BootstrapSmokeError(f"mirror input is missing: {source}")
        shutil.copy2(source, directory / source.name)


def install_commands(base_url: str, *, windows: bool) -> list[tuple[str, list[str]]]:
    """The README command for this host, once per shell and prompt mode."""
    if not windows:
        return [("sh", ["/bin/sh", "-c", f"curl -fsSL {base_url}/bootstrap.sh | sh"])]
    commands: list[tuple[str, list[str]]] = []
    for shell in ("powershell", "pwsh"):
        executable = shutil.which(shell)
        if executable is None:
            continue
        for label, flags in ((shell, []), (f"{shell} -NonInteractive", ["-NonInteractive"])):
            commands.append(
                (
                    label,
                    [
                        executable,
                        "-NoProfile",
                        *flags,
                        "-ExecutionPolicy",
                        "Bypass",
                        "-Command",
                        f"irm {base_url}/bootstrap.ps1 | iex",
                    ],
                )
            )
    if not commands:
        raise BootstrapSmokeError("no PowerShell executable is available")
    return commands


def user_path() -> str | None:
    if sys.platform != "win32":
        return None
    import winreg

    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
        try:
            value, _ = winreg.QueryValueEx(key, "Path")
        except FileNotFoundError:
            return ""
    return str(value)


def run_install(
    label: str,
    command: list[str],
    *,
    base_url: str,
    version: str,
    root: Path,
) -> dict[str, object]:
    windows = os.name == "nt"
    suffix = ".exe" if windows else ""
    prefix = root / "prefix"
    home = root / "home"
    home.mkdir(parents=True)
    environment = dict(os.environ)
    for name in ("UNI_EDIT_REPO", "UNI_EDIT_NATIVE_BIN"):
        environment.pop(name, None)
    environment.update(
        {
            "UNI_EDIT_BASE_URL": base_url,
            "UNI_EDIT_VERSION": f"v{version}",
            "UNI_EDIT_PREFIX": str(prefix),
        }
    )
    if not windows:
        environment.update({"HOME": str(home), "SHELL": "/bin/sh"})
    path_before = user_path()
    completed = subprocess.run(
        command,
        check=False,
        capture_output=True,
        text=True,
        errors="replace",
        stdin=subprocess.DEVNULL,
        start_new_session=not windows,
        env=environment,
        timeout=300,
    )
    if user_path() != path_before:
        raise BootstrapSmokeError(f"{label}: the user PATH was modified without a question")
    if completed.returncode != 0:
        raise BootstrapSmokeError(
            f"{label}: install command exited {completed.returncode}: "
            f"stdout={completed.stdout!r} stderr={completed.stderr!r}"
        )
    for expected in (
        "Checksum verified.",
        "PATH was not modified.",
        f"uni-edit installed: uni-edit {version}",
    ):
        if expected not in completed.stdout:
            raise BootstrapSmokeError(
                f"{label}: install output lacks {expected!r}: {completed.stdout!r}"
            )
    if any(home.iterdir()):
        raise BootstrapSmokeError(f"{label}: a shell profile was written without a question")
    for product in ("uni-edit", "uni-edit-mcp"):
        binary = prefix / "bin" / f"{product}{suffix}"
        started = subprocess.run(
            [str(binary), "--version"],
            check=False,
            capture_output=True,
            text=True,
            timeout=30,
        )
        if started.returncode != 0 or started.stdout != f"{product} {version}\n":
            raise BootstrapSmokeError(
                f"{label}: installed {product} answered {started.returncode} {started.stdout!r}"
            )
    return {"shell": label, "prefix": str(prefix)}


def certify_bootstrap(dist: Path, target: str) -> dict[str, object]:
    version = package_native.repository_version()
    with tempfile.TemporaryDirectory(prefix="uni-edit-bootstrap-smoke-") as temp_dir:
        root = Path(temp_dir)
        served = root / "mirror"
        served.mkdir()
        stage_mirror(served, dist=dist, version=version, target=target)
        runs: list[dict[str, object]] = []
        with mirror(served) as base_url:
            commands = install_commands(base_url, windows=os.name == "nt")
            for index, (label, command) in enumerate(commands):
                runs.append(
                    run_install(
                        label,
                        command,
                        base_url=base_url,
                        version=version,
                        root=root / f"run-{index}",
                    )
                )
    return {
        "ok": True,
        "target": target,
        "version": version,
        "terminal": False,
        "runs": [run["shell"] for run in runs],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--dist", type=Path, required=True)
    parser.add_argument("--target", choices=sorted(package_native.SUPPORTED_TARGETS), required=True)
    arguments = parser.parse_args()
    try:
        evidence = certify_bootstrap(arguments.dist.resolve(), arguments.target)
    except (
        BootstrapSmokeError,
        package_native.NativePackageError,
        OSError,
        subprocess.TimeoutExpired,
    ) as error:
        print(f"bootstrap smoke failed: {error}", file=sys.stderr)
        return 1
    print(json.dumps(evidence, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
