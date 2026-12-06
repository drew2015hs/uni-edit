#!/bin/sh
# uni-edit one-line bootstrap installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.sh | sh
#
# It detects the platform, downloads the matching release archive plus its
# SHA-256 sidecar, verifies the checksum, and runs the archive's own
# install.sh. Only this bootstrap talks to the network; the inner installer
# stays offline and versioned.

set -eu

repo=${UNI_EDIT_REPO:-drew2015hs/uni-edit}
version=${UNI_EDIT_VERSION:-}
prefix=${UNI_EDIT_PREFIX:-${HOME:?HOME is required}/.local}
modify_path=ask

fail() {
  printf 'uni-edit bootstrap: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'USAGE'
Download, verify, and install the latest uni-edit native release.

Usage:
  bootstrap.sh [--version vX.Y.Z] [--prefix PREFIX] [--yes] [--no-modify-path]

Options:
  --version vX.Y.Z   Install an exact release tag instead of the latest.
  --prefix PREFIX    Install under PREFIX (default: $HOME/.local).
  --yes              Assume yes for the PATH question (non-interactive).
  --no-modify-path   Never edit a shell profile; print instructions instead.

Environment:
  UNI_EDIT_REPO      GitHub repository (default: drew2015hs/uni-edit).
  UNI_EDIT_VERSION   Same as --version.
  UNI_EDIT_PREFIX    Same as --prefix.
  UNI_EDIT_BASE_URL  Mirror directory holding the release archives; when set,
                     --version is required and GitHub is never contacted.

Windows users: run packaging/bootstrap.ps1 in PowerShell instead.
USAGE
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      [ "$#" -ge 2 ] || fail "--version requires a tag such as v0.1.0"
      version=$2
      shift 2
      ;;
    --prefix)
      [ "$#" -ge 2 ] || fail "--prefix requires a path"
      prefix=$2
      shift 2
      ;;
    --yes)
      modify_path=yes
      shift
      ;;
    --no-modify-path)
      modify_path=no
      shift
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

have() {
  command -v "$1" >/dev/null 2>&1
}

download() {
  url=$1
  out=$2
  if have curl; then
    case "$url" in
      https://*)
        curl -fsSL --proto '=https' --retry 2 -o "$out" "$url" \
          || fail "download failed: $url"
        ;;
      *)
        curl -fsSL -o "$out" "$url" || fail "download failed: $url"
        ;;
    esac
  elif have wget; then
    wget -q -O "$out" "$url" || fail "download failed: $url"
  else
    fail "curl or wget is required"
  fi
}

detect_target() {
  os=$(uname -s)
  arch=$(uname -m)
  case "$os" in
    Linux)
      case "$arch" in
        x86_64|amd64) printf 'x86_64-unknown-linux-musl\n' ;;
        aarch64|arm64) printf 'aarch64-unknown-linux-musl\n' ;;
        *) fail "no prebuilt archive for Linux/$arch; see the README source build section" ;;
      esac
      ;;
    Darwin)
      case "$arch" in
        arm64|aarch64) printf 'aarch64-apple-darwin\n' ;;
        x86_64) printf 'x86_64-apple-darwin\n' ;;
        *) fail "no prebuilt archive for macOS/$arch" ;;
      esac
      ;;
    MINGW*|MSYS*|CYGWIN*)
      fail "on Windows run packaging/bootstrap.ps1 in PowerShell"
      ;;
    *)
      fail "unsupported platform: $os/$arch"
      ;;
  esac
}

published_target() {
  case "$1:$2" in
    0.1.0:x86_64-unknown-linux-musl) printf 'x86_64-unknown-linux-gnu\n' ;;
    *) printf '%s\n' "$2" ;;
  esac
}

resolve_latest_tag() {
  # The /releases/latest URL redirects to /releases/tag/vX.Y.Z.
  if have curl; then
    final=$(curl -fsSLI -o /dev/null -w '%{url_effective}' \
      "https://github.com/$repo/releases/latest") \
      || fail "cannot resolve the latest release of $repo"
  else
    final=$(wget -q --max-redirect=10 --server-response -O /dev/null \
      "https://github.com/$repo/releases/latest" 2>&1 \
      | sed -n 's/^ *Location: *//p' | tail -1) \
      || fail "cannot resolve the latest release of $repo"
  fi
  tag=${final##*/}
  case "$tag" in
    v[0-9]*) printf '%s\n' "$tag" ;;
    *) fail "no published release found for $repo (resolved: $final)" ;;
  esac
}

