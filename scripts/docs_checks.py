from __future__ import annotations

import re
from pathlib import Path
from urllib.parse import unquote, urlsplit


ROOT = Path(__file__).resolve().parents[1]
ACTIVE_REGISTER = Path("docs/findings/2026-07-23-deep-audit-and-roadmap.md")
IMPLEMENTATION_PLAN = Path("docs/implementation-plan.md")
ACTIVE_MARKER = "<!-- docs-status: active-register -->"
MIRROR_MARKER = "<!-- docs-status: execution-mirror -->"
ARCHIVED_MARKER = "<!-- docs-status: archived -->"
ALLOWED_ADR_STATUSES = {
    "Accepted",
    "Deprecated",
    "Proposed",
    "Rejected",
    "Superseded",
}
ALLOWED_ISSUE_STATUSES = {"accepted", "done", "in_progress", "open"}
EXPECTED_OPEN_ISSUES = {
    "A30",
}
EXPECTED_IN_PROGRESS_ISSUES = {
    "A56",
    "A57",
    "A58",
    "A59",
    "A60",
    "A61",
    "A62",
}
CURRENT_DOCS = (
    Path("README.md"),
    Path("CONTEXT.md"),
    Path(".claude/INSTALL.md"),
    Path("docs/README.md"),
    Path("docs/architecture.md"),
    Path("docs/claude-code-integration.md"),
    Path("docs/windows-hardening-roadmap.md"),
    IMPLEMENTATION_PLAN,
    ACTIVE_REGISTER,
)
STALE_ACTIVE_PHRASES = (
    "because Phase 1 `apply` accepts only a file path",
    "Phase 2 MCP is deferred until Phase 1 plugin feedback is resolved",
    "Phase 2\uff08\u95e8\u7981\uff1aPhase 1 \u9a8c\u8bc1\u901a\u8fc7\uff09",
    "Phase 2 MCP \u63d0\u4f9b typed",
    "\u672a\u51b3\u5de5\u7a0b\u9879\u6536\u655b\u4e8e\u672c\u6587\u4ef6 Phase 4",
    "MCP server \u523b\u610f\u5ef6\u540e\uff1a\u5148",
)
ADR_FILENAME = re.compile(r"^(?P<number>[0-9]{4})-.+\.md$")
ADR_REFERENCE = re.compile(r"\bADR-(?P<number>[0-9]{4})\b")
MARKDOWN_LINK = re.compile(r"!?\[[^\]]*]\((?P<target>[^)]+)\)")
ISSUE_ROW = re.compile(
    r"^\|\s*(?P<issue>A[0-9]{2})\s*\|\s*P[0-9]\s*\|"
    r"\s*(?P<status>[a-z_]+)\s*\|",
    re.MULTILINE,
)


class DocsCheckError(RuntimeError):
    """One or more documentation invariants failed."""


def markdown_files(root: Path) -> list[Path]:
    ignored_parts = {
        ".git",
        ".mypy_cache",
        ".pytest_cache",
        ".ruff_cache",
        ".venv",
        ".worktrees",
        "__pycache__",
        "build",
        "dist",
        "node_modules",
        "target",
    }
    result: list[Path] = []
    for path in root.rglob("*.md"):
        relative = path.relative_to(root)
        if relative.parts[:2] == ("docs", "backups"):
            continue
        if any(part in ignored_parts or part.endswith(".egg-info") for part in relative.parts):
            continue
        result.append(path)
    return sorted(result)


def adr_files(root: Path) -> list[tuple[int, Path]]:
    directory = root / "docs" / "adr"
    result: list[tuple[int, Path]] = []
    if not directory.is_dir():
        return result
    for path in sorted(directory.glob("*.md")):
        match = ADR_FILENAME.fullmatch(path.name)
        if match:
            result.append((int(match.group("number")), path))
    return result


