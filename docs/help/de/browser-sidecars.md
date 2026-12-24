# Browser-Vorschauen und SideCars

Iframe-Vorschauen und SideCars verweigern Verbindungen zu den eigenen Listener-Adressen und Ports von CodeNomad, auch über DNS-Aliase. Verwenden Sie den separaten Server-Port Ihrer Anwendung.

## Sitzungsbrowser öffnen {#session-browser}

1. Wählen Sie in der Symbolleiste einer Unterhaltung **Web-Vorschau öffnen**.
2. Geben Sie in der Vorschau-Symbolleiste unter **Vorschau-URL** eine `http://`- oder `https://`-Adresse ohne Zugangsdaten ein. Wählen Sie **Los** oder drücken Sie Enter. Verwenden Sie in der Symbolleiste **Zurück**, **Vorwärts** und **Aktualisieren**.
3. Wählen Sie **Vorschau schließen**, um zur Unterhaltung zurückzukehren. Öffnen Sie die Vorschau im selben Tab und in derselben Unterhaltung erneut, um die gespeicherte URL zu laden.

Service Worker bleiben in entfernten Vorschauen deaktiviert.

Ein Klick auf einen `localhost`- oder `127.0.0.1`-Link in einer Unterhaltung öffnet ihn im Systembrowser. Dort verweist die Adresse auf Ihr Gerät. Für eine Vorschau auf dem Projektserver wählen Sie **Web-Vorschau öffnen** und geben die URL dort ein.

Speichern Sie Ihre Arbeit einschließlich noch nicht abgesendeter Formulareingaben, bevor Sie die Vorschau schließen oder **Hier öffnen** wählen. Beim Übertragen einer schwebenden Vorschau, beim Serverwechsel oder beim erneuten Verbinden einer Remote-Vorschau kann die Seite neu geladen werden.

Wählen Sie auf dem Desktop in der Vorschau-Symbolleiste **Schwebendes Fenster**, um die Sitzungsvorschau in ein schwebendes Fenster auszulagern, während der Chat im Hauptfenster sichtbar bleibt. Wählen Sie **In Unterhaltung andocken** oder den Vorschau-Umschalter in der Kopfzeile der Unterhaltung, um sie wieder anzudocken; das Schließen des schwebenden Fensters schließt die Vorschau. Agenten können die Vorschau auch bei minimiertem Fenster verwenden. **Kommentarmodus** und die Auswahl **Viewport-Größe** bleiben im angedockten Zustand verfügbar. Beim Abdocken und Andocken bleiben die Seite, ungesendete Formulareingaben, ausgewählte Dateien und der Browser-Tab des Agenten erhalten.

Ist die Wiederherstellung beim Start aktiviert, kann ein Tab mit zuvor geöffneter Vorschau die Seite beim Aktivieren neu laden, sobald die Unterhaltung wieder verbunden ist. CodeNomad speichert die Position im Verlauf und bis zu 64 URLs pro Sitzung. Alle Sitzungen eines Fensters teilen sich den Speicherplatz. Speichere Formulareingaben vor dem Schließen, da die Seite neu geladen wird.

Remote-Vorschauen nutzen den Projektserver und zeigen die Anwendungs-URL. Wenn Sie die Vorschau oder den Tab schließen, die Verbindung trennen oder die App beenden, gehen ungespeicherte Eingaben auf der Seite verloren. Halten Sie interne Ladeadressen privat.

Beim Schließen der Vorschau bleiben Adresse und Verlauf für diese Sitzung auf diesem Server erhalten. Schließen Sie den Tab bei geöffneter Vorschau, werden beide gelöscht, sofern die Vorschau nicht auch in einem anderen Tab ausgewählt ist. Ist einer gespeicherten Adresse kein Server zugeordnet, geben Sie sie auf dem gewünschten Server erneut ein.

**Web-Vorschau öffnen** bleibt bei einer aktiven Unterhaltung sichtbar. Der Zugriff auf entfernte Vorschauen richtet sich nach der Richtlinie des Hosts.

