# CodeNomad herunterladen

Kostenlos und quelloffen (MIT). Die Desktop-App enthält `codenomad-rs` und verbindet sich mit Ihrem OpenCode-Dienst. Prüfen Sie die [Voraussetzungen](install.md#requirements).

## Desktop- und Mobil-Apps {#desktop}

{{release}}

{{download-button}}

| Plattform | Download | Hinweise |
| --- | --- | --- |
| Windows 10 oder neuer | [Installationsprogramm, x64](release:rune-windows-x64) | Benutzer-Installationsprogramm (`setup.exe`); eingebettete Vorschauen nutzen WebView2. |
| macOS 14 oder neuer (Vorschauen pro Profil) | [Archiv, Apple Silicon](release:rune-macos-arm64) · [Archiv, Intel](release:rune-macos-x64) | Entpackt `CodeNomad Rune.app`; eingebettete Vorschauen nutzen WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Erfordert Vulkan/OpenGL-Treiber und WebKitGTK 4.1 für eingebettete Vorschauen. |
| Android 8.0 (API 26) oder neuer | [Signierte APK, arm64](release:rune-android-arm64) | Remote-Client für einen laufenden CodeNomad-Host; siehe [Mobiler Zugriff](mobile.md#android-app). |
| iPhone und iPad | [Unsignierte IPA](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Siehe [Installation auf iPhone und iPad](mobile.md#ios-app). |

Desktop-Releases bündeln die native App, das `codenomad-rs`-Backend und das WebAssembly-Browserpaket – mit In-App-Updates und ohne Node.js oder npm. Native Browser-Automatisierung durch Agenten wird unter Windows, macOS und Linux unterstützt; macOS und Linux nutzen WebKit-Vorschauen mit enginespezifischen Grenzen bei Pixeldichte und Eingabe. [Plattformdetails](install.md#desktop-downloads).

## Eigenständiger Rust-Server {#standalone-server}

Betreiben Sie CodeNomad ohne Node.js mit dem nativen `codenomad-rs`-Archiv (inklusive Web-Oberfläche und Plugins):

| Plattform | Eigenständiger Rust-Server (`codenomad-rs`) |
| --- | --- |
| Windows 10 oder neuer | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archiv, Apple Silicon](release:server-macos-arm64) · [Archiv, Intel](release:server-macos-x64) |
| Linux | [Archiv, x64](release:server-linux-x64) · [Archiv, arm64](release:server-linux-arm64) |

Installieren Sie mit einem Befehl und aktualisieren Sie später mit `codenomad-rs --upgrade`. Das Skript prüft das Archiv, wenn `latest-rune.json` eine SHA-256-Prüfsumme enthält:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Paketmanager und eigenständiger Server {#package-managers}

WinGet bietet CodeNomad 1.x als `NeuralNomadsAI.CodeNomad` an. Für CodeNomad 2.0 unter Windows öffnen Sie die [GitHub-Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases), wählen eine veröffentlichte Vorschau `v2.0.0-dev-*` und führen deren `CodeNomad-Rune-windows-x64-<version>-setup.exe` aus.

Um CodeNomad als eigenständigen Server zu betreiben und im Browser zu verwenden, starten Sie `codenomad-rs` auf dem Host mit seinem `public/`-WebAssembly-UI-Paket:

```sh
codenomad-rs serve --generate-token
```

Die Seite [Eigenständiger Server](server.md#run) behandelt die erste Anmeldung, den Ablageort des UI-Pakets, Adressen und Authentifizierung; die [Anforderungen](install.md#requirements) nennen Git und OpenCode (auf dem Server-Host ist keine Node.js-Laufzeit erforderlich).

## Installation und erster Start {#verify-and-install}

Laden Sie nur von dieser Seite oder den [offiziellen Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) herunter, und führen Sie niemals ein nicht vertrauenswürdiges Archiv aus, nur um eine Warnung zu umgehen.

- **Linux**: Machen Sie das AppImage ausführbar (oder starten Sie es mit `--appimage-extract-and-run`, falls FUSE nicht verfügbar ist); siehe [Unter Linux installieren](install.md#linux-install).
- **macOS**: Entpacken Sie `CodeNomad Rune.app`; blockiert macOS den ersten Start, siehe [macOS-Quarantäne](troubleshooting.md#macos-quarantine).
- **Android**: Installieren Sie die signierte APK und koppeln Sie sie mit Ihrem Host; siehe [Android-App](mobile.md#android-app).
- **Serverhost**: Installieren Sie Git und eine kompatible OpenCode-CLI, siehe [Voraussetzungen](install.md#requirements). Desktop-Nutzer können [OpenCode beim ersten Start auswählen](install.md#first-launch).

## Entwicklung unterstützen {#support-development}

Die Seite [CodeNomad unterstützen](sponsor.md) erklärt, warum Sponsoring zählt und wie es gehandhabt wird.

{{funding}}
