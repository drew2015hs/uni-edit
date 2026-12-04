from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import time
import tomllib


ROOT = Path(__file__).resolve().parents[1]
STARTUP_SAMPLES = 7
MAX_STARTUP_MEDIAN_SECONDS = 1.0
MAX_LARGE_READ_SECONDS = 10.0
MAX_WRITE_SECONDS = 10.0
MAX_HELP_BYTES = 16 * 1024
MAX_AGENT_BYTES = 64 * 1024
LARGE_READ_BYTES = 5 * 1024 * 1024
WRITE_BYTES = 1 * 1024 * 1024


class CertificationError(RuntimeError):
    """The native installed-binary contract did not hold."""


def binary_path(raw: Path) -> Path:
    candidate = raw
    if os.name == "nt" and candidate.suffix.lower() != ".exe":
        candidate = Path(f"{candidate}.exe")
    candidate = candidate.resolve()
    if not candidate.is_file():
        raise CertificationError(f"native binary was not found at {candidate}")
    return candidate


def cargo_version() -> str:
    payload = tomllib.loads((ROOT / "crates" / "uni-edit-core" / "Cargo.toml").read_text(encoding="utf-8"))
    value = payload.get("package", {}).get("version")
    if not isinstance(value, str) or not value:
        raise CertificationError("crates/uni-edit-core/Cargo.toml has no package version")
    return value


def child_environment(bin_dir: Path) -> dict[str, str]:
    environment = os.environ.copy()
    for name in ("PYTHONHOME", "PYTHONPATH", "VIRTUAL_ENV", "CONDA_PREFIX"):
        environment.pop(name, None)
    environment["PATH"] = str(bin_dir)
    return environment


def run_command(
    command: str,
    args: list[str],
    *,
    cwd: Path,
    environment: dict[str, str],
    stdin: bytes | None = None,
    timeout: float = 30.0,
) -> tuple[subprocess.CompletedProcess[bytes], float]:
    started = time.perf_counter()
    result = subprocess.run(
        [command, *args],
        cwd=cwd,
        env=environment,
        input=stdin,
        capture_output=True,
        check=False,
        timeout=timeout,
    )
    return result, time.perf_counter() - started


def require_success(
    result: subprocess.CompletedProcess[bytes],
    label: str,
) -> None:
    if result.returncode != 0:
        raise CertificationError(
            f"{label} failed: rc={result.returncode} "
            f"stdout={result.stdout!r} stderr={result.stderr!r}"
        )


def json_stdout(result: subprocess.CompletedProcess[bytes], label: str) -> dict[str, object]:
    require_success(result, label)
    try:
        payload = json.loads(result.stdout)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise CertificationError(f"{label} emitted invalid JSON: {error}") from error
    if not isinstance(payload, dict):
        raise CertificationError(f"{label} JSON must be an object")
    return payload


def install_binary(source: Path, bin_dir: Path) -> Path:
    suffix = ".exe" if os.name == "nt" else ""
    installed = bin_dir / f"uni-edit{suffix}"
    shutil.copy2(source, installed)
    if os.name != "nt":
        installed.chmod(installed.stat().st_mode | 0o111)
    typed_source = source.with_name(f"uni-edit-mcp{suffix}")
    if typed_source.is_file():
        typed_installed = bin_dir / f"uni-edit-mcp{suffix}"
        shutil.copy2(typed_source, typed_installed)
        if os.name != "nt":
            typed_installed.chmod(typed_installed.stat().st_mode | 0o111)
    return installed


def write_config(workspace: Path) -> None:
    (workspace / ".uni-edit.toml").write_bytes(
        b'[defaults]\nencoding = "utf-8"\nnewline = "preserve"\nmanaged = true\n'
    )


