# Webvorschauen und SideCars

Sehen Sie Ihre Web-App neben der Unterhaltung, lassen Sie Agenten sie testen und öffnen Sie eigene Webwerkzeuge als Tabs.

## Eine Webvorschau öffnen {#session-browser}

1. Wählen Sie im Kopfbereich einer Unterhaltung **Web-Vorschau öffnen**.
2. Geben Sie eine `http`- oder `https`-Adresse in **Vorschau-URL** ein und wählen Sie **Los**.
3. Öffnet ein Link oder eine Schaltfläche eine Seite in derselben Vorschau, gelangen Sie mit **Zurück** zur vorherigen Seite. **Vorschau schließen** führt zur Unterhaltung zurück. Beim erneuten Öffnen wird dieselbe Adresse neu geladen.

In der Desktop-App verschieben **Schwebendes Fenster** und **In Unterhaltung andocken** dieselbe Seite, ohne sie neu zu laden. Wenn Sie das Fenster schließen, schließt sich auch die Vorschau. Speichern Sie ungesendete Eingaben, bevor Sie die Seite neu laden oder die Vorschau oder ihren Tab schließen.

CodeNomad Web hält die vier zuletzt verwendeten Vorschauen im Hintergrund offen. Ältere Seiten können bei der Rückkehr neu geladen werden. Auch **Zurück** und **Vorwärts** können die aktuelle Seite neu laden.

### Wo sich Links öffnen {#links}

In den installierten Apps öffnet ein Klick oder Tipp auf einen Web- oder Dateilink in einer Unterhaltung ihn in CodeNomad. Strg+Klick (Cmd+Klick auf dem Mac) oder ein Mittelklick öffnet ihn extern. Zum Tauschen aktivieren Sie **Einstellungen → Allgemein → Links standardmäßig außerhalb von CodeNomad öffnen**. Mit Rechtsklick oder langem Drücken wählen Sie das Ziel oder kopieren den Link. Auf iPhone und iPad wird eine Datei extern über das Teilen-Menü geöffnet.

In CodeNomad Web verarbeitet der Browser Klicks und Rechtsklicks auf Weblinks. Die Einstellung hat hier keine Wirkung.

In der Vorschau bezeichnet `localhost` den Projektrechner, im Browser Ihr aktuelles Gerät. Um den Projektrechner zu erreichen, fügen Sie die Adresse in **Vorschau-URL** ein.

### Auf das zeigen, was sich ändern soll {#preview-comments}

Aktivieren Sie auf dem Desktop und im Browser den **Kommentarmodus**, wählen Sie ein Element aus, schreiben Sie Ihre Notiz und wählen Sie **Kommentar hinzufügen**. Sie wird in Ihren Entwurf eingefügt.

### Die Bildschirmgröße ändern {#templates}

Auf dem Desktop und im Browser bietet **Viewport-Größe**:

- **Responsiver Viewport**: der gesamte verfügbare Platz
- **Desktop-Viewport (1440 x 900)**
- **Tablet-Viewport (768 x 1024)** und **Tablet-Querformat (1024 x 768)**
- **Mobile-Viewport (390 x 844)** und **Mobile-Querformat (844 x 390)**

In der Desktop-App erkennt die Seite bei den mobilen Größen außerdem ein Smartphone, und beim Wechsel zu ihnen oder von ihnen wird die Seite neu geladen. Im Browser ändert sich nur die Größe. Smartphone-Tastaturen und Systemleisten werden nicht simuliert.

### Details und Grenzen {#preview-details}

- Wenn eine CodeNomad-Benachrichtigung die Vorschau verdeckt, schließen Sie die Benachrichtigung, um die Seite wieder zu sehen.
- Bei einem Projekt auf einem anderen Server bezeichnet `localhost` diesen Server, auch bei einer Portweiterleitung. Service Worker sind dort deaktiviert.
- Auf dem Computer sowie unter Android, iPhone und iPad laden öffentliche Websites direkt auf Ihrem Gerät. Beim Wechsel zu einer anderen Website zeigt die Adressleiste die neue Adresse an.
- Auf Android, iPhone und iPad öffnet sich jeweils ein Anmeldefenster im Vollbild. Wechseln Sie vorher den Tab, kann das Fenster der Seite auch dann antworten, wenn seine Animationen pausieren. Bei Ihrer Rückkehr sehen Sie es, falls es noch offen ist. Die Leiste zeigt die Adresse der Website oder bei Projektseiten die Adresse des Projekts. Schließen Sie das Fenster, um zur Seite zurückzukehren. Gewöhnliche Links für einen neuen Tab bleiben in der Vorschau.
- In der Desktop-App teilen sich die Vorschauen Anmeldungen und Website-Speicher über Projekte und Unterhaltungen hinweg. Wenn Sie sich in einer Vorschau von einer Website abmelden, sind Sie auch in den anderen abgemeldet.
- Auf einem anderen Gerät öffnet die Vorschau-Schaltfläche die Seite, die die CodeNomad-App auf dem Computer des Servers für diese Unterhaltung anzeigt, falls es eine gibt. Die Seite wird getrennt geladen: Was Sie auf einer Seite eingeben, erscheint nicht auf der anderen, und Anmeldungen kommen nicht mit.
- Adressen mit Benutzername oder Passwort werden abgelehnt. Kamera, Mikrofon, Standort und Benachrichtigungen sind blockiert. Downloads am Desktop landen in Ihrem Downloads-Ordner, ohne Dateien zu überschreiben.
- Im Browser muss eine Website, die das Einbetten in eine andere Seite verweigert, in einem eigenen Tab geöffnet werden.
- Unter Linux braucht die Desktop-Vorschau ein X11-Fenster, kein Wayland-Fenster.
- Auf einem gekoppelten Gerät funktionieren Vorschauen, solange **Web-Vorschauen** unter **Einstellungen → Remote-Zugriff → Fernsteuerung** auf dem Host aktiviert ist. Standardmäßig ist die Option aktiviert. Halten Sie die interne Adresse einer Vorschau geheim. Ist die Option deaktiviert, sagt die Vorschau das, und **Remote-Zugriff** öffnet die Einstellung.

