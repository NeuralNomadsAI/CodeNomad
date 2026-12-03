# Download CodeNomad

Free and open-source (MIT) desktop app for Windows, macOS and Linux, plus a remote Android app. It connects to your OpenCode service; check the [requirements](install.md#requirements) first.

## Desktop and Android apps {#desktop}

{{release}}

{{download-button}}

| Platform | Rune (new native) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 or later | [Installer, x64](release:rune-windows-x64) | [Installer, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS — Rune & Tauri 14+; Electron 13.5+ | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (tested on Ubuntu 24.04) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [Debian package, x64](release:electron-linux-x64) |
| Android 8.0 (API 26) or later | [Signed APK, arm64](release:rune-android-arm64) | — | — |

All three desktop builds provide the same workspace and native agent browser automation on Windows, macOS and Linux. Rune is the new native Rust app (bundling the `codenomad-rs` backend without a Node.js runtime, plus Linux arm64 and an Android remote APK); Rune and Tauri can install updates from within the app, while Electron is updated by downloading a new release. Rune and Tauri on macOS/Linux use native WebKit previews with engine-specific density and input limits. [Compare the builds](install.md#desktop-downloads).

## Standalone Rust server {#standalone-server}

Run CodeNomad headless without Node.js using the native `codenomad-rs` archive (bundled with the web interface and plugins):

| Platform | Standalone Rust server (`codenomad-rs`) |
| --- | --- |
| Windows 10 or later | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

Install with one command (verifies SHA-256 against `latest-rune.json`) and update in place later with `codenomad-rs --upgrade`:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Package managers {#package-managers}

On Windows, winget installs either the Rune build or the Tauri build:

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

To run CodeNomad as a standalone server and use it in a browser, start it with npm on a host with Node.js 24:

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

The [standalone server](server.md#run) page covers the first sign-in, global installation, addresses and authentication; the [requirements](install.md#requirements) list Node.js, Git and OpenCode.

## Install and first launch {#verify-and-install}

Download only from this page or the [official releases](https://github.com/NeuralNomadsAI/CodeNomad/releases), and never run an untrusted archive merely to bypass a warning.

- **Linux**: make the AppImage executable (Rune x64/arm64 or Tauri x64) or install the Electron Debian package; see [Install on Linux](install.md#linux-install).
- **macOS**: if macOS blocks the first launch, see [macOS quarantine](troubleshooting.md#macos-quarantine).
- **Android**: install the signed Rune APK and pair with a running CodeNomad host; see [Mobile and PWA](mobile.md).
- **Every platform**: install Git and a compatible OpenCode CLI as listed in the [requirements](install.md#requirements), then [select OpenCode on first launch](install.md#first-launch). Other launch problems are covered in [troubleshooting](troubleshooting.md#desktop-launch).

## Support development {#support-development}

The [Support CodeNomad](sponsor.md) page explains why sponsorship matters and how it is handled.

{{funding}}
