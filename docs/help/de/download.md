# CodeNomad herunterladen

Kostenlos und quelloffen (MIT). Die Desktop-App enthält `codenomad-rs` und verbindet sich mit Ihrem OpenCode-Dienst. Prüfen Sie die [Voraussetzungen](install.md#requirements).

## Desktop- und Mobil-Apps {#desktop}

Auf Desktop-Systemen laden der automatische Button und die Tabelle unten das neueste stabile CodeNomad-Release herunter. Auf Smartphones und Tablets öffnet der automatische Button den [Leitfaden zum mobilen Zugriff](mobile.md). Vorschau- und Alpha-Builds stehen auf der [Release-Seite](https://github.com/NeuralNomadsAI/CodeNomad/releases) bereit.

{{release}}

{{download-button}}

| Plattform | Download | Hinweise |
| --- | --- | --- |
| Windows 10 oder neuer | [Installationsprogramm, x64](release:rune-windows-x64) | Benutzer-Installationsprogramm (`setup.exe`); eingebettete Vorschauen nutzen WebView2. |
| macOS 14 oder neuer (Vorschauen pro Profil) | [Archiv, Apple Silicon](release:rune-macos-arm64) · [Archiv, Intel](release:rune-macos-x64) | Entpackt `CodeNomad.app`; eingebettete Vorschauen nutzen WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Erfordert Vulkan/OpenGL-Treiber und WebKitGTK 4.1 für eingebettete Vorschauen. |
| Android 8.0 (API 26) oder neuer | [Signierte APK, arm64](release:rune-android-arm64) | Remote-Client für einen laufenden CodeNomad-Host; siehe [Mobiler Zugriff](mobile.md#android-app). |
| iPhone und iPad | [Neuestes Release](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Unsigniertes `CodeNomad-ios-<version>-unsigned.ipa`; siehe [Installation auf iPhone und iPad](mobile.md#ios-app). |

Desktop-Releases bündeln die native App, das `codenomad-rs`-Backend und das WebAssembly-Browserpaket – mit In-App-Updates und ohne Node.js oder npm. Native Browser-Automatisierung durch Agenten wird unter Windows, macOS und Linux unterstützt; macOS und Linux nutzen WebKit-Vorschauen mit enginespezifischen Grenzen bei Pixeldichte und Eingabe. Unter Linux brauchen eingebettete Vorschauen ein X11-Fenster; native Wayland-Fenster werden nicht unterstützt. [Plattformdetails](install.md#desktop-downloads).

## Eigenständiger Rust-Server {#standalone-server}

Für eine Headless-Installation von CodeNomad laden Sie das passende Archiv für Ihre Plattform herunter. Jedes Archiv enthält `codenomad-rs`, seine Weboberfläche und Plugins.

| Plattform | Download |
| --- | --- |
| Windows 10 oder neuer | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archiv, Apple Silicon](release:server-macos-arm64) · [Archiv, Intel](release:server-macos-x64) |
| Linux | [Archiv, x64](release:server-linux-x64) · [Archiv, arm64](release:server-linux-arm64) |

Für die Installation des neuesten stabilen Servers mit einem Befehl (für Vorschauen `CODENOMAD_UPDATE_FEED=preview` setzen oder unter macOS und Linux an `sh -s -- --channel preview` weiterleiten) nutzen Sie das folgende Skript. Unter macOS und Linux müssen `python3`, `curl` und `tar` im `PATH` liegen. Das Installationsprogramm prüft das Archiv anhand der SHA-256-Prüfsumme, wenn `latest-rune.json` eine enthält:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Paketmanager und eigenständiger Server {#package-managers}

Installieren Sie stabile signierte Releases unter Windows über WinGet mit `winget install NeuralNomadsAI.CodeNomad` oder nutzen Sie das [Installationsprogramm](#desktop) oben.

Um CodeNomad als eigenständigen Server zu betreiben und im Browser zu verwenden, starten Sie `codenomad-rs` auf dem Host mit seinem `public/`-WebAssembly-UI-Paket:

```sh
codenomad-rs serve --generate-token
```

Öffnen Sie unter Windows nach der Installation mit einem Befehl das Terminal erneut, um den Benutzer-`PATH` zu laden. Verwenden Sie bei Bedarf in PowerShell `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` statt `codenomad-rs`. Unter macOS und Linux liegt der Standard-Symlink unter `~/.local/bin/codenomad-rs`; nutzen Sie den Pfad, falls `~/.local/bin` nicht im `PATH` liegt. Unter macOS und Linux bleibt der `PATH` unverändert.

Die Seite [Eigenständiger Server](server.md#run) behandelt die erste Anmeldung, den Ablageort des UI-Pakets, Adressen und Authentifizierung; die [Anforderungen](install.md#requirements) nennen Git und OpenCode (auf dem Server-Host ist keine Node.js-Laufzeit erforderlich).

## Installation und erster Start {#verify-and-install}

Laden Sie nur von dieser Seite oder den [offiziellen Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) herunter, und führen Sie niemals ein nicht vertrauenswürdiges Archiv aus, nur um eine Warnung zu umgehen.

- **Linux**: Machen Sie das AppImage ausführbar (oder starten Sie es mit `--appimage-extract-and-run`, falls FUSE nicht verfügbar ist); siehe [Unter Linux installieren](install.md#linux-install).
- **macOS**: Entpacken Sie `CodeNomad.app`; blockiert macOS den ersten Start, siehe [macOS-Quarantäne](troubleshooting.md#macos-quarantine).
- **Android**: Installieren Sie die APK und koppeln Sie sie mit Ihrem Host. Bei einer Vorschauversion mit der Endung `-debug.apk` installieren Sie Updates manuell. Siehe [Android-App](mobile.md#android-app).
- **Serverhost**: Installieren Sie Git und eine kompatible OpenCode-CLI, siehe [Voraussetzungen](install.md#requirements). Desktop-Nutzer können [OpenCode beim ersten Start auswählen](install.md#first-launch).
