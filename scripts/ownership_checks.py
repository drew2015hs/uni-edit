"""Machine-enforced product/reference ownership checks (ADR-0055).

Fails when production wiring (crates, hooks, adapters, host manifests,
installers, packaging, CI) depends on or invokes the Python reference,
when legacy layout paths reappear, or when CI stops naming the product
and reference roles distinctly. Doc files may state the prohibition;
only executable wiring is scanned.

Static boundary (ADR-0055 amendment): product files must not contain the
reference distribution name, any reference/python path literal (forward or
escaped-backslash form), or a Python import of the reference `uni_edit`
module. This is a deliberately static check for wiring-level dependency --
not a sandbox for arbitrary dynamic execution. Two files are exempt from the
path-literal rule because they *enforce* the separation:
.github/workflows/ci.yml builds the reference in its explicitly named
reference-package roles, and scripts/package_native.py carries the archive
exclusion literal that keeps reference content out of product archives.
"""
from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE_MARKER = "uni-edit-reference"
# Path literals that indicate product wiring reaching into the reference tree.
REFERENCE_PATH_FRAGMENTS = (
    "reference/python",
    "reference\\python",
)
# Python import statements of the reference module (the product must never
# import `uni_edit` from the reference tree).
REFERENCE_IMPORT_FRAGMENTS = (
    "import uni_edit",
    "import uni_edit\r",
    "from uni_edit ",
    "from uni_edit.",
    "from uni_edit\t",
    "from uni_edit\r",
)
# Files exempt from REFERENCE_PATH_FRAGMENTS / REFERENCE_IMPORT_FRAGMENTS:
# their reference mentions are the enforcement mechanism itself.
REFERENCE_LITERAL_EXEMPT_FILES = frozenset(
    {
        ".github/workflows/ci.yml",
        "scripts/package_native.py",
    }
)

PRODUCT_SCAN_DIRS = (
    "crates",
    "hooks",
    "packaging",
    ".claude-plugin",
    ".cursor-plugin",
    ".opencode",
    ".codex",
)
PRODUCT_SCAN_FILES = (
    "scripts/package_native.py",
    "scripts/native_smoke.py",
    "scripts/native_archive_smoke.py",
    "scripts/bootstrap_smoke.py",
    "scripts/native_manifest.py",
    "scripts/install-cli-path.sh",
    "package.json",
    ".github/workflows/ci.yml",
)
REQUIRED_PATHS = (
    "crates/uni-edit-core/Cargo.toml",
    "crates/uni-edit-cli/Cargo.toml",
    "reference/python/pyproject.toml",
    "reference/python/src/uni_edit/__init__.py",
)
FORBIDDEN_LEGACY_PATHS = (
    "src/uni_edit",
    "rust-core",
)
# Typed MCP is product-only; these must never reappear under the reference tree.
FORBIDDEN_REFERENCE_TYPED_PATHS = (
    "reference/python/src/uni_edit/mcp.py",
    "reference/python/src/uni_edit/typed.py",
    "reference/python/src/uni_edit/uni_edit_mcp.py",
)
FORBIDDEN_REFERENCE_TYPED_NAME_FRAGMENTS = (
    "uni-edit-mcp",
    "uni_edit_mcp",
)
EXCLUDED_DIR_PARTS = {"target", "node_modules", "__pycache__", ".egg-info"}
# Build directories: exactly "target" or "target-<suffix>" (target-e3,
# target-gates). Product directories that merely start with "target"
# (targets/, targeting/) must stay inside the scan.
EXCLUDED_DIR_PREFIXES = ("target-",)
# Comment prefixes per file extension: reference-path mentions on comment
# lines are provenance prose; only executable lines are flagged.
COMMENT_PREFIXES = {
    ".rs": ("//",),
    ".py": ("#",),
    ".sh": ("#",),
    ".toml": ("#",),
    ".yml": ("#",),
    ".yaml": ("#",),
    ".js": ("//",),
    ".ts": ("//",),
}


