# Download CodeNomad

Free and open-source (MIT). Desktop builds bundle the `codenomad-rs` backend and connect to your OpenCode service; check the [requirements](install.md#requirements) first.

## Desktop and mobile apps {#desktop}

On desktop, the automatic button and the table below download the latest stable CodeNomad release. On phones and tablets, the automatic button opens the [mobile access guide](mobile.md). Preview and alpha builds are published on the [releases page](https://github.com/NeuralNomadsAI/CodeNomad/releases).

{{release}}

{{download-button}}

| Platform | Download | Notes |
| --- | --- | --- |
| Windows 10 or later | [Installer, x64](release:rune-windows-x64) | Per-user installer (`setup.exe`); embedded previews use WebView2. |
| macOS 14 or later (per-profile previews) | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | Extracts `CodeNomad.app`; embedded previews use WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Requires Vulkan/OpenGL drivers and WebKitGTK 4.1 for embedded previews. |
| Android 8.0 (API 26) or later | [Signed APK, arm64](release:rune-android-arm64) | Remote client for a running CodeNomad host; see [Android app](mobile.md#android-app). |
| iPhone and iPad | [Latest release](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Unsigned `CodeNomad-ios-<version>-unsigned.ipa`; see [iPhone and iPad installation](mobile.md#ios-app). |

Desktop releases bundle the native app, the `codenomad-rs` backend and the WebAssembly browser bundle, with in-app updates and no Node.js or npm requirement. Native agent browser automation is supported on Windows, macOS and Linux; macOS and Linux use WebKit previews with engine-specific density and input limits. On Linux, embedded previews require an X11 window; native Wayland windows are unsupported. [Platform details](install.md#desktop-downloads).

## Standalone Rust server {#standalone-server}

For a headless CodeNomad installation, download the archive for your platform. Each archive contains `codenomad-rs`, its web interface and plugins.

| Platform | Download |
| --- | --- |
| Windows 10 or later | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

For a one-command install of the latest stable server (for previews, set `CODENOMAD_UPDATE_FEED=preview`, or pipe to `sh -s -- --channel preview` on macOS and Linux), use the script below. On macOS and Linux, have `python3`, `curl` and `tar` on your `PATH`. The installer checks the archive against the SHA-256 digest when `latest-rune.json` includes one:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Package managers and standalone server {#package-managers}

On Windows, install stable signed releases from WinGet with `winget install NeuralNomadsAI.CodeNomad`, or use the [installer](#desktop) above.

To run CodeNomad as a standalone server and use it in a browser, start `codenomad-rs` on the host with its `public/` WebAssembly UI bundle:

```sh
codenomad-rs serve --generate-token
```

After the one-command install on Windows, reopen your terminal to pick up the user `PATH`. If needed, use `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` in PowerShell in place of `codenomad-rs`. On macOS and Linux, the installer leaves `PATH` unchanged. Use the default symlink `~/.local/bin/codenomad-rs` if `~/.local/bin` is outside your `PATH`.

The [standalone server](server.md#run) page covers first sign-in, UI bundle placement, addresses and authentication; the [requirements](install.md#requirements) list Git and OpenCode (no Node.js runtime is needed on the server host).

## Install and first launch {#verify-and-install}

Download only from this page or the [official releases](https://github.com/NeuralNomadsAI/CodeNomad/releases), and never run an untrusted archive merely to bypass a warning.

- **Linux**: make the AppImage executable (or run with `--appimage-extract-and-run` if FUSE is unavailable); see [Install on Linux](install.md#linux-install).
- **macOS**: extract `CodeNomad.app`; if macOS blocks the first launch, see [macOS quarantine](troubleshooting.md#macos-quarantine).
- **Android**: install the APK and pair with your host. For a `-debug.apk` preview, install updates manually. See [Android app](mobile.md#android-app).
- **Backend host**: install Git and a compatible OpenCode CLI as listed in the [requirements](install.md#requirements). Desktop users can [select OpenCode on first launch](install.md#first-launch).
