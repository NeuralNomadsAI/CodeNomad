# Desktop-Fenster und Daten

## Fenster, Tabs und gemeinsamer Dienst {#windows-tabs}

1. Öffnen Sie mit **Neue Instanz** einen leeren Tab im aktuellen Fenster und wählen Sie ein Projekt.
2. Wählen Sie **Fenster → Neues Fenster** für ein separates Anwendungsfenster: `Ctrl+Shift+N` unter Windows, `Ctrl+Alt+N` unter Linux oder `Cmd+Option+N` unter macOS.
3. Aktivieren Sie unter **Einstellungen → Erweitert** die Option **Vorhandenes Fenster beim zweiten Start fokussieren**, um zu einem offenen Fenster zurückzukehren, statt ein neues zu öffnen.

Bei einem lokalen Projekt öffnen das Menü **Datei** und die **Befehlspalette** den aktiven Arbeitsbaum im Dateimanager, Terminal oder in einem unterstützten Editor. Unter **Dateien → Arbeitsbereich** öffnen Sie einzelne Dateien und Ordner über die Aktionen in der jeweiligen Zeile.

Projekt-Tabs, ausgewählte Unterhaltungen und Layout gehören zum Fenster. OpenCode-Sitzungen/-Nachrichten gehören zum gemeinsamen nativen OpenCode-Dienst: Andere Fenster können dieselbe Unterhaltung sehen. Das Schließen eines Projekt-Tabs schließt das Projekt in CodeNomad, nicht seine OpenCode-Sitzungen; öffnen Sie es erneut, um sie wiederzufinden. Ein anderes Fenster, das dieselbe Projektverbindung anzeigt, schließt seinen Tab ebenfalls und zeigt eine Benachrichtigung; separat geöffnete Tabs desselben Ordners sind nicht betroffen. Beim Schließen, Beenden oder Neuladen eines Fensters gibt CodeNomad die Projektverbindungen auf dem Server frei, sobald der Fensterzustand gespeichert ist. Die Startwiederherstellung verbindet gespeicherte Tabs erneut; siehe [Projekte](projects.md). Verwenden Sie geschlossene Fenster nicht als Beweis, dass Agent oder geplante Mission gestoppt wurde.

Die Desktop-Automatisierung bleibt im vom Agenten geprüften Fenster, auch wenn Sie das Fenster wechseln. Mit `codenomad.inspect({targets:true})` kann der Agent die verfügbaren lokalen Fenster auflisten und ein anderes anhand seiner Kennung prüfen.
Native Maus- und Tastatureingaben im App-Fenster sind nur auf dessen Hauptseite möglich. Für die Webvorschau einer Unterhaltung gibt es eigene Werkzeuge.

Anwendungsmenüs verwenden die Oberflächensprache von CodeNomad, sobald ein Fenster geladen ist. **Hilfe → Über CodeNomad** öffnet **Einstellungen → Info** mit Version, Updates und Diagnose. **Hilfe → CodeNomad unterstützen** öffnet die Seite [CodeNomad unterstützen](sponsor.md) im Browser.

## Desktop-Startargumente {#desktop-cli}

Geben Sie diese Argumente nach der Desktop-Programmdatei (`codenomad-rune`) an, im Terminal oder im Feld **Ziel** einer Windows-Verknüpfung. Ersetzen Sie die Beispielpfade durch Ihren Programmpfad.

| Argument | Wirkung |
| --- | --- |
| `--new-window` | Fordert ein neues Anwendungsfenster im selben Profil an (verbunden mit dem laufenden lokalen Backend), selbst wenn **Vorhandenes Fenster beim zweiten Start fokussieren** aktiviert ist. |
| `--uninstall` *(Windows)* | Entfernt eine benutzerbezogene Windows-Installation. Fügen Sie `--quiet` für eine stille Deinstallation hinzu. |

