from __future__ import annotations

from collections.abc import Iterator
import json
import os
from pathlib import Path
import platform
import shutil
import sys

from .config import Config, ConfigError, Rule, discover_config
from .core import (
    UniEditError,
    display_path,
    find_git_root,
    load_raw_file,
    path_policy,
    resolve_config_rule,
    verify_file,
)


IGNORED_SCAN_DIRECTORIES = frozenset(
    {
        ".git",
        ".hg",
        ".mypy_cache",
        ".pytest_cache",
        ".ruff_cache",
        ".svn",
        ".tox",
        ".venv",
        "__pycache__",
        "build",
        "dist",
        "node_modules",
        "venv",
    }
)

SUPPORTED_ADAPTERS = frozenset(
    {"auto", "standalone", "claude", "cursor", "opencode", "gemini", "codex"}
)


def profile_risk_flags(
    profile: dict[str, object],
    *,
    include_scope: bool = True,
) -> list[str]:
    risks: list[str] = []
    encoding = str(profile.get("encoding", "unknown"))
    if encoding not in {"ascii", "utf-8"}:
        risks.append(f"encoding:{encoding}")
    bom = str(profile.get("bom", "none"))
    if bom != "none":
        risks.append(f"bom:{bom}")
    newline = str(profile.get("newline", "none"))
    if newline == "mixed":
        risks.append("mixed_newlines")
    else:
        dominant = str(profile.get("dominant_newline", newline))
        if dominant not in {"lf", "none"}:
            risks.append(f"newline:{dominant}")
    size = profile.get("size")
    if profile.get("trailing_newline") == "none" and isinstance(size, int) and size > 0:
        risks.append("no_trailing_newline")
    if profile.get("ambiguous_encoding") is True:
        risks.append("ambiguous_encoding")
    elif profile.get("encoding_requires_rule") is True:
        risks.append("uncertain_encoding")
    if profile.get("text_like") is False:
        risks.append("binary_like")
    if include_scope and profile.get("managed") is False:
        risks.append("unmanaged")
    return risks


def check_config(
    start_path: Path,
    *,
    config_path: Path | None = None,
) -> dict[str, object]:
    try:
        config = discover_config(start_path, explicit_path=config_path)
    except ConfigError as error:
        raise UniEditError(str(error), code="invalid_config") from error
    if config.config_path is None:
        raise UniEditError(
            f"no .uni-edit.toml found from {start_path.resolve()}",
            code="config_not_found",
        )

    issues = config_rule_issues(config)
    return {
        "ok": not issues,
        "config_path": display_path(config.config_path),
        "root_dir": display_path(config.root_dir.resolve()),
        "defaults": {
            "encoding": config.default_encoding,
            "newline": config.default_newline,
            "managed": config.default_managed,
        },
        "rule_count": len(config.rules),
        "rules": [
            {
                "index": index,
                "glob": rule.glob,
                "encoding": rule.encoding,
                "newline": rule.newline,
                "managed": rule.managed,
            }
            for index, rule in enumerate(config.rules, start=1)
        ],
        "issues": issues,
    }


def config_rule_issues(config: Config) -> list[dict[str, object]]:
    issues: list[dict[str, object]] = []
    seen: dict[str, int] = {}
    catch_all_index: int | None = None
    for index, rule in enumerate(config.rules, start=1):
        previous = seen.get(rule.glob)
        if previous is not None:
            issues.append(
                {
                    "code": "duplicate_glob",
                    "rule_index": index,
                    "message": (
                        f"rule {index} repeats glob {rule.glob!r} from rule {previous}; "
                        "first-match semantics make it unreachable"
                    ),
                }
            )
        else:
            seen[rule.glob] = index

        if catch_all_index is not None:
            issues.append(
                {
                    "code": "unreachable_rule",
                    "rule_index": index,
                    "message": (
                        f"rule {index} is unreachable because catch-all rule "
                        f"{catch_all_index} appears first"
                    ),
                }
            )
        elif rule.glob in {"*", "**", "**/*"}:
            catch_all_index = index
    return issues


