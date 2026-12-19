# Building CodeNomad

This guide covers the Rune client (`codenomad-rune`), Rust backend (`codenomad-rs`), WebAssembly bundle, Android APK and iOS app.

## Prerequisites

### Core toolchain

- **Rust `1.99.1`** (`edition = "2024"`, Cargo resolver `3`) with `rustfmt` and `clippy`:

```bash
rustup toolchain install 1.99.1 --component rustfmt --component clippy
rustup target add --toolchain 1.99.1 wasm32-unknown-unknown   # WebAssembly UI bundle
rustup target add --toolchain 1.99.1 aarch64-linux-android    # Android arm64 APK
rustup target add --toolchain 1.99.1 aarch64-apple-ios aarch64-apple-ios-sim # macOS host
```

- **Pinned OpenCode Bun** — Package installation (`bun.lock`), bundled OpenCode plugin builds, web/mobile packaging, generator scripts, and public help validation use the Bun runtime embedded in the OpenCode CLI pinned in [`.opencode-bun`](.opencode-bun) (`BUN_BE_BUN=1`). Prepend the verified shim directory to `PATH` with `export PATH="$(bash scripts/setup-opencode-bun.sh):$PATH"` (POSIX/Git Bash) or `$env:PATH = "$(pwsh -NoProfile -File scripts/setup-opencode-bun.ps1);$env:PATH"` (Windows PowerShell). Desktop releases, standalone `codenomad-rs` binaries, and source builds require no Node.js or npm installation.
- **Git** — Required in `PATH` for source checkouts and backend Git/worktree tests.
- **`wasm-bindgen-cli`** *(WebAssembly bundle only)* — Must match the exact `wasm-bindgen` version pinned in `Cargo.lock`:

```bash
VER=$(awk '/name = "wasm-bindgen"/{getline; gsub(/"/, "", $3); print $3; exit}' Cargo.lock)
cargo +1.99.1 install --locked wasm-bindgen-cli --version "$VER"
```

### Platform dependencies

- **Windows (x64)**:
  - Visual Studio Build Tools with the MSVC C++ toolchain. [`.cargo/config.toml`](.cargo/config.toml) configures hybrid CRT linking (`+crt-static` with dynamic `ucrt.lib`), so shipped Windows executables require no Visual C++ Redistributable.
  - `nasm` on `PATH` for building `codenomad-rs` (`aws-lc-sys`, e.g., `choco install nasm`).
- **macOS (`arm64` and `x64`)**:
  - Xcode Command Line Tools (`xcode-select --install`).
  - For iOS, use Xcode with the iPhoneOS SDK; the simulator build also requires the iPhoneSimulator SDK.
- **Linux (`x64` and `arm64`)**:
  - Debian/Ubuntu build and WebKitGTK/graphics dependencies:

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential pkg-config libxkbcommon-dev libwayland-dev libx11-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev mesa-vulkan-drivers libvulkan1
```

- **Android (`arm64`)**:
  - Java 21 (Temurin), Gradle `9.9.2`.
  - Android SDK 36 (`platforms;android-36`, `build-tools;36.0.0`) and Android NDK `30.0.16248370`.
  - Configure `ANDROID_HOME`/`ANDROID_SDK_ROOT` and `ANDROID_NDK_HOME`. For the variables below, use absolute tool paths under `$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/<host>/bin`, where `<host>` is the installed NDK's host tag (for example, `linux-x86_64`):
    - `CC_aarch64_linux_android` → `aarch64-linux-android26-clang`
    - `CXX_aarch64_linux_android` → `aarch64-linux-android26-clang++`
    - `AR_aarch64_linux_android` → `llvm-ar`
    - `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER` → `aarch64-linux-android26-clang`

## Workspace layout and Cargo profiles

The root [`Cargo.toml`](Cargo.toml) lists the client, shared crates and vendored workspace member. `packages/rune-app` builds `codenomad-rune` by default; `--example android --features android` builds the Android `cdylib`.

[`packages/server-rs`](packages/server-rs/Cargo.toml) (`codenomad-rs`) is excluded from the root workspace and built with `--manifest-path packages/server-rs/Cargo.toml`.

| Manifest | Profile | Configuration |
| --- | --- | --- |
| Root `Cargo.toml` | `dev` | `debug = 0` |
| Root `Cargo.toml` | `dist` | `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"` |
| Root `Cargo.toml` | `wasm-dist` | Inherits `dist`, sets `codenomad-rune-app` to `opt-level = "s"` |
| `packages/server-rs/Cargo.toml` | `release` | `debug = "line-tables-only"` |
| `packages/server-rs/Cargo.toml` | `dist` | `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `debug = false`, `strip = "symbols"` |

## Generated sources and bundled OpenCode plugins

Install locked build dependencies first (required by `bundle-web.mjs` and the plugin builds):

```bash
bun install --frozen-lockfile --ignore-scripts
```

Theme tokens (`assets/theme.json`), palettes (`assets/palettes.json`), hotkey definitions (`assets/hotkeys.json`) and the ten locale catalogues (`assets/catalogues/`) are edited directly in `crates/rune-theme-codenomad`.

Desktop packages and standalone user-service installs bundle the unified OpenCode plugin payload (`codenomad/plugin.mjs`, exporting both `desktopPlugin` and `missionsPlugin`) into `packages/opencode-plugins/dist/plugins`:

```bash
bun run --cwd packages/opencode-plugins build
```

## Building targets

### Desktop client and Rust server

```bash
# Development builds
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml --target-dir packages/server-rs/target

