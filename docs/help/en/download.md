# Download CodeNomad

Free and open-source (MIT). Desktop builds bundle the `codenomad-rs` backend and connect to your OpenCode service; check the [requirements](install.md#requirements) first.

## Desktop and mobile apps {#desktop}

This guide covers CodeNomad 2.0. Open the [2.0 preview release](https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0-dev-20261208-4aa2f2d5) and select the asset shown in the preview column. In the filenames below, `<version>` is `2.0.0-dev-20261208-4aa2f2d5`. On desktop, the automatic button and the stable column point to the latest stable release. On phones and tablets, the automatic button opens the [mobile access guide](mobile.md).

{{release}}

{{download-button}}

| Platform | 2.0 preview asset | Stable | Notes |
| --- | --- | --- | --- |
| Windows 10 or later | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [Installer, x64](release:rune-windows-x64) | Per-user installer (`setup.exe`); embedded previews use WebView2. |
| macOS 14 or later (per-profile previews) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` or `x64`) | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | Extracts `CodeNomad Rune.app`; embedded previews use WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` or `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Requires Vulkan/OpenGL drivers and WebKitGTK 4.1 for embedded previews. |
| Android 8.0 (API 26) or later | `CodeNomad-Rune-android-arm64-<version>.apk` | [Signed APK, arm64](release:rune-android-arm64) | Remote client for a running CodeNomad host; see [Android app](mobile.md#android-app). |
| iPhone and iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [Stable release](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | See [iPhone and iPad installation](mobile.md#ios-app). |

Desktop releases bundle the native app, the `codenomad-rs` backend and the WebAssembly browser bundle, with in-app updates and no Node.js or npm requirement. Native agent browser automation is supported on Windows, macOS and Linux; macOS and Linux use WebKit previews with engine-specific density and input limits. On Linux, embedded previews require an X11 window; native Wayland windows are unsupported. [Platform details](install.md#desktop-downloads).

## Standalone Rust server {#standalone-server}

For a headless CodeNomad 2.0 installation, select the matching archive in the [same preview release](https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0-dev-20261208-4aa2f2d5). Each archive contains `codenomad-rs`, its web interface and plugins.

| Platform | 2.0 preview asset | Stable |
| --- | --- | --- |
| Windows 10 or later | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` or `x64`) | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` or `arm64`) | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

For a one-command install, select the preview channel explicitly. It tracks the newest eligible release; use the archive above to install that exact 2.0 preview. On macOS and Linux, have `python3`, `curl` and `tar` on your `PATH`. The installer checks the archive against the SHA-256 digest when `latest-rune.json` includes one:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## Package managers and standalone server {#package-managers}

WinGet offers CodeNomad 1.x as `NeuralNomadsAI.CodeNomad`. To install CodeNomad 2.0 on Windows, use the [preview installer](#desktop) above.

To run CodeNomad as a standalone server and use it in a browser, start `codenomad-rs` on the host with its `public/` WebAssembly UI bundle:

```sh
codenomad-rs serve --generate-token
```

After the one-command install on Windows, reopen your terminal to pick up the user `PATH`. If needed, use `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` in PowerShell in place of `codenomad-rs`. On macOS and Linux, the installer leaves `PATH` unchanged. Use the default symlink `~/.local/bin/codenomad-rs` if `~/.local/bin` is outside your `PATH`.

The [standalone server](server.md#run) page covers first sign-in, UI bundle placement, addresses and authentication; the [requirements](install.md#requirements) list Git and OpenCode (no Node.js runtime is needed on the server host).

## Install and first launch {#verify-and-install}

Download only from this page or the [official releases](https://github.com/NeuralNomadsAI/CodeNomad/releases), and never run an untrusted archive merely to bypass a warning.

- **Linux**: make the AppImage executable (or run with `--appimage-extract-and-run` if FUSE is unavailable); see [Install on Linux](install.md#linux-install).
- **macOS**: extract `CodeNomad Rune.app`; if macOS blocks the first launch, see [macOS quarantine](troubleshooting.md#macos-quarantine).
- **Android**: install the signed APK and pair with your host; see [Android app](mobile.md#android-app).
- **Backend host**: install Git and a compatible OpenCode CLI as listed in the [requirements](install.md#requirements). Desktop users can [select OpenCode on first launch](install.md#first-launch).

## Support development {#support-development}

The [Support CodeNomad](sponsor.md) page explains why sponsorship matters and how it is handled.

{{funding}}