def explain_file(
    file_path: Path,
    *,
    config_path: Path | None = None,
) -> dict[str, object]:
    path = file_path.expanduser().resolve()
    policy = path_policy(path, config_path=config_path)
    if policy["state"] == "policy_error":
        raise UniEditError(
            str(policy.get("reason") or "unable to resolve path policy"),
            code=str(policy.get("error") or "policy_error"),
        )

    config, rule = resolve_config_rule(path, config_path)
    result: dict[str, object] = {
        "ok": True,
        "path": display_path(path),
        "exists": path.is_file(),
        "state": policy["state"],
        "root_dir": policy.get("root_dir"),
        "config_path": policy.get("config_path"),
        "relative_path": policy.get("relative_path"),
        "matched_rule": policy.get("matched_rule"),
        "effective": {
            "encoding": rule.encoding,
            "newline": rule.newline,
            "managed": rule.managed,
        },
        "profile": None,
        "risks": [],
        "verification_ok": None,
        "issues": [],
        "recommendations": [],
    }

    recommendations: list[dict[str, str]] = []
    if policy["state"] == "unmanaged":
        recommendations.append(
            {
                "code": "unmanaged",
                "action": "Add an explicit managed rule if this file needs byte-preserving edits.",
            }
        )

    if path.is_file():
        verification = verify_file(path, config_path=config_path)
        profile = verification["profile"]
        if not isinstance(profile, dict):
            raise UniEditError("verification returned no file profile", code="verify_failed")
        risks = profile_risk_flags(profile, include_scope=False)
        result["profile"] = profile
        result["risks"] = risks
        result["verification_ok"] = verification["ok"]
        result["issues"] = verification["issues"]

        if profile.get("encoding") == "ascii" and rule.encoding == "auto":
            recommendations.append(
                {
                    "code": "ascii_unicode_upgrade",
                    "action": (
                        'ASCII bytes are UTF-8 compatible, but auto preserves ASCII. '
                        'Set encoding = "utf-8" for this path before inserting Unicode.'
                    ),
                }
            )
        if profile.get("encoding_requires_rule") is True and rule.encoding == "auto":
            ambiguous = profile.get("ambiguous_encoding") is True
            recommendations.append(
                {
                    "code": "ambiguous_encoding" if ambiguous else "uncertain_encoding",
                    "action": (
                        "Review encoding_evidence and set an explicit encoding rule "
                        "before writing this file."
                    ),
                }
            )

    result["recommendations"] = recommendations
    return result


