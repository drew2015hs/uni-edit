from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
if __package__ in {None, ""}:
    sys.path.insert(0, str(ROOT))

from scripts import native_smoke, package_native  # noqa: E402


class ArchiveSmokeError(RuntimeError):
    """A shipped-archive installation invariant did not hold."""


def infer_target(archive: Path, version: str) -> str:
    matches = [
        target
        for target in package_native.SUPPORTED_TARGETS
        if archive.name == package_native.archive_filename(version, target)
    ]
    if len(matches) != 1:
        raise ArchiveSmokeError(
            f"cannot infer one supported target from archive name {archive.name!r}"
        )
    return matches[0]


def validate_sidecar(archive: Path) -> None:
    sidecar = archive.with_name(f"{archive.name}.sha256")
    if not sidecar.is_file():
        raise ArchiveSmokeError(f"archive checksum sidecar is missing: {sidecar}")
    expected = f"{package_native.sha256(archive)}  {archive.name}\n"
    actual = sidecar.read_text(encoding="ascii")
    if actual != expected:
        raise ArchiveSmokeError(
            f"archive checksum sidecar mismatch: expected={expected!r} actual={actual!r}"
        )


def extract_archive(archive: Path, destination: Path) -> Path:
    if archive.name.endswith(".tar.gz"):
        with tarfile.open(archive, mode="r:gz") as source:
            source.extractall(destination, filter="data")
    elif archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as source:
            source.extractall(destination)
    else:
        raise ArchiveSmokeError(f"unsupported archive format: {archive}")
    roots = [path for path in destination.iterdir() if path.is_dir()]
    if len(roots) != 1:
        raise ArchiveSmokeError(
            f"archive must extract one top-level directory, found {roots}"
        )
    return roots[0]


def without_python(environment: dict[str, str]) -> dict[str, str]:
    result = {
        key: value
        for key, value in environment.items()
        if not key.upper().startswith(("PYTHON", "VIRTUAL_ENV", "CONDA"))
    }
    return result


def assert_python_unavailable(environment: dict[str, str]) -> None:
    search_path = environment.get("PATH", "")
    found = {
        name: shutil.which(name, path=search_path)
        for name in ("python", "python3", "py")
    }
    found = {name: path for name, path in found.items() if path}
    if found:
        raise ArchiveSmokeError(
            f"restricted native smoke PATH still exposes Python: {found}"
        )


def posix_tools(directory: Path) -> Path:
    directory.mkdir()
    required = (
        "bash",
        "cat",
        "chmod",
        "cp",
        "dirname",
        "git",
        "ln",
        "mkdir",
        "mv",
        "readlink",
        "rm",
        "sed",
    )
    for name in required:
        source = shutil.which(name)
        if source is None:
            raise ArchiveSmokeError(f"required native smoke tool is missing: {name}")
        (directory / name).symlink_to(Path(source).resolve())
    return directory


def windows_tool_path() -> str:
    paths: list[str] = []
    for name in ("bash.exe", "git.exe"):
        executable = shutil.which(name)
        if executable is None:
            raise ArchiveSmokeError(
                f"required Windows adapter smoke tool is missing: {name}"
            )
        parent = str(Path(executable).resolve().parent)
        if parent not in paths:
            paths.append(parent)
    return os.pathsep.join(paths)


def installer_environment(tool_path: str) -> dict[str, str]:
    environment = without_python(dict(os.environ))
    environment["PATH"] = tool_path
    assert_python_unavailable(environment)
    return environment


def run_installer(
    extracted: Path,
    *,
    prefix: Path,
    target: str,
    environment: dict[str, str],
) -> subprocess.CompletedProcess[bytes]:
    if package_native.target_contract(target).executable_suffix:
        powershell = shutil.which("pwsh") or shutil.which("powershell")
        if powershell is None:
            raise ArchiveSmokeError("PowerShell is required for the Windows installer smoke")
        command = [
            str(Path(powershell).resolve()),
            "-NoProfile",
            "-File",
            str(extracted / "install.ps1"),
            "-Prefix",
            str(prefix),
        ]
    else:
        command = [
            "/bin/sh",
            str(extracted / "install.sh"),
            "--prefix",
            str(prefix),
        ]
    return subprocess.run(
        command,
        check=False,
        capture_output=True,
        env=environment,
        timeout=30,
    )


def require_success(
    completed: subprocess.CompletedProcess[bytes],
    label: str,
) -> None:
    if completed.returncode != 0:
        raise ArchiveSmokeError(
            f"{label} failed with {completed.returncode}: "
            f"stdout={completed.stdout!r} stderr={completed.stderr!r}"
        )


def installed_binary(prefix: Path, target: str) -> Path:
    suffix = package_native.target_contract(target).executable_suffix
    return prefix / "bin" / f"uni-edit{suffix}"


