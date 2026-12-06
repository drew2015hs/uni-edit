from __future__ import annotations

import argparse
from dataclasses import dataclass
from datetime import datetime, timezone
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import stat
import subprocess
import sys
import tarfile
import tempfile
from typing import BinaryIO, cast
import zipfile

ROOT = Path(__file__).resolve().parents[1]
if __package__ in {None, ""}:
    sys.path.insert(0, str(ROOT))

from scripts import release_checks  # noqa: E402


class NativePackageError(RuntimeError):
    """A native distribution invariant did not hold."""


@dataclass(frozen=True)
class Target:
    triple: str
    archive_suffix: str
    executable_suffix: str


SUPPORTED_TARGETS: dict[str, Target] = {
    target.triple: target
    for target in (
        Target("x86_64-unknown-linux-musl", ".tar.gz", ""),
        Target("aarch64-unknown-linux-musl", ".tar.gz", ""),
        Target("aarch64-apple-darwin", ".tar.gz", ""),
        Target("x86_64-apple-darwin", ".tar.gz", ""),
        Target("x86_64-pc-windows-msvc", ".zip", ".exe"),
    )
}

RUNTIME_FILES: tuple[str, ...] = (
    ".claude/INSTALL.md",
    ".claude-plugin/marketplace.json",
    ".claude-plugin/plugin.json",
    ".codex/INSTALL.md",
    ".cursor-plugin/plugin.json",
    ".opencode/INSTALL.md",
    ".opencode/plugins/uni-edit.js",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    "hooks/hooks-cursor.json",
    "hooks/hooks.json",
    "hooks/lib.sh",
    "hooks/post-tool-verify",
    "hooks/pre-tool-bash-guard",
    "hooks/pre-tool-guard",
    "hooks/run-hook.cmd",
    "hooks/session-start",
    "package.json",
    "skills/using-uni-edit/BOOTSTRAP.md",
    "skills/using-uni-edit/REFERENCE.md",
    "skills/using-uni-edit/SKILL.md",
)

EXECUTABLE_RUNTIME_FILES: frozenset[str] = frozenset(
    {
        "hooks/post-tool-verify",
        "hooks/pre-tool-bash-guard",
        "hooks/pre-tool-guard",
        "hooks/run-hook.cmd",
        "hooks/session-start",
    }
)


@dataclass(frozen=True)
class ArchiveEntry:
    data: bytes
    mode: int


def target_contract(triple: str) -> Target:
    try:
        return SUPPORTED_TARGETS[triple]
    except KeyError as error:
        raise NativePackageError(
            f"unsupported native target {triple!r}; expected one of "
            f"{sorted(SUPPORTED_TARGETS)}"
        ) from error


def archive_stem(version: str, target: str) -> str:
    return f"uni-edit-{version}-{target}"


def archive_filename(version: str, target: str) -> str:
    contract = target_contract(target)
    return f"{archive_stem(version, target)}{contract.archive_suffix}"


def repository_version(root: Path = ROOT) -> str:
    try:
        return release_checks.check_repository(root)
    except release_checks.ReleaseCheckError as error:
        raise NativePackageError(str(error)) from error


