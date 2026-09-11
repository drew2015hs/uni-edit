from __future__ import annotations

import argparse
import ast
import hashlib
import json
from pathlib import Path
import re
import tarfile
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[1]
STABLE_VERSION = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
VERSION_MIRRORS: tuple[tuple[str, tuple[object, ...]], ...] = (
    ("package.json", ("version",)),
    (".claude-plugin/plugin.json", ("version",)),
    (".claude-plugin/marketplace.json", ("plugins", 0, "version")),
    (".cursor-plugin/plugin.json", ("version",)),
)


class ReleaseCheckError(RuntimeError):
    """A release invariant did not hold."""


def source_version(root: Path = ROOT) -> str:
    source_path = root / "reference" / "python" / "src" / "uni_edit" / "__init__.py"
    tree = ast.parse(source_path.read_text(encoding="utf-8"), filename=str(source_path))
    for statement in tree.body:
        if not isinstance(statement, ast.Assign):
            continue
        if not any(isinstance(target, ast.Name) and target.id == "__version__" for target in statement.targets):
            continue
        if isinstance(statement.value, ast.Constant) and isinstance(statement.value.value, str):
            version = statement.value.value
            if not STABLE_VERSION.fullmatch(version):
                raise ReleaseCheckError(
                    f"authoritative version must be stable SemVer X.Y.Z, got {version!r}"
                )
            return version
    raise ReleaseCheckError(f"no literal __version__ assignment found in {source_path}")


def nested_value(payload: object, keys: tuple[object, ...]) -> object:
    current = payload
    for key in keys:
        if isinstance(key, int) and isinstance(current, list):
            current = current[key]
        elif isinstance(key, str) and isinstance(current, dict):
            current = current[key]
        else:
            raise ReleaseCheckError(f"cannot resolve manifest key path {keys!r}")
    return current


def rust_core_version(root: Path = ROOT) -> str:
    cargo = tomllib.loads((root / "crates" / "uni-edit-core" / "Cargo.toml").read_text(encoding="utf-8"))
    version = cargo.get("package", {}).get("version")
    if not isinstance(version, str):
        raise ReleaseCheckError("crates/uni-edit-core/Cargo.toml is missing package.version")
    return version


def check_repository(root: Path = ROOT) -> str:
    version = source_version(root)
    errors: list[str] = []

    pyproject = tomllib.loads(
        (root / "reference" / "python" / "pyproject.toml").read_text(encoding="utf-8")
    )
    project = pyproject.get("project", {})
    if project.get("version") is not None:
        errors.append("pyproject.toml must not duplicate a static project.version")
    if "version" not in project.get("dynamic", []):
        errors.append("pyproject.toml project.dynamic must include version")
    dynamic_version = (
        pyproject.get("tool", {})
        .get("setuptools", {})
        .get("dynamic", {})
        .get("version", {})
        .get("attr")
    )
    if dynamic_version != "uni_edit.__version__":
        errors.append("setuptools dynamic version must read uni_edit.__version__")
    expected_scripts = {"uni-edit-reference": "uni_edit.cli:main"}
    if project.get("scripts") != expected_scripts:
        errors.append(
            "Python distribution must publish only the uni-edit-reference "
            "console script"
        )

    for relative_path, keys in VERSION_MIRRORS:
        path = root / relative_path
        payload = json.loads(path.read_text(encoding="utf-8"))
        mirrored = nested_value(payload, keys)
        if mirrored != version:
            errors.append(f"{relative_path} has version {mirrored!r}, expected {version!r}")

    rust_version = rust_core_version(root)
    if rust_version != version:
        errors.append(
            f"crates/uni-edit-core/Cargo.toml has version {rust_version!r}, expected {version!r}"
        )

    if errors:
        raise ReleaseCheckError("; ".join(errors))
    return version


def check_tag(tag: str, version: str) -> None:
    expected = f"v{version}"
    if tag != expected:
        raise ReleaseCheckError(f"release tag must be exactly {expected!r}, got {tag!r}")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def artifact_hashes(dist_dir: Path) -> dict[str, str]:
    artifacts = sorted(
        path
        for path in dist_dir.iterdir()
        if path.is_file() and (path.suffix == ".whl" or path.name.endswith(".tar.gz"))
    )
    return {path.name: sha256(path) for path in artifacts}


