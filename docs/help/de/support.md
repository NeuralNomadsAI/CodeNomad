# Fehlerberichte und Quellcode-Builds

Verwenden Sie das Repository für Fehlerberichte, aktuelle Releases und Beiträge. Die [Fehlerbehebung](troubleshooting.md) beschreibt sichere Wiederherstellung vor einer Meldung.

## Fehler melden {#report-a-bug}

1. Öffnen Sie **Einstellungen → Info → Diagnose**.
2. Wählen Sie **Fehler melden**, um das GitHub-Issue-Formular zu öffnen.
3. Prüfen Sie vorausgefüllte Versions-/Clientinformationen. Ergänzen Sie eine minimale Reproduktion, erwartetes Verhalten und tatsächliches Ergebnis und senden Sie dann über GitHub ab.

Die Aktion füllt die Versionen von CodeNomad und OpenCode (einschließlich des laufenden OpenCode-Dienstes, wenn er von der installierten Version abweicht), Ihr Betriebssystem, den Clienttyp (in einem Webbrowser mit dessen User-Agent) und das Betriebssystem des Servers vorab aus. Listeneradressen, Arbeitsbereichspfade, Zugangsdaten und Unterhaltungstext werden nicht vorausgefüllt. Formularöffnen ist noch keine Meldung.

Benötigen Sie mehr Diagnosen, erzeugen **In Zwischenablage kopieren** oder **.txt herunterladen** einen separaten Bericht. Dieser ausführlichere Bericht kann lokale Pfade und Netzwerkadressen enthalten: Prüfen und schwärzen Sie ihn vor dem Anhängen. Screenshots oder Log-Auszüge können weiterhin Geheimnisse enthalten, selbst wenn der automatische Diagnosebericht Authentifizierungsgeheimnisse ausschließt.

## Community und Releases {#community}

| Ressource | Verwendung |
| --- | --- |
| [CodeNomad-Repository](https://github.com/NeuralNomadsAI/CodeNomad) | Quelltext, Projektaktivität und Dokumentation. |
| [Issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Vor reproduzierbarer Fehlermeldung oder Funktionswunsch vorhandene Meldungen durchsuchen. |
| [Pull Requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Vorgeschlagene Änderungen prüfen oder Beitrag koordinieren. |
| [Download-Seite](download.md) | Die neuesten stabilen Desktop-Builds für Ihre Plattform. |
| [Neuestes Release](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Stabile Download-Artefakte. |
| [Alle Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Veröffentlichte Vorschauen und Release-Hinweise. |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | Projektorganisation. |
| [MIT-Lizenz](../../../LICENSE) | Lizenzbedingungen. |

Bei Problemen mit nativer OpenCode-Konfiguration statt CodeNomad-Steuerung beachten Sie [OpenCodes Dokumentation](https://opencode.ai/v2/docs/) und [Upstream-Releases](https://github.com/anomalyco/opencode/releases).

## Aus Quellcode bauen {#build-from-source}

Verwenden Sie Rust `1.99.1` (`rustup`), Git, eine kompatible OpenCode-CLI sowie die in `.node-version` festgelegte Node.js-Version (für Paketierungs- und Hilfe-Skripte). Installieren Sie auf x86_64-Desktop-Hosts und Linux `nasm` für die AVIF-Assemblierung; Linux benötigt zudem Entwicklungsheader für Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 und `pkg-config`. Führen Sie die Befehle aus einem Entwicklungs-Checkout aus:

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

Für das WebAssembly-Browser-Bundle fügen Sie das Ziel `wasm32-unknown-unknown` hinzu (`rustup target add --toolchain 1.99.1 wasm32-unknown-unknown`), installieren die in `Cargo.lock` festgelegte Version von `wasm-bindgen-cli`, bauen mit `--profile wasm-dist` und paketieren mit `node scripts/rune/bundle-web.mjs`. Für Android fügen Sie `aarch64-linux-android` hinzu, richten Android SDK/NDK ein, bauen das `android`-Bibliotheksbeispiel mit `--features android` und erstellen die APK mit `node scripts/rune/bundle-android.mjs`.

Native Paketierung benötigt passende Zielwerkzeuge; bevorzugen Sie Builds auf dem Ziel-OS.

### Bauen und validieren {#build-and-validate}

| Befehl vom Repository-Stamm aus | Zweck |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | Desktop-Client (`codenomad-rune`) bauen. |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | Eigenständigen Rust-Server (`codenomad-rs`) bauen. |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | WebAssembly-Client für Browser- und Mobilzugriff bauen. |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Android-arm64-Bibliothek bauen (paketiert mit `scripts/rune/bundle-android.mjs`). |
| `cargo test --locked --workspace` | Tests für Rust-Client und gemeinsame Crates ausführen. |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Tests des Rust-Servers ausführen. |
| `cargo fmt --all -- --check` | Formatierung des Rust-Workspace prüfen (`--manifest-path packages/server-rs/Cargo.toml` für den Server). |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Clippy-Prüfungen auf Korrektheit und verdächtigen Code ausführen. |
| `cargo run --locked -p rune-style-policy` | Einhaltung von Theme-Tokens und Stilrichtlinien prüfen. |
| `npm run test:help` | Alle öffentlichen Hilfesprachen und Links validieren. |
| `npm run build:help` | Eigenständige öffentliche Hilfe nach `dist/help` bauen. |

Der Hilfe-Build benötigt keinen laufenden CodeNomad- oder OpenCode-Dienst. Paketierungsdetails siehe [BUILD.md](../../../BUILD.md), gezielte Validierung und PR-Konventionen [CONTRIBUTING.md](../../../CONTRIBUTING.md).

## Paketübersicht und Beiträge {#contribute}

| Paket / Crate | Zuständigkeit |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | Nativer Desktop-, WebAssembly- und Android-Client-Arbeitsbereich, Bedienelemente und Plattformadapter. |
| `packages/server-rs` (`codenomad-rs`) | Rust-Server: Arbeitsbereichs-/API-/Git-Steuerung, OpenCode-Verbindung, Authentifizierung, Fernsteuerung, Ereignisse und Sprache. |
| `crates/rune-theme-codenomad` | Theme-Tokens, gemeinsame UI-Komponenten, Markdown-/Mathematik-Darstellung und Sprachkataloge in zehn Sprachen. |
| `crates/codenomad-*` | Client-Protokoll (`codenomad-client`), PsychoScript-Panel-Skript-Laufzeit (`codenomad-panel-script`), Desktop-WebViews, Host-Prozess, Updater, Installer und Benachrichtigungen. |
| `crates/rune-style-policy` | Build-Zeit-Prüfung für Theme-Tokens und Stilrichtlinien. |

1. Besprechen Sie den Umfang im passenden Issue vor sich überschneidender Implementierung.
2. Erstellen Sie einen Branch von `dev` und halten Sie die Änderung fokussiert.
3. Führen Sie Prüfungen des betroffenen Bereichs aus, aktualisieren Sie die Benutzerhilfe zusammen mit dem Verhalten und richten Sie den PR an `dev`.

Quellen öffentlicher Hilfe liegen in `docs/help/<locale>/`. Bewahren Sie explizite ID, Ebene und Reihenfolge jeder englischen Überschrift über Übersetzungen hinweg; übersetzte Überschriften dürfen Deep Links nicht brechen. Der [Hilfe-Wartungsvertrag](../../../dev-docs/USER_HELP.md) beschreibt strenge Vollständigkeitsprüfungen und die statische Veröffentlichungspipeline.
