# CodeNomad

Das KI-Coding-Cockpit für OpenCode: ein nativer Desktop-, WebAssembly-Browser- und Android-Arbeitsbereich auf Basis von `codenomad-rs` für Entwickler, die viele Agenten über Projekte, lange Unterhaltungen und Git-Worktrees hinweg betreiben.

[CodeNomad herunterladen](download.md)

{{tour-video}}

## Lange Arbeit an Missionen übergeben {#missions}

Beschreiben Sie die Arbeit einmal. Der Koordinator der Mission plant sie als Aufgabenbaum, delegiert begrenzte Aufgaben an native OpenCode-Unterhaltungen und meldet Ergebnisse mit ihren Belegen. Führen Sie Arbeit einmalig, zu gewählten Zeiten oder Intervallen oder nach einer bestätigten Projektänderung aus; Erstellen speichert eine pausierte Mission für Ihren ausdrücklichen Start. Playbooks decken Fehlerbehebung, Produktauslieferung und den Vergleich zweier Modelle mit einem blinden Gutachter ab. Siehe [Missionen](missions.md).

## Vom Smartphone aus weiterarbeiten {#phone-access}

Fernsteuerung koppelt ein Smartphone, ein Tablet oder einen anderen Computer über einen Einmallink oder QR-Code mit Ihrem laufenden CodeNomad-Backend, ohne einen eingehenden Netzwerkport zu öffnen. Vom Smartphone aus können Sie Unterhaltungen verfolgen sowie Fragen und Berechtigungsanfragen beantworten; Projekte, Zugangsdaten und Agentenausführung bleiben auf dem Host. Siehe [Fernsteuerung](remote-control.md) und [Mobil und PWA](mobile.md).

## Sich in langen Verläufen zurechtfinden {#large-histories}

Durchsuchen Sie den gesamten gespeicherten Verlauf einer Unterhaltung oder lassen Sie Ergebnisse aus dem geöffneten Projekt und seinen Worktrees nach Relevanz ordnen, bei Bedarf einschließlich Werkzeugausgaben und Denkprozessen. Die Nachrichten-Timeline springt durch lange Sitzungen, ohne jede Nachricht dazwischen zu laden. Siehe [Verlauf, Suche und Bereinigung](history.md).

## Zuerst lesen {#read-this-first}

CodeNomad verbindet Ihren Arbeitsbereich mit einem gemeinsam genutzten OpenCode-Hintergrunddienst. Sitzungen und Nachrichten gehören zu OpenCode; Tabs, Eingabeentwürfe und Layout zum CodeNomad-Client. Das Schließen eines Projekt-Tabs schließt das Projekt in CodeNomad; Sitzungen laufen in OpenCode weiter und sind nach erneutem Öffnen des Projekts wieder verfügbar. CodeNomad zu schließen beendet nicht OpenCode.