def doctor(
    start_path: Path,
    *,
    config_path: Path | None = None,
    adapter: str = "auto",
) -> dict[str, object]:
    if adapter not in SUPPORTED_ADAPTERS:
        supported = ", ".join(sorted(SUPPORTED_ADAPTERS))
        raise UniEditError(
            f"unsupported adapter {adapter!r}; expected one of {supported}",
            code="invalid_arguments",
        )

    start = start_path.expanduser().resolve()
    checks: list[dict[str, object]] = []

    python_ok = sys.version_info >= (3, 12)
    checks.append(
        diagnostic_check(
            "python",
            "pass" if python_ok else "fail",
            f"Python {platform.python_version()} (requires >= 3.12)",
            action="Install Python 3.12 or newer." if not python_ok else None,
        )
    )

    bundle_root = resolve_bundle_root()
    cli_candidates = [bundle_root / "uni-edit"]
    path_cli = shutil.which("uni-edit")
    cli_ok = any(candidate.is_file() and os.access(candidate, os.X_OK) for candidate in cli_candidates)
    cli_ok = cli_ok or path_cli is not None
    checks.append(
        diagnostic_check(
            "cli",
            "pass" if cli_ok else "fail",
            f"bundle={display_path(bundle_root)}, path_cli={path_cli}",
            action="Install the uni-edit wrapper on PATH." if not cli_ok else None,
        )
    )

    checked_config: dict[str, object] | None = None
    try:
        checked_config = check_config(start, config_path=config_path)
    except UniEditError as error:
        checks.append(
            diagnostic_check(
                "config",
                "fail",
                str(error),
                action="Run uni-edit init --scan, then review and activate the proposal.",
            )
        )
    else:
        config_ok = bool(checked_config["ok"])
        config_issues = checked_config["issues"]
        issue_count = len(config_issues) if isinstance(config_issues, list) else 0
        checks.append(
            diagnostic_check(
                "config",
                "pass" if config_ok else "fail",
                (
                    f"{checked_config['config_path']} "
                    f"({checked_config['rule_count']} rules, "
                    f"{issue_count} issues)"
                ),
                action="Fix issues reported by uni-edit config check." if not config_ok else None,
            )
        )
        defaults = checked_config["defaults"]
        rules = checked_config["rules"]
        wide_policy = isinstance(defaults, dict) and defaults.get("managed") is True
        has_managed_rule = isinstance(rules, list) and any(
            isinstance(item, dict) and item.get("managed") is True for item in rules
        )
        if wide_policy:
            checks.append(
                diagnostic_check(
                    "policy_scope",
                    "warn",
                    "defaults.managed=true applies the workflow broadly",
                    action="Prefer explicit risky-path rules for new repositories.",
                )
            )
        elif not has_managed_rule:
            checks.append(
                diagnostic_check(
                    "policy_scope",
                    "warn",
                    "no managed rule protects any path",
                    action="Add at least one explicit managed rule.",
                )
            )
        else:
            checks.append(diagnostic_check("policy_scope", "pass", "explicit managed rules found"))

    git_executable = shutil.which("git")
    if git_executable is None:
        checks.append(
            diagnostic_check(
                "git",
                "fail",
                "git executable not found",
                action="Install Git to enable changed-file baseline verification.",
            )
        )
    else:
        try:
            git_root = find_git_root(start)
        except UniEditError as error:
            checks.append(
                diagnostic_check(
                    "git",
                    "warn",
                    str(error),
                    action="Initialize a Git repository to enable baseline verification.",
                )
            )
        else:
            checks.append(
                diagnostic_check("git", "pass", f"repository={display_path(git_root)}")
            )

    adapter_name = detect_adapter(adapter)
    adapter_result = diagnose_adapter(adapter_name, bundle_root)
    adapter_status = "pass"
    if adapter_result["enforcement"] == "unavailable":
        adapter_status = "fail"
    elif adapter_result["enforcement"] == "guidance_only":
        adapter_status = "warn"
    adapter_action = adapter_result.get("action")
    checks.append(
        diagnostic_check(
            "adapter",
            adapter_status,
            (
                f"{adapter_result['name']}: "
                f"enforcement={adapter_result['enforcement']}, "
                f"bootstrap={adapter_result['bootstrap_available']}, "
                f"skill={adapter_result['skill_available']}, "
                f"hooks={adapter_result['hooks_available']}, "
                f"write_guard={adapter_result['write_guard_available']}, "
                f"post_verify={adapter_result['post_write_verify_available']}"
            ),
            action=adapter_action if isinstance(adapter_action, str) else None,
        )
    )

    failures = [item["name"] for item in checks if item["status"] == "fail"]
    warnings = [item["name"] for item in checks if item["status"] == "warn"]
    return {
        "ok": not failures,
        "root": display_path(start),
        "checks": checks,
        "failures": failures,
        "warnings": warnings,
        "adapter": adapter_result,
    }


def diagnostic_check(
    name: str,
    status: str,
    message: str,
    *,
    action: str | None = None,
) -> dict[str, object]:
    result: dict[str, object] = {
        "name": name,
        "status": status,
        "message": message,
    }
    if action:
        result["action"] = action
    return result


def resolve_bundle_root() -> Path:
    for name in ("CLAUDE_PLUGIN_ROOT", "UNI_EDIT_REPO_ROOT"):
        value = os.environ.get(name, "").strip()
        if value:
            return Path(value).expanduser().resolve()
    here = Path(__file__).resolve()
    for ancestor in here.parents:
        if (ancestor / "uni-edit").is_file() and (ancestor / "hooks").is_dir():
            return ancestor
    return here.parents[2]


def detect_adapter(requested: str) -> str:
    if requested != "auto":
        return requested
    for env_name, adapter in (
        ("CLAUDE_PLUGIN_ROOT", "claude"),
        ("CURSOR_PLUGIN_ROOT", "cursor"),
        ("OPENCODE_CONFIG", "opencode"),
        ("GEMINI_CLI_HOME", "gemini"),
        ("CODEX_HOME", "codex"),
    ):
        if os.environ.get(env_name):
            return adapter
    return "standalone"