def adapter_doctor_smoke(
    command: str,
    *,
    workspace: Path,
    environment: dict[str, str],
) -> list[str]:
    passed = []
    for adapter in ("claude", "cursor", "opencode", "gemini", "codex"):
        completed, _ = native_smoke.run_command(
            command,
            ["doctor", "--adapter", adapter, "--json"],
            cwd=workspace,
            environment=environment,
        )
        native_smoke.require_success(completed, f"installed {adapter} doctor")
        payload = native_smoke.json_stdout(
            completed,
            f"installed {adapter} doctor",
        )
        adapter_payload = payload.get("adapter")
        if not isinstance(adapter_payload, dict):
            raise ArchiveSmokeError(f"{adapter} doctor omitted adapter evidence")
        if adapter_payload.get("name") != adapter:
            raise ArchiveSmokeError(
                f"{adapter} doctor selected {adapter_payload.get('name')!r}"
            )
        if adapter_payload.get("artifact_issues") != []:
            raise ArchiveSmokeError(
                f"{adapter} doctor reported artifact issues: "
                f"{adapter_payload.get('artifact_issues')!r}"
            )
        passed.append(adapter)
    return passed


def hook_wrapper_command(prefix: Path, target: str) -> list[str]:
    hooks = prefix / "share" / "uni-edit" / "hooks"
    if package_native.target_contract(target).executable_suffix:
        command_processor = os.environ.get("COMSPEC") or shutil.which("cmd.exe")
        if not command_processor:
            raise ArchiveSmokeError("cmd.exe is required for the Windows hook smoke")
        return [
            str(Path(command_processor).resolve()),
            "/d",
            "/c",
            str(hooks / "run-hook.cmd"),
            "pre-tool-guard",
        ]
    return [str(hooks / "pre-tool-guard")]


def native_hook_smoke(
    binary: Path,
    *,
    prefix: Path,
    target: str,
    workspace: Path,
    environment: dict[str, str],
) -> None:
    hooks = prefix / "share" / "uni-edit" / "hooks"
    for asset in hooks.iterdir():
        if asset.is_file() and "python" in asset.read_text(encoding="utf-8").lower():
            raise ArchiveSmokeError(f"installed hook still references Python: {asset.name}")

    managed_path = workspace / "hook-managed.txt"
    managed_path.write_bytes(b"managed\n")
    payload = json.dumps(
        {
            "tool_name": "Edit",
            "tool_input": {"file_path": str(managed_path)},
        }
    ).encode()
    commands = {
        "native transport": [str(binary), "__hook", "pre-tool-guard"],
        "installed wrapper": hook_wrapper_command(prefix, target),
    }
    responses: dict[str, object] = {}
    for label, command in commands.items():
        completed = subprocess.run(
            command,
            input=payload,
            cwd=workspace,
            env=environment,
            check=False,
            capture_output=True,
            timeout=10,
        )
        require_success(completed, f"installed hook {label}")
        response = json.loads(completed.stdout)
        if response.get("hookSpecificOutput", {}).get("permissionDecision") != "deny":
            raise ArchiveSmokeError(
                f"installed hook {label} did not deny managed Edit: {response!r}"
            )
        responses[label] = response
    if responses["native transport"] != responses["installed wrapper"]:
        raise ArchiveSmokeError("installed hook wrapper changed the native hook response")


def typed_server_smoke(
    *,
    prefix: Path,
    target: str,
    workspace: Path,
    environment: dict[str, str],
) -> None:
    """Certify the installed typed MCP server over real stdio.

    A missing or broken installed uni-edit-mcp is a hard failure: the typed
    surface is part of the certified product, so the smoke must fail closed
    instead of reporting a soft flag (ADR-0064 repair round).
    """
    suffix = package_native.target_contract(target).executable_suffix
    mcp_binary = prefix / "bin" / f"uni-edit-mcp{suffix}"
    if not mcp_binary.is_file():
        raise ArchiveSmokeError(f"installer did not publish typed server: {mcp_binary}")
    requests = "\n".join(
        [
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": {},
                        "clientInfo": {"name": "archive-smoke", "version": "0"},
                    },
                }
            ),
            json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        ]
    ) + "\n"
    try:
        completed = subprocess.run(
            [str(mcp_binary.resolve())],
            input=requests.encode(),
            cwd=workspace,
            env=environment,
            check=False,
            capture_output=True,
            timeout=15,
        )
    except subprocess.TimeoutExpired as error:
        raise ArchiveSmokeError(f"installed typed server did not exit: {error}") from error
    require_success(completed, "installed typed server handshake")
    responses: dict[object, dict[str, object]] = {}
    for line in completed.stdout.decode("utf-8", "replace").splitlines():
        if not line.strip():
            continue
        try:
            parsed = json.loads(line)
        except json.JSONDecodeError as error:
            raise ArchiveSmokeError(
                f"installed typed server emitted a non-JSON line: {line!r}"
            ) from error
        if isinstance(parsed, dict) and "id" in parsed:
            responses[parsed["id"]] = parsed
    initialize = responses.get(1)
    initialize_result = initialize.get("result") if isinstance(initialize, dict) else None
    if not isinstance(initialize_result, dict):
        raise ArchiveSmokeError(f"installed typed server answered initialize: {initialize!r}")
    server_info = initialize_result.get("serverInfo")
    if not isinstance(server_info, dict) or server_info.get("name") != "uni-edit":
        raise ArchiveSmokeError(
            f"installed typed server reported serverInfo: {server_info!r}"
        )
    listing = responses.get(2)
    listing_result = listing.get("result") if isinstance(listing, dict) else None
    if not isinstance(listing_result, dict):
        raise ArchiveSmokeError(f"installed typed server answered tools/list: {listing!r}")
    tools = listing_result.get("tools")
    if not isinstance(tools, list):
        raise ArchiveSmokeError(f"installed typed server tools/list result: {listing!r}")
    names = {tool.get("name") for tool in tools if isinstance(tool, dict)}
    required = {"uni_edit_read", "uni_edit_replace"}
    missing = required - names
    if missing:
        raise ArchiveSmokeError(
            f"installed typed server is missing required tools: {sorted(missing)}"
        )