## Was Agenten tun können {#signins-automation}

Bitten Sie einen Agenten, Ihre App zu testen, zum Beispiel: „Öffne http://localhost:3000 und prüfe das Registrierungsformular.“ Er verwendet die Vorschau seiner Unterhaltung, auch während Sie woanders arbeiten. Dafür braucht es die Desktop-, Android-, iPhone- oder iPad-App mit geöffnetem Projekt und die Browser-Werkzeuge von OpenCode (2.6.7 oder neuer).

| Aktion des Agenten | Windows | macOS und Linux | Android, iPhone und iPad |
| --- | --- | --- | --- |
| Seiten öffnen und lesen, in Auswahllisten wählen | Ja | Ja | Ja |
| Textfelder ausfüllen oder leeren | Ja | Ja | Ja |
| Screenshot der Vorschau an der aktuellen Scrollposition machen | Ja | Ja | Ja |
| Klicken, mit der Maus zeigen und scrollen | Ja | Ja | Ja |
| Tasten drücken | Ja | Nein | Nein |
| Konsolen- und Netzwerkmeldungen lesen | Ja | Nein | Nein |
| Dateien an ein Formular anhängen | Ja | Nein | Nein |
| JavaScript ausführen | Ja, außer auf den eigenen Seiten eines entfernten Servers | Nein | Nein |

- Auf Android, iPhone und iPad werden Klicks und Scrollen per Skript simuliert: Menüs, die nur über CSS `:hover` aufgehen, bleiben zu, und manche Seiten ignorieren solche Klicks. Frames einer anderen Website sind nicht erreichbar.
- Ein Anhang stammt von dem Computer, auf dem OpenCode läuft: bis zu 8 Dateien und insgesamt 5 MiB, sofern die Berechtigung besteht, sie zu lesen.
- Bitten Sie den Agenten, die Vorschau ohne Angabe einer Adresse anzuzeigen. So bleiben die aktuelle Seite und Ihre Eingaben erhalten.
- Sie können in einem anderen Tab weiterschreiben, während der Agent klickt, scrollt oder einen Screenshot macht. Auf dem Mac können Sie ein schwebendes Fenster über CodeNomad geöffnet lassen. Prüfen Sie nach einer Zeitüberschreitung die Seite, bevor Sie es erneut versuchen. Die Aktion kann bereits ausgeführt worden sein.
- In einer ausgeblendeten Vorschau können Animationen zwischen den Aktionen des Agenten pausieren. Lassen Sie die Vorschau sichtbar, um die Animationen durchgehend zu sehen. Auf dem Smartphone oder Tablet kann auch ein App-Wechsel die Vorschau anhalten.
- Auf dem Desktop öffnen sich Pop-ups einer Website und zusätzliche Seiten eines Agenten in eigenen Fenstern, bis zu acht pro Unterhaltung. Bei einem Projekt auf einem anderen Server gilt das auch für öffentliche Websites. Auf den eigenen Seiten dieses Servers kann eine Website ein Anmeldefenster öffnen, der Agent bleibt aber auf der Hauptseite. SideCars behalten eine einzige Ansicht.
- Auf dem Desktop kann ein Pop-up einer ausgeblendeten Vorschau antworten, ohne Ihre Eingabe zu unterbrechen. Bei der Rückkehr zur Vorschau sehen Sie alle noch offenen Fenster.
- Unter Windows und Linux kann eine Website Sie bitten, eine Aktion des Agenten zu bestätigen. Kehren Sie zum betreffenden Tab zurück und antworten Sie in der Vorschau.
- Ein Agent verwendet die Vorschau des Tabs, aus dem Ihre letzte Nachricht kam. Sonst bevorzugt er die, die Sie gerade vor sich haben, dann die, die er bereits verwendet, dann die auf dem Computer, auf dem CodeNomad läuft.
- Sie können eine Seite auf einem anderen Computer oder Telefon verlangen, etwa auf Ihrem PC, während Sie vom Telefon aus schreiben, oder umgekehrt. Dort muss das Projekt in CodeNomad geöffnet sein. Die Seite öffnet sich dort in der Vorschau dieser Unterhaltung, ohne die angezeigte Unterhaltung zu wechseln.

