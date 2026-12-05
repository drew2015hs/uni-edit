from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[1]
HOOKS_DIR = REPO_ROOT / "hooks"
HOOK_TEST_TMP = REPO_ROOT / "tests" / "_hook_tmp"
NOMINAL_CLI_PATH_BYTES = 64


def native_binary() -> Path:
    explicit = os.environ.get("UNI_EDIT_NATIVE_BIN")
    if explicit:
        candidate = Path(explicit).resolve()
        if candidate.is_file():
            return candidate
        raise RuntimeError(f"UNI_EDIT_NATIVE_BIN does not exist: {candidate}")

    suffix = ".exe" if os.name == "nt" else ""
    for profile in ("release", "debug"):
        candidate = REPO_ROOT / "crates" / "target" / profile / f"uni-edit-rs{suffix}"
        if candidate.is_file():
            return candidate
    raise RuntimeError(
        "native hook tests require a built Rust CLI; run "
        "cargo build --manifest-path crates/Cargo.toml --locked"
    )


def hook_command(name: str) -> list[str]:
    if os.name == "nt":
        command_processor = os.environ.get("COMSPEC", r"C:\Windows\System32\cmd.exe")
        return [
            command_processor,
            "/d",
            "/s",
            "/c",
            str(HOOKS_DIR / "run-hook.cmd"),
            name,
        ]
    return [str(HOOKS_DIR / name)]


def run_hook(
    name: str,
    payload: dict[str, object],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
) -> tuple[int, str]:
    run_env = os.environ.copy()
    run_env["UNI_EDIT_NATIVE_BIN"] = str(native_binary())
    run_env["UNI_EDIT_REPO_ROOT"] = str(REPO_ROOT)
    run_env.pop("CLAUDE_PLUGIN_ROOT", None)
    if env:
        run_env.update(env)
    completed = subprocess.run(
        hook_command(name),
        input=json.dumps(payload),
        text=True,
        capture_output=True,
        check=False,
        cwd=str(cwd or REPO_ROOT),
        env=run_env,
    )
    return completed.returncode, completed.stdout.strip()


