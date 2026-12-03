#!/usr/bin/env bash
set -Eeuo pipefail

release_step_error() {
  local c=${4//%/%25}
  c=${c//$'\r'/%0D}
  c=${c//$'\n'/%0A}
  printf '::error::exit %s at line %s: %s (pipeline statuses: %s)\n' "$1" "$2" "$c" "$3" >&2
}
trap 'release_step_error "$?" "$LINENO" "${PIPESTATUS[*]}" "$BASH_COMMAND"' ERR

[[ "${ARCH_LABEL:-}" == "arm64" || "${ARCH_LABEL:-}" == "x64" ]]
[[ "${EXPECTED_MACHO_ARCH:-}" == "arm64" || "${EXPECTED_MACHO_ARCH:-}" == "x86_64" ]]
[[ "${ARTIFACT_ID:-}" =~ ^[0-9]+$ ]]
[[ "${EXPECTED_SHA256:-}" =~ ^[0-9a-f]{64}$ ]]
[[ "${GITHUB_RUN_ID:-}" =~ ^[0-9]+$ ]]
[[ -n "${VERSION:-}" ]]

UNSIGNED_DIR="${RUNNER_TEMP}/rune-macos-unsigned"
STAGE="${RUNNER_TEMP}/rune-macos-stage-${ARCH_LABEL}"
APP="${STAGE}/CodeNomad Rune.app"
RELEASE_DIR="${RUNNER_TEMP}/rune-macos-release"
KEYCHAIN_PATH="${RUNNER_TEMP}/codenomad-rune-signing.keychain-db"
CERT_PATH="${RUNNER_TEMP}/codenomad-rune-signing.p12"
ENTITLEMENTS_PATH="${RUNNER_TEMP}/codenomad-rune-entitlements.plist"
NOTARY_KEY_PATH="${RUNNER_TEMP}/codenomad-rune-notary-key.p8"
NOTARY_ZIP="${RUNNER_TEMP}/codenomad-rune-notary-${ARCH_LABEL}.zip"

cleanup() {
  if [[ -f "$KEYCHAIN_PATH" ]]; then
    security delete-keychain "$KEYCHAIN_PATH" || true
  fi
  rm -f "$CERT_PATH" "$ENTITLEMENTS_PATH" "$NOTARY_KEY_PATH" "$NOTARY_ZIP"
}
trap cleanup EXIT

rm -rf "$UNSIGNED_DIR" "$STAGE" "$RELEASE_DIR"
mkdir -p "$UNSIGNED_DIR" "$STAGE" "$RELEASE_DIR"

META=$(gh api "repos/${GITHUB_REPOSITORY}/actions/artifacts/${ARTIFACT_ID}")
jq -e --argjson id "$ARTIFACT_ID" --argjson run_id "$GITHUB_RUN_ID" --arg rx "^rune-macos-unsigned-${ARCH_LABEL}-a[1-9][0-9]*$" \
  '.id == $id and .workflow_run.id == $run_id and .expired == false and (.name | test($rx)) and (.digest | type == "string" and test("^sha256:[0-9a-f]{64}$"))' \
  <<< "$META" >/dev/null
EXPECTED_DIGEST=$(jq -r '.digest' <<< "$META")

ZIP_PATH=$(mktemp "${RUNNER_TEMP}/macos-unsigned-${ARCH_LABEL}-zip-XXXXXX")
gh api "repos/${GITHUB_REPOSITORY}/actions/artifacts/${ARTIFACT_ID}/zip" > "$ZIP_PATH"
read -r ZIP_SHA256 _ < <(shasum -a 256 "$ZIP_PATH")
if [[ "sha256:${ZIP_SHA256}" != "$EXPECTED_DIGEST" ]]; then
  rm -f "$ZIP_PATH"
  echo "Digest mismatch for unsigned macOS ${ARCH_LABEL} artifact (${ARTIFACT_ID}): got sha256:${ZIP_SHA256}, expected ${EXPECTED_DIGEST}" >&2
  exit 1
fi

EXPECTED_TAR="CodeNomad-Rune-macos-${ARCH_LABEL}-${VERSION}-unsigned.app.tar.gz"
UNSIGNED_TAR="${UNSIGNED_DIR}/${EXPECTED_TAR}"
python3 - "$ZIP_PATH" "$EXPECTED_TAR" "$UNSIGNED_TAR" <<'PY'
import shutil, stat, sys, zipfile
zip_path, expected, out_file = sys.argv[1:4]
with zipfile.ZipFile(zip_path) as zf:
    infos = zf.infolist()
    if len(infos) != 1 or infos[0].filename != expected:
        raise SystemExit(f"Unexpected zip entries: {[i.filename for i in infos]}")
    if stat.S_ISLNK(infos[0].external_attr >> 16):
        raise SystemExit(f"Refusing symlink entry: {expected}")
    with zf.open(infos[0], "r") as src, open(out_file, "wb") as dst:
        shutil.copyfileobj(src, dst)
PY
rm -f "$ZIP_PATH"

read -r ACTUAL_SHA256 _ < <(shasum -a 256 "$UNSIGNED_TAR")
if [[ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]]; then
  echo "Unsigned macOS ${ARCH_LABEL} tarball SHA-256 mismatch: got ${ACTUAL_SHA256}, expected ${EXPECTED_SHA256}" >&2
  exit 1
fi

python3 - "$UNSIGNED_TAR" "$STAGE" <<'PY'
import os, posixpath, shutil, sys, tarfile
tar_path, stage_dir = sys.argv[1:3]
stage_real = os.path.realpath(stage_dir)
with tarfile.open(tar_path, "r|gz") as tf:
    for m in tf:
        if not (m.isreg() or m.isdir()):
            raise SystemExit(f"Refusing non-regular/non-directory entry in macOS tarball: {m.name} (type={m.type!r})")
        if posixpath.isabs(m.name):
            raise SystemExit(f"Refusing absolute path in macOS tarball: {m.name}")
        parts = [p for p in m.name.split("/") if p not in ("", ".")]
        if not parts or any(p == ".." for p in parts) or parts[0] != "CodeNomad Rune.app":
            raise SystemExit(f"Refusing out-of-bundle path in macOS tarball: {m.name}")
        dest = os.path.join(stage_real, *parts)
        if os.path.commonpath([stage_real, dest]) != stage_real:
            raise SystemExit(f"Refusing escaped path in macOS tarball: {m.name}")
        if m.isdir():
            os.makedirs(dest, exist_ok=True)
        else:
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            src = tf.extractfile(m)
            if src is None:
                raise SystemExit(f"Could not read regular file entry: {m.name}")
            with src, open(dest, "wb") as dst:
                shutil.copyfileobj(src, dst)
            os.chmod(dest, m.mode & 0o777)
PY
rm -f "$UNSIGNED_TAR"

if [[ ! -d "$APP" || -L "$APP" || ! -d "${APP}/Contents/MacOS" || -L "${APP}/Contents/MacOS" ]]; then
  echo "Invalid macOS .app bundle structure for ${ARCH_LABEL}" >&2
  exit 1
fi
xattr -cr "$APP"
MACOS_ENTRIES="$(find "${APP}/Contents/MacOS" -mindepth 1 -maxdepth 1 -exec basename {} \; | LC_ALL=C sort)"
EXPECTED_ENTRIES="$(printf 'codenomad-rs\ncodenomad-rune')"
if [[ "$MACOS_ENTRIES" != "$EXPECTED_ENTRIES" ]]; then
  echo "Unexpected entries in Contents/MacOS for ${ARCH_LABEL} (only Mach-O binaries are permitted):" >&2
  printf '%s\n' "$MACOS_ENTRIES" >&2
  exit 1
fi
for bin in codenomad-rs codenomad-rune; do
  if [[ ! -f "${APP}/Contents/MacOS/${bin}" || -L "${APP}/Contents/MacOS/${bin}" ]]; then
    echo "Expected regular executable at Contents/MacOS/${bin} for ${ARCH_LABEL}" >&2
    exit 1
  fi
  chmod 755 "${APP}/Contents/MacOS/${bin}"
  ACTUAL_ARCH="$(lipo -archs "${APP}/Contents/MacOS/${bin}")"
  if [[ "$ACTUAL_ARCH" != "$EXPECTED_MACHO_ARCH" ]]; then
    echo "Unexpected Mach-O arch for ${ARCH_LABEL} ${bin}: got '${ACTUAL_ARCH}', expected '${EXPECTED_MACHO_ARCH}'" >&2
    exit 1
  fi
done
if [[ ! -d "${APP}/Contents/Resources/plugins" || ! -d "${APP}/Contents/Resources/public" ]]; then
  echo "Missing Contents/Resources/{plugins,public} in ${ARCH_LABEL} bundle" >&2
  exit 1
fi

SIGN_SECRETS=0
[[ -n "${APPLE_CERTIFICATE:-}" ]] && SIGN_SECRETS=$((SIGN_SECRETS + 1))
[[ -n "${APPLE_CERTIFICATE_PASSWORD:-}" ]] && SIGN_SECRETS=$((SIGN_SECRETS + 1))
[[ -n "${APPLE_SIGNING_IDENTITY:-}" ]] && SIGN_SECRETS=$((SIGN_SECRETS + 1))

NOTARY_SECRETS=0
[[ -n "${APPLE_API_KEY_BASE64:-}" ]] && NOTARY_SECRETS=$((NOTARY_SECRETS + 1))
[[ -n "${APPLE_API_KEY_ID:-}" ]] && NOTARY_SECRETS=$((NOTARY_SECRETS + 1))
[[ -n "${APPLE_API_ISSUER_ID:-}" ]] && NOTARY_SECRETS=$((NOTARY_SECRETS + 1))

if [[ "$SIGN_SECRETS" -ne 0 && "$SIGN_SECRETS" -ne 3 ]]; then
  echo "Incomplete Apple Developer signing secrets: configure all of APPLE_CERTIFICATE, APPLE_CERTIFICATE_PASSWORD, and APPLE_SIGNING_IDENTITY" >&2
  exit 1
fi

if [[ "$SIGN_SECRETS" -eq 3 ]]; then
  if [[ "$NOTARY_SECRETS" -ne 0 && "$NOTARY_SECRETS" -ne 3 ]]; then
    echo "Incomplete Apple notarization secrets: configure all of APPLE_API_KEY_BASE64, APPLE_API_KEY_ID, and APPLE_API_ISSUER_ID" >&2
    exit 1
  fi

  KEYCHAIN_PASSWORD="$(openssl rand -base64 32)"
  echo "::add-mask::${KEYCHAIN_PASSWORD}"

  printf '%s' "$APPLE_CERTIFICATE" | tr -d '[:space:]' | base64 --decode > "$CERT_PATH"
  chmod 600 "$CERT_PATH"

  security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
  security set-keychain-settings -lut 21600 "$KEYCHAIN_PATH"
  security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"
  security import "$CERT_PATH" \
    -P "$APPLE_CERTIFICATE_PASSWORD" \
    -A -t cert -f pkcs12 -k "$KEYCHAIN_PATH"
  rm -f "$CERT_PATH"
  security set-key-partition-list -S apple-tool:,apple:,codesign: -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN_PATH"

  KEYCHAINS=("$KEYCHAIN_PATH")
  while IFS= read -r kc; do
    kc="$(printf '%s' "$kc" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' -e 's/^"//' -e 's/"$//')"
    if [[ -n "$kc" && "$kc" != "$KEYCHAIN_PATH" ]]; then
      KEYCHAINS+=("$kc")
    fi
  done < <(security list-keychains -d user)
  security list-keychains -d user -s "${KEYCHAINS[@]}"
  security find-identity -v -p codesigning "$KEYCHAIN_PATH"

  cat > "$ENTITLEMENTS_PATH" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.device.audio-input</key>
  <true/>
</dict>
</plist>
EOF

  if [[ "$NOTARY_SECRETS" -eq 3 ]]; then
    printf '%s' "$APPLE_API_KEY_BASE64" | tr -d '[:space:]' | base64 --decode > "$NOTARY_KEY_PATH"
    chmod 600 "$NOTARY_KEY_PATH"
  else
    echo "::warning::Apple notarization secrets (APPLE_API_KEY_BASE64, APPLE_API_KEY_ID, APPLE_API_ISSUER_ID) are not configured; skipping notarization and stapling."
  fi
else
  echo "::warning::Apple Developer signing secrets (APPLE_CERTIFICATE, APPLE_CERTIFICATE_PASSWORD, APPLE_SIGNING_IDENTITY) are not configured; applying ad-hoc signature."
  if [[ "$NOTARY_SECRETS" -ne 0 ]]; then
    echo "::warning::Ignoring Apple notarization secrets because Developer ID signing secrets are not configured."
  fi
fi

NOTARIZED=false
if [[ "$SIGN_SECRETS" -eq 3 ]]; then
  codesign --force --options runtime --timestamp \
    --keychain "$KEYCHAIN_PATH" \
    --sign "$APPLE_SIGNING_IDENTITY" \
    "${APP}/Contents/MacOS/codenomad-rs"
  codesign --force --options runtime --timestamp \
    --entitlements "$ENTITLEMENTS_PATH" \
    --keychain "$KEYCHAIN_PATH" \
    --sign "$APPLE_SIGNING_IDENTITY" \
    "${APP}/Contents/MacOS/codenomad-rune"
  codesign --force --options runtime --timestamp \
    --entitlements "$ENTITLEMENTS_PATH" \
    --keychain "$KEYCHAIN_PATH" \
    --sign "$APPLE_SIGNING_IDENTITY" \
    "$APP"
  codesign --verify --deep --strict --verbose=2 "$APP"

  if [[ "$NOTARY_SECRETS" -eq 3 ]]; then
    ditto -c -k --keepParent "$APP" "$NOTARY_ZIP"

    if ! NOTARY_JSON="$(xcrun notarytool submit "$NOTARY_ZIP" \
      --key "$NOTARY_KEY_PATH" \
      --key-id "$APPLE_API_KEY_ID" \
      --issuer "$APPLE_API_ISSUER_ID" \
      --wait \
      --output-format json)"; then
      echo "Apple notarization submission failed for ${ARCH_LABEL}" >&2
      printf '%s\n' "$NOTARY_JSON" >&2
      exit 1
    fi
    NOTARY_STATUS="$(jq -r '.status // empty' <<< "$NOTARY_JSON")"
    NOTARY_ID="$(jq -r '.id // empty' <<< "$NOTARY_JSON")"
    echo "Notarization status (${ARCH_LABEL}): ${NOTARY_STATUS:-unknown} (id: ${NOTARY_ID:-unknown})"
    if [[ "$NOTARY_STATUS" != "Accepted" ]]; then
      if [[ -n "$NOTARY_ID" ]]; then
        xcrun notarytool log "$NOTARY_ID" \
          --key "$NOTARY_KEY_PATH" \
          --key-id "$APPLE_API_KEY_ID" \
          --issuer "$APPLE_API_ISSUER_ID" || true
      fi
      echo "Apple notarization rejected (${ARCH_LABEL}) with status: ${NOTARY_STATUS:-unknown}" >&2
      exit 1
    fi
    rm -f "$NOTARY_ZIP"

    xcrun stapler staple "$APP"
    xcrun stapler validate "$APP"
    codesign --verify --deep --strict --verbose=2 "$APP"
    spctl --assess --type execute --verbose=4 "$APP"
    NOTARIZED=true
  fi
else
  codesign --force --sign - "${APP}/Contents/MacOS/codenomad-rs"
  codesign --force --sign - "${APP}/Contents/MacOS/codenomad-rune"
  codesign --force --sign - "$APP"
  codesign --verify --deep --strict --verbose=2 "$APP"
fi

ARCHIVE="${RELEASE_DIR}/CodeNomad-Rune-macos-${ARCH_LABEL}-${VERSION}.app.tar.gz"
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -czf "$ARCHIVE" -C "$STAGE" "CodeNomad Rune.app"

SERVER_STAGE="$(mktemp -d)"
cp "${APP}/Contents/MacOS/codenomad-rs" "${SERVER_STAGE}/codenomad-rs"
chmod 755 "${SERVER_STAGE}/codenomad-rs"
cp -R "${APP}/Contents/Resources/public" "${SERVER_STAGE}/public"
cp -R "${APP}/Contents/Resources/plugins" "${SERVER_STAGE}/plugins"
SERVER_ARCHIVE="${RELEASE_DIR}/CodeNomad-Server-macos-${ARCH_LABEL}-${VERSION}.tar.gz"
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -czf "$SERVER_ARCHIVE" -C "$SERVER_STAGE" codenomad-rs public plugins
rm -rf "$SERVER_STAGE"
read -r SERVER_ARCHIVE_SHA256 _ < <(shasum -a 256 "$SERVER_ARCHIVE")
echo "server_sha256=${SERVER_ARCHIVE_SHA256}" >> "$GITHUB_OUTPUT"

VERIFY_DIR="$(mktemp -d)"
tar -xzf "$ARCHIVE" -C "$VERIFY_DIR"
codesign --verify --deep --strict --verbose=2 "${VERIFY_DIR}/CodeNomad Rune.app"
if [[ "$NOTARIZED" == "true" ]]; then
  xcrun stapler validate "${VERIFY_DIR}/CodeNomad Rune.app"
  spctl --assess --type execute --verbose=4 "${VERIFY_DIR}/CodeNomad Rune.app"
fi
rm -rf "$VERIFY_DIR" "$STAGE"

read -r ARCHIVE_SHA256 _ < <(shasum -a 256 "$ARCHIVE")
echo "sha256=${ARCHIVE_SHA256}" >> "$GITHUB_OUTPUT"
