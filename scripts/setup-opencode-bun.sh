#!/usr/bin/env bash
# Download and verify the pinned OpenCode CLI binary and expose its embedded Bun
# (BUN_BE_BUN=1) via `bun` / `bunx` shims. Requires no Node.js or npm.
set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
MANIFEST="$REPO_ROOT/.opencode-bun"

ADD_GITHUB_PATH=0
PRINT_MODE="dir"
for arg in "$@"; do
  case "$arg" in
    --github-path) ADD_GITHUB_PATH=1 ;;
    --print-bin) PRINT_MODE="bin" ;;
    --print-dir) PRINT_MODE="dir" ;;
    --quiet) PRINT_MODE="none" ;;
    *) echo "Unknown argument: $arg" >&2; exit 2 ;;
  esac
done

detect_target() {
  local uname_s uname_m os arch musl=""
  uname_s=$(uname -s)
  uname_m=$(uname -m)
  case "$uname_s" in
    Linux)
      os="linux"
      local ldd_out=""
      ldd_out=$(ldd --version 2>&1 || true)
      if printf '%s' "$ldd_out" | grep -qi musl; then
        musl="-musl"
      elif ! printf '%s' "$ldd_out" | grep -qiE 'glibc|gnu libc' && ls /lib/ld-musl-*.so.1 >/dev/null 2>&1; then
        musl="-musl"
      fi
      ;;
    Darwin) os="darwin" ;;
    MINGW*|MSYS*|CYGWIN*) os="windows" ;;
    *) echo "Unsupported OS: $uname_s" >&2; exit 1 ;;
  esac

  local raw_arch="${PROCESSOR_ARCHITEW6432:-${PROCESSOR_ARCHITECTURE:-$uname_m}}"
  case "$raw_arch" in
    x86_64|AMD64|amd64) arch="x64" ;;
    arm64|aarch64|ARM64) arch="arm64" ;;
    *) echo "Unsupported architecture: $raw_arch" >&2; exit 1 ;;
  esac
  printf '%s-%s%s' "$os" "$arch" "$musl"
}

TARGET=$(detect_target)
VERSION=""
TARBALL_URL=""
INTEGRITY=""
while read -r key col2 col3 _ || [ -n "${key:-}" ]; do
  key="${key%$'\r'}"
  col2="${col2%$'\r'}"
  col3="${col3%$'\r'}"
  case "$key" in
    ""|\#*) continue ;;
    version) VERSION="$col2" ;;
    "$TARGET") TARBALL_URL="$col2"; INTEGRITY="$col3" ;;
  esac
done < "$MANIFEST"

if [ -z "$VERSION" ] || [ -z "$TARBALL_URL" ] || [ -z "$INTEGRITY" ]; then
  echo "Missing .opencode-bun entry for target $TARGET" >&2
  exit 1
fi

case "$TARGET" in
  windows-*) EXE_NAME="opencode.exe"; IS_WINDOWS=1 ;;
  *) EXE_NAME="opencode"; IS_WINDOWS=0 ;;
esac

to_posix() {
  if [ "$IS_WINDOWS" = 1 ] && command -v cygpath >/dev/null 2>&1; then
    cygpath -u "$1"
  else
    printf '%s' "$1"
  fi
}

if [ -n "${CODENOMAD_OPENCODE_BUN_CACHE:-}" ]; then
  CACHE_ROOT="$(to_posix "$CODENOMAD_OPENCODE_BUN_CACHE")"
elif [ -n "${RUNNER_TOOL_CACHE:-}" ]; then
  CACHE_ROOT="$(to_posix "$RUNNER_TOOL_CACHE")/codenomad-opencode-bun"
elif [ -n "${XDG_CACHE_HOME:-}" ]; then
  CACHE_ROOT="$(to_posix "$XDG_CACHE_HOME")/codenomad/opencode-bun"
elif [ "$IS_WINDOWS" = 1 ] && [ -n "${LOCALAPPDATA:-}" ]; then
  CACHE_ROOT="$(to_posix "$LOCALAPPDATA")/codenomad/opencode-bun"
else
  CACHE_ROOT="$HOME/.cache/codenomad/opencode-bun"
fi

INSTALL_DIR="$CACHE_ROOT/$VERSION/$TARGET"
BIN_PATH="$INSTALL_DIR/$EXE_NAME"
STAMP_PATH="$INSTALL_DIR/.integrity"

