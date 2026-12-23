# Desktop-Fenster und Daten

## Fenster, Tabs und gemeinsamer Dienst {#windows-tabs}

Öffnen Sie unter Windows und Linux ein Menü und bewegen Sie den Mauszeiger über einen anderen Menütitel, um zum jeweiligen Menü zu wechseln.

1. Öffnen Sie mit **Neuer Tab** einen leeren Tab im aktuellen Fenster und wählen Sie ein Projekt.
2. Wählen Sie **Fenster → Neues Fenster** für ein separates Anwendungsfenster: `Ctrl+Shift+N` unter Windows, `Ctrl+Alt+N` unter Linux oder `Cmd+Option+N` unter macOS.
3. Aktivieren Sie unter **Einstellungen → Erweitert** die Option **Vorhandenes Fenster beim zweiten Start fokussieren**, um zu einem offenen Fenster zurückzukehren, statt ein neues zu öffnen.

Bei einem lokalen Projekt öffnen das Menü **Datei** und die **Befehlspalette** den aktiven Arbeitsbaum im Dateimanager, Terminal oder in einem unterstützten Editor. Unter **Dateien → Arbeitsbereich** öffnen Sie einzelne Dateien und Ordner über die Aktionen in der jeweiligen Zeile.

Projekt-Tabs, ausgewählte Unterhaltungen und Layout gehören zum Fenster. OpenCode-Sitzungen/-Nachrichten gehören zum gemeinsamen nativen OpenCode-Dienst: Andere Fenster können dieselbe Unterhaltung sehen. Das Schließen eines Projekt-Tabs schließt das Projekt in CodeNomad, nicht seine OpenCode-Sitzungen; öffnen Sie es erneut, um sie wiederzufinden. Ein anderes Fenster, das dieselbe Projektverbindung anzeigt, schließt seinen Tab ebenfalls und zeigt eine Benachrichtigung; separat geöffnete Tabs desselben Ordners sind nicht betroffen. Beim Schließen, Beenden oder Neuladen eines Fensters gibt CodeNomad die Projektverbindungen auf dem Server frei, sobald der Fensterzustand gespeichert ist. Die Startwiederherstellung verbindet gespeicherte Tabs erneut; siehe [Projekte](projects.md). OpenCode-Arbeit und geplante Missionen können nach dem Schließen des Fensters weiterlaufen.

Die Desktop-Automatisierung bleibt im vom Agenten geprüften Fenster, auch wenn Sie das Fenster wechseln. Mit `codenomad.inspect({targets:true})` kann der Agent die verfügbaren Fenster auflisten, auch die anderer mit diesem Server verbundener Computer, und ein anderes anhand seiner Kennung prüfen.

Ein Agent kann im Hauptfenster die **Einstellungen** öffnen, das Fenster `settings` auswählen, Einstellungen ändern und das Fenster schließen. Bei ungespeicherten Änderungen erscheinen dieselben Rückfragen wie bei manueller Eingabe.
Native Maus- und Tastatureingaben im App-Fenster sind nur auf dessen Hauptseite möglich. Für die Webvorschau einer Unterhaltung gibt es eigene Werkzeuge.

Anwendungsmenüs verwenden die Oberflächensprache von CodeNomad, sobald ein Fenster geladen ist. **Hilfe → Über CodeNomad** öffnet **Einstellungen → Info** mit Version, Updates und Diagnose. **Hilfe → CodeNomad unterstützen** öffnet die Seite [CodeNomad unterstützen](sponsor.md) im Browser.

## Desktop-Startargumente {#desktop-cli}

Geben Sie diese Argumente nach der Desktop-Programmdatei (`CodeNomad`) an, im Terminal oder im Feld **Ziel** einer Windows-Verknüpfung. Ersetzen Sie die Beispielpfade durch Ihren Programmpfad.

| Argument | Wirkung |
| --- | --- |
| `--new-window` | Fordert ein neues Anwendungsfenster im selben Profil an (verbunden mit dem laufenden lokalen Backend), selbst wenn **Vorhandenes Fenster beim zweiten Start fokussieren** aktiviert ist. |
| `--uninstall` *(Windows)* | Entfernt eine benutzerbezogene Windows-Installation. Fügen Sie `--quiet` für eine stille Deinstallation hinzu. |

In **PowerShell**:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

Im **Ziel** der Windows-Verknüpfung steht `"C:\path\to\CodeNomad.exe" --new-window` (`&` gehört zu PowerShell). Unter Linux verwenden Sie die AppImage-Datei, etwa `./CodeNomad-linux-x64-<version>.AppImage --new-window`.

