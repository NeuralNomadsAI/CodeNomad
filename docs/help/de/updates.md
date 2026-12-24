# Updates

## Release-Kanal wählen {#feed}

1. Öffnen Sie **Einstellungen → Info → Updates**.
2. Setzen Sie **Update-Kanal** auf **Stabile Releases**, **Vorschau- und stabile Releases** oder **Alpha-Releases (Rune)**.
3. Wählen Sie **Aktualisieren**, um nach Updates zu suchen, und prüfen Sie das angebotene Release, bevor Sie eine Installation annehmen.

Der Kanal ändert nur die angebotenen Releases. Desktop-Datenprofile, Entwürfe, Fenster, OpenCode-Sitzungen und Dienstkonfiguration bleiben unverändert. Ohne explizite Auswahl verwenden `-alpha`-Builds standardmäßig Alpha, `-dev`-Builds Vorschauen und andere Builds stabile Releases.

Der stabile Kanal wählt das neueste finale Release mit `latest-rune.json` und lehnt kleinere semantische Versionen ab. Vorschau und Alpha verwenden nach Möglichkeit den Veröffentlichungszeitpunkt: Auch eine spätere Veröffentlichung mit niedrigerer Versionsnummer kann angeboten werden. Lesen Sie die Versionshinweise und sichern Sie Entwürfe vor dem Neustart.

## Desktop- oder Android-Installation aktualisieren {#desktop-update}

1. Verwenden Sie auf dem Desktop **Hilfe → Nach Updates suchen…**, die Update-Benachrichtigung oder **Einstellungen → Info → Updates**. Öffnen Sie unter Android **Einstellungen → Info → Updates** oder folgen Sie der Update-Benachrichtigung in der App.
2. Prüfen Sie bei einer geeigneten Desktop-Installation das überprüfte Angebot und wählen Sie ausdrücklich **Installieren und neu starten**.
3. Wählen Sie unter Android **Installieren und neu starten**. Erlauben Sie CodeNomad beim ersten Mal auf der von Android geöffneten Einstellungsseite, Apps zu installieren. Ab Android 12 werden Updates danach in der Regel ohne Bestätigung installiert; die App wird geschlossen und Sie öffnen sie erneut.
4. Sichern Sie vor Installation/Neustart wichtige Arbeit in jedem Fenster und prüfen Sie nach erneutem Start **Einstellungen → Info**.

| Installation | In-App-Update-Verhalten |
| --- | --- |
| Windows x64 (`CodeNomad-windows-x64-<version>-setup.exe`) | Prüft die Installersignatur und, falls angegeben, SHA-256, dann ersetzt das vorbereitete Setup die App und startet sie neu. |
| macOS Apple Silicon / Intel (`.app`-Bundle) | Lädt das signierte `.app.tar.gz`-Paket herunter, prüft es, tauscht das beschreibbare `.app`-Bundle atomar aus und startet neu. |
| Linux x64 / arm64 AppImage | Erfordert einen eingebetteten Updater-Schlüssel und eine reguläre Datei unter `$APPIMAGE` in einem beschreibbaren übergeordneten Verzeichnis. Weder die Datei noch das Verzeichnis dürfen symbolische Links sein. Der Updater lädt die signierte `.AppImage` herunter, prüft sie, ersetzt die Datei atomar und startet die App neu. |
| Android `arm64` APK | Prüft `latest-rune.json` und dessen Ed25519-Minisign-Signatur (`latest-rune.json.sig`) und bietet anschließend **Installieren und neu starten** an: Die App lädt die APK herunter, prüft Signatur und SHA-256 und installiert sie über sich selbst. |
| Manueller Download | Verwenden Sie unter Android **APK herunterladen**, falls angeboten. Auf dem Desktop und im Browser öffnet **Update herunterladen** die Release-Seite. |

Unter **Einstellungen → Info → Updates** zeigen geeignete Desktop-Installationen und Android **Installieren und neu starten** an, sobald ein geprüftes Release verfügbar ist. **Hilfe → Nach Updates suchen…** startet die Desktop-Prüfung und meldet verfügbare Updates.

