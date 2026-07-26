#!/usr/bin/env bash

_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_REPO_ROOT="$(cd "${_LIB_DIR}/.." && pwd)"

_print_native_candidate() {
  local candidate="$1"
  if [ -n "${candidate}" ] && [ -x "${candidate}" ]; then
    printf '%s\n' "${candidate}"
    return 0
  fi
  if [ -n "${candidate}" ] && [ -x "${candidate}.exe" ]; then
    printf '%s\n' "${candidate}.exe"
    return 0
  fi
  return 1
}

uni_edit_cmd() {
  local root candidate

  if _print_native_candidate "${UNI_EDIT_NATIVE_BIN:-}"; then
    return 0
  fi

  for root in "${CLAUDE_PLUGIN_ROOT:-}" "${CURSOR_PLUGIN_ROOT:-}"; do
    [ -n "${root}" ] || continue
    for candidate in \
      "${root%/}/bin/uni-edit" \
      "${root%/}/../../bin/uni-edit"; do
      if _print_native_candidate "${candidate}"; then
        return 0
      fi
    done
  done

  for candidate in \
    "${_REPO_ROOT}/../../bin/uni-edit" \
    "${_REPO_ROOT}/bin/uni-edit" \
    "${_REPO_ROOT}/rust-core/target/release/uni-edit-rs" \
    "${_REPO_ROOT}/rust-core/target/debug/uni-edit-rs"; do
    if _print_native_candidate "${candidate}"; then
      return 0
    fi
  done

  candidate="$(command -v uni-edit 2>/dev/null || true)"
  if _print_native_candidate "${candidate}"; then
    return 0
  fi

  return 1
}

run_native_hook() {
  local kind="$1" cli
  case "${kind}" in
    pre-tool-guard|pre-tool-bash-guard|post-tool-verify) ;;
    *)
      printf 'uni-edit native hook rejected unknown kind: %s\n' "${kind}" >&2
      return 2
      ;;
  esac

  if ! cli="$(uni_edit_cmd)"; then
    printf 'uni-edit native hook unavailable: install the native CLI or set UNI_EDIT_NATIVE_BIN.\n' >&2
    return 127
  fi
  exec "${cli}" __hook "${kind}"
}