verify_sha256() {
  dir=$1
  sidecar=$2
  if have sha256sum; then
    (cd "$dir" && sha256sum -c "$sidecar" >/dev/null 2>&1) \
      || fail "checksum verification failed"
  elif have shasum; then
    (cd "$dir" && shasum -a 256 -c "$sidecar" >/dev/null 2>&1) \
      || fail "checksum verification failed"
  else
    fail "sha256sum or shasum is required to verify the download"
  fi
}

path_contains() {
  case ":$PATH:" in
    *":$1:"*) return 0 ;;
    *) return 1 ;;
  esac
}

profile_file() {
  shell_name=${SHELL:-}
  shell_name=${shell_name##*/}
  case "$shell_name" in
    zsh) printf '%s\n' "$HOME/.zshrc" ;;
    bash) printf '%s\n' "$HOME/.bashrc" ;;
    *) printf '%s\n' "$HOME/.profile" ;;
  esac
}

configure_path() {
  bin_dir=$prefix/bin
  if path_contains "$bin_dir"; then
    return 0
  fi
  export_line="export PATH=\"$bin_dir:\$PATH\""
  profile=$(profile_file)
  answer=$modify_path
  if [ "$answer" = ask ]; then
    if (exec </dev/tty >/dev/tty) 2>/dev/null; then
      printf 'Add %s to PATH in %s? [Y/n] ' "$bin_dir" "$profile" >/dev/tty
      read -r reply </dev/tty || reply=
      case "$reply" in
        n|N|no|NO) answer=no ;;
        *) answer=yes ;;
      esac
    else
      answer=no
    fi
  fi
  if [ "$answer" = yes ]; then
    if [ ! -f "$profile" ] || ! grep -Fqx "$export_line" "$profile"; then
      {
        printf '\n# Added by the uni-edit installer\n'
        printf '%s\n' "$export_line"
      } >>"$profile"
    fi
    printf 'PATH updated in %s; restart the shell or run:\n  %s\n' \
      "$profile" "$export_line"
  else
    printf 'PATH was not modified. To use uni-edit, run:\n  %s\n' "$export_line"
  fi
}

target=$(detect_target)
if [ -n "${UNI_EDIT_BASE_URL:-}" ]; then
  [ -n "$version" ] || fail "UNI_EDIT_BASE_URL requires --version"
else
  [ -n "$version" ] || version=$(resolve_latest_tag)
fi
case "$version" in
  v*) ;;
  *) version=v$version ;;
esac
bare_version=${version#v}
target=$(published_target "$bare_version" "$target")
archive_name=uni-edit-$bare_version-$target.tar.gz
base_url=${UNI_EDIT_BASE_URL:-https://github.com/$repo/releases/download/$version}

workdir=$(mktemp -d "${TMPDIR:-/tmp}/uni-edit-bootstrap.XXXXXX") \
  || fail "cannot create a temporary directory"
trap 'rm -rf -- "$workdir"' EXIT HUP INT TERM

printf 'Downloading %s (%s) ...\n' "$archive_name" "$version"
download "$base_url/$archive_name" "$workdir/$archive_name"
download "$base_url/$archive_name.sha256" "$workdir/$archive_name.sha256"
verify_sha256 "$workdir" "$archive_name.sha256"
printf 'Checksum verified.\n'

tar -xzf "$workdir/$archive_name" -C "$workdir" \
  || fail "cannot extract $archive_name"
payload_dir=$workdir/uni-edit-$bare_version-$target
[ -x "$payload_dir/install.sh" ] || fail "archive is missing install.sh"
sh "$payload_dir/install.sh" --prefix "$prefix"

configure_path

installed_version=$("$prefix/bin/uni-edit" --version) \
  || fail "installed binary failed to run"
printf '\nuni-edit installed: %s\n' "$installed_version"
printf 'Get started inside a repository:\n  uni-edit init --scan\n'