Die In-App-Installation prüft die Paketsignatur und, falls enthalten, SHA-256. Stabile Versionen und Android verlangen außerdem die Prüfung der separaten Signatur von `latest-rune.json` und eine SHA-256-Prüfsumme für das Paket. Ein Desktop-Build ohne Update-Schlüssel kann **Update herunterladen** anbieten und damit die Release-Seite ohne Manifestprüfung öffnen.

Die Desktop-Installation speichert den Fensterzustand, schließt alle Fenster des Profils und stoppt den lokalen `codenomad-rs` vor dem Ersetzen und Neustarten der App. Der gemeinsame OpenCode-Dienst läuft weiter, während CodeNomad-Funktionen auf den Neustart warten.

## Von CodeNomad 2.0.x aktualisieren {#from-2-0}

CodeNomad 2.1 braucht kein Plugin in OpenCode. Es entfernt einmalig das Plugin, das frühere Versionen installiert haben, und verschiebt Ihre Missionen auf den CodeNomad-Server.

Beenden Sie jedes noch laufende CodeNomad 2.0.x, auch Server: Bis dahin werden die Missionen nicht verschoben und das Plugin bleibt. Wenn Sie zu 2.0.x zurückkehren, zeigt es die Missionen so, wie sie beim Update waren, und pausiert: Setzen Sie die gewünschten fort. Was sie in 2.1 getan haben, wird nicht zurückübertragen. Siehe [Missionen](missions.md#lifetime).

## Eigenständigen Server aktualisieren {#standalone-update}

1. Ermitteln Sie, wie Sie `codenomad-rs` betreiben (Release-Programmdatei oder Quellcode-Build), und sichern Sie Arbeit, die von diesem Backend abhängt.
2. Stoppen Sie den laufenden `codenomad-rs`-Prozess über seine normale Prozess- oder Dienststeuerung.
3. Ersetzen Sie die Programmdatei `codenomad-rs` und das Nachbarverzeichnis `public/` aus demselben Serverarchiv. Siehe [Aus den Quellen bauen](support.md#build-from-source) für einen lokalen Build.
4. Starten Sie `codenomad-rs` mit demselben `--config`-Pfad sowie denselben Authentifizierungs- und TLS-Flags neu; siehe [Eigenständiger Server](server.md).

Bei einer unterstützten eigenständigen Installation ersetzt `codenomad-rs --upgrade` Programmdatei und Weboberfläche. Vorrang hat das Feed-Argument, dann `CODENOMAD_UPDATE_FEED`, dann die Vorgabe anhand der installierten Version. **Update-Kanal** in den Einstellungen steuert die in der App angebotenen Versionen. Siehe [Eigenständiger Server](server.md).

## OpenCode-Wartung getrennt halten {#opencode-separate}

CodeNomad-Updates, OpenCode-CLI-Updates, Neustarts des gemeinsamen Dienstes und das Neuladen der nativen Konfiguration sind getrennte Vorgänge. Das Neuladen wirkt sich auf geladene Locations und Anfragen aus.

Desktop-Builds enthalten `CodeNomad`, das native `codenomad-rs`-Backend und das WebAssembly-UI-Bundle; eine gebündelte Node.js- oder npm-Laufzeit wird weder mitgeliefert noch benötigt. Systemwerkzeuge, die Plattform-WebView (WebView2, WKWebView oder WebKitGTK) und der OpenCode-Dienst werden unabhängig verwaltet.

Verwenden Sie **Einstellungen → OpenCode** für Laufzeitauswahl, Installation/Update und explizite Dienststeuerung. Prüfen Sie vor Neustart/Neuladen die [OpenCode-Einrichtung](opencode.md), besonders bei geteiltem Daemon mit anderen Fenstern/Nutzern oder Missionen. Wiederholen Sie niemals einen ungewissen Prompt/eine Änderung allein wegen abgeschlossenem Update/Wiederverbinden.