def check_reproducible(first: Path, second: Path) -> None:
    first_hashes = artifact_hashes(first)
    second_hashes = artifact_hashes(second)
    if not first_hashes:
        raise ReleaseCheckError(f"no wheel or sdist artifacts found in {first}")
    if first_hashes != second_hashes:
        raise ReleaseCheckError(
            "repeat builds differ: "
            f"first={json.dumps(first_hashes, sort_keys=True)} "
            f"second={json.dumps(second_hashes, sort_keys=True)}"
        )


def require_members(names: set[str], required_suffixes: tuple[str, ...], label: str) -> None:
    missing = [
        suffix
        for suffix in required_suffixes
        if not any(name.endswith(suffix) for name in names)
    ]
    if missing:
        raise ReleaseCheckError(f"{label} is missing required members: {missing}")


def check_artifacts(dist_dir: Path, version: str) -> None:
    wheel_path = dist_dir / f"uni_edit-{version}-py3-none-any.whl"
    sdist_path = dist_dir / f"uni_edit-{version}.tar.gz"
    expected = {wheel_path.name, sdist_path.name}
    actual = set(artifact_hashes(dist_dir))
    if actual != expected:
        raise ReleaseCheckError(f"expected artifacts {sorted(expected)}, got {sorted(actual)}")

    with zipfile.ZipFile(wheel_path) as archive:
        wheel_names = set(archive.namelist())
        require_members(
            wheel_names,
            (
                "uni_edit/__init__.py",
                "uni_edit/cli.py",
                "uni_edit/py.typed",
                ".dist-info/METADATA",
                ".dist-info/entry_points.txt",
                "LICENSE",
            ),
            "wheel",
        )
        if any("__pycache__/" in name or name.endswith(".pyc") for name in wheel_names):
            raise ReleaseCheckError("wheel contains Python cache artifacts")
        if any(name.startswith("tests/") for name in wheel_names):
            raise ReleaseCheckError("wheel contains repository tests")

        entry_name = next(
            name for name in wheel_names if name.endswith(".dist-info/entry_points.txt")
        )
        entry_points = archive.read(entry_name).decode("utf-8")
        expected_entry_points = (
            "[console_scripts]\n"
            "uni-edit-reference = uni_edit.cli:main\n"
        )
        if entry_points != expected_entry_points:
            raise ReleaseCheckError(
                f"wheel console-script boundary mismatch: {entry_points!r}"
            )

        metadata_name = next(
            name for name in wheel_names if name.endswith(".dist-info/METADATA")
        )
        metadata = archive.read(metadata_name).decode("utf-8")
        for field in (
            "Name: uni-edit",
            f"Version: {version}",
            "Requires-Python: >=3.12",
            "License-File: LICENSE",
        ):
            if field not in metadata:
                raise ReleaseCheckError(f"wheel metadata is missing {field!r}")

    with tarfile.open(sdist_path, "r:gz") as archive:
        sdist_names = set(archive.getnames())
        require_members(
            sdist_names,
            (
                "/pyproject.toml",
                "/README.md",
                "/LICENSE",
                "/MANIFEST.in",
                "/src/uni_edit/__init__.py",
                "/src/uni_edit/py.typed",
            ),
            "sdist",
        )
        if any("__pycache__/" in name or name.endswith(".pyc") for name in sdist_names):
            raise ReleaseCheckError("sdist contains Python cache artifacts")
        if any("/tests/" in name for name in sdist_names):
            raise ReleaseCheckError("sdist contains repository tests")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Validate uni-edit release invariants")
    parser.add_argument("--tag", help="Require an exact v<version> release tag")
    parser.add_argument("--dist", type=Path, help="Validate wheel and sdist contents")
    parser.add_argument(
        "--compare",
        type=Path,
        help="Compare a second build directory byte-for-byte with --dist",
    )
    return parser


def main() -> int:
    args = build_parser().parse_args()
    try:
        version = check_repository()
        if args.tag:
            check_tag(args.tag, version)
        if args.dist:
            check_artifacts(args.dist, version)
        if args.compare:
            if not args.dist:
                raise ReleaseCheckError("--compare requires --dist")
            check_reproducible(args.dist, args.compare)
    except (OSError, KeyError, IndexError, json.JSONDecodeError, ReleaseCheckError) as error:
        print(f"release check failed: {error}")
        return 1

    print(f"release checks passed for {version}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