Auf dem Desktop verhalten sich Remote-Vorschauen wie lokale: Kontextmenüs, Zwischenablage, Link-Ziehen und Downloads funktionieren, unter Windows und Linux auch Drucken und Seitendialoge. Eine interne Ladeadresse, die aus einem Link kopiert oder mit einer Seite gedruckt wird, öffnet sich nur auf diesem Computer, solange die Vorschau geöffnet ist. Kamera, Mikrofon, Standort und Benachrichtigungen bleiben verweigert. Speichern Sie die Arbeit der Seite vor dem Schließen.

Für die Fernsteuerung ist **Web-Vorschauen** unter **Einstellungen → Remote-Zugriff → Fernsteuerung** auf dem Host standardmäßig aktiv. Ausschalten sperrt den Zugriff und beendet laufende Vorschauen und ihre WebSockets. Die Schaltfläche **Web-Vorschau öffnen** bleibt sichtbar. Die Abmeldung in einem gekoppelten Browser löscht sein Geräte-Cookie und entzieht dem Gerät den Vorschauzugriff. Über [**Widerrufen** auf dem Host](remote-control.md#paired-devices) können Sie auch den Gerätezugriff beenden.

## Geteilte Anmeldungen und Automatisierungsgrenzen {#signins-automation}

Der automatisierte Desktop-Neustart (`codenomad.act`, `restart`) startet das geprüfte Profil mit derselben Konfiguration und demselben Build neu. Wird das ursprüngliche Fenster wiederhergestellt, wird es erneut geprüft; andernfalls meldet die Automatisierung das fehlende Fenster und prüft kein anderes. Eine erfolgreiche Prüfung während der Wiederverbindung hat Vorrang.

Wird der Neustart abgebrochen, listen Sie die offenen Fenster mit `codenomad.inspect` und `targets: true` auf und prüfen Sie das gewünschte Fenster anhand seines `target`.

Native Vorschauen teilen Cookies, Anmeldungen und Websitespeicher über Projekte/Sitzungen innerhalb derselben Desktop-Engine und desselben Profil-/Konfigurationsbereichs, getrennt vom vertrauenswürdigen CodeNomad-Renderer. Abmelden von einer Website in einer Vorschau betrifft andere Vorschauen desselben Speichers. Dokumente, Formulare, Sitzungsspeicher, Navigationsverläufe und Automatisierungszuordnungen gehören jeweils zur Sitzung.

Jedes Desktop-Fenster kann pro Sitzung höchstens eine native Vorschau haben. Zeigt ein doppelter Tab **Vorschau in einer anderen Registerkarte geöffnet**, wählen Sie **Zur Registerkarte**, um die Vorschau zu finden, oder **Hier öffnen**, um sie hierher zu verschieben. Auf demselben Server bleibt die Seite in einer direkten, angedockten Vorschau aktiv. Eine schwebende Vorschau öffnet sich angedockt an der gespeicherten Adresse. Schließen Sie den Tab mit der Vorschau, endet die laufende Seite und ein anderer Tab kann die Vorschau öffnen.

Gibt es in mehreren Fenstern eine Vorschau für dieselbe Sitzung, bevorzugt die Automatisierung zuerst eine verfügbare Seite, dann eine aktive Vorschau und schließlich das zuletzt von ihr verwendete Fenster.

Solange das Projekt in der Desktop-App verbunden ist, können Agenten die Vorschau ihrer Sitzung mit den Browser-Werkzeugen von OpenCode (ab 2.6.7) öffnen, darin navigieren und Snapshots erstellen. Beim Wechsel des Projekts oder der Unterhaltung bleibt dieselbe Seite geöffnet. Unter Windows sind Eingaben und PNG-Aufnahmen auch im Hintergrund möglich. Falls WebView2 bei ausgeblendeter Vorschau einen Vorgang ablehnt, blenden Sie die Vorschau ein und prüfen Sie die Seite, bevor Sie es erneut versuchen. In einer lokalen Vorschau bezeichnet `localhost` diesen Computer, auch wenn OpenCode in WSL läuft. Die Vorschau eines gespeicherten entfernten Projekts läuft über dessen Server; dort meint `localhost` den entfernten Server.

Vor einer Aktion oder Aufnahme erstellt der Agent einen Snapshot der Vorschau. Ändert sich die Vorschau, bricht der Befehl ab, statt eine andere Vorschau zu verwenden.

Unter Windows kann ein Agent mit `browser.files.upload` Dateien an ein Formular in der eingebetteten Vorschau anhängen, ohne einen Dateiauswahldialog zu öffnen. Das Werkzeug akzeptiert bis zu acht Dateien vom Rechner, auf dem OpenCode läuft (insgesamt 5 MiB), und benötigt Leseberechtigung dafür.

| Client | Vorschauimplementierung | Agenten-Browser-Automatisierung | Mobilvorlagen |
| --- | --- | --- | --- |
| Windows-Desktop | Eingebettete WebView2-Vorschau; Downloads, Dialoge und Drucken | Öffnen, Navigieren, Snapshots, native Eingabe, PNG-Aufnahmen und Upload über Dateifelder. JavaScript (`browser.evaluate`) ist in direkten Vorschauen verfügbar. | Android-/Chromium-Identität, Touch- und Pixeldichte-Emulation |
| macOS- und Linux-Desktop | Eingebettete WKWebView- (macOS) oder WebKitGTK-Vorschau (Linux, X11-Fenster erforderlich); Downloads; Dialoge und Drucken unter Linux | Öffnen, Navigieren, Snapshots und Auswahl per Skript. Native Maus- und Tastatureingaben, PNG-Aufnahmen, Datei-Uploads und JavaScript-Auswertung sind nicht verfügbar. | Mobile WebKit-Identität und CSS-Viewport; native Dichte-/Eingabegrenzen |
| Android-App | Eingebettete Android-WebView-Vorschau | Kein lokales Desktop-Vorschauziel | Passt sich dem verfügbaren Vorschaubereich an |
| Webbrowser / Remote-Ansicht | Iframe-Fallback | Kein lokales Desktop-Vorschauziel | Nur Abmessungen |

Aktivieren Sie den **Kommentarmodus** in der Vorschau-Symbolleiste (verfügbar in Desktop- und Web-Vorschauen), wählen Sie ein Element auf der Seite, geben Sie Ihre Notiz ein und wählen Sie **Kommentar hinzufügen**, um sie in den Gesprächsentwurf einzufügen. Bei Websites, die eine Iframe-Einbettung in einer Browseransicht blockieren, öffnen Sie sie in einem externen Browser.

Auf dem Desktop öffnen sich neue Tabs in derselben Vorschau. **Zurück** führt zur vorherigen Seite. In der direkten Webvorschau öffnen sich Popups wie Anmeldefenster sowie weitere von einem Agenten geöffnete URLs in separaten schwebenden Unterfenstern (bis zu acht pro Sitzung) mit eigener Browser-Tab-Kennung, sodass die Formulareingaben auf der ursprünglichen Seite erhalten bleiben. Das Schließen der Hauptvorschau schließt auch ihre Unterfenster. Entfernte Vorschauen und SideCars bleiben in einer einzigen Ansicht. Unter Windows erfordern von einer Website ausgelöste Popups und neue Tabs eine Benutzergeste.

Eingegebene/wiederhergestellte Adressen erlauben HTTP(S) ohne Zugangsdaten; Websites können auch leere und gleichursprüngliche Blob-Dokumente öffnen. Datei- und App-Schemata bleiben gesperrt. In der Desktop-Vorschau landen Downloads im Download-Ordner, lassen vorhandene Dateien unverändert und werden manuell geöffnet. Unter Android blockieren entfernte Vorschauen Downloads; eine uneingeschränkte Vorschau übergibt zulässige Download-URLs an das System. Kamera, Mikrofon, Standort und Benachrichtigungen werden verweigert; klassifizierte Berechtigungen benötigen Zustimmung, unbekannte Anfragen zeigen einen Fehler. Unter Windows und Linux unterstützen Vorschauen `alert`-, `confirm`- und `prompt`-Dialoge der Seite sowie das Drucken.

Speichern Sie die Arbeit auf der Seite, bevor Sie das zugehörige CodeNomad-Fenster schließen oder neu laden.

## Eine von sechs Ansichtsgrößenvorlagen wählen {#templates}

1. Öffnen Sie die kompakte Schaltfläche **Viewport-Größe** in der Vorschau-Symbolleiste (dargestellt als aktuelles Gerätesymbol mit Pfeil).
2. Wählen Sie eine Vorlage mit dem Zeiger oder mit Pfeiltasten und Enter (`Escape` schließt die Liste und setzt den Fokus zurück). Verwenden Sie für die gewünschte Ausrichtung die Hoch- oder Querformat-Vorlage.
3. Rechnen Sie bei Desktop-Vorschauen mit einem Neuladen beim Aktivieren, Ändern oder Verlassen der mobilen Emulation.

- **Responsiver Viewport** nutzt den verfügbaren Vorschaubereich.
- **Desktop-Viewport (1440 x 900)**
- **Tablet-Viewport (768 x 1024)**
- **Tablet-Querformat (1024 x 768)**
- **Mobile-Viewport (390 x 844)**
- **Mobile-Querformat (844 x 390)**

Unter Windows setzen Mobilvorgaben in der Vorschau Android-/Chromium-Identität, Ausrichtung, Touch und DPR 2,75. Unter macOS und Linux verwenden sie eine mobile WebKit-Identität und passen den CSS-Viewport unabhängig vom App-Zoom an; native Grenzen für Pixeldichte und Eingabe gelten. Auf allen drei Plattformen lädt die Seite beim Aktivieren, Wechseln und Verlassen der mobilen Emulation neu. Im Browser-Iframe ändern sich nur die Maße. Die Profile dienen als Layoutreferenz. Telefontastaturen, Systemleisten und Texteinstellungen mobiler Betriebssysteme bleiben außen vor. Speichern Sie Ihre Arbeit auf der Seite, bevor Sie die Vorgabe wechseln.

## SideCar registrieren {#register-sidecar}

1. Starten Sie das Webwerkzeug separat auf dem CodeNomad-Backend-Host, lauschend auf `127.0.0.1:<port>`.
2. Öffnen Sie **Einstellungen → SideCars**. Geben Sie **Name** und **Port** ein; prüfen Sie den abgeleiteten **Basispfad** (`/sidecars/<id>`).
3. Setzen Sie **Protokoll** passend zum Upstream-Dienst und wählen Sie **Präfix-Modus**.
4. Wählen Sie **SideCar hinzufügen** und dann beim laufenden Dienst **Vorschau öffnen**. [Projekt-Tabs](projects.md#open-project).

SideCars erscheinen unter **Zuletzt verwendete Tabs** auf dem Gerät, auf dem sie geöffnet wurden, auch wenn sie auf einem gespeicherten Server laufen.

| Auswahl | Exakte Wirkung |
| --- | --- |
| HTTPS (Formularstandard) | CodeNomad verbindet sich zum Upstream als `https://127.0.0.1:<port>`. |
| HTTP | CodeNomad verbindet sich mit dem Dienst unter `http://127.0.0.1:<port>`. Die öffentliche CodeNomad-Verbindung behält ihre eigene TLS-Einstellung. |
| Präfix entfernen (Standard) | `/sidecars/<id>/path` wird als `/path` an den Upstream weitergegeben. |
| Präfix beibehalten | `/sidecars/<id>/path` wird unverändert weitergegeben. Konfigurieren Sie den eigenen Basispfad des Dienstes entsprechend. |

Registrierung ist von Clients geteilte Serverkonfiguration; sie installiert oder startet den Dienst nicht. Der Port liegt auf dem Backend-Host, nicht auf Ihrem anzeigenden Notebook/Telefon. Entfernen der Registrierung stoppt den separat gestarteten Prozess nicht. Auch Tab-Schließen stoppt ihn nicht.

Prüfen Sie bei Nichterreichbarkeit Prozess und Port auf dem Backend. Wenn HTML lädt, Ressourcen oder WebSockets aber fehlschlagen, prüfen Sie Basispfad und Präfixmodus des Tools. Korrigieren Sie die Registrierung über **Bearbeiten** in der vorhandenen SideCar-Zeile unter **Einstellungen → SideCars**. Lassen Sie den Upstream-Dienst an Loopback gebunden. SideCar-Anwendungen können Terminal oder Dateien mit den Rechten des Serverkontos zugänglich machen; vertrauen Sie nur geeigneten Benutzern und Konfigurationen.

Ein SideCar ist eine vertrauenswürdige Erweiterung von CodeNomad, keine Vorschau in einer Sandbox: Seine Seite läuft unter dem eigenen Origin von CodeNomad, sodass seine Skripte CodeNomad mit Ihrem angemeldeten Zugang nutzen können. Registrieren Sie nur Dienste, deren Code Sie vertrauen. CodeNomad leitet seine eigenen Anmelde-Cookies nicht an den Dienst weiter, während die eigenen Cookies des Dienstes erhalten bleiben.

SideCar-Seiten (`/sidecars/`) und WebSockets verwenden standardmäßig Host-Loopback. Aktivieren Sie für den Zugriff von anderen Geräten auf dem Host **SideCars über HTTPS öffnen** unter **Einstellungen → SideCars** und verwenden Sie einen [über direktes HTTPS gekoppelten Browser](remote-control.md#direct-https). Der [Fernsteuerungstunnel](remote-control.md#remote-surface) blockiert die Seiten und WebSockets. Gekoppelte Geräte können weiterhin die Registrierungs-API (`/api/sidecars`) nutzen. Webvorschauen (`/previews/`) verwenden eigene Zugriffstoken und bleiben verfügbar, solange sie aktiviert sind.

In einem leeren Tab öffnet **Durchsuchen → SideCars** die Einstellungen für den Hauptrechner. Unter **Server** können Sie den Rechner wechseln und dort SideCars hinzufügen, bearbeiten oder entfernen. Entfernte SideCars öffnen sich in isolierten Vorschau-Tabs ohne Zugriff auf CodeNomad oder dessen Cookies.

## OpenVSCode-Server-Rezept {#openvscode}

1. Führen Sie auf dem Backend-Host Docker mit an Loopback gebundenem Dienst aus:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Registrieren Sie **Name** `VSCode`, **Port** `8000`, **Protokoll** `HTTP`, **Präfix-Modus** **Präfix beibehalten**.
3. Prüfen Sie den angezeigten Basispfad `/sidecars/vscode` und öffnen Sie den SideCar.

Dieses Shell-Rezept bindet Ihr Home-Verzeichnis in den Container ein; verwenden Sie eine engere Einbindung, wenn der Editor nur darauf zugreifen soll. `--server-base-path` des Dienstes muss exakt der Registrierung entsprechen. Stoppen Sie den Container anschließend separat; SideCar-Löschung entfernt weder ihn noch seine Dateien.

## ttyd-Terminal-Rezept {#ttyd}

1. Starten Sie auf dem Backend-Host ein beschreibbares, an Loopback gebundenes Shell-Terminal:

```sh
ttyd --interface 127.0.0.1 --writable zsh
```

2. Registrieren Sie **Name** `Terminal`, **Port** `7681`, **Protokoll** `HTTP`, **Präfix-Modus** **Präfix entfernen**.
3. Öffnen Sie den SideCar unter seinem angezeigten Basispfad `/sidecars/terminal`.

Das Terminal läuft mit den Rechten des Kontos, das ttyd gestartet hat. Wählen Sie eine andere Shell, falls `zsh` fehlt. Verwenden Sie bei geändertem ttyd-Standard den tatsächlichen Port und stoppen Sie ttyd anschließend separat. Authentifizieren und schützen Sie CodeNomad-Zugriff; ein beschreibbares Terminal ist keine Sandbox.
