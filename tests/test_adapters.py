from __future__ import annotations

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock


REPO_ROOT = Path(__file__).resolve().parents[1]
SRC = REPO_ROOT / "reference" / "python" / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

from uni_edit.diagnostics import diagnose_adapter  # noqa: E402


SHARED_FILES = (
    "skills/using-uni-edit/BOOTSTRAP.md",
    "skills/using-uni-edit/SKILL.md",
)
ADAPTER_FILES: dict[str, tuple[str, ...]] = {
    "standalone": (),
    "claude": (
        ".claude-plugin/plugin.json",
        *SHARED_FILES,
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
        *SHARED_FILES,
        "hooks/hooks-cursor.json",
        "hooks/run-hook.cmd",
        "hooks/lib.sh",
        "hooks/session-start",
    ),
    "opencode": (
        ".opencode/plugins/uni-edit.js",
        *SHARED_FILES,
    ),
    "gemini": (
        "GEMINI.md",
        *SHARED_FILES,
    ),
    "codex": (
        "AGENTS.md",
        *SHARED_FILES,
    ),
}
EXECUTABLE_FILES = frozenset(
    {
        "hooks/run-hook.cmd",
        "hooks/session-start",
        "hooks/pre-tool-guard",
        "hooks/pre-tool-bash-guard",
        "hooks/post-tool-verify",
    }
)


def materialize_adapter(root: Path, name: str) -> None:
    for relative_path in ADAPTER_FILES[name]:
        path = root / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.suffix == ".json":
            content = "{}\n"
        elif path.suffix == ".js":
            content = "export {};\n"
        else:
            content = "adapter artifact\n"
        path.write_text(content, encoding="utf-8")
        if relative_path in EXECUTABLE_FILES:
            path.chmod(0o755)