Um sich mit einem anderen CodeNomad-Server zu verbinden oder lokale und entfernte Projekte in Tabs zu öffnen, verwenden Sie **Durchsuchen** in einem leeren Tab oder **Einstellungen → Server**; siehe [gespeicherte Server](remote-access.md#saved-servers) und [Remote-Projekt-Tabs](remote-access.md#remote-project-tabs).

Desktop-Profil und Konfiguration wählen Sie vor dem Start mit `CODENOMAD_PROFILE` und `CLI_CONFIG`; siehe [Datenprofile](#data-profiles). Backend-Listener, TLS und Anmeldung sind in der [Server-CLI-Referenz](server.md#cli-reference) beschrieben.

## Einstellungen und Startwiederherstellung {#preferences-startup}

1. Öffnen Sie **Einstellungen** aus dem Desktop-Fenster, das Sie konfigurieren möchten. Das native Fenster verwendet den Standort des aktiven Projekts, auch bei einem gespeicherten entfernten Projekt.
2. Schalten Sie unter **Allgemein** die Option **Vorherigen Zustand wiederherstellen** ein oder aus. Ist der Schalter während einer Änderung ausgegraut, warten Sie mit dem Beenden, bis er wieder verfügbar ist.
3. Bevor Sie **Gespeicherten Startzustand löschen** wählen, sichern Sie wichtige ungesendete Entwürfe aus allen offenen Fenstern dieses Profils an anderer Stelle. Die Aktion setzt die gespeicherte Fensterliste zurück und löscht die gespeicherten Startdaten und Fensterpositionen ohne Rückfrage.

Die Wiederherstellung kann Arbeitsbereichs- und SideCar-Tabs, aktive Sitzungen, ungesendeten Text, Scrollpositionen, Panels, Fensterposition und Zoom wiederherstellen. Tabs, Entwürfe und Layout werden pro Fenster gespeichert. Jedes offene Fenster führt den Löschvorgang separat aus. Die CodeNomad-Konfiguration und die OpenCode-Unterhaltungen bleiben erhalten.

Jeder Projekt-Tab stellt seine eigene Auswahl im rechten Panel, seinen Dateien-Modus und seine Missionsleseansicht und -auswahl wieder her, auch bei mehreren Tabs derselben Unterhaltung.

Wenn Sie den Startzustand löschen oder die Wiederherstellung deaktivieren, wird in allen offenen Fenstern des Profils der Verlauf geschlossener [Webvorschauen](browser-sidecars.md#session-browser) gelöscht. Offene Vorschauen behalten ihre Seite und ihren Verlauf.

Die Startoptionen in **Einstellungen** verwenden das Fenster, aus dem sie geöffnet wurden, oder bei geschlossenem bzw. unbekanntem Ursprung das zuletzt genutzte Fenster. Vor Änderungen zeigen die Steuerelemente dessen Werte. Öffnen Sie **Einstellungen** im gewünschten Fenster oder Projektstandort. Beim erneuten Öffnen beim Start sind die Projektoptionen nach dem Öffnen des Projekts wieder verbunden. Wenn der Ordner in mehreren Tabs geöffnet ist, rufen Sie **Einstellungen** aus dem gewünschten Tab auf.

Browser- und Mobil-Apps zeigen Einstellungen in der Hauptansicht.

[Remote-Tabs wiederherstellen](projects.md#restore-remote-tabs).

## Desktop-Datenprofile {#data-profiles}

1. Klappen Sie in den nativen **Einstellungen → Allgemein** unter **Vorherigen Zustand wiederherstellen** den Eintrag **Datenprofil** auf. Er listet alle Profile auf diesem Computer mit Größe, Erstellungsdatum und letzter Verwendung auf, das geöffnete zuerst.
2. Wählen Sie das Profil, das der nächste Start öffnet, oder wählen Sie **Neues Profil** und geben Sie einen Namen aus 1–64 Kleinbuchstaben, Ziffern, Punkten, Bindestrichen oder Unterstrichen ein, beginnend mit einem Buchstaben oder einer Ziffer.
3. Wählen Sie **In … neu starten**, um sofort zu wechseln; andernfalls öffnet sich das gewählte Profil beim nächsten Start. Erneutes Auswählen des geöffneten Profils hebt die Änderung auf.

Profile aus einer anderen Konfiguration werden aufgelistet, können hier aber nicht gewählt werden. Ohne gemerkte Auswahl prüft ein paketierter Start Standard-, `dev`- und `dev-v2`-Profil auf wiederherstellbare Arbeit und öffnet das zuletzt verwendete davon, oder das Standardprofil, wenn keines solche Arbeit enthält. Die Auswahl eines Profils verschiebt, vereint oder löscht keine Profildaten.

Ein vor dem Programmstart gesetztes `CODENOMAD_PROFILE` hat Vorrang vor dieser Auswahl; **Datenprofil** zeigt die Profile dann an, ohne eine Auswahl zu erlauben. `default` oder `stable` wählt das Standardprofil, und ein ungültiger Name verhindert den Start, statt ein anderes Profil zu wählen. Beispielsweise in PowerShell vor dem Start der gewünschten Desktop-Programmdatei:

```powershell
$env:CODENOMAD_PROFILE = "review"
```

Setzen Sie für unabhängige Serverkonfiguration zusätzlich vor dem Start `CLI_CONFIG` auf eine separate Konfigurationsdatei. Standard ist `~/.config/codenomad/config.yaml`. Ein Profilname allein ändert weder diese Datei noch den gemeinsamen OpenCode-Dienst.

| Durch Desktop-Datenprofil isoliert | Nicht automatisch isoliert |
| --- | --- |
| Fenster-/Tab-Wiederherstellung, ungesendete Entwürfe und Desktop-Singleton-/Backend-Geltungsbereich | OpenCode-Sitzungen, Nachrichten, Anbieterzugangsdaten und Ausführung |
| Eingebetteter WebView-Vorschau- und SideCar-Speicher dieses Profils unter Betriebssystemgrenzen | CodeNomad-Konfiguration/Einstellungen, Sprachschlüssel, SideCars und Erweiterungsaktivierung bei geteilter Konfiguration |
| Nativer Vorschauspeicher innerhalb seines Profil-/Konfigurationsbereichs | Dateien geöffneter Projekte; Daten entfernter Server |

Unter macOS 14 und neuer verwenden eingebettete WebKit-Vorschauen und SideCars profilbezogene `WKWebsiteDataStore`-Container, die macOS außerhalb der Profilordner verwaltet. In älteren Versionen verwenden Webvorschauen gemeinsamen WebKit-Speicher und SideCars nicht dauerhaften Speicher. Verwenden Sie Profilnamen nicht zur Kontentrennung. Installierte Version und **Update-Kanal** wählen niemals ein anderes Datenprofil. Nicht paketierte Debug-Builds verwenden ohne explizite Auswahl das Profil `dev`.

## Ein gespeichertes Profil löschen {#delete-profiles}

1. Klappen Sie **Datenprofil** wie oben auf und aktualisieren Sie bei Bedarf die Liste.
2. Wählen Sie die Löschschaltfläche des zu entfernenden Profils. Das geöffnete Profil hat keine.
3. Bestätigen Sie erst, nachdem Sie benötigte Entwürfe andernorts gespeichert und benötigte Anmeldungen gesichert haben. Das Löschen eines Profils entfernt seine ungesendeten Entwürfe dauerhaft. Prüfen Sie vor einem erneuten Versuch jeden Bericht über eine unvollständige Löschung.

Die Löschung entfernt gespeicherte Tabs, Entwürfe, Layout und Webdaten in den Ordnern des Profils, auch bei einem aufgelisteten Profil einer anderen Konfiguration. Das geöffnete Profil, OpenCode-Unterhaltungen und Projektdateien bleiben erhalten. Ein geöffnetes Profil oder eines mit unbekanntem Zustand kann nicht gelöscht werden; schließen Sie die betreffenden CodeNomad-Fenster, aktualisieren Sie die Liste und versuchen Sie es erneut. Unbekannte Inhalte bleiben erhalten und werden gemeldet.

Unter macOS bleiben beim Löschen eines Profils dessen systemverwalteter WebKit-Speicher und Websitedaten erhalten. Zum Zurücksetzen der Startdaten des geöffneten Profils siehe [**Gespeicherten Startzustand löschen**](#preferences-startup).

## Zoom und Panel-Geometrie {#zoom-panels}

Bewegen Sie den Mauszeiger über Inhalte, die nicht ganz ins Panel passen, um die Bildlaufleiste einzublenden. Ziehen Sie bei breiten Markdown-Tabellen die untere Leiste, um weitere Spalten zu sehen, ohne die Unterhaltung zu verschieben.

1. Verwenden Sie **Ansicht → Vergrößern**, **Verkleinern** oder **Originalgröße** (`Ctrl++`, `Ctrl+-`, `Ctrl+0` unter Windows und Linux; `Cmd++`, `Cmd+-`, `Cmd+0` unter macOS).
2. Verwenden Sie **Linke Seitenleiste** und **Rechte Seitenleiste** an den festen äußeren Kopfecken zum Umschalten. Heften/lösen Sie Schubladen, soweit das Layout dies erlaubt.
3. Passen Bedienelemente nicht mehr, verringern Sie den Zoom oder verbreitern das Fenster; schmale Layouts verschieben Bedienelemente in Menüs und schließen Panels, die nicht mehr passen.

Desktop-Hauptfenster erzwingen eine minimale Inhaltsgröße (480 × 360 logische Pixel), und der Anwendungszoom skaliert zwischen 50 % und 200 %. Das Fenster **Einstellungen** und Fenster für Browser-Vorschauen haben eigene Größenregeln.

Panels lassen mindestens 390 Pixel für die Unterhaltung frei. Wenn angedockte Panels nicht mehr passen, schließen sie sich, das rechte zuerst. Sie kehren zurück, sobald wieder Platz ist, außer Sie haben sie im angedockten Zustand geschlossen. Öffnen Sie ein Panel ohne Platz, schwebt es über der Unterhaltung. Unter 420 Pixel Gesprächsbreite wird die Zeitleiste ausgeblendet; ihre Einstellung bleibt erhalten. Unter 480 Pixel wandern die Aktionen der Kopfzeile immer ins Überlaufmenü, bei Platzmangel auch bei größeren Breiten. Diese Layoutänderungen erhalten Ihren Prompt-Entwurf und Ihre native Sitzung. Siehe [Einstellungen und Layout](settings.md) und [Browser-Vorschauen und SideCars](browser-sidecars.md).