def executable_lines(text: str, suffix: str) -> list[str]:
    prefixes = COMMENT_PREFIXES.get(suffix)
    if prefixes is None:
        return text.splitlines()
    return [
        line
        for line in text.splitlines()
        if not line.lstrip().startswith(prefixes)
    ]


def is_excluded_dir(path: Path) -> bool:
    parts = path.parts
    return bool(
        EXCLUDED_DIR_PARTS.intersection(parts)
        or any(
            part == "target" or part.startswith(EXCLUDED_DIR_PREFIXES)
            for part in parts
        )
    )


def iter_scan_files(root: Path) -> list[Path]:
    files: list[Path] = []
    for name in PRODUCT_SCAN_DIRS:
        base = root / name
        if not base.is_dir():
            continue
        for path in base.rglob("*"):
            if not path.is_file():
                continue
            if is_excluded_dir(path):
                continue
            files.append(path)
    for name in PRODUCT_SCAN_FILES:
        path = root / name
        if path.is_file():
            files.append(path)
    return files


def ownership_failures(root: Path | None = None) -> list[str]:
    root = root if root is not None else ROOT
    failures: list[str] = []
    for relative in REQUIRED_PATHS:
        if not (root / relative).is_file():
            failures.append(f"missing required path: {relative}")
    for relative in FORBIDDEN_LEGACY_PATHS:
        if (root / relative).exists():
            failures.append(f"legacy path must not exist: {relative}")
    for relative in FORBIDDEN_REFERENCE_TYPED_PATHS:
        if (root / relative).exists():
            failures.append(
                f"typed/MCP surface must not live under reference/: {relative}"
            )
    reference_root = root / "reference"
    if reference_root.is_dir():
        for path in reference_root.rglob("*"):
            if not path.is_file():
                continue
            if EXCLUDED_DIR_PARTS.intersection(path.parts):
                continue
            relative = path.relative_to(root).as_posix()
            name = path.name.lower()
            if any(fragment in name for fragment in FORBIDDEN_REFERENCE_TYPED_NAME_FRAGMENTS):
                failures.append(
                    f"typed/MCP surface must not live under reference/: {relative}"
                )
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                continue
            if "uni-edit-mcp" in text or "uni_edit_mcp" in text:
                failures.append(
                    f"typed/MCP surface must not live under reference/: {relative}"
                )
    for path in iter_scan_files(root):
        relative = path.relative_to(root).as_posix()
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            failures.append(f"unreadable product file: {relative}")
            continue
        if REFERENCE_MARKER in text:
            failures.append(
                f"product wiring must not invoke {REFERENCE_MARKER}: {relative}"
            )
        if relative in REFERENCE_LITERAL_EXEMPT_FILES:
            continue
        code = "\n".join(executable_lines(text, path.suffix))
        if any(fragment in code for fragment in REFERENCE_PATH_FRAGMENTS):
            failures.append(
                f"product wiring must not reference the reference/python tree: "
                f"{relative}"
            )
        if any(fragment in code for fragment in REFERENCE_IMPORT_FRAGMENTS):
            failures.append(
                f"product wiring must not import the reference uni_edit module: "
                f"{relative}"
            )
    ci = (root / ".github/workflows/ci.yml").read_text(encoding="utf-8")
    for role in ("native-product", "reference-package"):
        if role not in ci:
            failures.append(f"CI must distinguish the {role} role by name")
    packaging = (root / "scripts/package_native.py").read_text(encoding="utf-8")
    if '"/reference/python/"' not in packaging:
        failures.append("native packaging must forbid reference/python content")
    return failures


def main() -> int:
    failures = ownership_failures()
    for failure in failures:
        print(f"ownership check failed: {failure}", file=sys.stderr)
    if failures:
        return 1
    print("ownership checks passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
