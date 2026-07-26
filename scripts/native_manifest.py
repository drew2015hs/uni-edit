from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
if __package__ in {None, ""}:
    sys.path.insert(0, str(ROOT))

from scripts import package_native  # noqa: E402


MANIFEST_NAME = "SHA256SUMS"


class NativeManifestError(RuntimeError):
    """The assembled native release set is incomplete or inconsistent."""


def expected_release_names(version: str, *, include_manifest: bool) -> set[str]:
    names: set[str] = set()
    for target in package_native.SUPPORTED_TARGETS:
        archive = package_native.archive_filename(version, target)
        names.add(archive)
        names.add(f"{archive}.sha256")
    if include_manifest:
        names.add(MANIFEST_NAME)
    return names


def validate_directory_entries(
    dist_dir: Path,
    *,
    version: str,
    include_manifest: bool,
) -> None:
    if not dist_dir.is_dir():
        raise NativeManifestError(f"native distribution directory does not exist: {dist_dir}")

    entries = list(dist_dir.iterdir())
    non_files = sorted(entry.name for entry in entries if not entry.is_file() or entry.is_symlink())
    if non_files:
        raise NativeManifestError(
            f"native distribution directory contains non-regular files: {non_files}"
        )

    expected = expected_release_names(version, include_manifest=include_manifest)
    actual = {entry.name for entry in entries}
    if actual != expected:
        raise NativeManifestError(
            "native release artifact set mismatch: "
            f"missing={sorted(expected - actual)} unexpected={sorted(actual - expected)}"
        )


def read_ascii(path: Path) -> str:
    try:
        return path.read_text(encoding="ascii")
    except UnicodeDecodeError as error:
        raise NativeManifestError(f"{path.name} is not ASCII") from error


def write_manifest(path: Path, content: str) -> None:
    with tempfile.NamedTemporaryFile(
        mode="w",
        encoding="ascii",
        newline="\n",
        prefix=f".{path.name}.",
        suffix=".tmp",
        dir=path.parent,
        delete=False,
    ) as temporary:
        temporary_path = Path(temporary.name)
        temporary.write(content)
    try:
        temporary_path.chmod(0o644)
        os.replace(temporary_path, path)
    finally:
        temporary_path.unlink(missing_ok=True)


def assemble_native_release(
    dist_dir: Path,
    *,
    version: str,
    write: bool,
) -> dict[str, object]:
    validate_directory_entries(
        dist_dir,
        version=version,
        include_manifest=(dist_dir / MANIFEST_NAME).exists(),
    )

    summaries: list[dict[str, object]] = []
    manifest_lines: list[str] = []
    for target in sorted(package_native.SUPPORTED_TARGETS):
        archive = dist_dir / package_native.archive_filename(version, target)
        summary = package_native.validate_archive(
            archive,
            version=version,
            target=target,
        )
        digest = str(summary["sha256"])
        expected_sidecar = f"{digest}  {archive.name}\n"
        sidecar = dist_dir / f"{archive.name}.sha256"
        if read_ascii(sidecar) != expected_sidecar:
            raise NativeManifestError(
                f"checksum sidecar does not match archive: {sidecar.name}"
            )
        summaries.append(summary)
        manifest_lines.append(expected_sidecar)

    manifest = dist_dir / MANIFEST_NAME
    expected_manifest = "".join(sorted(manifest_lines))
    if write:
        write_manifest(manifest, expected_manifest)

    validate_directory_entries(
        dist_dir,
        version=version,
        include_manifest=True,
    )
    if read_ascii(manifest) != expected_manifest:
        raise NativeManifestError(f"{MANIFEST_NAME} does not match the certified artifact set")

    return {
        "artifacts": summaries,
        "manifest": MANIFEST_NAME,
        "manifest_sha256": package_native.sha256(manifest),
        "targets": sorted(package_native.SUPPORTED_TARGETS),
        "version": version,
    }


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Validate and assemble the complete uni-edit native release set"
    )
    parser.add_argument("--dist", type=Path, required=True)
    parser.add_argument(
        "--write",
        action="store_true",
        help=f"atomically create or replace {MANIFEST_NAME} after validating every artifact",
    )
    return parser


def main() -> int:
    args = build_parser().parse_args()
    try:
        version = package_native.repository_version()
        summary = assemble_native_release(
            args.dist.resolve(),
            version=version,
            write=args.write,
        )
    except (
        NativeManifestError,
        package_native.NativePackageError,
        OSError,
    ) as error:
        print(f"native release assembly failed: {error}")
        return 1
    summary["ok"] = True
    print(json.dumps(summary, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