class AdapterTests(unittest.TestCase):
    def test_adapter_capability_matrix_is_host_specific(self) -> None:
        expected = {
            "standalone": ("guidance_only", False, False, False),
            "claude": ("hard_guardrail", True, True, True),
            "cursor": ("guidance_only", True, False, False),
            "opencode": ("guidance_only", False, False, False),
            "gemini": ("guidance_only", False, False, False),
            "codex": ("guidance_only", False, False, False),
        }
        for name, (
            enforcement,
            hooks_available,
            write_guard_available,
            post_write_verify_available,
        ) in expected.items():
            with self.subTest(adapter=name), tempfile.TemporaryDirectory() as temp_dir:
                root = Path(temp_dir)
                materialize_adapter(root, name)
                with mock.patch(
                    "uni_edit.diagnostics.find_bash",
                    return_value="/bin/bash",
                ):
                    result = diagnose_adapter(name, root)

                self.assertEqual(result["enforcement"], enforcement)
                self.assertEqual(result["hooks_available"], hooks_available)
                self.assertEqual(
                    result["write_guard_available"],
                    write_guard_available,
                )
                self.assertEqual(
                    result["post_write_verify_available"],
                    post_write_verify_available,
                )
                self.assertEqual(result["artifact_issues"], [])
                self.assertEqual(
                    result["bootstrap_available"],
                    name != "standalone",
                )
                self.assertEqual(result["skill_available"], name != "standalone")
                if name in {"claude", "cursor"}:
                    self.assertEqual(result["runtime"], "bash")
                    self.assertTrue(result["runtime_available"])
                else:
                    self.assertIsNone(result["runtime_available"])
                if name not in {"standalone", "claude"}:
                    self.assertIn("block", result["action"])

    def test_missing_host_transport_only_affects_its_adapter(self) -> None:
        missing_by_adapter = {
            "claude": ".claude-plugin/plugin.json",
            "cursor": ".cursor-plugin/plugin.json",
            "opencode": ".opencode/plugins/uni-edit.js",
            "gemini": "GEMINI.md",
            "codex": "AGENTS.md",
        }
        expected_enforcement = {
            "standalone": "guidance_only",
            "claude": "hard_guardrail",
            "cursor": "guidance_only",
            "opencode": "guidance_only",
            "gemini": "guidance_only",
            "codex": "guidance_only",
        }
        for name, missing_path in missing_by_adapter.items():
            with self.subTest(adapter=name), tempfile.TemporaryDirectory() as temp_dir:
                root = Path(temp_dir)
                for adapter in ADAPTER_FILES:
                    materialize_adapter(root, adapter)
                (root / missing_path).unlink()
                with mock.patch(
                    "uni_edit.diagnostics.find_bash",
                    return_value="/bin/bash",
                ):
                    results = {
                        adapter: diagnose_adapter(adapter, root)
                        for adapter in ADAPTER_FILES
                    }

                issue = f"missing:{missing_path}"
                for adapter, result in results.items():
                    with self.subTest(checked_adapter=adapter):
                        if adapter == name:
                            self.assertEqual(result["enforcement"], "unavailable")
                            self.assertFalse(result["artifacts_available"])
                            self.assertEqual(result["artifact_issues"], [issue])
                            self.assertEqual(result["hook_issues"], [])
                            self.assertIn("artifact_issues", result["action"])
                        else:
                            self.assertEqual(
                                result["enforcement"],
                                expected_enforcement[adapter],
                            )
                            self.assertEqual(result["artifact_issues"], [])

    def test_missing_bash_only_disables_hook_based_adapters(self) -> None:
        for name in ("claude", "cursor", "opencode"):
            with self.subTest(adapter=name), tempfile.TemporaryDirectory() as temp_dir:
                root = Path(temp_dir)
                materialize_adapter(root, name)
                with mock.patch(
                    "uni_edit.diagnostics.find_bash",
                    return_value=None,
                ):
                    result = diagnose_adapter(name, root)

                if name in {"claude", "cursor"}:
                    self.assertEqual(result["enforcement"], "unavailable")
                    self.assertFalse(result["runtime_available"])
                    self.assertIn("Install Bash", result["action"])
                else:
                    self.assertEqual(result["enforcement"], "guidance_only")
                    self.assertIsNone(result["runtime_available"])

    @unittest.skipUnless(shutil.which("node"), "Node.js is required")
    def test_opencode_injects_only_the_shared_bootstrap(self) -> None:
        plugin_path = REPO_ROOT / ".opencode" / "plugins" / "uni-edit.js"
        checked = subprocess.run(
            ["node", "--check", str(plugin_path)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(checked.returncode, 0, checked.stderr)

        script = """
import { pathToFileURL } from "url";
const module = await import(pathToFileURL(process.argv[1]).href);
const plugin = await module.UniEditPlugin();
const config = {};
await plugin.config(config);
const output = { system: [] };
await plugin["experimental.chat.system.transform"]({}, output);
process.stdout.write(JSON.stringify({ config, output }));
"""
        completed = subprocess.run(
            ["node", "--input-type=module", "-e", script, str(plugin_path)],
            capture_output=True,
            text=True,
        )
        self.assertEqual(completed.returncode, 0, completed.stderr)
        payload = json.loads(completed.stdout)
        self.assertIn(str(REPO_ROOT / "skills"), payload["config"]["skills"]["paths"])

        bootstrap_path = REPO_ROOT / "skills" / "using-uni-edit" / "BOOTSTRAP.md"
        bootstrap = bootstrap_path.read_text(encoding="utf-8").strip()
        context = payload["output"]["system"][0]
        self.assertEqual(
            context,
            f"<EXTREMELY_IMPORTANT>\n{bootstrap}\n</EXTREMELY_IMPORTANT>",
        )
        self.assertLess(len(context.encode("utf-8")), 1000)
        self.assertNotIn("# Using uni-edit", context)

    @unittest.skipUnless(shutil.which("node"), "Node.js is required")
    def test_opencode_fails_visibly_when_bootstrap_is_missing(self) -> None:
        source = REPO_ROOT / ".opencode" / "plugins" / "uni-edit.js"
        with tempfile.TemporaryDirectory() as temp_dir:
            plugin_path = Path(temp_dir) / ".opencode" / "plugins" / "uni-edit.js"
            plugin_path.parent.mkdir(parents=True)
            shutil.copyfile(source, plugin_path)
            script = """
import { pathToFileURL } from "url";
const module = await import(pathToFileURL(process.argv[1]).href);
const plugin = await module.UniEditPlugin();
try {
  await plugin["experimental.chat.system.transform"]({}, { system: [] });
} catch (error) {
  process.stdout.write(error.message);
  process.exit(0);
}
process.exit(2);
"""
            completed = subprocess.run(
                ["node", "--input-type=module", "-e", script, str(plugin_path)],
                capture_output=True,
                text=True,
            )

        self.assertEqual(completed.returncode, 0, completed.stderr)
        self.assertIn("uni-edit bootstrap is missing:", completed.stdout)
        self.assertIn("BOOTSTRAP.md", completed.stdout)

    def test_all_instruction_adapters_share_a_sub_kilobyte_bootstrap(self) -> None:
        bootstrap_path = REPO_ROOT / "skills" / "using-uni-edit" / "BOOTSTRAP.md"
        bootstrap = bootstrap_path.read_text(encoding="utf-8")
        self.assertLess(len(bootstrap.encode("utf-8")), 1000)
        self.assertIn("Load `using-uni-edit` on demand", bootstrap)
        self.assertTrue((bootstrap_path.parent / "SKILL.md").is_file())
        self.assertEqual(
            (REPO_ROOT / "GEMINI.md").read_text(encoding="utf-8"),
            "@./skills/using-uni-edit/BOOTSTRAP.md\n",
        )


if __name__ == "__main__":
    unittest.main()