def check_adr_files(root: Path) -> list[str]:
    errors: list[str] = []
    numbered = adr_files(root)
    if not numbered:
        return ["docs/adr contains no numbered ADR files"]

    numbers = [number for number, _ in numbered]
    expected = list(range(1, max(numbers) + 1))
    if numbers != expected:
        errors.append(f"ADR numbers must be contiguous 0001..{max(numbers):04d}, got {numbers}")

    for number, path in numbered:
        text = path.read_text(encoding="utf-8")
        match = re.search(r"^## Status\s*$\n+(?P<status>[^\n]+)", text, re.MULTILINE)
        relative = path.relative_to(root)
        if match is None:
            errors.append(f"{relative}: missing ## Status")
            continue
        status = match.group("status").strip().split(maxsplit=1)[0]
        if status not in ALLOWED_ADR_STATUSES:
            errors.append(
                f"{relative}: unsupported ADR status {status!r}; "
                f"expected one of {sorted(ALLOWED_ADR_STATUSES)}"
            )
        if int(path.name[:4]) != number:
            errors.append(f"{relative}: ADR filename number could not be resolved")
    return errors


def link_target(raw_target: str) -> str:
    raw_target = raw_target.strip()
    if raw_target.startswith("<"):
        closing = raw_target.find(">")
        if closing != -1:
            return raw_target[1:closing]
    return raw_target.split(maxsplit=1)[0]


def check_local_links(root: Path, paths: list[Path] | None = None) -> list[str]:
    errors: list[str] = []
    root = root.resolve()
    documents = markdown_files(root) if paths is None else paths
    for document in documents:
        document = document.resolve()
        text = document.read_text(encoding="utf-8")
        for match in MARKDOWN_LINK.finditer(text):
            target = link_target(match.group("target"))
            parsed = urlsplit(target)
            if parsed.scheme or parsed.netloc or target.startswith("#"):
                continue
            relative_target = unquote(parsed.path)
            if not relative_target or relative_target.startswith("/"):
                continue
            candidate = (document.parent / relative_target).resolve()
            try:
                candidate.relative_to(root)
            except ValueError:
                errors.append(
                    f"{document.relative_to(root)}: local link escapes repository: {target}"
                )
                continue
            if not candidate.exists():
                errors.append(
                    f"{document.relative_to(root)}: broken local link {target!r}"
                )
    return errors


def check_adr_references(root: Path, paths: list[Path]) -> list[str]:
    existing = {number for number, _ in adr_files(root)}
    errors: list[str] = []
    for document in paths:
        text = document.read_text(encoding="utf-8")
        for match in ADR_REFERENCE.finditer(text):
            number = int(match.group("number"))
            if number not in existing:
                errors.append(
                    f"{document.relative_to(root)}: references missing ADR-{number:04d}"
                )
    return errors


def check_lifecycle(root: Path, paths: list[Path]) -> list[str]:
    errors: list[str] = []
    active_holders = [
        path.relative_to(root)
        for path in paths
        if ACTIVE_MARKER in path.read_text(encoding="utf-8")
    ]
    if active_holders != [ACTIVE_REGISTER]:
        errors.append(
            f"active register marker must appear only in {ACTIVE_REGISTER}, "
            f"got {active_holders}"
        )

    plan_text = (root / IMPLEMENTATION_PLAN).read_text(encoding="utf-8")
    if plan_text.count(MIRROR_MARKER) != 1:
        errors.append(f"{IMPLEMENTATION_PLAN}: expected exactly one execution-mirror marker")

    historical = sorted((root / "docs" / "checkpoints").glob("*.md"))
    historical.extend(
        path
        for path in sorted((root / "docs" / "findings").glob("*.md"))
        if path.relative_to(root) != ACTIVE_REGISTER
    )
    for path in historical:
        if ARCHIVED_MARKER not in path.read_text(encoding="utf-8"):
            errors.append(f"{path.relative_to(root)}: missing archived lifecycle marker")
    return errors