def certify_functional(
    command: str,
    *,
    workspace: Path,
    environment: dict[str, str],
    version: str,
) -> dict[str, object]:
    version_result, _ = run_command(
        command,
        ["--version"],
        cwd=workspace,
        environment=environment,
    )
    require_success(version_result, "installed version")
    expected_version = f"uni-edit {version}\n".encode()
    if version_result.stdout != expected_version or version_result.stderr:
        raise CertificationError(
            f"installed version mismatch: expected={expected_version!r} "
            f"stdout={version_result.stdout!r} stderr={version_result.stderr!r}"
        )

    help_result, _ = run_command(
        command,
        ["--help"],
        cwd=workspace,
        environment=environment,
    )
    require_success(help_result, "installed help")
    if b"usage: uni-edit" not in help_result.stdout:
        raise CertificationError("installed help omitted the public usage line")
    if len(help_result.stdout) > MAX_HELP_BYTES:
        raise CertificationError(
            f"root help exceeded {MAX_HELP_BYTES} bytes: {len(help_result.stdout)}"
        )

    write_config(workspace)
    target = workspace / "smoke.txt"
    target.write_bytes(b"before\n")
    read_result, _ = run_command(
        command,
        ["read", "smoke.txt", "--agent"],
        cwd=workspace,
        environment=environment,
    )
    read_payload = json_stdout(read_result, "installed read")
    revision = read_payload.get("revision")
    if not isinstance(revision, str) or len(revision) != 64:
        raise CertificationError("installed read omitted a SHA-256 revision")

    replace_result, _ = run_command(
        command,
        [
            "replace",
            "smoke.txt",
            "--old",
            "before",
            "--new",
            "after",
            "--expect-hash",
            revision,
            "--agent",
        ],
        cwd=workspace,
        environment=environment,
    )
    replace_payload = json_stdout(replace_result, "installed replace")
    if replace_payload.get("ok") is not True or target.read_bytes() != b"after\n":
        raise CertificationError("installed replace did not publish exact verified bytes")

    return {
        "help_bytes": len(help_result.stdout),
        "functional_read": True,
        "functional_write": True,
    }


def typed_payload(response: dict[str, object]) -> object:
    """Return the payload of a typed tool result in any content mode.

    ADR-0074: the default `text` mode sends no structuredContent; the first
    line of content[0].text is a JSON object - the read metadata line, or the
    whole compact payload of every other result.
    """
    result = response.get("result")
    if not isinstance(result, dict):
        return None
    structured = result.get("structuredContent")
    if isinstance(structured, dict):
        return structured
    content = result.get("content")
    if not isinstance(content, list) or not content:
        return None
    first = content[0]
    text = first.get("text") if isinstance(first, dict) else None
    if not isinstance(text, str) or not text:
        return None
    try:
        return json.loads(text.splitlines()[0])
    except ValueError:
        return None


def typed_is_error(response: dict[str, object]) -> bool:
    result = response.get("result")
    return isinstance(result, dict) and result.get("isError") is True