In **PowerShell**:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad Rune\codenomad-rune.exe" --new-window
```

Im **Ziel** der Windows-Verknüpfung steht `"C:\path\to\codenomad-rune.exe" --new-window` (`&` gehört zu PowerShell). Unter Linux verwenden Sie die AppImage-Datei, etwa `./CodeNomad-Rune-linux-x64-<version>.AppImage --new-window`.

Um sich mit einem anderen CodeNomad-Server zu verbinden oder lokale und entfernte Projekte in Tabs zu öffnen, verwenden Sie **Durchsuchen** in einem leeren Tab oder **Einstellungen → Server**; siehe [gespeicherte Server](remote-access.md#saved-servers) und [Remote-Projekt-Tabs](remote-access.md#remote-project-tabs).

Desktop-Profil und Konfiguration wählen Sie vor dem Start mit `CODENOMAD_PROFILE` und `CLI_CONFIG`; siehe [Datenprofile](#data-profiles). Backend-Listener, TLS und Anmeldung sind in der [Server-CLI-Referenz](server.md#cli-reference) beschrieben.

## Einstellungen und Startwiederherstellung {#preferences-startup}

1. Öffnen Sie **Einstellungen** aus dem Desktop-Fenster, das Sie konfigurieren möchten. Das native Fenster verwendet den Standort des aktiven Projekts, auch bei einem gespeicherten entfernten Projekt.
2. Schalten Sie unter **Allgemein** die Option **Vorherigen Zustand wiederherstellen** ein oder aus.
3. Verwenden Sie zum Vergessen des gespeicherten Fensterlayouts **Gespeicherten Startzustand löschen**. Dies wirkt sofort, ohne Bestätigung.

Wiederherstellung kann Arbeitsbereichs-/SideCar-Tabs und aktive Sitzungen, ungesendeten Text, Scrollpositionen, Panels, Fensterposition und Zoom erneut öffnen. Es handelt sich um fensterbezogenen Client-Zustand, keine Kopie der nativen Unterhaltungsdatenbank. Löschen entfernt gespeicherte Tabs, Entwürfe und Layout; es löscht weder CodeNomad-Konfiguration noch OpenCode-Unterhaltungen. Sichern Sie wichtige ungesendete Entwürfe vorher anderswo.

Jeder Projekt-Tab stellt seine eigene Auswahl im rechten Panel, seinen Dateien-Modus und seine Missionsleseansicht und -auswahl wieder her, auch bei mehreren Tabs derselben Unterhaltung. Gespeicherte Browser-URLs und der Verlauf öffnen sich auf Anforderung erneut; siehe [Browser-Vorschauen und SideCars](browser-sidecars.md#session-browser).

Das Einstellungsfenster hat keinen separaten Wiederherstellungszustand: Diese Bedienelemente zielen auf das Fenster, das es öffnete. Ist dieses geschlossen oder unbekannt, weil die Einstellungen beim Start wieder geöffnet wurden, folgen sie stattdessen dem zuletzt verwendeten Fenster; eine für ein anderes Fenster vorbereitete Änderung wird nie angewendet, die Bedienelemente zeigen zuerst den Wert des neuen Fensters. Um ein bestimmtes Fenster zu konfigurieren, öffnen Sie die Einstellungen aus diesem Fenster. Projektbezogene Einstellungen verwenden ebenfalls die Location des öffnenden Fensters und bleiben ohne sie nicht verfügbar. Werden die Einstellungen beim Start wieder geöffnet, verbinden sie sich erneut, sobald dieses Projekt fertig geöffnet ist; solange der Ordner noch startet oder in mehreren Tabs geöffnet ist, bleiben sie nicht verfügbar, bis Sie die Einstellungen aus dem gewünschten Fenster öffnen.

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

Unter macOS 14 und neuer verwenden eingebettete WebKit-Vorschauen und SideCars profilbezogene `WKWebsiteDataStore`-Container, die macOS außerhalb der Profilordner verwaltet; ältere macOS-Versionen ohne identifizierte Speicher weichen auf gemeinsamen WebKit-Speicher aus. Verwenden Sie Profilnamen nicht zur sicherheitsbezogenen Kontentrennung. Installierte Version und **Update-Kanal** wählen niemals ein anderes Datenprofil. Nicht paketierte Debug-Builds verwenden ohne explizite Auswahl das Profil `dev`.

## Ein gespeichertes Profil löschen {#delete-profiles}

1. Klappen Sie **Datenprofil** wie oben auf und aktualisieren Sie bei Bedarf die Liste.
2. Wählen Sie die Löschschaltfläche des zu entfernenden Profils. Das geöffnete Profil hat keine.
3. Bestätigen Sie erst nach Sicherung benötigter Entwürfe/Anmeldungen. Prüfen Sie vor Wiederholung Berichte zu unvollständiger Entfernung.

Die Löschung entfernt gespeicherte Tabs, Entwürfe, Layout und zugehörigen Webspeicher/Cache/Anmeldungen dieses Profils, auch bei einem aufgelisteten Profil einer anderen Konfiguration. Sie bewahrt geöffnetes Profil, OpenCode-Unterhaltungen und Projektdateien. Ein geöffnetes Profil oder eines mit unbekanntem Zustand kann nicht gelöscht werden; schließen Sie die relevanten CodeNomad-Fenster, aktualisieren Sie die Liste und versuchen Sie es erneut. Unbekannte Inhalte werden behalten und gemeldet statt pauschal gelöscht.

Unter macOS liegen vom System verwaltete WebKit-Speichercontainer außerhalb der Profilordner. Diese Bereinigung ist nicht rückgängig zu machen: Eine erhaltene native Unterhaltung stellt keinen gelöschten ungesendeten Entwurf wieder her. **Gespeicherten Startzustand löschen** ist die kleinere Aktion, wenn Sie nur das aktuelle Fenster zurücksetzen möchten.

## Zoom und Panel-Geometrie {#zoom-panels}

1. Verwenden Sie **Ansicht → Vergrößern**, **Verkleinern** oder **Originalgröße** (`Ctrl++`, `Ctrl+-`, `Ctrl+0` unter Windows und Linux; `Cmd++`, `Cmd+-`, `Cmd+0` unter macOS).
2. Verwenden Sie **Linke Seitenleiste** und **Rechte Seitenleiste** an den festen äußeren Kopfecken zum Umschalten. Heften/lösen Sie Schubladen, soweit das Layout dies erlaubt.
3. Passen Bedienelemente nicht mehr, verringern Sie den Zoom oder verbreitern das Fenster; schmale Layouts verschieben Bedienelemente in Menüs und schließen Panels, die nicht mehr passen.

Desktop-Hauptfenster erzwingen eine minimale Inhaltsgröße (480 × 360 logische Pixel), und der Anwendungszoom skaliert zwischen 50 % und 200 %. Einstellungs- und Browser-Vorschau-Fenster haben eigene Größenregeln.

Panels behalten eine Mindestbreite für die Unterhaltung (390 Pixel). Ein angedocktes Panel, das nicht mehr passt, schließt sich, das rechte Panel zuerst, und kehrt zurück, sobald das Fenster wieder Platz hat, sofern Sie es nicht geschlossen haben, während es angedockt war; ein Panel, das Sie ohne Platz öffnen, schwebt über der Unterhaltung. Unter 420 Pixeln Unterhaltungsbreite wird die Timeline ausgeblendet und Kopfaktionen verwenden ihr Überlaufmenü; die gespeicherte Timeline-Einstellung bleibt erhalten. Diese Geometrieänderungen verändern weder Prompt-Entwurf noch native Sitzung. Siehe [Einstellungen und Layout](settings.md) und [Browser-Vorschauen und SideCars](browser-sidecars.md).
