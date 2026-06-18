#!/usr/bin/env bash

set -euo pipefail

DEST_DIR="${HOME}/.local/bin"
DEST="${DEST_DIR}/uni-edit"

usage() {
  cat <<'EOF'
Install uni-edit onto PATH as ~/.local/bin/uni-edit.

Usage:
  scripts/install-cli-path.sh [SOURCE]

SOURCE defaults to the first existing candidate:
  1. $CLAUDE_PLUGIN_ROOT/uni-edit
  2. Newest ~/.claude/plugins/cache/uni-edit-dev/uni-edit/*/uni-edit
  3. ./uni-edit next to this script's repository root

Ensure ~/.local/bin is on your PATH (and Claude Code inherits it).
EOF
}

resolve_source() {
  if [ -n "${1:-}" ]; then
    if [ ! -x "$1" ]; then
      echo "install-cli-path: source is not executable: $1" >&2
      exit 1
    fi
    printf '%s\n' "$1"
    return 0
  fi

  if [ -n "${CLAUDE_PLUGIN_ROOT:-}" ] && [ -x "${CLAUDE_PLUGIN_ROOT}/uni-edit" ]; then
    printf '%s\n' "${CLAUDE_PLUGIN_ROOT}/uni-edit"
    return 0
  fi

  local cache_root="${HOME}/.claude/plugins/cache/uni-edit-dev/uni-edit"
  if [ -d "${cache_root}" ]; then
    local candidate
    candidate="$(find "${cache_root}" -mindepth 2 -maxdepth 2 -name uni-edit -type f -perm -111 2>/dev/null | sort -V | tail -1)"
    if [ -n "${candidate}" ]; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  fi

  local repo_root
  repo_root="$(cd "$(dirname "$0")/.." && pwd)"
  if [ -x "${repo_root}/uni-edit" ]; then
    printf '%s\n' "${repo_root}/uni-edit"
    return 0
  fi

  echo "install-cli-path: could not find uni-edit; pass SOURCE explicitly" >&2
  exit 1
}

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
  usage
  exit 0
fi

SOURCE="$(resolve_source "${1:-}")"
mkdir -p "${DEST_DIR}"
ln -sf "${SOURCE}" "${DEST}"
chmod +x "${SOURCE}"

echo "Installed ${DEST} -> ${SOURCE}"
if command -v uni-edit >/dev/null 2>&1; then
  echo "Verified: $(command -v uni-edit)"
  uni-edit inspect "${SOURCE}" --json >/dev/null 2>&1 || true
else
  echo "Note: ~/.local/bin is not on PATH in this shell. Add to shell profile:"
  echo '  export PATH="${HOME}/.local/bin:${PATH}"'
fi