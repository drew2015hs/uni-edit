#!/bin/sh

set -eu

fail() {
  printf 'uni-edit installer: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'USAGE'
Install, inspect, or roll back a versioned uni-edit native payload.

Usage:
  ./install.sh [--prefix PREFIX]
  ./install.sh --list [--prefix PREFIX]
  ./install.sh --rollback VERSION-TARGET [--prefix PREFIX]

The default prefix is $HOME/.local. The installer never edits shell profiles,
downloads code, removes older payloads, or falls back to Python.
USAGE
}

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
prefix=${HOME:?HOME is required}/.local
mode=install
rollback_id=

while [ "$#" -gt 0 ]; do
  case "$1" in
    --prefix)
      [ "$#" -ge 2 ] || fail "--prefix requires a path"
      prefix=$2
      shift 2
      ;;
    --list)
      [ "$mode" = install ] || fail "choose only one of --list and --rollback"
      mode=list
      shift
      ;;
    --rollback)
      [ "$mode" = install ] || fail "choose only one of --list and --rollback"
      [ "$#" -ge 2 ] || fail "--rollback requires VERSION-TARGET"
      mode=rollback
      rollback_id=$2
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "unknown argument: $1"
      ;;
  esac
done

case "$prefix" in
  /*) ;;
  *) fail "--prefix must be an absolute path: $prefix" ;;
esac
[ "$prefix" != "/" ] || fail "refusing to install into /"

versions_root=$prefix/lib/uni-edit
stable_bin=$prefix/bin/uni-edit
stable_mcp=$prefix/bin/uni-edit-mcp
stable_share=$prefix/share/uni-edit
current_file=$versions_root/CURRENT
stage_path=
tmp_bin_link=
tmp_mcp_link=
tmp_share_link=
tmp_current=

cleanup() {
  [ -z "$stage_path" ] || rm -rf -- "$stage_path"
  [ -z "$tmp_bin_link" ] || rm -f -- "$tmp_bin_link"
  [ -z "$tmp_mcp_link" ] || rm -f -- "$tmp_mcp_link"
  [ -z "$tmp_share_link" ] || rm -f -- "$tmp_share_link"
  [ -z "$tmp_current" ] || rm -f -- "$tmp_current"
}
trap cleanup EXIT HUP INT TERM

validate_id() {
  case "$1" in
    ''|*[!A-Za-z0-9._-]*) fail "invalid payload identifier: $1" ;;
  esac
}

payload_path() {
  printf '%s/%s\n' "$versions_root" "$1"
}

validate_payload() {
  candidate=$(payload_path "$1")
  [ -d "$candidate" ] || fail "payload is not installed: $1"
  [ -f "$candidate/.complete" ] || fail "payload is incomplete: $1"
  marker=$(sed -n '1p' "$candidate/.complete")
  [ "$marker" = "$1" ] || fail "payload marker mismatch: $1"
  [ -x "$candidate/bin/uni-edit" ] || fail "payload binary is missing or not executable: $1"
  [ -x "$candidate/bin/uni-edit-mcp" ] || fail "payload typed server is missing or not executable: $1"
  [ -d "$candidate/share/uni-edit" ] || fail "payload adapter bundle is missing: $1"
}

managed_link_target() {
  path=$1
  kind=$2
  if [ ! -e "$path" ] && [ ! -L "$path" ]; then
    printf '\n'
    return 0
  fi
  [ -L "$path" ] || fail "refusing to replace unrelated path: $path"
  target=$(readlink "$path") || fail "cannot inspect managed link: $path"
  case "$kind:$target" in
    bin:"$versions_root"/*/bin/uni-edit) ;;
    mcp:"$versions_root"/*/bin/uni-edit-mcp) ;;
    share:"$versions_root"/*/share/uni-edit) ;;
    *) fail "refusing to replace unrelated link: $path -> $target" ;;
  esac
  printf '%s\n' "$target"
}

restore_link() {
  path=$1
  prior=$2
  scratch=$path.restore.$$
  rm -f -- "$scratch"
  if [ -n "$prior" ]; then
    ln -s -- "$prior" "$scratch" || return 1
    mv -f -- "$scratch" "$path" || return 1
  else
    rm -f -- "$path" || return 1
  fi
}

