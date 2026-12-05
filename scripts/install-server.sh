#!/usr/bin/env sh
# Install standalone CodeNomad Rust server (`codenomad-rs` + `public/` + `plugins/`).
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/rust/scripts/install-server.sh | sh
#   curl -fsSL ... | sh -s -- --channel alpha
set -eu

REPO="${CODENOMAD_GITHUB_REPO:-NeuralNomadsAI/CodeNomad}"
CHANNEL="${CODENOMAD_UPDATE_FEED:-stable}"
INSTALL_DIR="${CODENOMAD_SERVER_DIR:-$HOME/.local/lib/codenomad-server}"
BIN_DIR="${CODENOMAD_BIN_DIR:-$HOME/.local/bin}"

while [ $# -gt 0 ]; do
  case "$1" in
    --channel)
      CHANNEL="$2"
      shift 2
      ;;
    --dir)
      INSTALL_DIR="$2"
      shift 2
      ;;
    --bin-dir)
      BIN_DIR="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage: install-server.sh [--channel stable|preview|alpha] [--dir <install-dir>] [--bin-dir <bin-dir>]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS:$ARCH" in
  Linux:x86_64|Linux:amd64) TARGET="linux-x86_64-server" ;;
  Linux:aarch64|Linux:arm64) TARGET="linux-aarch64-server" ;;
  Darwin:arm64|Darwin:aarch64) TARGET="darwin-aarch64-server" ;;
  Darwin:x86_64) TARGET="darwin-x86_64-server" ;;
  *)
    echo "Unsupported platform: $OS/$ARCH" >&2
    exit 1
    ;;
esac

for tool in curl tar python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "Missing required tool: $tool" >&2
    exit 1
  fi
done

TMP="$(mktemp -d)"
cleanup() { rm -rf "$TMP"; }
trap cleanup EXIT

RELEASES_JSON="$TMP/releases.json"
curl -fsSL -H "Accept: application/vnd.github+json" \
  "https://api.github.com/repos/${REPO}/releases?per_page=100" -o "$RELEASES_JSON"

TAG="$(python3 - "$RELEASES_JSON" "$CHANNEL" <<'PY'
import json, re, sys
releases = json.load(open(sys.argv[1], "r", encoding="utf-8"))
channel = sys.argv[2].lower()

def has_manifest(r):
    return any(a.get("name") == "latest-rune.json" for a in (r.get("assets") or []))

def is_alpha(tag):
    return bool(re.search(r"-alpha(?:[.-]|$)", tag, re.I))

eligible = [r for r in releases if not r.get("draft") and has_manifest(r)]
if channel == "stable":
    eligible = [r for r in eligible if not r.get("prerelease") and not is_alpha(r.get("tag_name", ""))]
elif channel == "preview":
    eligible = [r for r in eligible if not is_alpha(r.get("tag_name", ""))]
elif channel != "alpha":
    sys.stderr.write(f"Unsupported channel: {channel}\n")
    sys.exit(1)

eligible.sort(key=lambda r: r.get("published_at") or "", reverse=True)
if not eligible:
    sys.stderr.write(f"No matching release with latest-rune.json found for channel '{channel}'.\n")
    sys.exit(1)
print(eligible[0]["tag_name"])
PY
)"

MANIFEST_JSON="$TMP/latest-rune.json"
curl -fsSL "https://github.com/${REPO}/releases/download/${TAG}/latest-rune.json" -o "$MANIFEST_JSON"

META="$(python3 - "$MANIFEST_JSON" "$TARGET" <<'PY'
import json, sys
m = json.load(open(sys.argv[1], "r", encoding="utf-8"))
target = sys.argv[2]
entry = (m.get("platforms") or {}).get(target)
if not entry:
    sys.stderr.write(f"Release {m.get('version')} does not publish standalone target '{target}'.\n")
    sys.exit(1)
url = entry.get("url", "")
if not url.startswith("https://"):
    sys.stderr.write(f"Refusing non-HTTPS URL: {url}\n")
    sys.exit(1)
print(m.get("version", ""))
print(url)
print((entry.get("sha256") or "").lower())
PY
)"

VERSION="$(printf '%s\n' "$META" | sed -n '1p')"
ASSET_URL="$(printf '%s\n' "$META" | sed -n '2p')"
EXPECTED_SHA="$(printf '%s\n' "$META" | sed -n '3p')"

ARCHIVE="$TMP/server.tar.gz"
echo "Downloading codenomad-rs ${VERSION} (${TARGET}) from ${TAG}..."
curl -fsSL "$ASSET_URL" -o "$ARCHIVE"

if [ -n "$EXPECTED_SHA" ]; then
  if command -v sha256sum >/dev/null 2>&1; then
    ACTUAL_SHA="$(sha256sum "$ARCHIVE" | awk '{print $1}')"
  else
    ACTUAL_SHA="$(shasum -a 256 "$ARCHIVE" | awk '{print $1}')"
  fi
  if [ "$ACTUAL_SHA" != "$EXPECTED_SHA" ]; then
    echo "SHA-256 mismatch: expected ${EXPECTED_SHA}, got ${ACTUAL_SHA}" >&2
    exit 1
  fi
fi

STAGE="$TMP/stage"
mkdir -p "$STAGE"
tar -xzf "$ARCHIVE" -C "$STAGE"
if [ ! -f "$STAGE/codenomad-rs" ] || [ ! -f "$STAGE/public/index.html" ] || [ ! -d "$STAGE/plugins" ]; then
  echo "Archive is incomplete (missing codenomad-rs, public/index.html, or plugins/)." >&2
  exit 1
fi
chmod 755 "$STAGE/codenomad-rs"

mkdir -p "$(dirname "$INSTALL_DIR")" "$BIN_DIR"
OLD_DIR="${INSTALL_DIR}.old.$$"
if [ -d "$INSTALL_DIR" ]; then
  mv "$INSTALL_DIR" "$OLD_DIR"
fi
if ! mv "$STAGE" "$INSTALL_DIR"; then
  [ -d "$OLD_DIR" ] && mv "$OLD_DIR" "$INSTALL_DIR"
  exit 1
fi
rm -rf "$OLD_DIR"
ln -sf "$INSTALL_DIR/codenomad-rs" "$BIN_DIR/codenomad-rs"

echo "Installed codenomad-rs ${VERSION} to ${INSTALL_DIR}"
echo "Symlink: ${BIN_DIR}/codenomad-rs"
echo "Start:   codenomad-rs serve --generate-token"
echo "Upgrade: codenomad-rs --upgrade"