def certify_typed(bin_dir: Path, environment: dict[str, str]) -> dict[str, object]:
    suffix = ".exe" if os.name == "nt" else ""
    mcp = bin_dir / f"uni-edit-mcp{suffix}"
    if not mcp.is_file():
        return {
            "typed_handshake": False,
            "typed_absolute_roundtrip": False,
            "typed_relative_rejected": False,
        }

    def tool_call(request_id: int, name: str, arguments: dict[str, object]) -> dict[str, object]:
        return {
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        }

    with tempfile.TemporaryDirectory(prefix="uni-edit-typed-smoke-") as temp_dir:
        workspace = Path(temp_dir)
        write_config(workspace)
        target = workspace / "smoke.txt"
        target.write_bytes(b"before\n")
        abs_target = str(target.resolve())

        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
            tool_call(2, "uni_edit_read", {"file": abs_target, "lines": "1-1"}),
            tool_call(3, "uni_edit_read", {"file": "smoke.txt", "lines": "1-1"}),
        ]
        # Replace is filled after we know the revision from the absolute read.
        # Send handshake + absolute read + relative reject first, then a second
        # process for replace so the revision stays fresh without parsing mid-stream.
        first_batch = (
            "".join(json.dumps(item) + chr(10) for item in requests)
        ).encode()
        completed = subprocess.run(
            [str(mcp)],
            input=first_batch,
            capture_output=True,
            timeout=20,
            env=environment,
            cwd=str(workspace.parent),
        )
        if completed.returncode != 0:
            raise CertificationError(
                f"typed smoke failed: returncode={completed.returncode} "
                f"stderr={completed.stderr!r}"
            )
        try:
            lines = [
                json.loads(line)
                for line in completed.stdout.decode("utf-8").splitlines()
                if line.strip()
            ]
        except (ValueError, UnicodeDecodeError) as error:
            raise CertificationError(f"typed smoke produced invalid JSON: {error}") from error
        if len(lines) < 3:
            raise CertificationError(
                f"typed smoke returned too few responses: {completed.stdout!r}"
            )
        handshake, absolute_read, relative_read = lines[0], lines[1], lines[2]
        if handshake.get("result", {}).get("serverInfo", {}).get("name") != "uni-edit":
            raise CertificationError("typed handshake returned unexpected server info")

        absolute_payload = typed_payload(absolute_read)
        if not isinstance(absolute_payload, dict) or typed_is_error(absolute_read):
            raise CertificationError(f"typed absolute read failed: {absolute_read!r}")
        revision = absolute_payload.get("revision")
        if not isinstance(revision, str) or len(revision) != 64:
            raise CertificationError("typed absolute read omitted a SHA-256 revision")

        relative_payload = typed_payload(relative_read)
        if (
            not isinstance(relative_payload, dict)
            or not typed_is_error(relative_read)
            or relative_payload.get("error") != "relative_path_rejected"
        ):
            raise CertificationError(
                f"typed relative path was not rejected: {relative_read!r}"
            )

        replace_batch = (
            json.dumps(
                tool_call(
                    4,
                    "uni_edit_replace",
                    {
                        "file": abs_target,
                        "old": "before\n",
                        "new": "after\n",
                        "expect_hash": revision,
                    },
                )
            )
            + chr(10)
        ).encode()
        completed = subprocess.run(
            [str(mcp)],
            input=replace_batch,
            capture_output=True,
            timeout=20,
            env=environment,
            cwd=str(workspace.parent),
        )
        if completed.returncode != 0:
            raise CertificationError(
                f"typed replace smoke failed: returncode={completed.returncode} "
                f"stderr={completed.stderr!r}"
            )
        try:
            replace_response = json.loads(completed.stdout.decode("utf-8").splitlines()[0])
        except (ValueError, IndexError, UnicodeDecodeError) as error:
            raise CertificationError(f"typed replace smoke produced no JSON: {error}") from error
        replace_payload = typed_payload(replace_response)
        if (
            not isinstance(replace_payload, dict)
            or typed_is_error(replace_response)
            or replace_payload.get("ok") is not True
            or target.read_bytes() != b"after\n"
        ):
            raise CertificationError(
                f"typed absolute replace did not publish verified bytes: {replace_response!r}"
            )

    return {
        "typed_handshake": True,
        "typed_absolute_roundtrip": True,
        "typed_relative_rejected": True,
    }