switch_payload() {
  selected=$1
  validate_id "$selected"
  validate_payload "$selected"
  selected_root=$(payload_path "$selected")
  selected_bin=$selected_root/bin/uni-edit
  selected_mcp=$selected_root/bin/uni-edit-mcp
  selected_share=$selected_root/share/uni-edit

  mkdir -p -- "$prefix/bin" "$prefix/share" "$versions_root"
  old_bin=$(managed_link_target "$stable_bin" bin)
  old_mcp=$(managed_link_target "$stable_mcp" mcp)
  old_share=$(managed_link_target "$stable_share" share)

  tmp_bin_link=$prefix/bin/.uni-edit.$$.tmp
  tmp_mcp_link=$prefix/bin/.uni-edit-mcp.$$.tmp
  tmp_share_link=$prefix/share/.uni-edit.$$.tmp
  tmp_current=$versions_root/.CURRENT.$$.tmp
  rm -f -- "$tmp_bin_link" "$tmp_mcp_link" "$tmp_share_link" "$tmp_current"
  ln -s -- "$selected_bin" "$tmp_bin_link" || fail "cannot stage stable binary link"
  ln -s -- "$selected_mcp" "$tmp_mcp_link" || fail "cannot stage stable typed server link"
  ln -s -- "$selected_share" "$tmp_share_link" || fail "cannot stage stable share link"
  printf '%s\n' "$selected" >"$tmp_current" || fail "cannot stage CURRENT record"

  if ! mv -f -- "$tmp_bin_link" "$stable_bin"; then
    fail "cannot switch stable binary"
  fi
  tmp_bin_link=
  if ! mv -f -- "$tmp_mcp_link" "$stable_mcp"; then
    restore_link "$stable_bin" "$old_bin" || fail "typed server switch failed and binary restoration also failed"
    fail "cannot switch stable typed server; previous binary restored"
  fi
  tmp_mcp_link=
  if ! mv -f -- "$tmp_share_link" "$stable_share"; then
    restore_link "$stable_mcp" "$old_mcp" || fail "share switch failed and typed server restoration also failed"
    restore_link "$stable_bin" "$old_bin" || fail "share switch failed and binary restoration also failed"
    fail "cannot switch stable adapter bundle; previous binary and typed server restored"
  fi
  tmp_share_link=
  if ! mv -f -- "$tmp_current" "$current_file"; then
    restore_link "$stable_share" "$old_share" || fail "CURRENT update failed and share restoration also failed"
    restore_link "$stable_mcp" "$old_mcp" || fail "CURRENT update failed and typed server restoration also failed"
    restore_link "$stable_bin" "$old_bin" || fail "CURRENT update failed and binary restoration also failed"
    fail "cannot record current payload; previous installation restored"
  fi
  tmp_current=
  printf 'uni-edit %s selected at %s\n' "$selected" "$stable_bin"
}

install_payload() {
  [ -f "$script_dir/VERSION" ] || fail "archive VERSION is missing"
  [ -f "$script_dir/TARGET" ] || fail "archive TARGET is missing"
  version=$(sed -n '1p' "$script_dir/VERSION")
  target=$(sed -n '1p' "$script_dir/TARGET")
  payload_id=$version-$target
  validate_id "$payload_id"
  [ -x "$script_dir/bin/uni-edit" ] || fail "archive native binary is missing or not executable"
  [ -x "$script_dir/bin/uni-edit-mcp" ] || fail "archive typed server is missing or not executable"
  [ -d "$script_dir/share/uni-edit" ] || fail "archive adapter bundle is missing"

  mkdir -p -- "$versions_root"
  final_path=$(payload_path "$payload_id")
  if [ -e "$final_path" ]; then
    validate_payload "$payload_id"
  else
    stage_path=$versions_root/.stage-$payload_id-$$
    [ ! -e "$stage_path" ] || fail "staging path already exists: $stage_path"
    mkdir -p -- "$stage_path/bin" "$stage_path/share"
    cp -p -- "$script_dir/bin/uni-edit" "$stage_path/bin/uni-edit"
    cp -p -- "$script_dir/bin/uni-edit-mcp" "$stage_path/bin/uni-edit-mcp"
    cp -R -- "$script_dir/share/uni-edit" "$stage_path/share/uni-edit"
    chmod 755 "$stage_path/bin/uni-edit" "$stage_path/bin/uni-edit-mcp"
    printf '%s\n' "$payload_id" >"$stage_path/.complete"
    mv -- "$stage_path" "$final_path" || fail "cannot publish versioned payload"
    stage_path=
  fi
  switch_payload "$payload_id"
}

list_payloads() {
  current=
  if [ -f "$current_file" ]; then
    current=$(sed -n '1p' "$current_file")
  fi
  found=0
  for candidate in "$versions_root"/*; do
    [ -d "$candidate" ] || continue
    identifier=${candidate##*/}
    [ -f "$candidate/.complete" ] || continue
    marker=$(sed -n '1p' "$candidate/.complete")
    [ "$marker" = "$identifier" ] || continue
    found=1
    if [ "$identifier" = "$current" ]; then
      printf '* %s\n' "$identifier"
    else
      printf '  %s\n' "$identifier"
    fi
  done
  [ "$found" -eq 1 ] || printf 'no complete uni-edit payloads installed under %s\n' "$versions_root"
}

case "$mode" in
  install) install_payload ;;
  list) list_payloads ;;
  rollback) switch_payload "$rollback_id" ;;
  *) fail "internal mode error: $mode" ;;
esac
