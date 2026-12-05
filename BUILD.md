# Building CodeNomad

This guide covers building and packaging the native Rune client (`codenomad-rune`), the Rust backend server (`codenomad-rs`), the WebAssembly browser bundle, and the Android APK.

## Prerequisites

### Core toolchain

- **Rust `1.99.1`** (`edition = "2024"`, Cargo resolver `3`) with `rustfmt` and `clippy`:

```bash
rustup toolchain install 1.99.1 --component rustfmt --component clippy
rustup target add --toolchain 1.99.1 wasm32-unknown-unknown   # WebAssembly UI bundle
rustup target add --toolchain 1.99.1 aarch64-linux-android    # Android arm64 APK
```

- **Node.js and npm** — Use the exact releases pinned in [`.node-version`](.node-version) (`24.22.3`) and [`.npm-version`](.npm-version) (`12.2.3`) for generator scripts, bundling (`scripts/rune/`), building bundled OpenCode plugins, and public help validation. Desktop releases and standalone `codenomad-rs` binaries require no Node.js runtime.
- **Git** — Required in `PATH` for source checkouts and backend Git/worktree tests.
- **`wasm-bindgen-cli`** *(WebAssembly bundle only)* — Must match the exact `wasm-bindgen` version pinned in `Cargo.lock`:

```bash
VER=$(awk '/name = "wasm-bindgen"/{getline; gsub(/"/, "", $3); print $3; exit}' Cargo.lock)
cargo +1.99.1 install --locked wasm-bindgen-cli --version "$VER"
```

### Platform dependencies

- **Windows (x64)**:
  - Visual Studio Build Tools with the MSVC C++ toolchain. [`.cargo/config.toml`](.cargo/config.toml) configures hybrid CRT linking (`+crt-static` with dynamic `ucrt.lib`), so shipped Windows executables require no Visual C++ Redistributable.
  - `nasm` on `PATH` for AVIF assembly (e.g., `choco install nasm`).
- **macOS (`arm64` and `x64`)**:
  - Xcode Command Line Tools (`xcode-select --install`).
  - `nasm` on Intel (`x86_64`) Macs (`brew install nasm`).
- **Linux (`x64` and `arm64`)**:
  - Debian/Ubuntu build and WebKitGTK/graphics dependencies:

```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential pkg-config libxkbcommon-dev libwayland-dev libx11-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev mesa-vulkan-drivers libvulkan1 nasm
```

- **Android (`arm64`)**:
  - Java 21 (Temurin), Gradle `9.9.2`.
  - Android SDK 36 (`platforms;android-36`, `build-tools;36.0.0`) and Android NDK `30.0.16248370`.
  - Configure `ANDROID_HOME`/`ANDROID_SDK_ROOT`, `ANDROID_NDK_HOME`, and the NDK toolchain environment variables:
    - `CC_aarch64_linux_android` → `aarch64-linux-android26-clang`
    - `CXX_aarch64_linux_android` → `aarch64-linux-android26-clang++`
    - `AR_aarch64_linux_android` → `llvm-ar`
    - `CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER` → `aarch64-linux-android26-clang`

## Workspace layout and Cargo profiles

The root [`Cargo.toml`](Cargo.toml) defines the client and shared-crate workspace (12 members):

- `packages/rune-app` (`codenomad-rune-app`, default binary `codenomad-rune`; `--example android --features android` builds the Android `cdylib`)
- `crates/codenomad-client`
- `crates/rune-theme-codenomad`
- `crates/codenomad-host-process`
- `crates/codenomad-windows-notifications`
- `crates/codenomad-windows-install`
- `crates/codenomad-windows-webview`
- `crates/codenomad-desktop-webview`
- `crates/codenomad-desktop-updater`
- `crates/codenomad-rune-setup`
- `crates/rune-style-policy`
- `crates/codenomad-panel-script`

[`packages/server-rs`](packages/server-rs/Cargo.toml) (`codenomad-rs`) is excluded from the root workspace and built with `--manifest-path packages/server-rs/Cargo.toml`.

| Manifest | Profile | Configuration |
| --- | --- | --- |
| Root `Cargo.toml` | `dev` | `debug = 0` |
| Root `Cargo.toml` | `dist` | `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"` |
| Root `Cargo.toml` | `wasm-dist` | Inherits `dist`, sets `codenomad-rune-app` to `opt-level = "s"` |
| `packages/server-rs/Cargo.toml` | `release` | `debug = "line-tables-only"` |
| `packages/server-rs/Cargo.toml` | `dist` | `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `debug = false`, `strip = "symbols"` |

## Generated sources and bundled OpenCode plugins

Install locked Node.js dependencies first (required by `component-inventory.mjs`, `bundle-web.mjs`, and the plugin builds):

```bash
npm ci --ignore-scripts --no-audit --no-fund
```

Theme tokens, palettes, ten-locale catalogues, and hotkey definitions are generated from `packages/ui/src/` into `crates/rune-theme-codenomad`:

```bash
node scripts/rune/generate-theme.mjs --check
node scripts/rune/generate-palettes.mjs --check
node scripts/rune/generate-catalogues.mjs --check
node scripts/rune/generate-hotkeys.mjs --check
node scripts/rune/component-inventory.mjs --check
```

Omit `--check` to regenerate after changing tokens, palettes, translations, or shortcuts.

Desktop packages and standalone user-service installs bundle the four OpenCode plugins (`session-pruning`, `automation`, `missions`, `memory`) into `packages/server/dist/plugins`:

```bash
for script in pruning automation missions memory; do
  npm run "build:$script" --workspace @neuralnomads/codenomad
