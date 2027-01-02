#!/usr/bin/env bash
# Builds "out/CodeNomad Blood.app" (application and server) and its .app.tar.gz, the form the updater installs.
# Needs `blood` and Xcode's command line tools, on Apple Silicon. Its own name and identifier: it installs
# beside the Rust application, and publishes nothing.
# CN_PUBLIC is the built web interface (scripts/rune/bundle-web.mjs), which goes into Contents/Resources.
set -euo pipefail
public=$(cd "${CN_PUBLIC:?the built web interface, which a phone opens from a pairing link}" && pwd)
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=15.0
name="CodeNomad Blood"
app="out/$name.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
for target in cn.app.main.main:codenomad cn.server.main:codenomad-rs; do
  exe="$app/Contents/MacOS/${target#*:}"
  blood --no-color build "${target%:*}" -o "$exe"
  strip -x "$exe"
  codesign --force --sign - "$exe"
done
cp ../images/CodeNomad-Icon.icns "$app/Contents/Resources/AppIcon.icns"
cp -R "$public" "$app/Contents/Resources/public"
version=$(sed -n 's/^pub const VERSION: str = "\([0-9.]*\).*/\1/p' updater/version.blood)
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>ai.neuralnomads.codenomad.blood</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundleExecutable</key><string>codenomad</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>CodeNomad uses the microphone for voice input.</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"
COPYFILE_DISABLE=1 tar -czf "out/CodeNomad-Blood-macos-arm64.app.tar.gz" -C out "$name.app"