1. Prüfen Sie die [Host-Anforderungen](install.md#requirements) und die [OpenCode-Einrichtung](opencode.md).
2. [Öffnen Sie ein Projekt](projects.md) und wählen Sie dann Agent, Modell und Denkaufwand der Unterhaltung.
3. Prüfen Sie vor Änderungen an Zugangsdaten, Dienstneustarts oder dem Löschen von Verlauf den betroffenen Geltungsbereich. Andere Clients können denselben nativen Dienst verwenden.

Die öffentliche Hilfe funktioniert ohne CodeNomad, dessen Backend oder Anmeldung. **Hilfe → CodeNomad-Hilfe** auf dem Desktop und **Hilfe öffnen** in der Befehlspalette öffnen sie separat in der aktuellen Oberflächensprache. Sprachänderungen übersetzen keine gespeicherten Unterhaltungen.

**Einstellungen** öffnet in einem lokalen Desktop-Client das native Fenster **Einstellungen**; Browser- und Remote-Clients verwenden eingebettete Einstellungen. Pfade wie **Einstellungen → Anbieter** bezeichnen auf beiden Oberflächen denselben Einstellungsbereich.

Für einen eigenständigen Browser-Arbeitsbereich auf einem vorbereiteten Host erklärt die [Server-Anleitung](server.md) den Betrieb von `codenomad-rs` sowie die Anforderungen an Authentifizierung und TLS:

```sh
codenomad-rs serve --generate-token
```

## Client auswählen {#choose-your-client}

| Funktion | Lokaler Desktop | Direkter Browser (WASM) | Android-App & Fernsteuerung |
| --- | --- | --- | --- |
| Projekte, Unterhaltungen, Dateien und Verlauf | Ordner und native Sitzungen des Backends | Ordner und Sitzungen des verbundenen Servers | Autorisierte Arbeitsbereichsoberflächen des Hosts (Android nutzt die System-Dateiauswahl für Anhänge und gespeicherte Dateien) |
| Einstellungen und Desktop-Fenster | Native Einstellungen und mehrere Desktop-Fenster | Eingebettete Einstellungen im Browser | Eingebettete Einstellungen; nur auf dem Host verfügbare Desktop-Steuerung nicht verfügbar |
| Browser-Vorschau der Sitzung | Native WebView (WebView2, WKWebView, WebKitGTK) unter Windows, macOS und Linux | iframe, soweit verfügbar | Android WebView in der Android-App; iframe im Browser, solange der Host Web-Vorschauen erlaubt |
| Native Desktop-/Browser-Automatisierung | Zugeordnete lokale Fenster und Vorschauen | Kein Ersatz für native Desktop-Automatisierung | Nur auf dem Host verfügbare Automatisierungs-Endpunkte nicht verfügbar |
| Authentifizierung | Lokale Ersteinrichtung oder Passwortsitzung | Passwort über Loopback auf dem Host; [direkte HTTPS-Kopplung](remote-control.md#direct-https) von anderen Geräten | [Kopplung per Link oder QR-Code](mobile.md#connect) über Fernsteuerung oder direktes HTTPS |
| Installation und Updates | Native App mit signierten In-App-Updates | Bereitgestellt durch `codenomad-rs`; Browser-PWA optional über vertrauenswürdiges HTTPS | Signierte Android-`arm64`-APK mit In-App-Updates über **Installieren und neu starten** oder mobiler Browser/PWA |

Die genauen Grenzen erläutern [Browser-Vorschauen und SideCars](browser-sidecars.md), [Fernsteuerung](remote-control.md) und [Mobil/PWA](mobile.md). Das Verbinden von einem anderen Gerät macht dessen Dateisystem nicht zum Server-Arbeitsbereich.

## Zuständigkeit für den Zustand verstehen {#state-and-scope}

| Begriff | Bedeutung in CodeNomad |
| --- | --- |
| Projekt-Tab / Arbeitsbereich / Instanz | Eine CodeNomad-Verbindung zu einem ausdrücklich geöffneten Ordner; mehrere Tabs können den gemeinsamen Dienst nutzen. |
| Unterhaltung / Sitzung | Nativer OpenCode-Verlauf und Ausführung, die einem Verzeichnis zugeordnet sind. |
| Familie | Eine Unterhaltung mit ihren rekursiven Untersitzungen; relevant für Verschieben, Aktivität und Missionssteuerung. |
| Worktree | Ein zugehöriger Repository-Checkout, der zum Durchsuchen oder als Sitzungsort ausgewählt wurde. Ihn zu durchsuchen verschiebt keine Unterhaltung. |
| Location | Der verzeichnisbezogene native Laufzeitkontext von OpenCode; das Schließen eines Projekt-Tabs schließt das Projekt nur in CodeNomad und entfernt keine native Location. |
| CodeNomad-Backend | Der Server für Arbeitsbereiche, Git, Authentifizierung und Client-Verbindungen. Sein Konto und seine Umgebung bestimmen den Dateisystemzugriff des Backends. |
| Konfiguration | CodeNomad-Einstellungen im Konfigurationsverzeichnis des Servers; globale/projektbezogene OpenCode-Einstellungen haben ihren eigenen nativen Geltungsbereich. |
| Fenster | Eigene Tabs, Navigation, Entwürfe und wiederhergestellte Ansicht. Der native Verlauf wird gemeinsam genutzt, nicht für jedes Fenster kopiert. |
| Desktop-Datenprofil | In den Einstellungen gewählter nativer/Client-Speicher; isoliert nicht automatisch OpenCode-Sitzungen oder jede gemeinsam genutzte Konfiguration. |

Das Arbeitsbereichs-Stammverzeichnis begrenzt, welche Ordner CodeNomad öffnet; es ist keine Agenten-Sandbox. Lesen Sie die [Sicherheitshinweise](security.md), bevor Sie einen Host zugänglich machen oder umfassenden Werkzeugzugriff erlauben.

## Nach Aufgabe erkunden {#explore-by-task}

| Aufgabe | Anleitung |
| --- | --- |
| Arbeitsbereich installieren oder bereitstellen | [Installation](install.md), [Server-Referenz](server.md), [Netzwerk und TLS](remote-access.md) |
| Über Checkouts und Unterhaltungen hinweg arbeiten | [Projekte](projects.md), [Unterhaltungen](conversations.md), [Dateien](files.md) |
| Verlauf finden oder sicher bereinigen | [Verlauf](history.md) |
| Berechtigungen einer Unterhaltung einstellen oder Anfragen beantworten | [Berechtigungsmodi](permissions.md#conversation-mode), [Fragen und Berechtigungen](permissions.md) |
| Begrenzte oder geplante Arbeit koordinieren | [Missionen](missions.md) |
| Ausführung und Integrationen konfigurieren | [OpenCode](opencode.md), [Anbieter](providers.md), [Integrationen](integrations.md) |
| Weiteres Gerät verbinden | [Fernsteuerung](remote-control.md), [Sicherheit](security.md), [Mobil](mobile.md) |
| Arbeitsbereich anpassen | [Einstellungen](settings.md), [Tastenkürzel](shortcuts.md), [Sprache](voice.md), [Erweiterungen](extensions.md) |
| Native Anwendung verwalten | [Desktop](desktop.md), [Browser-Vorschauen und SideCars](browser-sidecars.md), [Updates](updates.md) |
| Probleme untersuchen oder beitragen | [Fehlerbehebung](troubleshooting.md), [Fehlerberichte und Quellcode-Builds](support.md), [CodeNomad unterstützen](sponsor.md) |

## Arbeit beobachten, ohne sie zu verändern {#monitor-work}

Das Status-Panel zeigt die Anbieternutzung und nativen Hintergrund-Shells der aktiven Sitzung. Unterhaltungsstatus und Unteraktivität kennzeichnen arbeitende, komprimierende und auf Eingaben wartende Sitzungen. Eine Hintergrund-Shell zu beobachten ist etwas anderes, als im Eingabefeld eine Shell-Anfrage zu senden oder einen separat gehosteten Terminal-SideCar zu verwenden.

1. Öffnen Sie **Status → Hintergrund-Shells** für die Location der ausgewählten Unterhaltung (oder den geöffneten Arbeitsbereich, wenn keine Unterhaltung ausgewählt ist).
2. Laufende, ausdrücklich in den Hintergrund verschobene Befehle belegen jeweils eine Zeile mit einer dezenten Statusanzeige; lange Befehle werden gekürzt. Klicken Sie auf den Befehl oder fokussieren Sie ihn und drücken Sie Enter oder die Leertaste, um sein Ausgabefenster zu öffnen.
3. Bewegen Sie den Zeiger auf den Befehl, fokussieren Sie ihn per Tastatur oder drücken Sie auf einem Touchscreen lange darauf. Die Details zeigen den vollständigen Befehl und Status sowie, soweit verfügbar, Ordner, Shell, PID, Exit-Code und Start-/Endzeit. Mit Escape oder einem Tippen außerhalb schließen Sie die Details.
4. Der Papierkorb steht rechts außerhalb des Befehlsfelds. Wählen und bestätigen Sie bei einer laufenden Shell **Stoppen und entfernen**; wird ein beendeter Eintrag noch angezeigt, wählen und bestätigen Sie **Entfernen**. Der Papierkorb wirkt auf die Shell, ohne ihre Ausgabe zu öffnen.

Das Entfernen einer laufenden Shell beendet diesen Prozess; das Schließen ihres Ausgabefensters nicht.

Ist ein Ergebnis ungewiss, aktualisieren Sie vor dem Wiederholen einer Änderung den maßgeblichen Zustand; senden Sie nicht allein wegen einer verpassten Benachrichtigung oder eines verpassten Ereignisses erneut.