write_atomic() {
  local dest="$1" mode="$2" content="$3" tmp
  tmp="$dest.tmp.$$"
  printf '%s' "$content" > "$tmp"
  if [ -n "$mode" ]; then chmod "$mode" "$tmp"; fi
  mv -f "$tmp" "$dest"
}

ensure_file() {
  local dest="$1" mode="$2" content="$3"
  if [ -f "$dest" ] && [ "$(cat "$dest")" = "$content" ]; then
    if [ -n "$mode" ] && [ ! -x "$dest" ]; then chmod "$mode" "$dest"; fi
    return 0
  fi
  write_atomic "$dest" "$mode" "$content"
}

ensure_shims() {
  local bun_sh bunx_sh cmd_bun cmd_bunx
  bun_sh='#!/bin/sh
dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ -x "$dir/opencode.exe" ]; then
  exec env BUN_BE_BUN=1 "$dir/opencode.exe" "$@"
fi
exec env BUN_BE_BUN=1 "$dir/opencode" "$@"
'
  bunx_sh='#!/bin/sh
dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ -x "$dir/opencode.exe" ]; then
  exec env BUN_BE_BUN=1 "$dir/opencode.exe" x "$@"
fi
exec env BUN_BE_BUN=1 "$dir/opencode" x "$@"
'
  ensure_file "$INSTALL_DIR/bun" +x "$bun_sh"
  ensure_file "$INSTALL_DIR/bunx" +x "$bunx_sh"
  if [ "$IS_WINDOWS" = 1 ]; then
    cmd_bun=$'@echo off\r\nsetlocal\r\nset "BUN_BE_BUN=1"\r\n"%~dp0opencode.exe" %*\r\n'
    cmd_bunx=$'@echo off\r\nsetlocal\r\nset "BUN_BE_BUN=1"\r\n"%~dp0opencode.exe" x %*\r\n'
    ensure_file "$INSTALL_DIR/bun.cmd" "" "$cmd_bun"
    ensure_file "$INSTALL_DIR/bunx.cmd" "" "$cmd_bunx"
  fi
}

mkdir -p "$INSTALL_DIR"
CURRENT_STAMP=""
if [ -f "$STAMP_PATH" ]; then
  CURRENT_STAMP=$(tr -d '\r\n' < "$STAMP_PATH")
fi
if [ ! -s "$BIN_PATH" ] || [ "$CURRENT_STAMP" != "$INTEGRITY" ]; then
  TMP_DIR="$INSTALL_DIR/.tmp.$$"
  trap 'rm -rf "$TMP_DIR"' EXIT
  rm -rf "$TMP_DIR"
  mkdir -p "$TMP_DIR"
  TGZ="$TMP_DIR/pkg.tgz"
  curl -fsSL --retry 3 --retry-delay 2 "$TARBALL_URL" -o "$TGZ"
  ACTUAL="sha512-$(openssl dgst -sha512 -binary "$TGZ" | openssl base64 -A)"
  if [ "$ACTUAL" != "$INTEGRITY" ]; then
    echo "Integrity mismatch for $TARBALL_URL" >&2
    echo "  expected: $INTEGRITY" >&2
    echo "  actual:   $ACTUAL" >&2
    exit 1
  fi
  tar -xzf "$TGZ" -C "$TMP_DIR" "package/bin/$EXE_NAME"
  chmod +x "$TMP_DIR/package/bin/$EXE_NAME"
  mv -f "$TMP_DIR/package/bin/$EXE_NAME" "$BIN_PATH"
  write_atomic "$STAMP_PATH" "" "$INTEGRITY"
  rm -rf "$TMP_DIR"
  trap - EXIT
fi

[ -x "$BIN_PATH" ] || chmod +x "$BIN_PATH"
ensure_shims

if [ "$ADD_GITHUB_PATH" = 1 ] && [ -n "${GITHUB_PATH:-}" ]; then
  if [ "$IS_WINDOWS" = 1 ] && command -v cygpath >/dev/null 2>&1; then
    cygpath -w "$INSTALL_DIR" >> "$GITHUB_PATH"
  else
    printf '%s\n' "$INSTALL_DIR" >> "$GITHUB_PATH"
  fi
fi

case "$PRINT_MODE" in
  dir) printf '%s\n' "$INSTALL_DIR" ;;
  bin) printf '%s\n' "$BIN_PATH" ;;
  none) ;;
esac