# Distribution builds
cargo +1.99.1 build --locked --profile dist -p codenomad-rune-app
cargo +1.99.1 build --locked --profile dist --manifest-path packages/server-rs/Cargo.toml --target-dir packages/server-rs/target
```

On Windows distribution builds, pass `--config scripts/rune/windows-dist.toml` for the client binary only:

```powershell
cargo +1.99.1 --config scripts/rune/windows-dist.toml build --locked --profile dist -p codenomad-rune-app
```

### Web / WebAssembly bundle

Ensure `bun install --frozen-lockfile --ignore-scripts` has run (`bundle-web.mjs` imports `sharp`), set `CARGO_TARGET_DIR` to an absolute path, compile the `wasm32-unknown-unknown` binary, and package the bundle with `scripts/rune/bundle-web.mjs`:

```bash
export CARGO_TARGET_DIR="$PWD/target"
export CODENOMAD_RUNE_VERSION=2.0.0 # Set to the package version before bundling.
cargo +1.99.1 build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app
rustup run 1.99.1 bun scripts/rune/bundle-web.mjs \
  --wasm "$CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm-dist/codenomad-rune.wasm" \
  --brotli-only-wasm \
  --out target/rune-web
```

`--brotli-only-wasm` stores `app_bg.wasm.br` (quality 9); `codenomad-rs` streams decoded raw bytes automatically for clients without Brotli. Build the [bundled OpenCode plugins](#generated-sources-and-bundled-opencode-plugins) and copy `packages/opencode-plugins/dist/plugins/` to `packages/server-rs/target/debug/plugins/` beside the development server. From the repository root, run that server (`codenomad-rs.exe` on Windows):

```bash
# Local password setup. Omit --generate-token after saving a password.
./packages/server-rs/target/debug/codenomad-rs serve --config target/rune-web-local --ui-dir target/rune-web --generate-token

# Headless Remote Control with its own profile.
./packages/server-rs/target/debug/codenomad-rs serve --config target/rune-web-remote --ui-dir target/rune-web --remote-control
```

See [headless pairing](docs/help/en/remote-control.md#headless-server-headless-server) for connecting devices. See [dev-docs/RUNE_WEB.md](dev-docs/RUNE_WEB.md) and [scripts/rune/web-README.md](scripts/rune/web-README.md) for qualification builds (`--features test-support` + `--test-support`).

### Windows installer (`x64`)

Build `target/rune-web` with the same `CODENOMAD_RUNE_VERSION` as the installer before packaging; `bundle-web.mjs` records it in `ui-version.json`. `scripts/rune/package-windows-installer.mjs` verifies hybrid static-CRT PE imports, packs the desktop binaries, plugins and web bundle into `payload.zip`, and builds the per-user self-extracting installer:

```powershell
$version = '2.0.0'
$env:CNRS_BUILD_VERSION = $version
$env:CODENOMAD_RUNE_VERSION = $version
cargo +1.99.1 build --locked --profile dist --manifest-path packages/server-rs/Cargo.toml --target-dir packages/server-rs/target
if ($LASTEXITCODE -ne 0) { throw 'codenomad-rs build failed' }
cargo +1.99.1 --config scripts/rune/windows-dist.toml build --locked --profile dist -p codenomad-rune-app
if ($LASTEXITCODE -ne 0) { throw 'codenomad-rune build failed' }

rustup run 1.99.1 bun scripts/rune/package-windows-installer.mjs `
  --rune-exe target/dist/codenomad-rune.exe `
  --server-exe packages/server-rs/target/dist/codenomad-rs.exe `
  --plugins-dir packages/opencode-plugins/dist/plugins `
  --public-dir target/rune-web `
  --build-setup `
  --profile dist `
  --version $version `
  --setup-out "target/rune-release/CodeNomad-windows-x64-$version-setup.exe"