## Ein SideCar registrieren {#register-sidecar}

Ein SideCar ist ein Webwerkzeug, das Sie selbst betreiben, etwa ein Editor oder ein Terminal, und das CodeNomad in einem Tab öffnet.

1. Starten Sie das Werkzeug auf dem Computer, auf dem CodeNomad läuft, sodass es auf `127.0.0.1` und einem Port lauscht.
2. Öffnen Sie **Einstellungen → SideCars** oder wählen Sie in einem leeren Tab unter **Durchsuchen** den Eintrag **SideCars**. Geben Sie **Name** und **Port** ein.
3. Legen Sie das **Protokoll** fest: **HTTPS** ist vorausgewählt, wählen Sie also für ein einfaches Werkzeug **HTTP**. Legen Sie den **Präfix-Modus** fest.
4. Wählen Sie **SideCar hinzufügen** und dann **Vorschau öffnen**. Später öffnen Sie es über den [Starter für neue Tabs](projects.md#new-instance-launcher) oder **Zuletzt verwendete Tabs**.

Fügen Sie nur Werkzeuge hinzu, deren Code Sie vertrauen. Ein SideCar läuft nicht in einer Sandbox: Seine Seite kann CodeNomad mit Ihrem angemeldeten Zugriff verwenden. In der Desktop-App öffnet sich ein Werkzeug auf demselben Computer mit **HTTP** und **Präfix entfernen** unter seiner eigenen Adresse, ohne diesen Zugriff.

| Präfix-Modus | Was das Werkzeug für `/sidecars/<id>/path` erhält |
| --- | --- |
| **Präfix entfernen** (Standard) | `/path` |
| **Präfix beibehalten** | `/sidecars/<id>/path`. Stellen Sie den Basispfad des Werkzeugs entsprechend ein. |

### Details und Grenzen {#sidecar-details}

- CodeNomad startet oder stoppt das Werkzeug nicht. Wenn Sie das SideCar entfernen oder seinen Tab schließen, läuft es weiter.
- Ist es nicht erreichbar, prüfen Sie Prozess und Port. Lädt die Seite ohne ihre Gestaltung oder ohne Live-Aktualisierungen, prüfen Sie Basispfad und Präfix-Modus und wählen Sie dann **Bearbeiten**.
- Um SideCars von anderen Geräten zu nutzen, aktivieren Sie **SideCars über HTTPS öffnen** und verwenden Sie einen [über direktes HTTPS gekoppelten Browser](remote-control.md#direct-https). Die [Fernsteuerung](remote-control.md#remote-surface) sperrt sie.
- Verwenden Sie **Server** unter **Einstellungen → SideCars**, um die SideCars eines anderen Servers zu verwalten. Sie öffnen sich in isolierten Tabs ohne Zugriff auf CodeNomad.
- CodeNomad sendet dem Werkzeug nie seine eigenen Anmelde-Cookies. Vorschauen und SideCars können nicht auf die eigenen Ports von CodeNomad zeigen.

## Rezept für OpenVSCode Server {#openvscode}

1. Starten Sie den Editor auf dem Computer, auf dem CodeNomad läuft, in einer Linux- oder macOS-Shell:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Fügen Sie ein SideCar mit **Name** `VSCode`, **Port** `8000`, **HTTP** und **Präfix beibehalten** hinzu.

Der Basispfad muss `/sidecars/vscode` lauten, wie im Befehl. Dieser Befehl gibt dem Editor Ihren gesamten Home-Ordner; binden Sie einen kleineren ein, wenn er reicht.

## Rezept für das ttyd-Terminal {#ttyd}

1. Starten Sie ein Terminal auf dem Computer, auf dem CodeNomad läuft:

```sh
ttyd --interface 127.0.0.1 --writable --check-origin zsh
```

2. Fügen Sie ein SideCar mit **Name** `Terminal`, **Port** `7681`, **HTTP** und **Präfix entfernen** hinzu.

Das Terminal hat die Rechte des Kontos, das ttyd gestartet hat, und jedes Programm auf diesem Computer kann sich damit verbinden. Behalten Sie `--check-origin` bei: Ohne diese Option könnte sich auch eine auf diesem Computer geöffnete Webseite verbinden. Verwenden Sie eine andere Shell, wenn Sie `zsh` nicht haben, und schützen Sie Ihren Zugang zu CodeNomad.