def check_active_register(root: Path) -> list[str]:
    errors: list[str] = []
    register_text = (root / ACTIVE_REGISTER).read_text(encoding="utf-8")
    rows = list(ISSUE_ROW.finditer(register_text))
    statuses = {match.group("issue"): match.group("status") for match in rows}
    expected_issues = {f"A{number:02d}" for number in range(1, 64)}
    if set(statuses) != expected_issues:
        missing = sorted(expected_issues - set(statuses))
        extra = sorted(set(statuses) - expected_issues)
        errors.append(f"active issue register mismatch: missing={missing}, extra={extra}")

    unsupported = {
        issue: status
        for issue, status in statuses.items()
        if status not in ALLOWED_ISSUE_STATUSES
    }
    if unsupported:
        errors.append(f"active issue register has unsupported statuses: {unsupported}")

    open_issues = {issue for issue, status in statuses.items() if status == "open"}
    if open_issues != EXPECTED_OPEN_ISSUES:
        errors.append(
            f"open issues must be {sorted(EXPECTED_OPEN_ISSUES)}, got {sorted(open_issues)}"
        )
    in_progress_issues = {
        issue for issue, status in statuses.items() if status == "in_progress"
    }
    if in_progress_issues != EXPECTED_IN_PROGRESS_ISSUES:
        errors.append(
            "in-progress issues must be "
            f"{sorted(EXPECTED_IN_PROGRESS_ISSUES)}, got {sorted(in_progress_issues)}"
        )
    for issue in ("A33", "A34", "A35"):
        if statuses.get(issue) != "done":
            errors.append(f"{issue} must be done at S3.0 exit")

    plan_text = (root / IMPLEMENTATION_PLAN).read_text(encoding="utf-8")
    for step in (
        "S3.0.1",
        "S3.0.2",
        "S3.0.3",
        "S3.1",
        "S3.3.1",
        "S3.3.2",
        "S3.3.3",
        "S3.3.4",
        "S3.3.5",
        "S3.4.1",
        "S3.4.2",
        "S4.0",
        "S4.1",
        "S4.2",
        "S4.3",
        "S4.4",
        "S4.5",
        "S4.6",
        "S4.7",
        "W0",
    ):
        if re.search(rf"^- \[x] {re.escape(step)}\b", plan_text, re.MULTILINE) is None:
            errors.append(f"{IMPLEMENTATION_PLAN}: {step} must be checked")

    unchecked = re.findall(r"^- \[ ] (?P<item>.+)$", plan_text, re.MULTILINE)
    expected_unchecked = {
        "S3.2 additional encodings with consumer fixtures (A30)",
        "W1 restore Windows publication and creation correctness (A56, A60)",
        "W2 restore Windows continuation and doctor behavior (A57, A58)",
        "W3 repair native certification, host-valid tests, and install UX (A59, A61, A62)",
        "W4 run complete release gates and close the hardening register",
    }
    if set(unchecked) != expected_unchecked:
        errors.append(
            "implementation-plan unchecked items must mirror the active issue backlog; "
            f"got {unchecked}"
        )
    return errors


def check_stale_active_wording(root: Path) -> list[str]:
    errors: list[str] = []
    for relative in CURRENT_DOCS:
        text = (root / relative).read_text(encoding="utf-8")
        for phrase in STALE_ACTIVE_PHRASES:
            if phrase in text:
                errors.append(f"{relative}: contains superseded wording {phrase!r}")
    return errors


def collect_errors(root: Path = ROOT) -> list[str]:
    paths = markdown_files(root)
    errors: list[str] = []
    errors.extend(check_adr_files(root))
    errors.extend(check_adr_references(root, paths))
    errors.extend(check_local_links(root, paths))
    errors.extend(check_lifecycle(root, paths))
    errors.extend(check_active_register(root))
    errors.extend(check_stale_active_wording(root))
    return errors


def check_repository(root: Path = ROOT) -> None:
    errors = collect_errors(root)
    if errors:
        raise DocsCheckError("\n".join(errors))


def main() -> int:
    try:
        check_repository()
    except (OSError, UnicodeError, DocsCheckError) as error:
        print(f"documentation checks failed:\n{error}")
        return 1
    print("documentation checks passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