done
```

## Building targets

### Desktop client and Rust server

```bash
# Development builds
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml

# Distribution builds
cargo +1.99.1 build --locked --profile dist -p codenomad-rune-app
cargo +1.99.1 build --locked --profile dist --manifest-path packages/server-rs/Cargo.toml
```

On Windows distribution builds, pass `--config scripts/rune/windows-dist.toml` for the client binary only:

```powershell
cargo +1.99.1 --config scripts/rune/windows-dist.toml build --locked --profile dist -p codenomad-rune-app
```

### Web / WebAssembly bundle

Ensure `npm ci --ignore-scripts --no-audit --no-fund` has run (`bundle-web.mjs` imports `sharp`), set `CARGO_TARGET_DIR` to an absolute path, compile the `wasm32-unknown-unknown` binary, and package the bundle with `scripts/rune/bundle-web.mjs`:

```bash
export CARGO_TARGET_DIR="$PWD/target"
cargo +1.99.1 build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app
node scripts/rune/bundle-web.mjs \
  --wasm "$CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm-dist/codenomad-rune.wasm" \
  --brotli-only-wasm \
  --out target/rune-web
```

`--brotli-only-wasm` stores `app_bg.wasm.br` (quality 9); `codenomad-rs` streams decoded raw bytes automatically for clients without Brotli. Serve any bundle with `codenomad-rs serve --ui-dir target/rune-web`. See [dev-docs/RUNE_WEB.md](dev-docs/RUNE_WEB.md) and [scripts/rune/web-README.md](scripts/rune/web-README.md) for qualification builds (`--features test-support` + `--test-support`).

### Windows installer (`x64`)

`scripts/rune/package-windows-installer.mjs` verifies hybrid static-CRT PE imports, packs `codenomad-rune.exe`, `codenomad-rs.exe`, bundled plugins, and `public/` into a deterministic `payload.zip`, and compiles `crates/codenomad-rune-setup` into a per-user self-extracting installer (`CodeNomad-Rune-windows-x64-<version>-setup.exe`):

```powershell
node scripts/rune/package-windows-installer.mjs `
  --rune-exe target/dist/codenomad-rune.exe `
  --server-exe packages/server-rs/target/dist/codenomad-rs.exe `
  --plugins-dir packages/server/dist/plugins `
  --public-dir target/rune-web `
  --build-setup `
  --profile dist `
  --version <version> `
  --setup-out target/rune-release/CodeNomad-Rune-windows-x64-<version>-setup.exe
```

Release builds sign the installer through SignPath when signing is enabled (see [CODE_SIGNING.md](CODE_SIGNING.md)).

### macOS app bundle (`arm64` and `x64`)

Build on each target architecture (`macos-26` for Apple Silicon, `macos-15-intel` for Intel). The `build-rune-macos-arm64`, `build-rune-macos-x64`, `sign-rune-macos-arm64`, and `sign-rune-macos-x64` jobs in [`.github/workflows/reusable-rune-release.yml`](.github/workflows/reusable-rune-release.yml) assemble `CodeNomad Rune.app`, sign it with Developer ID when configured (ad hoc otherwise) with optional notarization, and tar-gzip it into `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` with:

- `Contents/MacOS/codenomad-rune` and `Contents/MacOS/codenomad-rs`
- `Contents/Resources/plugins/` (bundled OpenCode plugins)
- `Contents/Resources/public/` (WebAssembly UI bundle)

### Linux AppImage (`x64` and `arm64`)

Verify glibc symbol bounds before packaging with `appimagetool` (implemented in the `build-rune-linux-x64` and `build-rune-linux-arm64` jobs of [`.github/workflows/reusable-rune-release.yml`](.github/workflows/reusable-rune-release.yml)):

```bash
# x64 (built on Ubuntu 22.04, glibc <= 2.35); arm64 uses Ubuntu 24.04 with GLIBC_MAX=2.39
bash scripts/rune/check-glibc.sh 2.35 target/dist/codenomad-rune packages/server-rs/target/dist/codenomad-rs
```

The AppDir places `codenomad-rune`, `codenomad-rs`, `plugins/`, and `public/` under `usr/bin/`, alongside `codenomad-rune.desktop`, `codenomad-rune.png`, and `AppRun`, producing `CodeNomad-Rune-linux-<arch>-<version>.AppImage`.

### Android APK (`arm64`)

```bash
export CARGO_TARGET_DIR="$PWD/target"
cargo +1.99.1 build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app
node scripts/rune/bundle-android.mjs \
  --lib "$CARGO_TARGET_DIR/aarch64-linux-android/dist/examples/libandroid.so" \
  --abi arm64-v8a \
  --version <version> \
  --version-code <integer-1-to-2100000000> \
  --release