```

Release builds sign the installer through SignPath when signing is enabled (see [CODE_SIGNING.md](CODE_SIGNING.md)).

### macOS app bundle (`arm64` and `x64`)

[The release workflow](.github/workflows/reusable-rune-release.yml) builds on `macos-15` for Apple Silicon and `macos-15-intel` for Intel. Both signing jobs run on `macos-15-intel`. The pipeline assembles `CodeNomad.app`, signs it with Developer ID when configured (ad hoc otherwise), optionally notarizes it, and packages `CodeNomad-macos-<arch>-<version>.app.tar.gz` with:

- `Contents/MacOS/codenomad` and `Contents/MacOS/codenomad-rs`
- `Contents/Resources/plugins/` (bundled OpenCode plugins)
- `Contents/Resources/public/` (WebAssembly UI bundle)

### Linux AppImage (`x64` and `arm64`)

Verify glibc symbol bounds before packaging with `appimagetool` (implemented in the `build-rune-linux-x64` and `build-rune-linux-arm64` jobs of [`.github/workflows/reusable-rune-release.yml`](.github/workflows/reusable-rune-release.yml)):

```bash
# x64 (built on Ubuntu 22.04, glibc <= 2.35); arm64 uses Ubuntu 24.04 with GLIBC_MAX=2.39
bash scripts/rune/check-glibc.sh 2.35 target/dist/codenomad-rune packages/server-rs/target/dist/codenomad-rs
```

The AppDir places `codenomad.desktop`, `codenomad.png`, and `AppRun` at its root, with `codenomad`, `codenomad-rs`, `plugins/`, and `public/` under `usr/bin/`. The package is `CodeNomad-linux-<arch>-<version>.AppImage`.

### Android APK (`arm64`)

```bash
export CARGO_TARGET_DIR="$PWD/target"
version=2.0.0
export CODENOMAD_RUNE_VERSION="$version"
version_code=20000 # For release updates, increase this beyond the last published code.
cargo +1.99.1 build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app
rustup run 1.99.1 bun scripts/rune/bundle-android.mjs \
  --lib "$CARGO_TARGET_DIR/aarch64-linux-android/dist/examples/libandroid.so" \
  --abi arm64-v8a \
  --version "$version" \
  --version-code "$version_code" \
  --release
```

For Google Play, pass `--play` with the same ARM64 library and a strictly increasing `--version-code` for each upload:

```bash
rustup run 1.99.1 bun scripts/rune/bundle-android.mjs \
  --lib "$CARGO_TARGET_DIR/aarch64-linux-android/dist/examples/libandroid.so" \
  --abi arm64-v8a \
  --play \
  --release \
  --version "$version" \
  --version-code "$version_code"