class HookTests(unittest.TestCase):
    def isolated_temp_dir(self) -> tempfile.TemporaryDirectory[str]:
        HOOK_TEST_TMP.mkdir(exist_ok=True)
        return tempfile.TemporaryDirectory(prefix="case-", dir=HOOK_TEST_TMP)

    def test_pre_tool_guard_denies_managed_file(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\n',
                encoding="utf-8",
            )
            target = root / "sample.txt"
            target.write_text("hello\n", encoding="utf-8")

            code, output = run_hook(
                "pre-tool-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Edit",
                    "tool_input": {"file_path": str(target)},
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            payload = json.loads(output)
            self.assertEqual(
                payload["hookSpecificOutput"]["permissionDecision"],
                "deny",
            )
            reason = payload["hookSpecificOutput"]["permissionDecisionReason"]
            self.assertIn("next_action:", reason)
            self.assertIn("create FILE", reason)
            self.assertIn("read FILE", reason)
            self.assertIn("patch", reason)
            self.assertIn("--agent", reason)
            self.assertLess(len(output.encode("utf-8")), 500)

    def test_pre_tool_guard_points_absent_managed_write_to_create(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "utf-8"\nnewline = "lf"\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "new.txt"

            code, output = run_hook(
                "pre-tool-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Write",
                    "tool_input": {"file_path": str(target)},
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            payload = json.loads(output)
            self.assertEqual(
                payload["hookSpecificOutput"]["permissionDecision"],
                "deny",
            )
            reason = payload["hookSpecificOutput"]["permissionDecisionReason"]
            self.assertIn("create FILE --content-file - --agent", reason)
            self.assertLess(len(output.encode("utf-8")), 500)

    def test_session_start_is_minimal_and_points_to_on_demand_skill(self) -> None:
        bootstrap_path = REPO_ROOT / "skills" / "using-uni-edit" / "BOOTSTRAP.md"
        bootstrap = bootstrap_path.read_text(encoding="utf-8").strip()
        self.assertLess(len(bootstrap.encode("utf-8")), 1000)

        code, output = run_hook(
            "session-start",
            {},
            env={"CLAUDE_PLUGIN_ROOT": str(REPO_ROOT)},
        )

        self.assertEqual(code, 0)
        payload = json.loads(output)
        context = payload["hookSpecificOutput"]["additionalContext"]
        cli = context.partition("\nResolved CLI: ")[2].partition("\n")[0]
        self.assertTrue(cli)
        escaped_cli = json.dumps(cli, ensure_ascii=False)[1:-1]
        self.assertEqual(output.count(escaped_cli), 1)
        self.assertLess(
            len(output.encode("utf-8"))
            - len(escaped_cli.encode("utf-8"))
            + NOMINAL_CLI_PATH_BYTES,
            1000,
        )
        self.assertLess(
            len(context.encode("utf-8")) - len(cli.encode("utf-8")) + NOMINAL_CLI_PATH_BYTES,
            1000,
        )
        self.assertIn(bootstrap, context)
        self.assertIn("using-uni-edit", context)
        self.assertIn("on demand", context)
        self.assertIn("create FILE", context)
        self.assertIn("read FILE", context)
        self.assertIn("--find LITERAL", context)
        self.assertIn("patch", context)
        self.assertIn("--agent", context)
        self.assertNotIn("# Using uni-edit", context)
        self.assertNotIn("next_action", payload)

    def test_entry_hooks_delegate_once_to_native_transport(self) -> None:
        for name in ("pre-tool-guard", "pre-tool-bash-guard", "post-tool-verify"):
            with self.subTest(name=name):
                hook_text = (HOOKS_DIR / name).read_text(encoding="utf-8")
                self.assertEqual(hook_text.count("run_native_hook"), 1)
                self.assertNotIn("_hook_python", hook_text)
                self.assertNotIn("HOOK_INPUT", hook_text)

        library = (HOOKS_DIR / "lib.sh").read_text(encoding="utf-8")
        self.assertIn('exec "${cli}" __hook "${kind}"', library)
        self.assertNotIn("python3", library)
        self.assertNotIn("_hook_python", library)

        windows_runner = (HOOKS_DIR / "run-hook.cmd").read_text(encoding="utf-8")
        self.assertIn('__hook "%HOOK_NAME%"', windows_runner)
        self.assertIn("native hook unavailable", windows_runner)
        self.assertIn("SessionStart unavailable", windows_runner)

    def test_pre_tool_guard_allows_file_without_config(self) -> None:
        with tempfile.TemporaryDirectory(
            prefix="uni-edit-hook-outside-",
        ) as temp_dir:
            root = Path(temp_dir)
            target = root / "sample.txt"
            target.write_text("hello\n", encoding="utf-8")

            code, output = run_hook(
                "pre-tool-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Edit",
                    "tool_input": {"file_path": str(target)},
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_allows_uni_edit(self) -> None:
        code, output = run_hook(
            "pre-tool-bash-guard",
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {
                    "command": "./uni-edit read README.md --json",
                },
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_denies_sed_on_managed_file(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\n',
                encoding="utf-8",
            )
            target = root / "sample.txt"
            target.write_text("hello\n", encoding="utf-8")

            code, output = run_hook(
                "pre-tool-bash-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Bash",
                    "tool_input": {
                        "command": f"sed -i 's/hello/world/' {target}",
                    },
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            payload = json.loads(output)
            self.assertEqual(
                payload["hookSpecificOutput"]["permissionDecision"],
                "deny",
            )

    def test_pre_tool_bash_guard_allows_read_only_grep(self) -> None:
        code, output = run_hook(
            "pre-tool-bash-guard",
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": "grep -R uni-edit ."},
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_allows_create_stdin_heredoc(self) -> None:
        command = (
            "uni-edit create new.txt --content-file - --agent <<'EOF'\n"
            "new content\n"
            "EOF"
        )

        code, output = run_hook(
            "pre-tool-bash-guard",
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": command},
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_allows_patch_stdin_heredoc(self) -> None:
        command = (
            "uni-edit patch sample.txt - --expect-hash abc123 --agent <<'PATCH'\n"
            "@@ -1 +1 @@\n"
            "-before\n"
            "+--dry-run\n"
            "PATCH"
        )

        code, output = run_hook(
            "pre-tool-bash-guard",
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": command},
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_treats_quoted_heredoc_body_as_literal(self) -> None:
        command = (
            "uni-edit patch sample.txt - --expect-hash abc123 --agent <<'LITERAL_PATCH'\n"
            "@@ -1 +1 @@\n"
            "-before\n"
            "+$(touch managed.txt) `echo x` | > && --dry-run\n"
            "LITERAL_PATCH"
        )

        code, output = run_hook(
            "pre-tool-bash-guard",
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": command},
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_denies_unquoted_heredoc(self) -> None:
        bodies = (
            "@@ -1 +1 @@\n-before\n+after",
            "$(touch managed.txt)\n@@ -1 +1 @@\n-before\n+after",
        )
        for body in bodies:
            with self.subTest(body=body):
                command = (
                    "uni-edit patch sample.txt - --expect-hash abc123 --agent <<PATCH\n"
                    f"{body}\n"
                    "PATCH"
                )
                code, output = run_hook(
                    "pre-tool-bash-guard",
                    {
                        "hook_event_name": "PreToolUse",
                        "tool_name": "Bash",
                        "tool_input": {"command": command},
                    },
                )

                self.assertEqual(code, 0)
                self.assertEqual(
                    json.loads(output)["hookSpecificOutput"]["permissionDecision"],
                    "deny",
                )

    def test_post_tool_verify_skips_read_only_bash(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\n',
                encoding="utf-8",
            )
            target = root / "sample.txt"
            target.write_text("hello\n", encoding="utf-8")

            code, output = run_hook(
                "post-tool-verify",
                {
                    "hook_event_name": "PostToolUse",
                    "tool_name": "Bash",
                    "tool_input": {
                        "command": f"{REPO_ROOT}/uni-edit read {target} --json",
                    },
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            self.assertEqual(output, "{}")

    def test_post_tool_verify_skips_ls(self) -> None:
        code, output = run_hook(
            "post-tool-verify",
            {
                "hook_event_name": "PostToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": "ls LegacySrc"},
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_post_tool_verify_skips_write_outside_managed_scope(self) -> None:
        with tempfile.TemporaryDirectory(
            prefix="uni-edit-hook-write-",
        ) as temp_dir:
            spec = Path(temp_dir) / "edit-spec.json"
            spec.write_text("{}", encoding="utf-8")

            code, output = run_hook(
                "post-tool-verify",
                {
                    "hook_event_name": "PostToolUse",
                    "tool_name": "Write",
                    "tool_input": {"file_path": str(spec)},
                },
                cwd=REPO_ROOT,
            )

            self.assertEqual(code, 0)
            self.assertEqual(output, "{}")

    def test_post_tool_verify_skips_uni_edit_replace_help(self) -> None:
        code, output = run_hook(
            "post-tool-verify",
            {
                "hook_event_name": "PostToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": "uni-edit replace --help"},
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_denies_compound_uni_edit_with_git(self) -> None:
        code, output = run_hook(
            "pre-tool-bash-guard",
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {
                    "command": "uni-edit replace file.txt --old a --new b && git add file.txt",
                },
            },
        )

        self.assertEqual(code, 0)
        payload = json.loads(output)
        self.assertEqual(payload["hookSpecificOutput"]["permissionDecision"], "deny")

    def test_pre_tool_bash_guard_does_not_trust_quoted_uni_edit_text(self) -> None:
        code, output = run_hook(
            "pre-tool-bash-guard",
            {
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {
                    "command": "printf '%s\\n' 'uni-edit read file.txt --json'",
                },
            },
        )

        self.assertEqual(code, 0)
        self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_denies_common_managed_write_bypasses(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            source = root / "source.txt"
            source.write_text("source\n", encoding="utf-8")
            target = root / "target.txt"
            target.write_text("target\n", encoding="utf-8")
            commands = [
                f"cp {source} {target}",
                f"mv {source} {target}",
                f"truncate -s 0 {target}",
                f"dd if=/dev/null of={target}",
                f"touch {target}",
                f"rm {target}",
                f"printf x | tee {target}",
                f"echo x 2> {target}",
                f"bash -c 'printf x > {target}'",
                f'echo "$(cp {source} {target})"',
                f"echo `truncate -s 0 {target}`",
                f"cat <(cp {source} {target})",
                (
                    "python3 -c 'from pathlib import Path; "
                    f'Path("{target}").write_text("x")\''
                ),
                (
                    "node -e 'require(\"fs\")."
                    f'writeFileSync("{target}", "x")\''
                ),
            ]

            for command in commands:
                with self.subTest(command=command):
                    code, output = run_hook(
                        "pre-tool-bash-guard",
                        {
                            "hook_event_name": "PreToolUse",
                            "tool_name": "Bash",
                            "tool_input": {"command": command},
                        },
                        cwd=root,
                    )
                    self.assertEqual(code, 0)
                    self.assertEqual(
                        json.loads(output)["hookSpecificOutput"][
                            "permissionDecision"
                        ],
                        "deny",
                    )

    def test_pre_tool_bash_guard_denies_all_mixed_uni_edit_separators(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nmanaged = true\n',
                encoding="utf-8",
            )
            source = root / "source.txt"
            source.write_text("source\n", encoding="utf-8")
            target = root / "target.txt"
            target.write_text("target\n", encoding="utf-8")
            commands = [
                f"uni-edit read {target} --json; cp {source} {target}",
                f"uni-edit read {target} --json || truncate -s 0 {target}",
                f"uni-edit read {target} --json | tee {target}",
                f"uni-edit read {target} --json & cp {source} {target}",
                f"uni-edit read {target} --json\ncp {source} {target}",
                f"uni-edit read {target} --json > {target}",
                f'uni-edit read "$(cp {source} {target})" --json',
            ]

            for command in commands:
                with self.subTest(command=command):
                    code, output = run_hook(
                        "pre-tool-bash-guard",
                        {
                            "hook_event_name": "PreToolUse",
                            "tool_name": "Bash",
                            "tool_input": {"command": command},
                        },
                        cwd=root,
                    )
                    self.assertEqual(code, 0)
                    self.assertEqual(
                        json.loads(output)["hookSpecificOutput"][
                            "permissionDecision"
                        ],
                        "deny",
                    )

    def test_pre_tool_bash_guard_allows_copy_from_managed_to_unmanaged(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nmanaged = true\n',
                encoding="utf-8",
            )
            source = root / "source.txt"
            source.write_text("source\n", encoding="utf-8")
            destination = Path(tempfile.gettempdir()) / f"uni-edit-copy-{root.name}.txt"
            command = f"cp {source} {destination}"
            if os.name == "nt":
                command = f"cp {source.as_posix()} {destination.as_posix()}"

            code, output = run_hook(
                "pre-tool-bash-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Bash",
                    "tool_input": {
                        "command": command,
                    },
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            self.assertEqual(output, "{}")

    def test_pre_tool_guard_fails_closed_for_missing_corrupt_and_policy_error(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            config_path = root / ".uni-edit.toml"
            config_path.write_text(
                '[defaults]\nencoding = "auto"\nnewline = "preserve"\nmanaged = true\n',
                encoding="utf-8",
            )
            corrupt = root / "corrupt.txt"
            corrupt.write_bytes(b"\x80")

            for label, target in (
                ("missing", root / "future.txt"),
                ("corrupt", corrupt),
            ):
                with self.subTest(label=label):
                    code, output = run_hook(
                        "pre-tool-guard",
                        {
                            "hook_event_name": "PreToolUse",
                            "tool_name": "Write",
                            "tool_input": {"file_path": str(target)},
                        },
                        cwd=root,
                    )
                    self.assertEqual(code, 0)
                    payload = json.loads(output)
                    self.assertEqual(
                        payload["hookSpecificOutput"]["permissionDecision"],
                        "deny",
                    )

            config_path.write_text('[defaults]\nmanaged = "yes"\n', encoding="utf-8")
            code, output = run_hook(
                "pre-tool-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Edit",
                    "tool_input": {"file_path": str(corrupt)},
                },
                cwd=root,
            )
            self.assertEqual(code, 0)
            self.assertEqual(
                json.loads(output)["hookSpecificOutput"]["permissionDecision"],
                "deny",
            )

    def test_pre_tool_guard_allows_explicitly_unmanaged_path(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                "\n".join(
                    [
                        "[defaults]",
                        "managed = true",
                        "",
                        "[[rules]]",
                        'glob = "generated/**"',
                        "managed = false",
                    ]
                ),
                encoding="utf-8",
            )
            target = root / "generated" / "future.bin"

            code, output = run_hook(
                "pre-tool-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Write",
                    "tool_input": {"file_path": str(target)},
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            self.assertEqual(output, "{}")

    def test_pre_tool_bash_guard_denies_redirect_to_new_managed_path(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "future.txt"

            code, output = run_hook(
                "pre-tool-bash-guard",
                {
                    "hook_event_name": "PreToolUse",
                    "tool_name": "Bash",
                    "tool_input": {"command": f"echo x > {target}"},
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            self.assertEqual(
                json.loads(output)["hookSpecificOutput"]["permissionDecision"],
                "deny",
            )

    def test_post_tool_verify_reports_corrupt_managed_file(self) -> None:
        with self.isolated_temp_dir() as temp_dir:
            root = Path(temp_dir)
            (root / ".uni-edit.toml").write_text(
                '[defaults]\nmanaged = true\n',
                encoding="utf-8",
            )
            target = root / "corrupt.txt"
            target.write_bytes(b"\x80")

            code, output = run_hook(
                "post-tool-verify",
                {
                    "hook_event_name": "PostToolUse",
                    "tool_name": "Write",
                    "tool_input": {"file_path": str(target)},
                },
                cwd=root,
            )

            self.assertEqual(code, 0)
            context = json.loads(output)["hookSpecificOutput"]["additionalContext"]
            self.assertIn(str(target), context)
            self.assertIn("verify failed", context)
            self.assertIn("next_action:", context)


if __name__ == "__main__":
    unittest.main()