def diagnose_adapter(name: str, bundle_root: Path) -> dict[str, object]:
    shared_artifacts = (
        "skills/using-uni-edit/BOOTSTRAP.md",
        "skills/using-uni-edit/SKILL.md",
    )
    adapter_artifacts: dict[str, tuple[str, ...]] = {
        "standalone": (),
        "claude": (
            ".claude-plugin/plugin.json",
            *shared_artifacts,
            "hooks/hooks.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
            "hooks/pre-tool-guard",
            "hooks/pre-tool-bash-guard",
            "hooks/post-tool-verify",
        ),
        "cursor": (
            ".cursor-plugin/plugin.json",
            *shared_artifacts,
            "hooks/hooks-cursor.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
        ),
        "opencode": (
            ".opencode/plugins/uni-edit.js",
            *shared_artifacts,
        ),
        "gemini": (
            "GEMINI.md",
            *shared_artifacts,
        ),
        "codex": (
            "AGENTS.md",
            *shared_artifacts,
        ),
    }
    adapter_hooks: dict[str, tuple[str, ...]] = {
        "claude": (
            "hooks/hooks.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
            "hooks/pre-tool-guard",
            "hooks/pre-tool-bash-guard",
            "hooks/post-tool-verify",
        ),
        "cursor": (
            "hooks/hooks-cursor.json",
            "hooks/run-hook.cmd",
            "hooks/lib.sh",
            "hooks/session-start",
        ),
    }
    executable_artifacts: dict[str, frozenset[str]] = {
        "claude": frozenset(
            {
                "hooks/run-hook.cmd",
                "hooks/session-start",
                "hooks/pre-tool-guard",
                "hooks/pre-tool-bash-guard",
                "hooks/post-tool-verify",
            }
        ),
        "cursor": frozenset(
            {
                "hooks/run-hook.cmd",
                "hooks/session-start",
            }
        ),
    }
    if name not in adapter_artifacts:
        supported = ", ".join(sorted(adapter_artifacts))
        raise UniEditError(
            f"unsupported adapter {name!r}; expected one of {supported}",
            code="invalid_arguments",
        )

    required_artifacts = adapter_artifacts[name]
    hook_artifacts = frozenset(adapter_hooks.get(name, ()))
    required_executables = executable_artifacts.get(name, frozenset())
    artifacts: list[dict[str, object]] = []
    artifact_issues: list[str] = []
    issues_by_path: dict[str, str] = {}
    for relative_path in required_artifacts:
        path = bundle_root / relative_path
        executable_required = relative_path in required_executables
        issue = None
        if not path.is_file():
            issue = f"missing:{relative_path}"
        elif executable_required and os.name != "nt" and not os.access(path, os.X_OK):
            issue = f"not_executable:{relative_path}"

        record: dict[str, object] = {
            "path": relative_path,
            "available": issue is None,
            "executable_required": executable_required,
        }
        if executable_required:
            record["executable"] = path.is_file() and (
                os.name == "nt" or os.access(path, os.X_OK)
            )
        artifacts.append(record)
        if issue is not None:
            artifact_issues.append(issue)
            issues_by_path[relative_path] = issue

    def artifact_available(relative_path: str) -> bool:
        return relative_path in required_artifacts and relative_path not in issues_by_path

    hook_issues = [
        issues_by_path[relative_path]
        for relative_path in hook_artifacts
        if relative_path in issues_by_path
    ]
    hooks_available = bool(hook_artifacts) and not hook_issues
    bash_path = find_bash()
    runtime_required = name in {"claude", "cursor"}
    runtime = "bash" if runtime_required else "host_managed" if name != "standalone" else "none"
    runtime_available: bool | None = bash_path is not None if runtime_required else None
    artifacts_available = not artifact_issues
    adapter_available = artifacts_available and runtime_available is not False
    write_guard_available = name == "claude" and adapter_available and hooks_available
    post_write_verify_available = write_guard_available

    if name == "standalone":
        enforcement = "guidance_only"
        action = (
            "Use uni-edit directly and add a host adapter if native write tools "
            "must be blocked."
        )
    elif not adapter_available:
        enforcement = "unavailable"
        actions = []
        if artifact_issues:
            actions.append("Restore the adapter artifacts listed in artifact_issues.")
        if runtime_available is False:
            actions.append("Install Bash so this adapter's hook commands can run.")
        actions.append("Do not assume managed writes are blocked until these checks pass.")
        action = " ".join(actions)
    elif write_guard_available and post_write_verify_available:
        enforcement = "hard_guardrail"
        action = None
    else:
        enforcement = "guidance_only"
        guidance_actions = {
            "cursor": (
                "Cursor injects the shared policy at SessionStart but does not block "
                "native writes; use least-privilege host permissions for hard enforcement."
            ),
            "opencode": (
                "OpenCode injects the shared policy and exposes detailed guidance on "
                "demand, but it does not block native writes."
            ),
            "gemini": (
                "Gemini imports the shared policy and points to detailed guidance on "
                "demand, but instruction files do not block native writes."
            ),
            "codex": (
                "Codex receives repository policy through AGENTS.md, but that guidance "
                "does not itself block native writes."
            ),
        }
        action = guidance_actions[name]

    return {
        "name": name,
        "enforcement": enforcement,
        "artifacts_available": artifacts_available,
        "artifacts": artifacts,
        "artifact_issues": artifact_issues,
        "bootstrap_available": artifact_available(
            "skills/using-uni-edit/BOOTSTRAP.md"
        ),
        "skill_available": artifact_available("skills/using-uni-edit/SKILL.md"),
        "runtime": runtime,
        "runtime_available": runtime_available,
        "bash_available": bash_path is not None,
        "bash_path": bash_path,
        "hooks_available": hooks_available,
        "hook_issues": hook_issues,
        "write_guard_available": write_guard_available,
        "post_write_verify_available": post_write_verify_available,
        "action": action,
    }


