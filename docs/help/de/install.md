# CodeNomad installieren

Installieren Sie die Desktop-App mit `codenomad-rs`, nutzen Sie einen [mobilen Client](mobile.md) mit laufendem Host oder starten Sie den [eigenständigen Server](server.md). OpenCode verwaltet Dienst und Verlauf.

## Desktop-Downloads {#desktop-downloads}

1. Öffnen Sie [die Download-Seite](download.md) oder [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases).
2. Wählen Sie das Paket für Ihr Betriebssystem und Ihren Prozessor.
3. Führen Sie das Installationsprogramm aus, entpacken Sie das Archiv oder machen Sie das AppImage ausführbar und starten Sie anschließend CodeNomad.

| Plattform | Paket | Architekturen | Plattformhinweise |
| --- | --- | --- | --- |
| Windows | Installationsprogramm (`CodeNomad-windows-x64-<version>-setup.exe`) | x64 | Windows 10 oder neuer; eingebettete Vorschauen verwenden WebView2. |
| macOS | Archiv (`CodeNomad-macos-<arch>-<version>.app.tar.gz`) | Apple Silicon (`arm64`), Intel (`x64`) | Entpackt `CodeNomad.app`; eingebettete Vorschauen verwenden WKWebView (profilbezogene Speicher ab macOS 14+). |
| Linux | AppImage (`CodeNomad-linux-<arch>-<version>.AppImage`) | x64, arm64 | Gebaut auf Ubuntu 22.04 (`x64`, glibc 2.35+) und Ubuntu 24.04 (`arm64`, glibc 2.39+); erfordert Vulkan-/OpenGL-Treiber sowie WebKitGTK 4.1 für eingebettete Vorschauen. |
| Android | Signierte APK (`CodeNomad-android-arm64-<version>.apk`) | arm64 | Android 8.0 (API 26) oder neuer; Remote-Client zur Verbindung mit einem laufenden CodeNomad-Host (siehe [Mobiler Zugriff](mobile.md#android-app)). |
| iPhone, iPad | Unsignierte App (`CodeNomad-ios-<version>-unsigned.ipa`) | arm64 | iOS 16 oder neuer; Installation mit einem Sideloading-Werkzeug, das sie mit Ihrem Apple-Konto signiert; Remote-Client (siehe [Mobiler Zugriff](mobile.md#ios-app)). |

Desktop-Releases bündeln die native Desktop-App, das native `codenomad-rs`-Backend und das WebAssembly-Browser-Bundle; für deren Betrieb ist keine Installation von Node.js oder npm erforderlich. Git wird nicht mitgeliefert. Native Browser-Automatisierung durch Agenten wird auf dem Desktop unter Windows, macOS und Linux unterstützt; macOS und Linux verwenden WebKit-Vorschauen mit enginespezifischen Grenzen bei Pixeldichte und Eingabe. Unter Linux brauchen eingebettete Vorschauen ein X11-Fenster; native Wayland-Fenster werden nicht unterstützt. Siehe [Browser-Vorschauen](browser-sidecars.md#signins-automation).

Wird ein überprüfter Download beim Start blockiert, lesen Sie die [plattformbezogene Fehlerbehebung](troubleshooting.md#desktop-launch). Führen Sie niemals ein nicht vertrauenswürdiges Archiv aus, nur um eine Warnung zu umgehen.

## Unter Linux installieren {#linux-install}

Ersetzen Sie im Ordner Ihres heruntergeladenen AppImage die tatsächliche Architektur (`x64` oder `arm64`) und Version:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

Falls FUSE nicht verfügbar ist, verwenden Sie den Entpacken-und-Ausführen-Modus des AppImage:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Bei Problemen mit Linux-Grafiktreibern oder FUSE-Startproblemen siehe [Linux-Grafik und FUSE](troubleshooting.md#linux-graphics).

## Anforderungen {#requirements}

| Anforderung | Wo sie verfügbar sein muss | Aktuelle Anforderung |
| --- | --- | --- |
| OpenCode-CLI | Ausgewählter Ausführungshost, gegebenenfalls einschließlich der ausgewählten WSL-Distribution | Mindestens **2.4.2**; **2.6.3** ist das empfohlene/qualifizierte Ziel. Neuere oder angepasste Versionen werden anhand der Schnittstellenverträge geprüft, nicht wegen fehlender Tests ausgeschlossen. |
| Git | Im `PATH` des CodeNomad-Backend-Kontos | Erforderlich für Repository-Identität, Git-Vorgänge und Worktrees. Wird nicht mit CodeNomad mitgeliefert. |
| Arbeitsbereichsordner | Für das Backend zugänglicher Datenträger | Ein ausdrücklich geöffneter physischer Ordner, kein von einem Remote-Browser oder Smartphone angenommener gerätelokaler Ordner. |
| Build-Toolchain *(nur für Quellcode-Builds)* | Build-Host | Rust `1.99.1`, Git sowie das in `.opencode-bun` festgelegte eingebettete Bun von OpenCode für Bundling- und Hilfeskripte; siehe [Aus Quellcode bauen](support.md#build-from-source). Desktop-Releases, eigenständige `codenomad-rs`-Programmdateien und Quellcode-Builds benötigen weder Node.js noch npm. |

Installieren Sie unter Windows [Git for Windows](https://gitforwindows.org/) mit aktiviertem Zugriff über Befehlszeile/Drittsoftware. Eine vom Benutzer beschreibbare benutzerbezogene Installation genügt. Unter macOS/Linux folgen Sie [Gits Plattformanleitung](https://git-scm.com/downloads).

Beenden Sie nach einer Änderung von `PATH` die Desktop-App vollständig und starten Sie sie neu, oder starten Sie das eigenständige Backend unter dem vorgesehenen Konto neu. Ein Browser-Neuladen aktualisiert die Backend-Umgebung nicht. Nur innerhalb von WSL verfügbares Git erfüllt die Git-Anforderung eines Windows-Backends nicht.

Ohne Git können Sie weiterhin einen physischen Ordner öffnen und verzeichnisgebundene Unterhaltungen führen, einschließlich einer Bitte an den Agenten um Installationshilfe. Repository-/Worktree-Vorgänge bleiben nicht verfügbar; der Sitzungszugriff bleibt auf genau diesen Ordner begrenzt. Der Ausführungshost des Agenten kann vom Backend-Host abweichen: Installieren Sie Git für das Backend, nicht nur für die Shell des Agenten.

## OpenCode beim ersten Start auswählen {#first-launch}

1. Wählen Sie bei der Einrichtung eine kompatible vorhandene Programmdatei oder nutzen Sie die angebotene OpenCode-Installation.
2. Prüfen Sie vor dem Öffnen eines Projekts den Laufzeitstatus.
3. Öffnen Sie **Einstellungen → OpenCode**, um Programmdatei, Installation und gemeinsamen Dienst getrennt zu verwalten.

CodeNomad bevorzugt kompatible Programmdateien im `PATH` und unterstützt eine ausdrücklich ausgewählte Programmdatei. Startet `PATH` ein älteres OpenCode, bietet die Einrichtung an, ein mit npm installiertes OpenCode 1.x nach Bestätigung zu ersetzen oder OpenCode 2 für CodeNomad neben einer auf anderem Weg erstellten Installation zu installieren, die sie nie verändert; siehe [OpenCode-Einrichtung](opencode.md#select-cli). Das Installieren/Aktualisieren einer CLI startet einen bereits laufenden gemeinsamen Dienst nicht stillschweigend neu. Die [OpenCode-Einrichtung](opencode.md) erläutert Neustart-/Neuladefolgen, WSL und die Sitzungsumgebung.

## Stattdessen einen Browser verwenden {#browser-install}

Installieren Sie Git und OpenCode auf dem Host und folgen Sie der [Serveranleitung](server.md) für `codenomad-rs` und sein WebAssembly-Paket in `public/`. Verwenden Sie am Host die angezeigte Loopback-HTTP-URL und auf anderen Geräten einen Tunnel- oder direkten HTTPS-Kopplungslink. Lassen Sie den Server während der Nutzung laufen.

Ports, Bindungen und TLS beschreibt der [Direktzugriff](remote-access.md). Zum Koppeln eines Geräts ohne eingehende Ports verwenden Sie die [Fernsteuerung](remote-control.md). Entwicklungs- und Paketierungsbefehle finden Sie unter [Quellcode-Builds](support.md#build-from-source).

## Upgrade von CodeNomad 1.x {#upgrade-v1}

CodeNomad 2.0 übernimmt vorhandene Desktop-Tabs und Einstellungen ohne Nutzerdaten zu löschen, migriert Missionen automatisch auf v3 und aktualisiert die gebündelten OpenCode-Plugins beim Verbinden. Unter Windows ersetzt der 2.0-Installer eine bestehende 1.x-Installation samt Verknüpfungen; entfernen Sie ein portables 1.x-Archiv manuell, sobald 2.0 läuft.
