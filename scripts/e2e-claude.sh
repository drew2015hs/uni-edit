#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

usage() {
  cat <<'EOF'
Run uni-edit Claude Code end-to-end scenarios via `claude -p`.

Usage:
  scripts/e2e-claude.sh [scenario ...]

Scenarios (default: all):
  plugin_loads     SessionStart injects skill; uni-edit plugin loads
  deny_edit        PreToolUse blocks native Edit on managed file
  deny_bash        PreToolUse blocks shell write to managed file
  uni_edit_success Agent edits managed file through uni-edit CLI

Environment:
  UNI_EDIT_E2E=1           Required by tests/test_e2e_claude.py (this script sets it)
  UNI_EDIT_E2E_SKIP=1      Skip e2e in unittest
  UNI_EDIT_E2E_SCENARIOS   Comma-separated scenario filter for unittest

Examples:
  scripts/e2e-claude.sh
  scripts/e2e-claude.sh deny_edit deny_bash
  UNI_EDIT_E2E=1 python3 -m unittest tests.test_e2e_claude -v
EOF
}

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  usage
  exit 0
fi

if ! command -v claude >/dev/null 2>&1; then
  echo "error: claude CLI not found on PATH" >&2
  exit 1
fi

export UNI_EDIT_E2E=1
cd "${REPO_ROOT}"

python3 - <<'PY' "$@"
import sys
from tests.e2e_claude_lib import run_all_scenarios

selected = sys.argv[1:] or None
results = run_all_scenarios(selected)
failed = [r for r in results if not r.passed]
for result in results:
    status = "PASS" if result.passed else "FAIL"
    session = f" session={result.session_id}" if result.session_id else ""
    print(f"[{status}] {result.name}: {result.detail}{session}")

if failed:
    raise SystemExit(1)
PY