def find_bash() -> str | None:
    found = shutil.which("bash")
    if found:
        return found
    if os.name == "nt":
        for candidate in (
            Path("C:/Program Files/Git/bin/bash.exe"),
            Path("C:/Program Files (x86)/Git/bin/bash.exe"),
        ):
            if candidate.is_file():
                return str(candidate)
    return None


def init_scan(
    root_path: Path,
    *,
    output_path: Path | None = None,
    max_files: int = 10_000,
    max_bytes: int = 2 * 1024 * 1024,
) -> dict[str, object]:
    root = root_path.expanduser().resolve()
    if not root.is_dir():
        raise UniEditError(f"scan root is not a directory: {root}", code="invalid_arguments")
    if max_files < 1 or max_bytes < 1:
        raise UniEditError("--max-files and --max-bytes must be positive", code="invalid_arguments")

    output = output_path or (root / ".uni-edit.proposed.toml")
    if not output.is_absolute():
        output = root / output
    output = output.expanduser().resolve()
    try:
        output.relative_to(root)
    except ValueError as error:
        raise UniEditError(
            f"proposal path must stay within scan root {root}: {output}",
            code="path_outside_root",
        ) from error
    if output.exists() or output.is_symlink():
        raise UniEditError(
            f"proposal already exists: {output}",
            code="proposal_exists",
        )
    if not output.parent.is_dir():
        raise UniEditError(
            f"proposal parent directory does not exist: {output.parent}",
            code="file_not_found",
        )

    proposed: list[dict[str, object]] = []
    needs_review: list[dict[str, object]] = []
    skipped: list[dict[str, object]] = []
    scanned = 0
    synthetic_config = Config(
        root_dir=root,
        config_path=None,
        default_encoding="auto",
        default_newline="preserve",
        default_managed=False,
    )

    for path in iter_scan_files(root, output):
        if scanned >= max_files:
            skipped.append(
                {
                    "path": None,
                    "reason": f"scan stopped at max_files={max_files}",
                }
            )
            break
        scanned += 1
        try:
            size = path.stat().st_size
        except OSError as error:
            skipped.append({"path": display_path(path.relative_to(root)), "reason": str(error)})
            continue
        if size > max_bytes:
            skipped.append(
                {
                    "path": display_path(path.relative_to(root)),
                    "reason": f"size {size} exceeds max_bytes={max_bytes}",
                }
            )
            continue
        try:
            raw = path.read_bytes()
            relative = path.relative_to(root).as_posix()
            loaded = load_raw_file(
                path,
                raw,
                synthetic_config,
                Rule(
                    glob=relative,
                    encoding="auto",
                    newline="preserve",
                    managed=False,
                ),
            )
        except (OSError, UniEditError) as error:
            needs_review.append(
                {
                    "path": display_path(path.relative_to(root)),
                    "risks": ["unprofiled"],
                    "reason": str(error),
                }
            )
            continue

        profile = loaded.profile.to_dict()
        risks = profile_risk_flags(profile, include_scope=False)
        if not risks:
            continue
        item: dict[str, object] = {
            "path": display_path(relative),
            "risks": risks,
            "encoding": proposal_encoding(profile),
            "newline": "preserve",
        }
        if (
            "binary_like" in risks
            or "ambiguous_encoding" in risks
            or "uncertain_encoding" in risks
        ):
            item["reason"] = "requires explicit human classification"
            needs_review.append(item)
        else:
            proposed.append(item)

    proposal_text = render_config_proposal(proposed, needs_review)
    write_exclusive_utf8(output, proposal_text)
    return {
        "ok": True,
        "root": display_path(root),
        "output": display_path(output),
        "scanned": scanned,
        "proposed_count": len(proposed),
        "review_count": len(needs_review),
        "skipped_count": len(skipped),
        "proposed": proposed,
        "needs_review": needs_review,
        "skipped": skipped,
    }


