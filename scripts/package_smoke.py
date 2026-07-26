from __future__ import annotations

from importlib.metadata import distribution
import os
from pathlib import Path
import subprocess
import sysconfig

from uni_edit import __version__


def main() -> int:
    entry_points = {
        entry.name
        for entry in distribution("uni-edit").entry_points
        if entry.group == "console_scripts"
    }
    if entry_points != {"uni-edit-reference"}:
        raise SystemExit(f"unexpected installed console scripts: {sorted(entry_points)}")

    scripts_dir = Path(sysconfig.get_path("scripts"))
    script_name = "uni-edit-reference.exe" if os.name == "nt" else "uni-edit-reference"
    executable = scripts_dir / script_name
    if not executable.is_file():
        raise SystemExit(f"installed console script was not found at {executable}")

    version_result = subprocess.run(
        [executable, "--version"],
        capture_output=True,
        check=False,
        text=True,
    )
    expected = f"uni-edit {__version__}"
    if version_result.returncode != 0 or version_result.stdout.strip() != expected:
        raise SystemExit(
            f"version smoke failed: expected {expected!r}, "
            f"got rc={version_result.returncode} stdout={version_result.stdout!r} "
            f"stderr={version_result.stderr!r}"
        )

    help_result = subprocess.run(
        [executable, "--help"],
        capture_output=True,
        check=False,
        text=True,
    )
    if help_result.returncode != 0 or "usage: uni-edit" not in help_result.stdout:
        raise SystemExit(
            f"help smoke failed: rc={help_result.returncode} "
            f"stdout={help_result.stdout!r} stderr={help_result.stderr!r}"
        )

    print(f"installed package smoke passed for {__version__}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
