# CodeNomad

[English](../README.md) · [Français](README.fr.md) · **Deutsch** · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [한국어](README.ko.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## Der native Rust-Client für OpenCode für Entwickler

**CodeNomad 2.0** ist ein nativer **Rust**-Arbeitsbereich für OpenCode auf Desktop, Browser und Mobilgeräten, der eine GPU-beschleunigte Oberfläche auf Basis von [Rune](https://github.com/anomalyco/rune) mit dem eigenständigen `codenomad-rs`-Server verbindet. Eine einzige Rust-Codebasis zielt auf **Windows, macOS, Linux, WebAssembly-Browser, Android und iOS** ohne Electron, Chromium oder Node.js: schneller Start, geringer Speicherbedarf und flüssiges Rendering bei großen Gesprächen und vielen Projekten.

> OpenCode liefert die Engine. CodeNomad liefert den Arbeitsbereich.

![Kurzrundgang durch CodeNomad 2.0: rekursive Missions, Live-Nachrichtenfilter, Split-Git-Diffs, integrierte Web-Vorschau und native Desktop-Einstellungen](screenshots/codenomad-2.0-tour.gif)

*CodeNomad 2.0 Oberfläche (dunkle Classic-Palette) mit Demodaten.*

[CodeNomad herunterladen](https://codenomad.neuralnomadsai.org/de/download.html) · [Benutzerhilfe (10 Sprachen)](https://codenomad.neuralnomadsai.org/de/) · [Deutschen Leitfaden auf GitHub lesen](help/de/index.md)

---

## Was CodeNomad 2.0 auszeichnet

- **⚡ Native Rust-Architektur mit Rune**: GPU-beschleunigte native UI und Rust-Backend (`codenomad-rs`) für Desktop, WebAssembly, Android und iOS. Schneller Start, wenig RAM, kein Node.js oder npm zur Laufzeit.
- **🌐 Echte Multi-Backend-Arbeitsbereiche in einem Fenster**: lokale Projekte und Repositories auf beliebig vielen gekoppelten Remote-Servern nebeneinander in Tabs. Kopplung über direktes HTTPS oder **Remote Control** per [OpenTunnel](https://github.com/anomalyco/opentunnel) ohne offene Ports.
- **🧭 Rekursive Missions (v3)**: delegiere langlaufende oder wiederkehrende Aufgaben an einen Aufgabenbaum mit Playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), Zeitplänen, parallelen Sub-Missions und Nachweisberichten.
- **🧠 Große Projektzahlen, Volltextsuche und Git-Worktrees**: hunderte Projekte und tausende Sitzungen in Tabs ohne Verzögerung, Verlaufssuche über Worktrees hinweg, Live-Filter und Git-Diffs direkt im Arbeitsbereich.
- **💬 Umfangreiche Gespräche und Kontingent-Schutz**: Markdown, Syntax-Highlighting, Inline- und Split-Diffs, Mermaid-Diagramme, `/btw`-Zwischenfragen und automatische Kontingent-Wiederholung.
- **🧩 Sandboxed JS/TS-Panel-Erweiterungen und SideCars**: rechte Panel-Erweiterungen, schwebende Fenster und lokale oder entfernte Web-Tools als SideCars.
- **🔎 Agentengesteuerte Browser-Vorschauen**: native WebViews unter Windows (WebView2), macOS (WKWebView), Linux (WebKitGTK 4.1 unter X11/XWayland) und Android WebView.
- **🎙️ Spracheingabe und Live-Sprache**: Prompts diktieren, Antworten anhören und direkte Sprachgespräche lokal und remote führen.
- **⌨️ Anpassbar**: Mehr-Fenster-Profile, Befehlspalette, konfigurierbare Tastenkürzel, 17 helle/dunkle Paletten und 11 Sprachen (inkl. RTL).

---

## Erste Schritte

### 🖥️ Desktop- und Mobil-Apps

Lade die neueste stabile Version von der [Download-Seite](https://codenomad.neuralnomadsai.org/de/download.html) oder aus [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) herunter.

| Plattform | Paket | Architekturen | Hinweise |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | Benutzer-Installer, Windows 10+, WebView2-Vorschau |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Entpackt `CodeNomad.app`, WKWebView-Vorschau (pro Profil ab macOS 14+) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64), WebKitGTK 4.1 unter X11/XWayland |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0+; Remote-Client mit In-App-Updates für `codenomad-rs` |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+; unsigniertes Paket zum Sideloading |

### 💻 Eigenständiger Server (`codenomad-rs`)

Starte `codenomad-rs` auf einem beliebigen Host und verbinde dich über Desktop, WebAssembly-Browser oder Android/iOS.

**Ein-Befehl-Installation**:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**Headless Remote Control** (ohne Passwort oder offenen Port):

```bash
codenomad-rs serve --remote-control
```

Alle CLI-Optionen und TLS-Details stehen im [Server-Leitfaden](help/de/server.md).

---

## Voraussetzungen

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: mindestens **2.6.7**.
- **[Git](https://git-scm.com/downloads)**: im `PATH` des Backends für Git-Diffs und Worktrees (ohne Git läuft CodeNomad im reinen Ordnermodus).

---

## Aus dem Quellcode bauen

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

Siehe [BUILD.md](../BUILD.md) und [CONTRIBUTING.md](../CONTRIBUTING.md).

---

## Community

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**Mit ♥ entwickelt von [Neural Nomads](https://neuralnomadsai.org)** · [MIT-Lizenz](../LICENSE) · [Datenschutz](../PRIVACY.md) · [Code-Signing-Richtlinie](../CODE_SIGNING.md)
