#!/usr/bin/env bash
# Assembles CodeNomad.app around a Rune iOS executable:
#   bundle-ios.sh <executable> <iPhoneOS|iPhoneSimulator> <app dir> <version> <build number>
# The bundle is unsigned; sideloading (Sideloadly) signs it with the user's account.
set -euo pipefail
executable="$1" platform="$2" app="$3" version="$4" build="$5"
bundle_id="${BUNDLE_ID:-ai.neuralnomads.codenomad.rune}"
minimum="${IPHONEOS_DEPLOYMENT_TARGET:-16.0}"
mkdir -p "$app"
cp "$executable" "$app/CodeNomad"
cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>CodeNomad</string>
  <key>CFBundleIdentifier</key><string>${bundle_id}</string>
  <key>CFBundleName</key><string>CodeNomad</string>
  <key>CFBundleDisplayName</key><string>CodeNomad</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>${build}</string>
  <key>CFBundleShortVersionString</key><string>${version%%-*}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>MinimumOSVersion</key><string>${minimum}</string>
  <key>LSRequiresIPhoneOS</key><true/>
  <key>CFBundleSupportedPlatforms</key><array><string>${platform}</string></array>
  <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
  <key>UILaunchScreen</key><dict/>
  <key>UIApplicationSceneManifest</key>
  <dict>
    <key>UIApplicationSupportsMultipleScenes</key><false/>
    <key>UISceneConfigurations</key>
    <dict>
      <key>UIWindowSceneSessionRoleApplication</key>
      <array>
        <dict>
          <key>UISceneConfigurationName</key><string>Default Configuration</string>
          <key>UISceneDelegateClassName</key><string>RuneIosSceneDelegate</string>
        </dict>
      </array>
    </dict>
  </dict>
  <key>UIRequiredDeviceCapabilities</key><array><string>arm64</string></array>
  <key>NSLocalNetworkUsageDescription</key><string>CodeNomad connects to your CodeNomad server on this network.</string>
</dict></plist>
PLIST
plutil -lint "$app/Info.plist"
