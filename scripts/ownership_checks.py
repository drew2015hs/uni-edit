"""Machine-enforced product/reference ownership checks (ADR-0055).

Fails when production wiring (crates, hooks, adapters, host manifests,
installers, packaging, CI) depends on or invokes the Python reference,
when legacy layout paths reappear, or when CI stops naming the product
and reference roles distinctly. Doc files may state the prohibition;
only executable wiring is scanned.
"""
from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE_MARKER = "uni-edit-reference"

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


def iter_scan_files() -> list[Path]:
    files: list[Path] = []
    for name in PRODUCT_SCAN_DIRS:
        base = ROOT / name
        if not base.is_dir():
            continue
        for path in base.rglob("*"):
            if not path.is_file():
                continue
            if EXCLUDED_DIR_PARTS.intersection(path.parts):
                continue
            files.append(path)
    for name in PRODUCT_SCAN_FILES:
        path = ROOT / name
        if path.is_file():
            files.append(path)
    return files


def ownership_failures() -> list[str]:
    failures: list[str] = []
    for relative in REQUIRED_PATHS:
        if not (ROOT / relative).is_file():
            failures.append(f"missing required path: {relative}")
    for relative in FORBIDDEN_LEGACY_PATHS:
        if (ROOT / relative).exists():
            failures.append(f"legacy path must not exist: {relative}")
    for relative in FORBIDDEN_REFERENCE_TYPED_PATHS:
        if (ROOT / relative).exists():
            failures.append(
                f"typed/MCP surface must not live under reference/: {relative}"
            )
    reference_root = ROOT / "reference"
    if reference_root.is_dir():
        for path in reference_root.rglob("*"):
            if not path.is_file():
                continue
            if EXCLUDED_DIR_PARTS.intersection(path.parts):
                continue
            relative = path.relative_to(ROOT).as_posix()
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
    for path in iter_scan_files():
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            failures.append(f"unreadable product file: {path.relative_to(ROOT)}")
            continue
        if REFERENCE_MARKER in text:
            failures.append(
                f"product wiring must not invoke {REFERENCE_MARKER}: "
                f"{path.relative_to(ROOT)}"
            )
    ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
    for role in ("native-product", "reference-package"):
        if role not in ci:
            failures.append(f"CI must distinguish the {role} role by name")
    packaging = (ROOT / "scripts/package_native.py").read_text(encoding="utf-8")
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