def validate_binary(
    binary: Path,
    version: str,
    target: str,
    product: str = "uni-edit",
) -> None:
    contract = target_contract(target)
    if not binary.is_file():
        raise NativePackageError(f"native binary does not exist: {binary}")
    if contract.executable_suffix and binary.suffix.lower() != contract.executable_suffix:
        raise NativePackageError(
            f"{target} binary must end with {contract.executable_suffix}: {binary}"
        )
    try:
        completed = subprocess.run(
            [str(binary), "--version"],
            check=False,
            capture_output=True,
            timeout=10,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise NativePackageError(f"could not execute native binary {binary}: {error}") from error
    expected = f"{product} {version}\n".encode()
    if completed.returncode != 0 or completed.stdout != expected or completed.stderr:
        raise NativePackageError(
            "native binary version mismatch: "
            f"expected={expected!r} returncode={completed.returncode} "
            f"stdout={completed.stdout!r} stderr={completed.stderr!r}"
        )


def typed_server(binary: Path, executable_suffix: str) -> Path:
    mcp = binary.with_name(f"uni-edit-mcp{executable_suffix}")
    if not mcp.is_file():
        raise NativePackageError(f"typed server binary does not exist: {mcp}")
    return mcp


def runtime_entries(
    binary: Path,
    *,
    root: Path,
    version: str,
    target: str,
) -> dict[str, ArchiveEntry]:
    contract = target_contract(target)
    entries: dict[str, ArchiveEntry] = {
        "VERSION": ArchiveEntry(f"{version}\n".encode(), 0o644),
        "TARGET": ArchiveEntry(f"{target}\n".encode(), 0o644),
        "LICENSE": ArchiveEntry((root / "LICENSE").read_bytes(), 0o644),
        "THIRD-PARTY-LICENSES.txt": ArchiveEntry(
            (root / "THIRD-PARTY-LICENSES.txt").read_bytes(),
            0o644,
        ),
        "README.md": ArchiveEntry((root / "README.md").read_bytes(), 0o644),
        "install.sh": ArchiveEntry((root / "packaging" / "install.sh").read_bytes(), 0o755),
        "install.ps1": ArchiveEntry(
            (root / "packaging" / "install.ps1").read_bytes(),
            0o644,
        ),
        f"bin/uni-edit{contract.executable_suffix}": ArchiveEntry(
            binary.read_bytes(),
            0o755,
        ),
        f"bin/uni-edit-mcp{contract.executable_suffix}": ArchiveEntry(
            typed_server(binary, contract.executable_suffix).read_bytes(),
            0o755,
        ),
    }
    for relative in RUNTIME_FILES:
        source = root / relative
        if not source.is_file():
            raise NativePackageError(f"required runtime asset is missing: {relative}")
        mode = 0o755 if relative in EXECUTABLE_RUNTIME_FILES else 0o644
        entries[f"share/uni-edit/{relative}"] = ArchiveEntry(source.read_bytes(), mode)
    return entries


def directory_names(file_names: set[str]) -> set[str]:
    directories: set[str] = set()
    for name in file_names:
        parent = PurePosixPath(name).parent
        while parent != PurePosixPath("."):
            directories.add(parent.as_posix())
            parent = parent.parent
    return directories


def epoch_value(raw: int | None) -> int:
    if raw is not None:
        epoch = raw
    else:
        text = os.environ.get("SOURCE_DATE_EPOCH", "0")
        try:
            epoch = int(text)
        except ValueError as error:
            raise NativePackageError(f"invalid SOURCE_DATE_EPOCH: {text!r}") from error
    if epoch < 0:
        raise NativePackageError("SOURCE_DATE_EPOCH must be non-negative")
    return epoch


def write_tar_gz(
    destination: Path,
    *,
    top: str,
    entries: dict[str, ArchiveEntry],
    epoch: int,
) -> None:
    names = {f"{top}/{name}" for name in entries}
    directories = directory_names(names)
    with destination.open("wb") as raw:
        with gzip.GzipFile(
            filename="",
            mode="wb",
            compresslevel=9,
            fileobj=raw,
            mtime=epoch,
        ) as compressed:
            with tarfile.open(
                mode="w",
                fileobj=cast(BinaryIO, compressed),
                format=tarfile.USTAR_FORMAT,
            ) as archive:
                for name in sorted(directories):
                    info = tarfile.TarInfo(name)
                    info.type = tarfile.DIRTYPE
                    info.mode = 0o755
                    info.uid = 0
                    info.gid = 0
                    info.uname = "root"
                    info.gname = "root"
                    info.mtime = epoch
                    archive.addfile(info)
                for relative, entry in sorted(entries.items()):
                    name = f"{top}/{relative}"
                    info = tarfile.TarInfo(name)
                    info.size = len(entry.data)
                    info.mode = entry.mode
                    info.uid = 0
                    info.gid = 0
                    info.uname = "root"
                    info.gname = "root"
                    info.mtime = epoch
                    archive.addfile(info, fileobj=io.BytesIO(entry.data))


def zip_timestamp(epoch: int) -> tuple[int, int, int, int, int, int]:
    minimum = int(datetime(1980, 1, 1, tzinfo=timezone.utc).timestamp())
    maximum = int(datetime(2107, 12, 31, 23, 59, 58, tzinfo=timezone.utc).timestamp())
    bounded = min(max(epoch, minimum), maximum)
    value = datetime.fromtimestamp(bounded, tz=timezone.utc)
    return (value.year, value.month, value.day, value.hour, value.minute, value.second)


def zip_info(name: str, *, mode: int, epoch: int, directory: bool) -> zipfile.ZipInfo:
    archive_name = f"{name}/" if directory else name
    info = zipfile.ZipInfo(archive_name, date_time=zip_timestamp(epoch))
    info.create_system = 3
    file_type = stat.S_IFDIR if directory else stat.S_IFREG
    info.external_attr = (file_type | mode) << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    return info


def write_zip(
    destination: Path,
    *,
    top: str,
    entries: dict[str, ArchiveEntry],
    epoch: int,
) -> None:
    names = {f"{top}/{name}" for name in entries}
    directories = directory_names(names)
    with zipfile.ZipFile(
        destination,
        mode="w",
        compression=zipfile.ZIP_DEFLATED,
        compresslevel=9,
        strict_timestamps=True,
    ) as archive:
        for name in sorted(directories):
            archive.writestr(
                zip_info(name, mode=0o755, epoch=epoch, directory=True),
                b"",
                compress_type=zipfile.ZIP_DEFLATED,
                compresslevel=9,
            )
        for relative, entry in sorted(entries.items()):
            archive.writestr(
                zip_info(
                    f"{top}/{relative}",
                    mode=entry.mode,
                    epoch=epoch,
                    directory=False,
                ),
                entry.data,
                compress_type=zipfile.ZIP_DEFLATED,
                compresslevel=9,
            )


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def expected_paths(version: str, target: str) -> tuple[set[str], dict[str, int]]:
    contract = target_contract(target)
    top = archive_stem(version, target)
    relative_modes = {
        "VERSION": 0o644,
        "TARGET": 0o644,
        "LICENSE": 0o644,
        "THIRD-PARTY-LICENSES.txt": 0o644,
        "README.md": 0o644,
        "install.sh": 0o755,
        "install.ps1": 0o644,
        f"bin/uni-edit{contract.executable_suffix}": 0o755,
        f"bin/uni-edit-mcp{contract.executable_suffix}": 0o755,
    }
    for relative in RUNTIME_FILES:
        relative_modes[f"share/uni-edit/{relative}"] = (
            0o755 if relative in EXECUTABLE_RUNTIME_FILES else 0o644
        )
    files = {f"{top}/{name}" for name in relative_modes}
    modes = {f"{top}/{name}": mode for name, mode in relative_modes.items()}
    directories = {f"{name}/" for name in directory_names(files)}
    return files | directories, modes


def validate_archive(path: Path, *, version: str, target: str) -> dict[str, object]:
    contract = target_contract(target)
    expected, expected_modes = expected_paths(version, target)
    contents: dict[str, bytes] = {}
    modes: dict[str, int] = {}
    names: list[str] = []

    if path.name != archive_filename(version, target):
        raise NativePackageError(
            f"native archive name mismatch: expected {archive_filename(version, target)!r}, "
            f"got {path.name!r}"
        )
    if contract.archive_suffix == ".tar.gz":
        with tarfile.open(path, mode="r:gz") as archive:
            for member in archive.getmembers():
                name = f"{member.name.rstrip('/')}/" if member.isdir() else member.name
                names.append(name)
                if member.issym() or member.islnk() or not (member.isdir() or member.isfile()):
                    raise NativePackageError(f"unsupported tar member type: {member.name}")
                modes[name.rstrip("/")] = member.mode & 0o777
                if member.isfile():
                    stream = archive.extractfile(member)
                    if stream is None:
                        raise NativePackageError(f"could not read tar member: {member.name}")
                    contents[name] = stream.read()
    else:
        with zipfile.ZipFile(path) as archive:
            for info in archive.infolist():
                name = info.filename
                names.append(name)
                modes[name.rstrip("/")] = (info.external_attr >> 16) & 0o777
                if not info.is_dir():
                    contents[name] = archive.read(info)

    if len(names) != len(set(names)):
        raise NativePackageError("native archive contains duplicate paths")
    actual = set(names)
    if actual != expected:
        raise NativePackageError(
            "native archive path mismatch: "
            f"missing={sorted(expected - actual)} unexpected={sorted(actual - expected)}"
        )
    for name, expected_mode in expected_modes.items():
        if modes.get(name) != expected_mode:
            raise NativePackageError(
                f"native archive mode mismatch for {name}: "
                f"expected={oct(expected_mode)} actual={oct(modes.get(name, -1))}"
            )
    for name in actual:
        pure = PurePosixPath(name.rstrip("/"))
        if pure.is_absolute() or ".." in pure.parts:
            raise NativePackageError(f"unsafe native archive path: {name}")

    top = archive_stem(version, target)
    if contents[f"{top}/VERSION"] != f"{version}\n".encode():
        raise NativePackageError("native archive VERSION content mismatch")
    if contents[f"{top}/TARGET"] != f"{target}\n".encode():
        raise NativePackageError("native archive TARGET content mismatch")
    forbidden = [
        name
        for name in actual
        if "/src/uni_edit/" in name
        or "/reference/python/" in name
        or "/tests/" in name
        or "__pycache__" in name
        or name.endswith(".pyc")
    ]
    if forbidden:
        raise NativePackageError(
            f"native archive contains development or Python runtime files: {forbidden}"
        )
    return {
        "archive": path.name,
        "sha256": sha256(path),
        "target": target,
        "version": version,
        "files": len(contents),
    }


def build_archive(
    binary: Path,
    *,
    target: str,
    output_dir: Path,
    root: Path = ROOT,
    epoch: int | None = None,
) -> tuple[Path, Path]:
    version = repository_version(root)
    validate_binary(binary, version, target)
    validate_binary(
        typed_server(binary, target_contract(target).executable_suffix),
        version,
        target,
        product="uni-edit-mcp",
    )
    timestamp = epoch_value(epoch)
    entries = runtime_entries(
        binary,
        root=root,
        version=version,
        target=target,
    )
    output_dir.mkdir(parents=True, exist_ok=True)
    destination = output_dir / archive_filename(version, target)
    with tempfile.NamedTemporaryFile(
        prefix=f".{destination.name}.",
        suffix=".tmp",
        dir=output_dir,
        delete=False,
    ) as temporary:
        temporary_path = Path(temporary.name)
    try:
        contract = target_contract(target)
        if contract.archive_suffix == ".tar.gz":
            write_tar_gz(
                temporary_path,
                top=archive_stem(version, target),
                entries=entries,
                epoch=timestamp,
            )
        else:
            write_zip(
                temporary_path,
                top=archive_stem(version, target),
                entries=entries,
                epoch=timestamp,
            )
        os.replace(temporary_path, destination)
    finally:
        temporary_path.unlink(missing_ok=True)

    summary = validate_archive(destination, version=version, target=target)
    checksum = output_dir / f"{destination.name}.sha256"
    checksum_text = f"{summary['sha256']}  {destination.name}\n"
    with tempfile.NamedTemporaryFile(
        mode="w",
        encoding="ascii",
        newline="\n",
        prefix=f".{checksum.name}.",
        suffix=".tmp",
        dir=output_dir,
        delete=False,
    ) as temporary:
        checksum_temp = Path(temporary.name)
        temporary.write(checksum_text)
    try:
        os.replace(checksum_temp, checksum)
    finally:
        checksum_temp.unlink(missing_ok=True)
    return destination, checksum


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Build one deterministic uni-edit native distribution"
    )
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--target", choices=sorted(SUPPORTED_TARGETS), required=True)
    parser.add_argument("--output-dir", type=Path, default=Path("dist/native"))
    parser.add_argument("--epoch", type=int)
    return parser


def main() -> int:
    args = build_parser().parse_args()
    try:
        archive, checksum = build_archive(
            args.binary.resolve(),
            target=args.target,
            output_dir=args.output_dir.resolve(),
            epoch=args.epoch,
        )
        summary = validate_archive(
            archive,
            version=repository_version(),
            target=args.target,
        )
    except (OSError, NativePackageError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"native package failed: {error}")
        return 1
    summary["checksum"] = str(checksum)
    print(json.dumps(summary, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
