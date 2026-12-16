#!/usr/bin/env sh
# Install standalone CodeNomad Rust server (`codenomad-rs` + `public/` + `plugins/`).
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh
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

if [ -e "$INSTALL_DIR/codenomad-rune" ] || [ -e "$INSTALL_DIR/codenomad-rune.exe" ]; then
  echo "Refusing to overwrite a CodeNomad desktop installation in $INSTALL_DIR." >&2
  exit 1
fi

TMP="$(mktemp -d)"
STAGE=
cleanup() {
  rm -rf "$TMP"
  if [ -n "$STAGE" ]; then rm -rf "$STAGE"; fi
}
trap cleanup EXIT

RELEASES_JSON="$TMP/releases.json"
PAGE=1
while :; do
  curl -fsSL -H "Accept: application/vnd.github+json" \
    "https://api.github.com/repos/${REPO}/releases?per_page=100&page=$PAGE" -o "$RELEASES_JSON"
  TAG="$(python3 - "$RELEASES_JSON" "$CHANNEL" "$PAGE" <<'PY'
import json, re, sys
from pathlib import Path

source = Path(sys.argv[1])
releases = json.loads(source.read_text(encoding="utf-8"))
channel = sys.argv[2].lower()
page = int(sys.argv[3])
if channel not in ("stable", "preview", "alpha"):
    sys.exit(f"Unsupported channel: {channel}")
if not isinstance(releases, list):
    sys.exit("Invalid GitHub releases response.")

best_file = source.with_name("best.json")
best = json.loads(best_file.read_text()) if best_file.exists() else None
number = r"(0|[1-9][0-9]{0,19})"
stable = re.compile(r"\.".join([number] * 3) + r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?")
for r in releases:
    if r.get("draft") or not r.get("published_at"):
        continue
    if not any(a.get("name") == "latest-rune.json" for a in (r.get("assets") or [])):
        continue
    tag = r.get("tag_name", "")
    version = re.sub(r"^(?:rune-)?[vV]", "", tag)
    if not re.fullmatch(r"[0-9][0-9A-Za-z.+-]*", version):
        continue
    rank = [r["published_at"]]
    if channel == "stable":
        match = stable.fullmatch(version)
        if r.get("prerelease") or not match:
            continue
        components = list(map(int, match.groups()))
        if max(components) >= 2**64:
            continue
        rank = components + rank
    elif channel == "preview" and re.search(r"-alpha(?:[.+-]|$)", version, re.I):
        continue
    if not best or rank > best["rank"]:
        best = {"rank": rank, "tag": tag}

if len(releases) < 100 or page >= 20 or (best and channel != "stable"):
    if not best:
        sys.exit(f"No matching release with latest-rune.json found for channel '{channel}'.")
    print(best["tag"])
elif best:
    best_file.write_text(json.dumps(best))
PY
)"
  [ -z "$TAG" ] || break
  PAGE=$((PAGE + 1))
done

MANIFEST_JSON="$TMP/latest-rune.json"
curl -fsSL "https://github.com/${REPO}/releases/download/${TAG}/latest-rune.json" -o "$MANIFEST_JSON"

META="$(python3 - "$MANIFEST_JSON" "$TARGET" "$TAG" <<'PY'
import json, re, sys
m = json.load(open(sys.argv[1], "r", encoding="utf-8"))
target = sys.argv[2]
if m.get("version") != re.sub(r"^(?:rune-)?[vV]", "", sys.argv[3]):
    sys.exit(f"Manifest version does not match release {sys.argv[3]}.")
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

mkdir -p "$INSTALL_DIR" "$BIN_DIR"
INSTALL_DIR="$(CDPATH= cd -P "$INSTALL_DIR" && pwd -P)"
BIN_DIR="$(CDPATH= cd -P "$BIN_DIR" && pwd -P)"
LINK="$BIN_DIR/codenomad-rs"
if [ "$INSTALL_DIR" != "$BIN_DIR" ] && [ -e "$LINK" ]; then
  if [ ! -L "$LINK" ] || [ -d "$LINK" ]; then
    echo "Refusing to overwrite $LINK." >&2
    exit 1
  fi
fi

STAGE="$(mktemp -d "$INSTALL_DIR/.cn-stage.XXXXXXXX")"
tar -xzf "$ARCHIVE" -C "$STAGE"
python3 - "$STAGE" <<'PY'
import shutil, sys, tempfile
from pathlib import Path

stage = Path(sys.argv[1])
dest = stage.parent
required = [Path("codenomad-rs"), Path("public/index.html"), Path("plugins/codenomad/plugin.mjs")]
entries = [path.parts[0] for path in required]

def validate(root, error):
    for path in required:
        if not (root / path).is_file() or any((root / p).is_symlink() for p in (path, *path.parents)):
            sys.exit(f"{error}: {path}.")

validate(stage, "Archive is incomplete")
if (stage / "public/boot.js").exists():
    app = stage / "public/app.js"
    if app.is_symlink() or not app.is_file() or not app.stat().st_size:
        sys.exit("Archive is incomplete: public/app.js.")
if any((dest / name).exists() or (dest / name).is_symlink() for name in entries):
    validate(dest, f"Refusing to overwrite an unrecognized installation in {dest}")
(stage / "codenomad-rs").chmod(0o755)

# Only swap the server payload. Keep the backup if rollback itself fails.
backup = Path(tempfile.mkdtemp(prefix=".cn-backup.", dir=dest))
moves = []
try:
    for name in entries:
        target = dest / name
        if target.exists():
            target.rename(backup / name)
            moves.append((backup / name, target))
        (stage / name).rename(target)
        moves.append((target, stage / name))
except BaseException:
    for src, dst in reversed(moves):
        src.rename(dst)
    backup.rmdir()
    raise
shutil.rmtree(backup)
PY
if [ "$INSTALL_DIR" != "$BIN_DIR" ]; then
  ln -sf "$INSTALL_DIR/codenomad-rs" "$LINK"
fi

echo "Installed codenomad-rs ${VERSION} to ${INSTALL_DIR}"
echo "Command: $LINK"
echo "Start:   codenomad-rs serve --generate-token"
echo "Upgrade: codenomad-rs --upgrade"