def certify_archive(archive: Path, *, performance: bool) -> dict[str, object]:
    version = package_native.repository_version()
    target = infer_target(archive, version)
    package_summary = package_native.validate_archive(
        archive,
        version=version,
        target=target,
    )
    validate_sidecar(archive)

    with tempfile.TemporaryDirectory(prefix="uni-edit-archive-smoke-") as temp_dir:
        root = Path(temp_dir)
        extracted = extract_archive(archive, root / "extract")
        prefix = root / "prefix"
        if os.name == "nt":
            tools_path = windows_tool_path()
        else:
            tools_path = str(posix_tools(root / "tools"))
        install_environment = installer_environment(tools_path)
        install = run_installer(
            extracted,
            prefix=prefix,
            target=target,
            environment=install_environment,
        )
        require_success(install, "archive installer")

        stable = installed_binary(prefix, target)
        if not stable.is_file():
            raise ArchiveSmokeError(f"installer did not publish stable binary: {stable}")
        command = str(stable.resolve())
        product_environment = without_python(dict(os.environ))
        product_environment.pop("UNI_EDIT_NATIVE_BIN", None)
        product_environment["PATH"] = os.pathsep.join(
            [str(prefix / "bin"), tools_path]
        )
        assert_python_unavailable(product_environment)

        workspace = root / "workspace"
        workspace.mkdir()
        functional = native_smoke.certify_functional(
            command,
            workspace=workspace,
            environment=product_environment,
            version=version,
        )
        adapters = adapter_doctor_smoke(
            command,
            workspace=workspace,
            environment=product_environment,
        )
        native_hook_smoke(
            stable,
            prefix=prefix,
            target=target,
            workspace=workspace,
            environment=product_environment,
        )
        typed_server_smoke(
            prefix=prefix,
            target=target,
            workspace=workspace,
            environment=product_environment,
        )
        evidence: dict[str, object] = {
            **package_summary,
            **functional,
            "adapters": adapters,
            "checksum": True,
            "hook_wrapper": True,
            "installed_path": command,
            "installer": "powershell" if os.name == "nt" else "sh",
            "native_hook": True,
            "python_on_path": False,
        }
        if performance:
            evidence.update(
                native_smoke.certify_performance(
                    command,
                    workspace=workspace,
                    environment=product_environment,
                )
            )
        return evidence


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Install and certify one shipped uni-edit native archive"
    )
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--archive", type=Path)
    source.add_argument(
        "--dist",
        type=Path,
        help="directory containing the target archive and its checksum sidecar",
    )
    parser.add_argument("--target", choices=sorted(package_native.SUPPORTED_TARGETS))
    parser.add_argument("--performance", action="store_true")
    return parser


def requested_archive(
    *,
    archive: Path | None,
    dist: Path | None,
    target: str | None,
) -> Path:
    if archive is not None:
        if target is not None:
            raise ArchiveSmokeError("--target is only valid with --dist")
        return archive.resolve()
    if dist is None or target is None:
        raise ArchiveSmokeError("--dist requires --target")
    version = package_native.repository_version()
    return (dist / package_native.archive_filename(version, target)).resolve()


def main() -> int:
    args = build_parser().parse_args()
    try:
        archive = requested_archive(
            archive=args.archive,
            dist=args.dist,
            target=args.target,
        )
        evidence = certify_archive(archive, performance=args.performance)
    except (
        ArchiveSmokeError,
        native_smoke.CertificationError,
        package_native.NativePackageError,
        OSError,
        subprocess.TimeoutExpired,
        tarfile.TarError,
        zipfile.BadZipFile,
        json.JSONDecodeError,
    ) as error:
        print(f"native archive smoke failed: {error}")
        return 1
    evidence["ok"] = True
    print(json.dumps(evidence, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
