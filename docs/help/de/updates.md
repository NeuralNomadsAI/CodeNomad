# Updates

## Release-Kanal wählen {#feed}

1. Öffnen Sie **Einstellungen → Info → Updates**.
2. Setzen Sie **Update-Kanal** auf **Stabile Releases**, **Vorschau- und stabile Releases** oder **Alpha-Releases (Rune)**.
3. Wählen Sie **Aktualisieren**, um nach Updates zu suchen, und prüfen Sie das angebotene Release, bevor Sie eine Installation annehmen.

Der Kanal ändert nur die angebotenen Releases. Desktop-Datenprofile, Entwürfe, Fenster, OpenCode-Sitzungen und Dienstkonfiguration bleiben unverändert. Ohne explizite Auswahl verwenden `-alpha`-Builds standardmäßig Alpha, `-dev`-Builds Vorschauen und andere Builds stabile Releases.

Stabil wählt das neueste endgültige Release mit `latest-rune.json`. Vorschau- und Alpha-Kanäle folgen der Veröffentlichungsreihenfolge, da Vorab-Builds eine Basisversionsnummer teilen können; Downgrades werden abgelehnt. Vorabpakete dienen zum Testen; lesen Sie die Release-Hinweise und schützen Sie wichtige Entwürfe vor einem Neustart.

## Desktop- oder Android-Installation aktualisieren {#desktop-update}

1. Verwenden Sie auf dem Desktop **Hilfe → Nach Updates suchen…**, die Update-Benachrichtigung oder **Einstellungen → Info → Updates**. Öffnen Sie unter Android **Einstellungen → Info → Updates** oder folgen Sie der Update-Benachrichtigung in der App.
2. Prüfen Sie bei einer geeigneten Desktop-Installation das überprüfte Angebot und wählen Sie ausdrücklich **Installieren und neu starten**.
3. Wählen Sie unter Android **Installieren und neu starten**. Erlauben Sie CodeNomad beim ersten Mal auf der von Android geöffneten Einstellungsseite, Apps zu installieren. Ab Android 12 werden Updates danach in der Regel ohne Bestätigung installiert; die App wird geschlossen und Sie öffnen sie erneut.
4. Sichern Sie vor Installation/Neustart wichtige Arbeit in jedem Fenster und prüfen Sie nach erneutem Start **Einstellungen → Info**.

| Installation | In-App-Update-Verhalten |
| --- | --- |
| Windows x64 (`CodeNomad-Rune-windows-x64-<version>-setup.exe`) | Lädt das Release-Installationsprogramm herunter, prüft SHA-256 und seine Ed25519-Minisign-Signatur und führt das bereitgestellte Setup im stillen Modus (`--silent --launch`) aus, um die App zu ersetzen und neu zu starten. |
| macOS Apple Silicon / Intel (`.app`-Bundle) | Lädt das signierte `.app.tar.gz`-Paket herunter, prüft es, tauscht das beschreibbare `.app`-Bundle atomar aus und startet neu. |
| Linux x64 / arm64 AppImage | Erfordert eine beschreibbare `$APPIMAGE`-Datei und einen eingebetteten Updater-Schlüssel; lädt das signierte `.AppImage` herunter, prüft es, tauscht es atomar aus und startet neu. |
| Android `arm64` APK | Prüft `latest-rune.json` und dessen Ed25519-Minisign-Signatur (`latest-rune.json.sig`) und bietet anschließend **Installieren und neu starten** an: Die App lädt die APK herunter, prüft Signatur und SHA-256 und installiert sie über sich selbst. |
| Nicht installierte Programmdatei, schreibgeschützter Speicherort, unsignierter/schlüsselloser Build oder Browser | Zeigt **Update herunterladen** (öffnet die Release-Seite) statt einer In-App-Installation. |

Unter **Einstellungen → Info → Updates** zeigen geeignete Desktop-Installationen und Android **Installieren und neu starten**, wenn ein überprüftes Release verfügbar ist, und Browser oder nicht geeignete Builds zeigen **Update herunterladen**. **Hilfe → Nach Updates suchen…** führt die native Update-Prüfung aus und benachrichtigt Sie, sobald ein Update bereitsteht.

Jedes Desktop- und Android-Update prüft `latest-rune.json` sowie Ed25519-Minisign-Signaturen (und die SHA-256-Prüfsumme der Nutzdaten, sofern angegeben) vor der Installation oder dem Herunterladen. Updater-Signaturen unterscheiden sich von OS-Code-Signatur- oder Notarisierungszusicherungen.

Die Desktop-Installation sichert den Fensterzustand, schließt alle Fenster des Profils und stoppt das zugehörige lokale `codenomad-rs`-Backend vor dem Ersetzen und Neustarten der App. Der unabhängig verwaltete OpenCode-Daemon wird nicht gestoppt. CodeNomad zu schließen unterbricht dennoch Backend-abhängige Funktionen bis zur Rückkehr; schließen Sie aus einer weiterlaufenden OpenCode-Sitzung nicht auf ununterbrochene UI-Dienste.

## Eigenständigen Server aktualisieren {#standalone-update}

1. Ermitteln Sie, wie Sie `codenomad-rs` betreiben (Release-Programmdatei oder Quellcode-Build), und sichern Sie Arbeit, die von diesem Backend abhängt.
2. Stoppen Sie den laufenden `codenomad-rs`-Prozess über seine normale Prozess- oder Dienststeuerung.
3. Ersetzen Sie die `codenomad-rs`-Programmdatei und ihr zugehöriges `public/`-WebAssembly-UI-Bundle (oder bauen Sie beides aus dem Quellcode neu; siehe [Aus Quellcode bauen](support.md#build-from-source)).
4. Starten Sie `codenomad-rs` mit demselben `--config`-Pfad sowie denselben Authentifizierungs- und TLS-Flags neu; siehe [Eigenständiger Server](server.md).

Bei einer unterstützten eigenständigen Installation ersetzt `codenomad-rs --upgrade` Programmdatei, Weboberfläche und mitgelieferte Plugins. Siehe [Eigenständiger Server](server.md).

## OpenCode-Wartung getrennt halten {#opencode-separate}

CodeNomad zu aktualisieren aktualisiert nicht die ausgewählte OpenCode-CLI. Diese CLI zu aktualisieren startet nicht den laufenden gemeinsamen Daemon neu. Native Konfiguration neu zu laden ist ein weiterer expliziter Vorgang mit eigenen Auswirkungen auf geladene Locations und Anfragen.

Desktop-Builds enthalten `codenomad-rune`, das native `codenomad-rs`-Backend und das WebAssembly-UI-Bundle; eine gebündelte Node.js- oder npm-Laufzeit wird weder mitgeliefert noch benötigt. Systemwerkzeuge, die Plattform-WebView (WebView2, WKWebView oder WebKitGTK) und der OpenCode-Dienst werden unabhängig verwaltet.

Verwenden Sie **Einstellungen → OpenCode** für Laufzeitauswahl, Installation/Update und explizite Dienststeuerung. Prüfen Sie vor Neustart/Neuladen die [OpenCode-Einrichtung](opencode.md), besonders bei geteiltem Daemon mit anderen Fenstern/Nutzern oder Missionen. Wiederholen Sie niemals einen ungewissen Prompt/eine Änderung allein wegen abgeschlossenem Update/Wiederverbinden.
