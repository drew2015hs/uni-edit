from __future__ import annotations

import os
import unittest

from tests.e2e_claude_lib import (
    SCENARIOS,
    claude_available,
    e2e_enabled,
    run_all_scenarios,
)


@unittest.skipUnless(claude_available(), "claude CLI not found")
@unittest.skipUnless(e2e_enabled(), "set UNI_EDIT_E2E=1 to run Claude e2e tests")
class ClaudeE2ETests(unittest.TestCase):
    def test_all_scenarios(self) -> None:
        selected = os.environ.get("UNI_EDIT_E2E_SCENARIOS", "").strip()
        names = [part.strip() for part in selected.split(",") if part.strip()] or None
        results = run_all_scenarios(names)
        failures = [result for result in results if not result.passed]
        if failures:
            lines = [
                f"{result.name}: {result.detail} (session={result.session_id})"
                for result in failures
            ]
            self.fail("Claude e2e failures:\n" + "\n".join(lines))

    def test_scenario_registry_matches_runners(self) -> None:
        self.assertEqual(
            set(SCENARIOS),
            {"plugin_loads", "deny_edit", "deny_bash", "uni_edit_success"},
        )


if __name__ == "__main__":
    unittest.main()