def iter_scan_files(root: Path, output: Path) -> Iterator[Path]:
    for directory, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames[:] = sorted(
            name
            for name in dirnames
            if name not in IGNORED_SCAN_DIRECTORIES
            and not (Path(directory) / name).is_symlink()
        )
        for name in sorted(filenames):
            path = Path(directory) / name
            if path == output or path.name in {".uni-edit.toml", ".uni-edit.proposed.toml"}:
                continue
            if path.is_symlink() or not path.is_file():
                continue
            yield path


def proposal_encoding(profile: dict[str, object]) -> str:
    encoding = str(profile.get("encoding", "auto"))
    if encoding == "ascii":
        return "utf-8"
    if encoding == "utf-8" and profile.get("bom") == "utf-8":
        return "utf-8-sig"
    return encoding


def render_config_proposal(
    proposed: list[dict[str, object]],
    needs_review: list[dict[str, object]],
) -> str:
    lines = [
        "# Generated by uni-edit init --scan.",
        "# Review this proposal before renaming it to .uni-edit.toml.",
        "",
        "[defaults]",
        'encoding = "utf-8"',
        'newline = "preserve"',
        "managed = false",
    ]
    for item in proposed:
        lines.extend(
            [
                "",
                "[[rules]]",
                f"glob = {json.dumps(item['path'], ensure_ascii=False)}",
                f"encoding = {json.dumps(item['encoding'], ensure_ascii=False)}",
                'newline = "preserve"',
                "managed = true",
            ]
        )
    if needs_review:
        lines.extend(["", "# Needs manual review; no active rule was generated:"])
        for item in needs_review:
            risk_values = item.get("risks")
            risks = (
                ", ".join(str(value) for value in risk_values)
                if isinstance(risk_values, list)
                else ""
            )
            lines.append(
                f"# {json.dumps(item['path'], ensure_ascii=False)}: {risks}"
            )
    return "\n".join(lines) + "\n"


def write_exclusive_utf8(path: Path, text: str) -> None:
    try:
        descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644)
    except FileExistsError as error:
        raise UniEditError(f"proposal already exists: {path}", code="proposal_exists") from error
    except (OSError, UnicodeError) as error:
        raise UniEditError(f"cannot create proposal {path}: {error}", code="write_failed") from error

    try:
        with os.fdopen(descriptor, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(text)
            handle.flush()
            os.fsync(handle.fileno())
    except (OSError, UnicodeError) as error:
        try:
            path.unlink()
        except OSError:
            pass
        raise UniEditError(f"cannot write proposal {path}: {error}", code="write_failed") from error
