#!/usr/bin/env bash
# Assembles CodeNomad.app around a Rune iOS executable:
#   bundle-ios.sh <executable> <iPhoneOS|iPhoneSimulator> <app dir> <version> <build number>
# The bundle is unsigned; sideloading (Sideloadly) signs it with the user's account.
set -euo pipefail
executable="$1" platform="$2" app="$3" version="$4" build="$5"
bundle_id="${BUNDLE_ID:-ai.neuralnomads.codenomad}"
minimum="${IPHONEOS_DEPLOYMENT_TARGET:-16.0}"
repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
icon_source="${IOS_ICON_SOURCE:-$repo_root/images/CodeNomad-Icon.png}"
case "$platform" in
  iPhoneOS) actool_platform="iphoneos" ;;
  iPhoneSimulator) actool_platform="iphonesimulator" ;;
  *) echo "Unsupported iOS platform: $platform" >&2; exit 1 ;;
esac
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
  <key>UISupportedInterfaceOrientations</key>
  <array>
    <string>UIInterfaceOrientationPortrait</string>
    <string>UIInterfaceOrientationLandscapeLeft</string>
    <string>UIInterfaceOrientationLandscapeRight</string>
  </array>
  <key>UISupportedInterfaceOrientations~ipad</key>
  <array>
    <string>UIInterfaceOrientationPortrait</string>
    <string>UIInterfaceOrientationPortraitUpsideDown</string>
    <string>UIInterfaceOrientationLandscapeLeft</string>
    <string>UIInterfaceOrientationLandscapeRight</string>
  </array>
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
  <key>NSCameraUsageDescription</key><string>CodeNomad uses the camera to scan server pairing QR codes.</string>
  <key>NSMicrophoneUsageDescription</key><string>CodeNomad uses the microphone for dictation and voice calls.</string>
  <key>UIBackgroundModes</key><array><string>audio</string></array>
  <key>NSLocalNetworkUsageDescription</key><string>CodeNomad connects to your CodeNomad server on this network.</string>
  <!-- The native preview bridge terminates pinned TLS for the web view on loopback. -->
  <key>NSAppTransportSecurity</key>
  <dict>
    <key>NSExceptionDomains</key>
    <dict>
      <key>127.0.0.1</key>
      <dict><key>NSExceptionAllowsInsecureHTTPLoads</key><true/></dict>
    </dict>
  </dict>
</dict></plist>
PLIST

if [ ! -f "$icon_source" ]; then
  echo "Missing iOS app icon source: $icon_source" >&2
  exit 1
fi
icon_work="$(mktemp -d "${TMPDIR:-/tmp}/codenomad-ios-icon.XXXXXX")"
trap 'rm -rf "$icon_work"' EXIT
icon_set="$icon_work/Assets.xcassets/AppIcon.appiconset"
mkdir -p "$icon_set"
cat > "$icon_work/Assets.xcassets/Contents.json" <<'JSON'
{"info":{"author":"xcode","version":1}}
JSON
cat > "$icon_set/Contents.json" <<'JSON'
{"images":[{"filename":"AppIcon.png","idiom":"universal","platform":"ios","size":"1024x1024"}],"info":{"author":"xcode","version":1}}
JSON
# iOS app icons must be opaque RGB (transparent corners render black on the home screen).
swift - "$icon_source" "$icon_set/AppIcon.png" <<'SWIFT'
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
guard args.count == 3,
      let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: args[1]) as CFURL, nil),
      let icon = CGImageSourceCreateImageAtIndex(src, 0, nil)
else { exit(1) }

let size = 1024
let inset = 124
let draw = size - inset * 2
guard let cs = CGColorSpace(name: CGColorSpace.sRGB),
      let ctx = CGContext(
          data: nil,
          width: size,
          height: size,
          bitsPerComponent: 8,
          bytesPerRow: size * 4,
          space: cs,
          bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
      )
else { exit(1) }
ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
ctx.fill(CGRect(x: 0, y: 0, width: size, height: size))
ctx.interpolationQuality = .high
ctx.draw(icon, in: CGRect(x: inset, y: inset, width: draw, height: draw))
guard let out = ctx.makeImage(),
      let dest = CGImageDestinationCreateWithURL(
          URL(fileURLWithPath: args[2]) as CFURL,
          UTType.png.identifier as CFString,
          1,
          nil
      )
else { exit(1) }
CGImageDestinationAddImage(dest, out, nil)
guard CGImageDestinationFinalize(dest) else { exit(1) }
SWIFT
xcrun actool "$icon_work/Assets.xcassets" \
  --compile "$app" \
  --platform "$actool_platform" \
  --target-device iphone \
  --target-device ipad \
  --minimum-deployment-target "$minimum" \
  --app-icon AppIcon \
  --output-partial-info-plist "$icon_work/icon.plist" \
  --output-format human-readable-text
plist_abs="$(cd "$app" && pwd)/Info.plist"
(cd "$icon_work" && /usr/libexec/PlistBuddy -c "Merge icon.plist" "$plist_abs")
test -f "$app/Assets.car"
icon_name="$(/usr/libexec/PlistBuddy -c "Print :CFBundleIcons:CFBundlePrimaryIcon:CFBundleIconName" "$plist_abs")"
test "$icon_name" = "AppIcon"
plutil -lint "$plist_abs"

privacy_manifest="$repo_root/packages/rune-app/ios/PrivacyInfo.xcprivacy"
if [ ! -f "$privacy_manifest" ]; then
  echo "Missing iOS privacy manifest: $privacy_manifest" >&2
  exit 1
fi
cp "$privacy_manifest" "$app/PrivacyInfo.xcprivacy"
plutil -lint "$app/PrivacyInfo.xcprivacy"
