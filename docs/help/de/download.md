# CodeNomad herunterladen

Kostenlos und quelloffen (MIT). Die Desktop-App enthält `codenomad-rs` und verbindet sich mit Ihrem OpenCode-Dienst. Prüfen Sie die [Voraussetzungen](install.md#requirements).

## Desktop- und Mobil-Apps {#desktop}

Dieser Leitfaden gilt für CodeNomad 2.0. Wählen Sie auf der [Release-Seite](https://github.com/NeuralNomadsAI/CodeNomad/releases) die neueste 2.0-Vorschau und die Datei aus der Vorschau-Spalte. In den Dateinamen unten ist `<version>` der gewählte Release-Tag ohne das führende `v`. Auf Desktop-Systemen verweisen der automatische Button und die Spalte Stabil auf das neueste stabile Release. Auf Smartphones und Tablets öffnet der automatische Button den [Leitfaden zum mobilen Zugriff](mobile.md).

{{release}}

{{download-button}}

| Plattform | Datei der 2.0-Vorschau | Stabil | Hinweise |
| --- | --- | --- | --- |
| Windows 10 oder neuer | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [Installationsprogramm, x64](release:rune-windows-x64) | Benutzer-Installationsprogramm (`setup.exe`); eingebettete Vorschauen nutzen WebView2. |
| macOS 14 oder neuer (Vorschauen pro Profil) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [Archiv, Apple Silicon](release:rune-macos-arm64) · [Archiv, Intel](release:rune-macos-x64) | Entpackt `CodeNomad Rune.app`; eingebettete Vorschauen nutzen WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Erfordert Vulkan/OpenGL-Treiber und WebKitGTK 4.1 für eingebettete Vorschauen. |
| Android 8.0 (API 26) oder neuer | `CodeNomad-Rune-android-arm64-<version>.apk` | [Signierte APK, arm64](release:rune-android-arm64) | Remote-Client für einen laufenden CodeNomad-Host; siehe [Mobiler Zugriff](mobile.md#android-app). |
| iPhone und iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [Stabil](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Siehe [Installation auf iPhone und iPad](mobile.md#ios-app). |

Desktop-Releases bündeln die native App, das `codenomad-rs`-Backend und das WebAssembly-Browserpaket – mit In-App-Updates und ohne Node.js oder npm. Native Browser-Automatisierung durch Agenten wird unter Windows, macOS und Linux unterstützt; macOS und Linux nutzen WebKit-Vorschauen mit enginespezifischen Grenzen bei Pixeldichte und Eingabe. Unter Linux brauchen eingebettete Vorschauen ein X11-Fenster; native Wayland-Fenster werden nicht unterstützt. [Plattformdetails](install.md#desktop-downloads).

## Eigenständiger Rust-Server {#standalone-server}

Für CodeNomad 2.0 ohne grafische Oberfläche wählen Sie auf der [Release-Seite](https://github.com/NeuralNomadsAI/CodeNomad/releases) die neueste 2.0-Vorschau und das passende Archiv. Jedes Archiv enthält `codenomad-rs`, seine Weboberfläche und Plugins.

| Plattform | Datei der 2.0-Vorschau | Stabil |
| --- | --- | --- |
| Windows 10 oder neuer | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [Archiv, Apple Silicon](release:server-macos-arm64) · [Archiv, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [Archiv, x64](release:server-linux-x64) · [Archiv, arm64](release:server-linux-arm64) |

Wählen Sie für die Installation mit einem Befehl ausdrücklich den Vorschaukanal. Er folgt dem neuesten geeigneten Release; für eine bestimmte Version verwenden Sie stattdessen deren Archiv. Unter macOS und Linux müssen `python3`, `curl` und `tar` im `PATH` liegen. Das Installationsprogramm prüft das Archiv anhand der SHA-256-Prüfsumme, wenn `latest-rune.json` eine enthält:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## Paketmanager und eigenständiger Server {#package-managers}

WinGet bietet CodeNomad 1.x als `NeuralNomadsAI.CodeNomad` an. Für CodeNomad 2.0 unter Windows nutzen Sie das [Vorschau-Installationsprogramm](#desktop) oben.

Um CodeNomad als eigenständigen Server zu betreiben und im Browser zu verwenden, starten Sie `codenomad-rs` auf dem Host mit seinem `public/`-WebAssembly-UI-Paket:

```sh
codenomad-rs serve --generate-token
```

Öffnen Sie unter Windows nach der Installation mit einem Befehl das Terminal erneut, um den Benutzer-`PATH` zu laden. Verwenden Sie bei Bedarf in PowerShell `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` statt `codenomad-rs`. Unter macOS und Linux liegt der Standard-Symlink unter `~/.local/bin/codenomad-rs`; nutzen Sie den Pfad, falls `~/.local/bin` nicht im `PATH` liegt. Unter macOS und Linux bleibt der `PATH` unverändert.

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
