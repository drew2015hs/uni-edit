"""Language-agnostic golden corpus runner for any uni-edit CLI binary.

The runner deliberately never imports uni_edit. Correct public behavior is
defined by filesystem setup, argv, raw or textual stdin, process results, and
the final filesystem state (ADR-0034, ADR-0036, and ADR-0040).

The original files / expect_files / expect_missing schema remains supported.
Version 2 cases may additionally use:

- setup: ordered file, directory, symlink, and hardlink descriptors;
- stdin_raw_b64: opaque stdin bytes without UTF-8 decoding or substitutions;
- env and cwd on a step;
- expect_tree: an exact recursive path manifest with type, bytes, mode,
  selected xattrs, link count, and same-file assertions;
- expect_no_globs: patterns that must leave no staging or backup artifacts;
- requires: explicit platform capabilities such as posix_mode, symlink,
  hardlink, and xattr.

Textual stdin_b64 retains the historical UTF-8 step-reference substitution.
New binary fixtures must use stdin_raw_b64. A case cannot provide both forms.

Matching rules:
- The workspace absolute path is replaced by "__WS__" in both streams.
- Inside a {"json": ...} expectation, "__ANY__" matches any value.
- "{stepN.field}" inside argv, textual stdin, cwd, or environment values replays
  a top-level string field from an earlier JSON result.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

ANY_SENTINEL = "__ANY__"
WS_SENTINEL = "__WS__"
STEP_REFERENCE = re.compile(r"\{step(\d+)\.([A-Za-z0-9_]+)\}")
FIXED_WORKSPACE_LENGTH = 96


def normalized_workspace(temp_dir: str) -> Path:
    """Pad the workspace path to a fixed length.

    Continuation tokens embed the canonical file path, and the compact
    envelope budget measures the final stdout including that token, so
    pagination boundaries depend on path length. A fixed-length workspace
    keeps recorded page splits identical on every machine and OS user.
    """
    padding = max(0, FIXED_WORKSPACE_LENGTH - len(temp_dir) - 1)
    workspace = Path(temp_dir) / ("w" + "x" * padding)
    workspace.mkdir(exist_ok=True)
    return workspace


def uses_python_shebang(path: Path) -> bool:
    if os.name != "nt" or not path.is_file():
        return False
    try:
        with path.open("rb") as stream:
            first_line = stream.readline(256).lower()
    except OSError:
        return False
    return first_line.startswith(b"#!") and b"python" in first_line


def cli_command(cli: Path, *arguments: str) -> list[str]:
    if uses_python_shebang(cli):
        return [sys.executable, str(cli), *arguments]
    return [str(cli), *arguments]


def cli_is_launchable(cli: Path) -> bool:
    if uses_python_shebang(cli):
        return True
    return cli.is_file() and shutil.which(str(cli)) is not None


def decode_b64(value: object, label: str) -> bytes:
    if not isinstance(value, str):
        raise ValueError(f"{label} must be a base64 string")
    try:
        return base64.b64decode(value, validate=True)
    except (ValueError, binascii.Error) as error:
        raise ValueError(f"{label} is not valid base64") from error


def relative_target(workspace: Path, value: object, label: str) -> Path:
    if not isinstance(value, str) or not value:
        raise ValueError(f"{label} must be a non-empty relative path")
    relative = Path(value)
    if relative.is_absolute() or any(part in {"", ".", ".."} for part in relative.parts):
        raise ValueError(f"{label} must stay inside the corpus workspace: {value!r}")
    return workspace.joinpath(*relative.parts)


def descriptor_map(value: object, label: str) -> dict[str, object]:
    if not isinstance(value, dict) or any(not isinstance(key, str) for key in value):
        raise ValueError(f"{label} must be an object with string keys")
    return value


def apply_setup_metadata(target: Path, descriptor: dict[str, object], label: str) -> None:
    mode = descriptor.get("mode")
    if mode is not None:
        if not isinstance(mode, int) or isinstance(mode, bool) or not 0 <= mode <= 0o7777:
            raise ValueError(f"{label}.mode must be an integer between 0 and 4095")
        os.chmod(target, mode, follow_symlinks=False)

    raw_xattrs = descriptor.get("xattrs_b64")
    if raw_xattrs is None:
        return
    xattrs = descriptor_map(raw_xattrs, f"{label}.xattrs_b64")
    setxattr = getattr(os, "setxattr", None)
    if setxattr is None:
        raise ValueError(f"{label} requires xattr support")
    for name, encoded in xattrs.items():
        setxattr(
            target,
            name,
            decode_b64(encoded, f"{label}.xattrs_b64[{name!r}]"),
            follow_symlinks=False,
        )


def setup_workspace(workspace: Path, case: dict[str, object]) -> None:
    legacy_files = descriptor_map(case.get("files", {}), "files")
    for relative, encoded in legacy_files.items():
        target = relative_target(workspace, relative, f"files[{relative!r}]")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(decode_b64(encoded, f"files[{relative!r}]"))

    setup = case.get("setup", [])
    if not isinstance(setup, list):
        raise ValueError("setup must be a list")
    for index, raw_descriptor in enumerate(setup):
        descriptor = descriptor_map(raw_descriptor, f"setup[{index}]")
        target = relative_target(workspace, descriptor.get("path"), f"setup[{index}].path")
        kind = descriptor.get("type")
        if kind == "directory":
            target.mkdir(parents=True, exist_ok=False)
        elif kind == "file":
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(
                decode_b64(descriptor.get("bytes_b64"), f"setup[{index}].bytes_b64")
            )
        elif kind == "symlink":
            link_target = descriptor.get("target")
            if not isinstance(link_target, str) or not link_target:
                raise ValueError(f"setup[{index}].target must be a non-empty string")
            target.parent.mkdir(parents=True, exist_ok=True)
            os.symlink(
                link_target,
                target,
                target_is_directory=bool(descriptor.get("target_is_directory", False)),
            )
        elif kind == "hardlink":
            source = relative_target(
                workspace,
                descriptor.get("target"),
                f"setup[{index}].target",
            )
            target.parent.mkdir(parents=True, exist_ok=True)
            os.link(source, target)
        else:
            raise ValueError(
                f"setup[{index}].type must be file, directory, symlink, or hardlink"
            )
        apply_setup_metadata(target, descriptor, f"setup[{index}]")


def missing_capabilities(case: dict[str, object]) -> list[str]:
    raw = case.get("requires", [])
    if not isinstance(raw, list) or any(not isinstance(item, str) for item in raw):
        raise ValueError("requires must be a list of capability strings")
    available = {
        "hardlink": hasattr(os, "link"),
        "posix_mode": os.name == "posix",
        "symlink": hasattr(os, "symlink") and os.name != "nt",
        "xattr": all(hasattr(os, name) for name in ("getxattr", "listxattr", "setxattr")),
    }
    unknown = sorted(set(raw) - set(available))
    if unknown:
        raise ValueError(f"unknown corpus capabilities: {unknown}")
    return sorted(item for item in raw if not available[item])


def step_stdin(step: dict[str, object], outputs: list[dict[str, object]]) -> bytes | None:
    forms = [
        name
        for name in ("stdin_b64", "stdin_raw_b64", "stdin_text")
        if name in step
    ]
    if len(forms) > 1:
        raise ValueError(f"step stdin forms are mutually exclusive: {forms}")
    if not forms:
        return None
    form = forms[0]
    if form == "stdin_raw_b64":
        return decode_b64(step[form], "stdin_raw_b64")
    if form == "stdin_text":
        value = step[form]
        if not isinstance(value, str):
            raise ValueError("stdin_text must be a string")
        return substitute_references(value, outputs).encode("utf-8")

    raw = decode_b64(step[form], "stdin_b64")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(
            "stdin_b64 is the legacy UTF-8 form; use stdin_raw_b64 for opaque bytes"
        ) from error
    return substitute_references(text, outputs).encode("utf-8")


def step_environment(
    case: dict[str, object],
    step: dict[str, object],
    outputs: list[dict[str, object]],
) -> dict[str, str]:
    environment = os.environ.copy()
    for label, raw_values in (("env", case.get("env", {})), ("step.env", step.get("env", {}))):
        values = descriptor_map(raw_values, label)
        for key, value in values.items():
            if not isinstance(value, str):
                raise ValueError(f"{label}[{key!r}] must be a string")
            environment[key] = substitute_references(value, outputs)
    return environment


def workspace_entries(workspace: Path) -> dict[str, Path]:
    result: dict[str, Path] = {}
    pending = [workspace]
    while pending:
        directory = pending.pop()
        with os.scandir(directory) as iterator:
            for entry in iterator:
                path = Path(entry.path)
                relative = path.relative_to(workspace).as_posix()
                result[relative] = path
                if entry.is_dir(follow_symlinks=False):
                    pending.append(path)
    return dict(sorted(result.items()))


def path_kind(path: Path) -> str:
    mode = path.lstat().st_mode
    if stat.S_ISREG(mode):
        return "file"
    if stat.S_ISDIR(mode):
        return "directory"
    if stat.S_ISLNK(mode):
        return "symlink"
    return "other"


def compare_tree_descriptor(
    relative: str,
    path: Path,
    raw_descriptor: object,
    workspace: Path,
    failures: list[str],
) -> None:
    descriptor = descriptor_map(raw_descriptor, f"expect_tree[{relative!r}]")
    expected_kind = descriptor.get("type")
    actual_kind = path_kind(path)
    if actual_kind != expected_kind:
        failures.append(
            f"tree {relative}: type {actual_kind!r} != {expected_kind!r}"
        )
        return

    if actual_kind == "file" and "bytes_b64" in descriptor:
        expected_bytes = decode_b64(
            descriptor["bytes_b64"],
            f"expect_tree[{relative!r}].bytes_b64",
        )
        actual_bytes = path.read_bytes()
        if actual_bytes != expected_bytes:
            failures.append(
                f"tree {relative}: bytes mismatch\n"
                f"  expected: {expected_bytes[:80]!r}\n"
                f"  actual:   {actual_bytes[:80]!r}"
            )
    if actual_kind == "symlink" and "target" in descriptor:
        expected_target = descriptor["target"]
        if not isinstance(expected_target, str):
            raise ValueError(f"expect_tree[{relative!r}].target must be a string")
        actual_target = os.readlink(path)
        if actual_target != expected_target:
            failures.append(
                f"tree {relative}: symlink target {actual_target!r} != {expected_target!r}"
            )

    actual_stat = path.lstat()
    if "mode" in descriptor:
        expected_mode = descriptor["mode"]
        if not isinstance(expected_mode, int) or isinstance(expected_mode, bool):
            raise ValueError(f"expect_tree[{relative!r}].mode must be an integer")
        actual_mode = stat.S_IMODE(actual_stat.st_mode)
        if actual_mode != expected_mode:
            failures.append(
                f"tree {relative}: mode {actual_mode:#o} != {expected_mode:#o}"
            )
    if "link_count" in descriptor:
        expected_count = descriptor["link_count"]
        if not isinstance(expected_count, int) or isinstance(expected_count, bool):
            raise ValueError(f"expect_tree[{relative!r}].link_count must be an integer")
        if actual_stat.st_nlink != expected_count:
            failures.append(
                f"tree {relative}: link count {actual_stat.st_nlink} != {expected_count}"
            )
    if "same_file_as" in descriptor:
        peer = relative_target(
            workspace,
            descriptor["same_file_as"],
            f"expect_tree[{relative!r}].same_file_as",
        )
        if not os.path.lexists(peer) or not os.path.samefile(path, peer):
            failures.append(
                f"tree {relative}: not the same file as {descriptor['same_file_as']!r}"
            )

    raw_xattrs = descriptor.get("xattrs_b64")
    if raw_xattrs is not None:
        xattrs = descriptor_map(
            raw_xattrs,
            f"expect_tree[{relative!r}].xattrs_b64",
        )
        getxattr = getattr(os, "getxattr", None)
        listxattr = getattr(os, "listxattr", None)
        if getxattr is None or listxattr is None:
            failures.append(f"tree {relative}: xattrs are unavailable")
        else:
            for name, encoded in xattrs.items():
                expected_value = decode_b64(
                    encoded,
                    f"expect_tree[{relative!r}].xattrs_b64[{name!r}]",
                )
                try:
                    actual_value = getxattr(path, name, follow_symlinks=False)
                except OSError as error:
                    failures.append(f"tree {relative}: missing xattr {name!r}: {error}")
                    continue
                if actual_value != expected_value:
                    failures.append(
                        f"tree {relative}: xattr {name!r} mismatch"
                    )
            if descriptor.get("xattrs_exact") is True:
                actual_names = set(listxattr(path, follow_symlinks=False))
                if actual_names != set(xattrs):
                    failures.append(
                        f"tree {relative}: xattr names {sorted(actual_names)!r} "
                        f"!= {sorted(xattrs)!r}"
                    )


def compare_filesystem_expectations(
    case: dict[str, object],
    workspace: Path,
    failures: list[str],
) -> None:
    raw_tree = case.get("expect_tree")
    if raw_tree is not None:
        expected_tree = descriptor_map(raw_tree, "expect_tree")
        actual_tree = workspace_entries(workspace)
        expected_paths = set(expected_tree)
        actual_paths = set(actual_tree)
        for relative in sorted(expected_paths - actual_paths):
            failures.append(f"tree {relative}: missing")
        for relative in sorted(actual_paths - expected_paths):
            failures.append(f"tree {relative}: unexpected")
        for relative in sorted(expected_paths & actual_paths):
            compare_tree_descriptor(
                relative,
                actual_tree[relative],
                expected_tree[relative],
                workspace,
                failures,
            )

    expected_files = descriptor_map(case.get("expect_files", {}), "expect_files")
    for relative, encoded in expected_files.items():
        expected_bytes = decode_b64(encoded, f"expect_files[{relative!r}]")
        target = relative_target(workspace, relative, f"expect_files[{relative!r}]")
        if not os.path.lexists(target):
            failures.append(f"file {relative}: missing")
            continue
        if path_kind(target) != "file":
            failures.append(f"file {relative}: expected a regular file")
            continue
        actual_bytes = target.read_bytes()
        if actual_bytes != expected_bytes:
            failures.append(
                f"file {relative}: bytes mismatch\n"
                f"  expected: {expected_bytes[:80]!r}\n"
                f"  actual:   {actual_bytes[:80]!r}"
            )

    raw_missing = case.get("expect_missing", [])
    if not isinstance(raw_missing, list):
        raise ValueError("expect_missing must be a list")
    for index, relative in enumerate(raw_missing):
        target = relative_target(workspace, relative, f"expect_missing[{index}]")
        if os.path.lexists(target):
            failures.append(f"file {relative}: unexpectedly exists")

    raw_patterns = case.get("expect_no_globs", [])
    if not isinstance(raw_patterns, list) or any(
        not isinstance(pattern, str) for pattern in raw_patterns
    ):
        raise ValueError("expect_no_globs must be a list of strings")
    for pattern in raw_patterns:
        matches = sorted(
            path.relative_to(workspace).as_posix()
            for path in workspace.glob(pattern)
        )
        if matches:
            failures.append(f"glob {pattern!r}: unexpected matches {matches!r}")


def mask_workspace(text: str, workspace: Path) -> str:
    plain = str(workspace)
    resolved = str(workspace.resolve())
    candidates = list(
        dict.fromkeys((resolved, "/private" + resolved, plain, "/private" + plain))
    )
    if os.name == "nt":
        candidates.extend(
            "\\\\?\\" + candidate
            for candidate in tuple(candidates)
            if not candidate.startswith("\\\\?\\")
        )
        candidates.extend(
            candidate.replace("\\", "/") for candidate in tuple(candidates)
        )
    for candidate in sorted(dict.fromkeys(candidates), key=len, reverse=True):
        escaped = json.dumps(candidate, ensure_ascii=False)[1:-1]
        text = text.replace(escaped, WS_SENTINEL)
        text = text.replace(candidate, WS_SENTINEL)
    if os.name == "nt":
        text = text.replace(WS_SENTINEL + "\\\\", WS_SENTINEL + "/")
        text = text.replace(WS_SENTINEL + "\\", WS_SENTINEL + "/")
    return text


# Path-bound token envelopes (uest1/uect1/uesp1) hide the workspace path
# inside their base64url payload, so plain text masking cannot reach them.
# Comparison rewrites the workspace path inside the decoded payload and
# re-encodes; the checksum is carried over unchanged because this is a
# comparison normalization, not a validation.
TOKEN_ENVELOPE_RE = re.compile(
    r"(?<![A-Za-z0-9_-])(uest1|uect1|uesp1)\.([A-Za-z0-9_-]+)\.([A-Za-z0-9_-]+)"
)


def mask_token_paths(text: str, workspace: Path) -> str:
    def rewrite(match: re.Match[str]) -> str:
        prefix, payload, checksum = match.groups()
        try:
            padded = payload + "=" * (-len(payload) % 4)
            decoded = base64.urlsafe_b64decode(padded).decode("utf-8")
        except (ValueError, UnicodeDecodeError):
            return match.group(0)
        masked = mask_workspace(decoded, workspace)
        # The policy fingerprint hashes the absolute config path, so it is
        # host-specific by construction; it is normalized on both sides and
        # covered by dedicated core tests instead of the corpus.
        masked = re.sub(
            r'"policy":"[A-Za-z0-9_=-]+"', '"policy":"__POLICY__"', masked
        )
        if masked == decoded:
            return match.group(0)
        reencoded = (
            base64.urlsafe_b64encode(masked.encode("utf-8"))
            .decode("ascii")
            .rstrip("=")
        )
        # The signature covers the original (unmasked) payload bytes and is
        # therefore host-specific as well; it is normalized on both sides.
        return f"{prefix}.{reencoded}.__SIG__"

    return TOKEN_ENVELOPE_RE.sub(rewrite, text)


def json_matches(expected: object, actual: object) -> bool:
    if expected == ANY_SENTINEL:
        return True
    if isinstance(expected, dict) and isinstance(actual, dict):
        if set(expected) != set(actual):
            return False
        return all(json_matches(expected[key], actual[key]) for key in expected)
    if isinstance(expected, list) and isinstance(actual, list):
        if len(expected) != len(actual):
            return False
        return all(
            json_matches(left, right) for left, right in zip(expected, actual)
        )
    return type(expected) is type(actual) and expected == actual


def substitute_references(value: str, step_outputs: list[dict[str, object]]) -> str:
    def replace(match: re.Match[str]) -> str:
        payload = step_outputs[int(match.group(1))]
        field = payload[match.group(2)]
        if not isinstance(field, str):
            raise KeyError(match.group(0))
        return field

    return STEP_REFERENCE.sub(replace, value)


def compare_stream(
    label: str,
    expectation: object,
    actual_text: str,
    workspace: Path,
    failures: list[str],
) -> None:
    masked = mask_token_paths(mask_workspace(actual_text, workspace), workspace)
    if isinstance(expectation, dict) and "json" in expectation:
        try:
            actual_payload = json.loads(masked)
        except ValueError:
            failures.append(f"{label}: expected JSON, got: {masked[:200]!r}")
            return
        if not json_matches(expectation["json"], actual_payload):
            failures.append(
                f"{label}: JSON mismatch\n  expected: "
                f"{json.dumps(expectation['json'], ensure_ascii=False)}\n"
                f"  actual:   {json.dumps(actual_payload, ensure_ascii=False)}"
            )
        return
    expected_text = expectation if isinstance(expectation, str) else ""
    if masked != expected_text:
        failures.append(
            f"{label}: text mismatch\n  expected: {expected_text!r}\n"
            f"  actual:   {masked!r}"
        )


def run_case(case_path: Path, cli: Path) -> list[str]:
    raw_case = json.loads(case_path.read_text(encoding="utf-8"))
    if not isinstance(raw_case, dict):
        return ["case root must be an object"]
    case: dict[str, object] = raw_case
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="uec-") as temp_dir:
        workspace = normalized_workspace(temp_dir)
        try:
            setup_workspace(workspace, case)
            raw_steps = case.get("steps")
            if not isinstance(raw_steps, list):
                raise ValueError("steps must be a list")
            step_outputs: list[dict[str, object]] = []
            for index, raw_step in enumerate(raw_steps):
                step = descriptor_map(raw_step, f"steps[{index}]")
                raw_argv = step.get("argv")
                if not isinstance(raw_argv, list) or any(
                    not isinstance(argument, str) for argument in raw_argv
                ):
                    raise ValueError(f"steps[{index}].argv must be a list of strings")
                argv = [
                    substitute_references(argument, step_outputs)
                    for argument in raw_argv
                ]
                raw_cwd = step.get("cwd")
                if raw_cwd is None:
                    cwd = workspace
                else:
                    if not isinstance(raw_cwd, str):
                        raise ValueError(f"steps[{index}].cwd must be a string")
                    cwd = relative_target(
                        workspace,
                        substitute_references(raw_cwd, step_outputs),
                        f"steps[{index}].cwd",
                    )
                    if not cwd.is_dir():
                        raise ValueError(f"steps[{index}].cwd is not a directory")

                raw_timeout = step.get("timeout", 120)
                if (
                    not isinstance(raw_timeout, int)
                    or isinstance(raw_timeout, bool)
                    or raw_timeout <= 0
                ):
                    raise ValueError(f"steps[{index}].timeout must be a positive integer")
                completed = subprocess.run(
                    cli_command(cli, *argv),
                    cwd=cwd,
                    env=step_environment(case, step, step_outputs),
                    input=step_stdin(step, step_outputs),
                    capture_output=True,
                    timeout=raw_timeout,
                )
                stdout_text = completed.stdout.decode("utf-8", errors="replace")
                stderr_text = completed.stderr.decode("utf-8", errors="replace")
                label = f"step {index}"
                expected_exit = step.get("exit", 0)
                if completed.returncode != expected_exit:
                    failures.append(
                        f"{label}: exit {completed.returncode} != "
                        f"{expected_exit}\n  stdout: {stdout_text[:200]!r}\n"
                        f"  stderr: {stderr_text[:200]!r}"
                    )
                compare_stream(
                    f"{label} stdout",
                    step.get("stdout", ""),
                    stdout_text,
                    workspace,
                    failures,
                )
                compare_stream(
                    f"{label} stderr",
                    step.get("stderr", ""),
                    stderr_text,
                    workspace,
                    failures,
                )
                parsed: dict[str, object] = {}
                for stream_text in (stdout_text, stderr_text):
                    try:
                        candidate = json.loads(stream_text)
                    except ValueError:
                        continue
                    if isinstance(candidate, dict):
                        parsed = candidate
                        break
                step_outputs.append(parsed)
            compare_filesystem_expectations(case, workspace, failures)
        except (KeyError, OSError, ValueError) as error:
            failures.append(f"case definition/setup error: {error}")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, help="uni-edit executable path")
    parser.add_argument(
        "--corpus",
        default=str(Path(__file__).parent),
        help="corpus directory containing cases/",
    )
    parser.add_argument(
        "--only",
        action="append",
        help="run only case names containing this text; repeatable (union)",
    )
    arguments = parser.parse_args()
    cli = Path(arguments.cli).resolve()
    if not cli.exists() or not cli_is_launchable(cli):
        print(f"CLI not executable: {cli}", file=sys.stderr)
        return 2
    case_paths = sorted((Path(arguments.corpus) / "cases").glob("*.json"))
    if arguments.only:
        case_paths = [
            path
            for path in case_paths
            if any(needle in path.stem for needle in arguments.only)
        ]
    if not case_paths:
        print("no corpus cases found", file=sys.stderr)
        return 2
    failed = 0
    skipped = 0
    for case_path in case_paths:
        raw_case = json.loads(case_path.read_text(encoding="utf-8"))
        if not isinstance(raw_case, dict):
            failures = ["case root must be an object"]
        else:
            try:
                unavailable = missing_capabilities(raw_case)
            except ValueError as error:
                failures = [f"case definition/setup error: {error}"]
            else:
                if unavailable:
                    skipped += 1
                    print(
                        f"skip {case_path.stem}: unavailable capabilities "
                        f"{', '.join(unavailable)}"
                    )
                    continue
                failures = run_case(case_path, cli)
        if failures:
            failed += 1
            print(f"FAIL {case_path.stem}")
            for failure in failures:
                print(f"  {failure}")
        else:
            print(f"ok   {case_path.stem}")
    runnable = len(case_paths) - skipped
    print(f"{runnable - failed}/{runnable} corpus cases passed", end="")
    if skipped:
        print(f"; {skipped} skipped")
    else:
        print()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