def certify_performance(
    command: str,
    *,
    workspace: Path,
    environment: dict[str, str],
) -> dict[str, object]:
    startup_samples: list[float] = []
    for _ in range(STARTUP_SAMPLES):
        result, elapsed = run_command(
            command,
            ["--version"],
            cwd=workspace,
            environment=environment,
        )
        require_success(result, "startup sample")
        startup_samples.append(elapsed)
    startup_median = statistics.median(startup_samples)
    if startup_median > MAX_STARTUP_MEDIAN_SECONDS:
        raise CertificationError(
            f"startup median {startup_median:.3f}s exceeded "
            f"{MAX_STARTUP_MEDIAN_SECONDS:.3f}s"
        )

    large = workspace / "large.txt"
    prefix = b"payload line\n"
    repeats = max(1, LARGE_READ_BYTES // len(prefix))
    large.write_bytes(prefix * repeats + b"UNIQUE_NEEDLE\n")
    read_result, read_elapsed = run_command(
        command,
        ["read", "large.txt", "--find", "UNIQUE_NEEDLE", "--context", "1", "--agent"],
        cwd=workspace,
        environment=environment,
        timeout=MAX_LARGE_READ_SECONDS + 5.0,
    )
    read_payload = json_stdout(read_result, "large bounded read")
    if read_elapsed > MAX_LARGE_READ_SECONDS:
        raise CertificationError(
            f"large read {read_elapsed:.3f}s exceeded {MAX_LARGE_READ_SECONDS:.3f}s"
        )
    if len(read_result.stdout) > MAX_AGENT_BYTES:
        raise CertificationError(
            f"agent read exceeded {MAX_AGENT_BYTES} bytes: {len(read_result.stdout)}"
        )
    if read_payload.get("matches") != 1:
        raise CertificationError("large bounded read did not select the unique anchor")

    write_target = workspace / "write.txt"
    anchor = b"OLD_UNIQUE_ANCHOR"
    padding = b"x" * max(1, (WRITE_BYTES - len(anchor) - 2) // 2)
    before = padding + b"\n" + anchor + b"\n" + padding
    write_target.write_bytes(before)
    revision = hashlib.sha256(before).hexdigest()
    write_result, write_elapsed = run_command(
        command,
        [
            "replace",
            "write.txt",
            "--old",
            anchor.decode(),
            "--new",
            "NEW_UNIQUE_ANCHOR",
            "--expect-hash",
            revision,
            "--agent",
        ],
        cwd=workspace,
        environment=environment,
        timeout=MAX_WRITE_SECONDS + 5.0,
    )
    write_payload = json_stdout(write_result, "large verified write")
    if write_elapsed > MAX_WRITE_SECONDS:
        raise CertificationError(
            f"large write {write_elapsed:.3f}s exceeded {MAX_WRITE_SECONDS:.3f}s"
        )
    if write_payload.get("ok") is not True or b"NEW_UNIQUE_ANCHOR" not in write_target.read_bytes():
        raise CertificationError("large verified write did not commit the candidate")

    return {
        "startup_median_ms": round(startup_median * 1000, 3),
        "large_read_ms": round(read_elapsed * 1000, 3),
        "large_read_stdout_bytes": len(read_result.stdout),
        "write_ms": round(write_elapsed * 1000, 3),
    }


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Certify an installed native uni-edit binary")
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--performance", action="store_true")
    return parser


def main() -> int:
    args = build_parser().parse_args()
    try:
        source = binary_path(args.binary)
        version = cargo_version()
        with tempfile.TemporaryDirectory(prefix="uni-edit-native-smoke-") as temp_dir:
            root = Path(temp_dir)
            bin_dir = root / "bin"
            workspace = root / "workspace"
            bin_dir.mkdir()
            workspace.mkdir()
            installed = install_binary(source, bin_dir)
            command = str(installed)
            environment = child_environment(bin_dir)
            evidence: dict[str, object] = {
                "ok": True,
                "version": version,
                "installed_path": str(installed),
                "installed_name": installed.name,
                "binary_bytes": installed.stat().st_size,
            }
            evidence.update(
                certify_functional(
                    command,
                    workspace=workspace,
                    environment=environment,
                    version=version,
                )
            )
            evidence.update(certify_typed(bin_dir, environment))
            if args.performance:
                evidence.update(
                    certify_performance(
                        command,
                        workspace=workspace,
                        environment=environment,
                    )
                )
    except (CertificationError, OSError, subprocess.SubprocessError) as error:
        print(json.dumps({"ok": False, "error": str(error)}, ensure_ascii=False))
        return 1

    print(json.dumps(evidence, ensure_ascii=False, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
