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
