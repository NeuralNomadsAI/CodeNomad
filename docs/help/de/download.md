# CodeNomad herunterladen

Kostenlose Open-Source-Desktop-App (MIT) für Windows, macOS und Linux sowie eine Remote-App für Android. Sie verbindet sich mit Ihrem OpenCode-Dienst; prüfen Sie zuerst die [Anforderungen](install.md#requirements).

## Desktop- und Android-Apps {#desktop}

{{release}}

{{download-button}}

| Plattform | Rune (neu, nativ) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 oder neuer | [Installationsprogramm, x64](release:rune-windows-x64) | [Installationsprogramm, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS – Rune & Tauri 14+; Electron 13.5+ | [Archiv, Apple Silicon](release:rune-macos-arm64) · [Archiv, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (unter Ubuntu 24.04 getestet) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [Debian-Paket, x64](release:electron-linux-x64) |
| Android 8.0 (API 26) oder neuer | [Signierte APK, arm64](release:rune-android-arm64) | — | — |

Alle drei Desktop-Builds bieten denselben Arbeitsbereich und native Browser-Automatisierung durch Agenten unter Windows, macOS und Linux. Rune ist die neue native Rust-App (mit integriertem `codenomad-rs`-Backend ohne Node.js-Laufzeit sowie Linux arm64 und einer Android-Remote-APK); Rune und Tauri installieren Updates direkt in der App, während Electron durch Herunterladen eines neuen Releases aktualisiert wird. Rune und Tauri verwenden unter macOS/Linux native WebKit-Vorschauen mit enginespezifischen Grenzen bei Pixeldichte und Eingabe. [Builds vergleichen](install.md#desktop-downloads).

## Eigenständiger Rust-Server {#standalone-server}

Betreiben Sie CodeNomad ohne Node.js mit dem nativen `codenomad-rs`-Archiv (inklusive Web-Oberfläche und Plugins):

| Plattform | Eigenständiger Rust-Server (`codenomad-rs`) |
| --- | --- |
| Windows 10 oder neuer | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archiv, Apple Silicon](release:server-macos-arm64) · [Archiv, Intel](release:server-macos-x64) |
| Linux | [Archiv, x64](release:server-linux-x64) · [Archiv, arm64](release:server-linux-arm64) |

Mit einem Befehl installieren (SHA-256-Prüfung über `latest-rune.json`) und später direkt mit `codenomad-rs --upgrade` aktualisieren:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Paketmanager {#package-managers}

Unter Windows installiert winget den Rune-Build oder den Tauri-Build:

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

Um CodeNomad als eigenständigen Server zu betreiben und im Browser zu verwenden, starten Sie ihn mit npm auf einem Host mit Node.js 24:

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

Die Seite [Eigenständiger Server](server.md#run) behandelt die erste Anmeldung, die globale Installation, Adressen und Authentifizierung; die [Anforderungen](install.md#requirements) nennen Node.js, Git und OpenCode.

## Installation und erster Start {#verify-and-install}

Laden Sie nur von dieser Seite oder den [offiziellen Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) herunter, und führen Sie niemals ein nicht vertrauenswürdiges Archiv aus, nur um eine Warnung zu umgehen.

- **Linux**: Machen Sie das AppImage ausführbar (Rune x64/arm64 oder Tauri x64) oder installieren Sie das Electron-Debian-Paket; siehe [Unter Linux installieren](install.md#linux-install).
- **macOS**: Blockiert macOS den ersten Start, siehe [macOS-Quarantäne](troubleshooting.md#macos-quarantine).
- **Android**: Installieren Sie die signierte Rune-APK und koppeln Sie sie mit einem laufenden CodeNomad-Host; siehe [Mobilgerät und PWA](mobile.md).
- **Alle Plattformen**: Installieren Sie Git und eine kompatible OpenCode-CLI wie in den [Anforderungen](install.md#requirements) aufgeführt und [wählen Sie dann OpenCode beim ersten Start](install.md#first-launch). Andere Startprobleme behandelt die [Fehlerbehebung](troubleshooting.md#desktop-launch).

## Entwicklung unterstützen {#support-development}

Die Seite [CodeNomad unterstützen](sponsor.md) erklärt, warum Sponsoring zählt und wie es gehandhabt wird.

{{funding}}
