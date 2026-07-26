#!/usr/bin/env bash

set -euo pipefail

DEST_DIR="${UNI_EDIT_BIN_DIR:-${HOME}/.local/bin}"
DEST="${DEST_DIR}/uni-edit"

usage() {
  cat <<'EOF'
Link an already-built native uni-edit binary into ~/.local/bin.

Usage:
  scripts/install-cli-path.sh [NATIVE_BINARY]

This is a source-checkout convenience command. Release users should extract a
native archive and run its install.sh or install.ps1 so the binary and adapter
assets are installed and rolled back together.

The source defaults to UNI_EDIT_NATIVE_BIN, an installed plugin binary, then
rust-core/target/release or rust-core/target/debug. Script launchers and Python
reference executables are rejected.
EOF
}

native_source() {
  local candidate="$1"
  if [ ! -f "${candidate}" ] || [ ! -x "${candidate}" ]; then
    return 1
  fi
  if [ "$(LC_ALL=C head -c 2 "${candidate}")" = '#!' ]; then
    return 1
  fi
  (
    cd "$(dirname "${candidate}")"
    printf '%s/%s\n' "$(pwd)" "$(basename "${candidate}")"
  )
}

resolve_source() {
  local repo_root root candidate
  if [ -n "${1:-}" ]; then
    if candidate="$(native_source "$1")"; then
      printf '%s\n' "${candidate}"
      return 0
    fi
    printf 'install-cli-path: not an executable native binary: %s\n' "$1" >&2
    exit 1
  fi

  if [ -n "${UNI_EDIT_NATIVE_BIN:-}" ]; then
    if candidate="$(native_source "${UNI_EDIT_NATIVE_BIN}")"; then
      printf '%s\n' "${candidate}"
      return 0
    fi
    printf 'install-cli-path: UNI_EDIT_NATIVE_BIN is not a native executable: %s\n' \
      "${UNI_EDIT_NATIVE_BIN}" >&2
    exit 1
  fi

  for root in "${CLAUDE_PLUGIN_ROOT:-}" "${CURSOR_PLUGIN_ROOT:-}"; do
    [ -n "${root}" ] || continue
    for candidate in "${root%/}/bin/uni-edit" "${root%/}/../../bin/uni-edit"; do
      if candidate="$(native_source "${candidate}")"; then
        printf '%s\n' "${candidate}"
        return 0
      fi
    done
  done

  repo_root="$(cd "$(dirname "$0")/.." && pwd)"
  for candidate in \
    "${repo_root}/rust-core/target/release/uni-edit-rs" \
    "${repo_root}/rust-core/target/debug/uni-edit-rs"; do
    if candidate="$(native_source "${candidate}")"; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  done

  printf '%s\n' 'install-cli-path: no built native binary found.' >&2
  printf '%s\n' 'next_action: cargo build --manifest-path rust-core/Cargo.toml --release --locked' >&2
  exit 1
}

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
  usage
  exit 0
fi

SOURCE="$(resolve_source "${1:-}")"
VERSION_OUTPUT="$("${SOURCE}" --version)"
case "${VERSION_OUTPUT}" in
  "uni-edit "*) ;;
  *)
    printf 'install-cli-path: unexpected native version output: %s\n' "${VERSION_OUTPUT}" >&2
    exit 1
    ;;
esac

mkdir -p "${DEST_DIR}"
if [ -L "${DEST}" ]; then
  if [ "$(readlink "${DEST}")" = "${SOURCE}" ]; then
    printf 'Already installed %s -> %s (%s)\n' "${DEST}" "${SOURCE}" "${VERSION_OUTPUT}"
    exit 0
  fi
  printf 'install-cli-path: refusing to replace existing symlink: %s\n' "${DEST}" >&2
  exit 1
fi
if [ -e "${DEST}" ]; then
  printf 'install-cli-path: refusing to replace existing path: %s\n' "${DEST}" >&2
  exit 1
fi

ln -s "${SOURCE}" "${DEST}"
printf 'Installed %s -> %s (%s)\n' "${DEST}" "${SOURCE}" "${VERSION_OUTPUT}"