```

`scripts/rune/bundle-android.mjs` stages `libmain.so` (and `libc++_shared.so` from the NDK when linked by `codenomad-panel-script`), resolves Rune's Kotlin host from the locked Cargo checkout, and invokes Gradle on `packages/rune-app/android` (`applicationId = "ai.neuralnomads.codenomad.rune"`, `minSdk = 26`, `targetSdk = 36`). Passing `--release` outputs an unsigned APK at `target/rune-android/build/outputs/apk/release/codenomad-rune-android-release-unsigned.apk` (omitting `--release` builds a debug-signed APK); the release workflow aligns and signs release APKs separately in `reusable-rune-release.yml`.

### Standalone server user-service installation

For signed unattended `codenomad-rs` deployments on Ubuntu (`systemd --user`) and Windows (console-less scheduled task supervisor `cnrs-supervisor.exe` + `cnrs-release`), see [`packages/server-rs/install/README.md`](packages/server-rs/install/README.md).

## Release workflows and deliverables

| Workflow | Purpose |
| --- | --- |
| [`.github/workflows/rune-native.yml`](.github/workflows/rune-native.yml) | Cross-platform CI (`windows-latest`, `macos-latest`, `ubuntu-latest`): generators, `rustfmt`, `clippy`, `rune-style-policy`, workspace and server tests, WASM builds, production probe checks, and offscreen/fixture qualification |
| [`.github/workflows/rune-ios.yml`](.github/workflows/rune-ios.yml) | iOS simulator verification and unsigned `.ipa` packaging |
| [`.github/workflows/dev-release.yml`](.github/workflows/dev-release.yml) | Nightly and manual `dev` prereleases (`vX.Y.Z-dev-*`) via `reusable-release.yml` and `reusable-rune-release.yml` |
| [`.github/workflows/release.yml`](.github/workflows/release.yml) | Stable `main` releases (`vX.Y.Z`) via `reusable-release.yml`, `reusable-rune-release.yml`, and `update-winget.yml` |
| [`.github/workflows/reusable-rune-release.yml`](.github/workflows/reusable-rune-release.yml) | Shared release pipeline producing desktop, mobile, standalone server artifacts, and signed `latest-rune.json` / `latest-rune.json.sig` updater manifests |

Release asset naming convention and signing conditions:

- `CodeNomad-Rune-windows-x64-<version>-setup.exe`
- `CodeNomad-Rune-macos-arm64-<version>.app.tar.gz`
- `CodeNomad-Rune-macos-x64-<version>.app.tar.gz`
- `CodeNomad-Rune-linux-x64-<version>.AppImage`
- `CodeNomad-Rune-linux-arm64-<version>.AppImage`
- `CodeNomad-Rune-android-arm64-<version>.apk` (release-signed; required when `include_android` is enabled on stable) or `CodeNomad-Rune-android-arm64-<version>-debug.apk` (debug-signed alpha build when Android keystore secrets are unset; Android is optional via `include_android`)
- `CodeNomad-Rune-ios-<version>-unsigned.ipa` (unsigned iPhone build for sideloading)
- `CodeNomad-Server-windows-x64-<version>.zip` and `CodeNomad-Server-{macos,linux}-{arm64,x64}-<version>.tar.gz` (standalone `codenomad-rs` server archives with bundled plugins and WebAssembly UI)
- `latest-rune.json` and `latest-rune.json.sig` (published when updater signing keys are configured — mandatory for stable, optional for alpha — listing desktop keys `windows-x86_64-rune`, `darwin-aarch64-rune`, `darwin-x86_64-rune`, `linux-x86_64-rune`, `linux-aarch64-rune`, standalone server keys `*-server`, and `android-arm64` only for release-signed APKs; see [Desktop updates](dev-docs/TAURI_UPDATER.md#rune))

## Public help site

Validate all ten locales and build the standalone static site into `dist/help`:

```bash
npm run test:help
npm run build:help
```

See [dev-docs/USER_HELP.md](dev-docs/USER_HELP.md) for the help contract and GitHub Pages publishing workflow.

## Brand assets

The logo is a hexagon framing a C and an n, drawn in equal bands: ring, gap, letter strokes, and counters share one width.

- `images/CodeNomad-Icon.svg` — vector source for the app icon (white ring and letters with black gaps on a transparent square canvas, legible on light and dark taskbars, docks, and tabs)
- `packages/ui/src/images/CodeNomad-Logo-OnDark.svg` — cropped hexagon for dark palettes and the loading screen
- `packages/ui/src/images/CodeNomad-Logo-OnLight.svg` — negative (black ring and letters, white gaps) for light palettes

After changing `images/CodeNomad-Icon.svg`, run `node scripts/generate-icons.mjs` from the repository root (requires Playwright's Chromium: `npx playwright install chromium`). It renders every target size directly from the SVG and writes `images/CodeNomad-Icon.png`, `packages/ui/src/images/CodeNomad-Icon.png`, and platform icon files (`icon.png`, `icon.ico`, `icon.icns`, and Linux PNG sizes).