```

The unsigned bundle is `target/rune-play/build/outputs/bundle/release/codenomad-rune-android-release.aab`. It uses `applicationId = "org.neuralnomadsai.codenomad"`, omits `REQUEST_INSTALL_PACKAGES` and the GitHub updater, and relies on Google Play for updates. Sign it with the upload key before submission.

`scripts/rune/bundle-android.mjs` stages `libmain.so` (and `libc++_shared.so` from the NDK when linked by `codenomad-panel-script`), resolves Rune's Kotlin host from the locked Cargo checkout, and invokes Gradle on `packages/rune-app/android` (`applicationId = "ai.neuralnomads.codenomad"`, `minSdk = 26`, `targetSdk = 36`). Passing `--release` outputs an unsigned APK at `target/rune-android/build/outputs/apk/release/codenomad-rune-android-release-unsigned.apk` (omitting `--release` builds a debug-signed APK); the release workflow aligns and signs release APKs separately in `reusable-rune-release.yml`.

### iOS app (`arm64`)

On macOS, build the executable and package it from a fresh staging directory:

```bash
(
  set -e
  version=2.0.0 # Set to the release version.
  CODENOMAD_RUNE_VERSION="$version" cargo +1.99.1 build --locked --profile dist --target aarch64-apple-ios --target-dir target -p codenomad-rune-app --bin codenomad-rune
  staging=$(mktemp -d "${TMPDIR:-/tmp}/codenomad-ios.XXXXXXXX")
  trap 'rm -rf -- "$staging"' EXIT
  archive="CodeNomad-ios-$version-unsigned.ipa"
  bash scripts/rune/bundle-ios.sh target/aarch64-apple-ios/dist/codenomad-rune iPhoneOS "$staging/Payload/CodeNomad.app" "$version" 1
  (cd "$staging" && zip -qry "$archive" Payload)
  mv -f "$staging/$archive" "$PWD/$archive"
)
```

For the Apple Silicon simulator, use `aarch64-apple-ios-sim` and `iPhoneSimulator`. The CI simulator and device packaging are in [`.github/workflows/rune-ios.yml`](.github/workflows/rune-ios.yml).

### Standalone server user-service installation

For signed unattended `codenomad-rs` deployments on Ubuntu (`systemd --user`) and Windows (console-less scheduled task supervisor `cnrs-supervisor.exe` + `cnrs-release`), see [`packages/server-rs/install/README.md`](packages/server-rs/install/README.md).

## Release workflows and deliverables

| Workflow | Purpose |
| --- | --- |
| [`.github/workflows/rune-native.yml`](.github/workflows/rune-native.yml) | Cross-platform CI (`windows-latest`, `macos-latest`, `ubuntu-latest`): script tests, `rustfmt`, `clippy`, `rune-style-policy`, workspace and server tests, WASM builds, production probe checks, and offscreen/fixture qualification |
| [`.github/workflows/rune-ios.yml`](.github/workflows/rune-ios.yml) | iOS simulator verification and unsigned `.ipa` packaging |
| [`.github/workflows/dev-release.yml`](.github/workflows/dev-release.yml) | Nightly and manual `dev` prereleases (`vX.Y.Z-dev-*`) via `reusable-release.yml` and `reusable-rune-release.yml` |
| [`.github/workflows/release.yml`](.github/workflows/release.yml) | Stable `main` releases (`vX.Y.Z`) via `reusable-release.yml`, `reusable-rune-release.yml`, and `update-winget.yml` |
| [`.github/workflows/reusable-rune-release.yml`](.github/workflows/reusable-rune-release.yml) | Shared release pipeline producing desktop, mobile, standalone server artifacts, and signed `latest-rune.json` / `latest-rune.json.sig` updater manifests |

Release asset naming convention and signing conditions:

- `CodeNomad-windows-x64-<version>-setup.exe`
- `CodeNomad-macos-arm64-<version>.app.tar.gz`
- `CodeNomad-macos-x64-<version>.app.tar.gz`
- `CodeNomad-linux-x64-<version>.AppImage`
- `CodeNomad-linux-arm64-<version>.AppImage`
- `CodeNomad-android-arm64-<version>.apk` (release-signed; required when `include_android` is enabled on stable) or `CodeNomad-android-arm64-<version>-debug.apk` (debug-signed when all Android signing secrets are unset on Alpha or `vX.Y.Z-dev-*` Preview builds; both use the alpha packaging channel).
- `CodeNomad-ios-<version>-unsigned.ipa` (unsigned iPhone build for sideloading)
- `CodeNomad-Server-windows-x64-<version>.zip` and `CodeNomad-Server-{macos,linux}-{arm64,x64}-<version>.tar.gz` (standalone `codenomad-rs` server archives with bundled plugins and WebAssembly UI)
- `latest-rune.json` and `latest-rune.json.sig` (published when updater signing keys are configured — mandatory for stable, optional for alpha — listing desktop keys `windows-x86_64-rune`, `darwin-aarch64-rune`, `darwin-x86_64-rune`, `linux-x86_64-rune`, `linux-aarch64-rune`, standalone server keys `*-server`, and `android-arm64` only for release-signed APKs; see [Desktop updates](dev-docs/TAURI_UPDATER.md#rune))

## Public help site

Validate all ten locales and build the standalone static site into `dist/help`:

```bash
bun run test:help
bun run build:help
```

See [dev-docs/USER_HELP.md](dev-docs/USER_HELP.md) for the help contract and GitHub Pages publishing workflow.

## Brand assets

The logo is a hexagon framing a C and an n, drawn in equal bands: ring, gap, letter strokes, and counters share one width.

- `images/CodeNomad-Icon.svg` — vector source for the app icon (white ring and letters with black gaps on a transparent square canvas, legible on light and dark taskbars, docks, and tabs)
- `crates/rune-theme-codenomad/src/empty_state.rs` — Rune's in-app logos as SVG paths: cropped hexagon for dark palettes, negative (black ring and letters, white gaps) for light palettes

After changing `images/CodeNomad-Icon.svg`, run `bun scripts/generate-icons.mjs` from the repository root (requires Playwright's Chromium: `bun ./node_modules/playwright/cli.js install chromium`). It renders every target size directly from the SVG and writes Rune's `images/CodeNomad-Icon.png`, `.ico`, `.icns` and `-32.png`.
