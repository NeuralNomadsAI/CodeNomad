# Unterhaltungen

In einer Unterhaltung bitten Sie einen Agenten um etwas und verfolgen seine Arbeit. Sie gehört zu einem Ordner und behält ihren eigenen Agenten, ihr Modell und ihren Entwurf. Die App nennt sie auch Sitzung.

## Eine Unterhaltung starten oder wieder öffnen {#navigate-conversations}

- Um eine zu starten, wählen Sie **Neue Sitzung**. Sie beginnt mit Ihrem Standard-Agenten und Ihren Standard-Berechtigungen.
- Um eine wieder zu öffnen, wählen Sie sie unter **Sitzungen**. Ist die Liste lang, verwenden Sie **Sitzungen suchen...**. Beim Zurückwechseln lesen Sie an derselben Stelle weiter.

Unterhaltungen, die eine Mission oder ein anderes Gerät in diesem Ordner startet, erscheinen automatisch in der Liste. Eine fehlende Unterhaltung gehört vielleicht zu einem anderen Ordner oder Worktree oder ist [archiviert](#archive).

Ist **Vorherigen Zustand wiederherstellen** aktiviert, öffnet die App auf dem Computer und auf Mobilgeräten die Unterhaltung an der gespeicherten Leseposition. Fehlt die Nachricht, sehen Sie die neuesten Nachrichten.

## Schreiben und anhängen {#drafts-attachments}

Schreiben Sie in das Eingabefeld und drücken Sie Enter, um zu senden. Mit Shift+Enter beginnen Sie eine neue Zeile. Beim Wechseln bleibt Ihr Entwurf bei seiner Unterhaltung.

- **Dateien und Bilder von diesem Gerät**: Fügen Sie sie ein, ziehen Sie sie auf das Nachrichtenfeld (auch im Browser) oder wählen Sie **Weitere Aktionen → Datei anhängen…**. Bis zu 10 Dateien und insgesamt 20 MiB.
- **Dateien des Projekts**: Tippen Sie `@` und einen Teil des Namens. Mit `#10-25` hängen Sie nur diese Zeilen an.
- **Ein Agent oder ein Skill**: Tippen Sie `@` und seinen Namen.
- **Teil einer Nachricht**: Markieren Sie den Text, klicken Sie mit der rechten Maustaste und wählen Sie **Als Zitat hinzufügen** oder **Als Code hinzufügen**.

Prüfen Sie vor dem Senden die Anhänge über Ihrem Text. Wird eine Datei abgelehnt, sagt ein Hinweis, warum, und die anderen bleiben erhalten.

### Details zu Entwürfen und Dateien {#draft-details}

- Entwürfe bleiben auf diesem Gerät. Ist **Vorherigen Zustand wiederherstellen** aktiviert, sind auch deren Dateien und Bilder nach einem Neustart der App oder dem Neuladen des Browser-Tabs wieder da.
- `@` findet auch die Bilder, Audio- und Videodateien, die schon am Entwurf hängen, und fügt eine Markierung wie `[Image #1]` ein, damit Sie sagen können, welche Sie meinen.
- Nach `@file#10-25` vervollständigt **Tab** nur den Namen und **Shift+Enter** fügt den Pfad ohne den Text ein. Von einer Datei können bis zu 5 MiB gelesen werden.
- Klicken Sie auf **Bild vergrößern**, um ein Bild zu vergrößern. Die Pfeiltasten zeigen das nächste, **Esc** schließt es.
- **Weitere Aktionen → Prompt-Text löschen** leert den Entwurf.

## Agent, Modell oder Denken ändern {#agent-model-thinking}

Verwenden Sie die Auswahlfelder unter dem Eingabefeld, auch in einem Ordner noch ohne Unterhaltung. Sie können sie jederzeit ändern: Vor der ersten Nachricht gilt die Wahl für die neue Unterhaltung, in einer bestehenden Unterhaltung ab Ihrer nächsten Nachricht bei unverändertem Verlauf.

- **Agent**: wie er arbeitet. Plan und Build sind zum Beispiel Agenten.
- **Modell**: Es erscheinen nur die Modelle, die Sie unter [Anbieter](providers.md#models) sichtbar gelassen haben.
- **Denken**: wie lange das Modell nachdenkt, falls es eine Wahl bietet. Neue Unteragenten verwenden dieselbe Stufe, sofern sie kein eigenes Modell haben.

## Senden, während der Agent arbeitet {#follow-ups}

Sie müssen nicht warten. Eine während der Arbeit gesendete Nachricht trägt den Vermerk **Wird eingeschoben**: Der Agent berücksichtigt sie, während er weiterarbeitet.

Soll sie erst nach der laufenden Arbeit behandelt werden, wählen Sie **Weitere Aktionen → Nachricht einreihen** oder drücken Sie Alt+Enter (Cmd+Shift+Return unter macOS). Damit dies zum Standard wird, aktivieren Sie **Gesendete Prompts in die Warteschlange stellen** unter **Einstellungen → Allgemein**; dasselbe Tastenkürzel schiebt die Nachricht dann ein.

Solange eine Nachricht wartet, können Sie sie kopieren, bearbeiten oder entfernen oder zwischen den beiden Arten wechseln.

Um den Agenten zu stoppen, drücken Sie zweimal Esc oder wählen Sie **Sitzung stoppen**. Was er bereits getan hat, bleibt bestehen. Zeigt eine Nachricht noch **Wird eingeschoben** an, bearbeitet der Agent sie als Nächstes.

## Rückgängig machen, wiederherstellen oder abzweigen {#fork-errors}

- **Rückgängig** geht zum Stand vor einer Ihrer Nachrichten zurück. Wählen Sie an dieser Nachricht **Änderungen bis hierhin rückgängig machen (löscht Nachrichten)** oder tippen Sie `/undo` für die letzte. Ihr Text kehrt ins Eingabefeld zurück, damit Sie ihn ändern können.
- **Wiederholen** stellt wieder her, was Sie rückgängig gemacht haben, bis Sie eine neue Nachricht senden: Wählen Sie **Letzte Nachricht wiederherstellen** oder tippen Sie `/redo`. Dabei werden auch die Dateien auf den Stand vor dem Rückgängigmachen zurückgesetzt; spätere Änderungen daran gehen verloren.
- **Abzweigen** startet an einer Stelle Ihrer Wahl eine neue Unterhaltung und lässt das Original unverändert. Wählen Sie **Nach dieser Nachricht abzweigen (Fork)**.

**Rückgängigmachen stellt auch Dateien wieder her.** Jede Datei, die sich geändert hat, während der Agent nach dieser Nachricht arbeitete, kehrt zum früheren Stand zurück, egal wer sie geändert hat. Auch was Sie oder eine andere Unterhaltung seitdem daran geändert haben, geht verloren. Um zurückzugehen, ohne eine Datei anzurühren, verwenden Sie eine Abzweigung.

Dafür ist ein Git-Repository nötig. In einem Ordner ohne Git bleiben die Dateien, wie sie sind. Ebenso Dateien, die Git ignoriert, und neue Dateien über 2 MiB.

Eine Abzweigung kopiert die Unterhaltung, nicht die Dateien: Beide Unterhaltungen arbeiten im selben Ordner. Um die Dateien zu trennen, verwenden Sie einen [Worktree](projects.md#select-create-worktree).

## Wenn eine Antwort fehlschlägt oder abbricht {#failed-reply}

- **Wiederholung**, mit Countdown: OpenCode versucht es selbst erneut. Warten Sie oder stoppen Sie die Sitzung.
- **Senden fehlgeschlagen**: Ihr Text steht noch im Eingabefeld. Lesen Sie den Fehler und senden Sie erneut.
- **Verbindung wird hergestellt**: CodeNomad holt den Stand nach. Nichts wird doppelt gesendet.
- **Als Entwurf behalten**: CodeNomad konnte nicht bestätigen, dass Ihre Nachricht angekommen ist. Wählen Sie dies, um es zu prüfen. Sobald CodeNomad bestätigt, dass OpenCode sie nie erhalten hat, können Sie erneut senden.

Ein fehlgeschlagener Agent hat vielleicht schon Dateien geändert. Sehen Sie unter [Dateien](files.md) nach, bevor Sie erneut fragen.

## Befehle verwenden {#commands-shell}

Tippen Sie `/`, um die verfügbaren Befehle zu sehen:

- `/compact`: fasst die Unterhaltung zusammen, um Kontext freizugeben. Frühere Nachrichten bleiben lesbar.
- `/undo` und `/redo`: zurück und wieder vorwärts.
- `/btw`: [eine Frage nebenbei stellen](#side-question).
- `/goal` und `/automation`: [bis zu einem Ergebnis weitermachen](#goal) oder [später ausführen](#automations), wenn Ihr OpenCode diese Befehle anbietet.
- Ihre eigenen [benutzerdefinierten Befehle](integrations.md).

### Selbst einen Shell-Befehl ausführen {#shell-mode}

Tippen Sie `!` in das leere Eingabefeld und dann Ihren Befehl. Er läuft sofort im Ordner der Unterhaltung, und seine Ausgabe wird Teil der Unterhaltung. Mit Esc verlassen Sie den Modus, ohne etwas auszuführen.

### Nebenbei fragen mit /btw {#side-question}

Senden Sie `/btw` und Ihre Frage, während der Agent arbeitet. Die Antwort öffnet sich in einem eigenen Fenster und wird nicht Teil der Unterhaltung. Das Modell antwortet aus der Unterhaltung heraus, kann aber keine Werkzeuge verwenden und keine Dateien ändern. Kopieren Sie, was Sie behalten möchten: Das Fenster wird geleert, wenn Sie zu einer anderen Unterhaltung wechseln.

## Auf ein Ziel hinarbeiten {#goal}

Senden Sie `/goal` und das gewünschte Ergebnis, zum Beispiel `/goal Make every test pass`. Der Agent macht Runde um Runde weiter, bis OpenCode das Ziel als erreicht beurteilt.

**Status** zeigt das Ziel, seinen Fortschritt und Schaltflächen zum Pausieren, Fortsetzen oder Löschen. OpenCode pausiert es auch, wenn Sie die Sitzung stoppen, wenn ein Lauf fehlschlägt oder nicht mehr vorankommt, wenn die Höchstzahl an Runden erreicht ist oder wenn OpenCode neu startet. Setzen Sie es fort, um weiterzumachen.

Für längere Arbeit, die auf mehrere Agenten verteilt wird, verwenden Sie eine [Mission](missions.md).

## Etwas später oder wiederholt ausführen {#automations}

Bitten Sie den Agenten oder verwenden Sie `/automation`, zum Beispiel um jede Stunde einen Build zu prüfen. Das Ergebnis erscheint in dieser Unterhaltung.

**Status** listet die Automationen der Unterhaltung auf. Dort können Sie eine sofort ausführen, pausieren, ändern oder löschen. Automationen, die einen Befehl ausführen oder auf ein Ereignis warten, werden über den Agenten geändert.

Eine Automation gehört zu einer Unterhaltung. Für wiederholte Arbeit, die einen Plan und mehrere Agenten braucht, verwenden Sie eine [geplante Mission](missions.md#daily-schedules).

## Sehen, was im Hintergrund läuft {#background-jobs}

Öffnen Sie **Status** im rechten Panel:

- **Hintergrundaufgaben**: Unteragenten, Bilder und Videos, die für diese Unterhaltung in Arbeit sind. Wählen Sie einen Eintrag für Details oder wählen Sie **Stoppen**.
- **Hintergrund-Shells**: Befehle, die in diesem Ordner noch laufen, etwa ein Entwicklungsserver. Klicken Sie auf einen, um seine Ausgabe zu lesen. **Stoppen und entfernen** beendet den Befehl.

Um einen Agenten zu befreien, der auf einen langen Befehl wartet, drücken Sie Ctrl+B (Cmd+B unter macOS): Der Befehl läuft im Hintergrund weiter.

## Dateien öffnen, die ein Agent nennt {#open-files-from-replies}

Klicken Sie in einer Antwort auf eine Datei, um sie in CodeNomad zu lesen. Dateien außerhalb des Projekts sind schreibgeschützt. Lokale Ordner und nicht darstellbare Dateien öffnet die Desktop-App über das System.

[Extern öffnen](browser-sidecars.md#links) verwendet bei lokalen Dateien das Original. Bei entfernten Dateien entsteht nur dabei eine Kopie: auf dem Desktop unter **Downloads/CodeNomad**, auf dem Telefon über das Teilen-Menü oder im Browser über **Kopie herunterladen** im Menü des Links. Änderungen an der Kopie lassen das Original unverändert.

## Unterhaltungen organisieren {#organize}

### Die Liste lesen {#session-list}

Ein Agent kann einen Teil seiner Arbeit an einen Unteragenten weitergeben, der unter der ersten eine eigene Unterhaltung erhält. Mit dem Pfeil blenden Sie diese Untersitzungen ein oder aus.

- Als **Arbeitet** markierte Unterhaltungen und solche, die gerade komprimiert werden, sind beschäftigt.
- Eine Unterhaltung, die Ihre Antwort braucht, steht zuoberst in der Liste.
- **Bereit** bedeutet, dass der Agent seit Ihrem letzten Blick fertig geworden ist. Das Öffnen der Unterhaltung entfernt die Markierung.
- **Unterbrochen** bedeutet, dass die Arbeit vor ihrem Ende abgebrochen ist. Klicken Sie auf die Markierung, um sie zu entfernen.

Um viele Markierungen zu entfernen, ziehen Sie mit der Maus darüber oder klicken Sie mit der rechten Maustaste auf einen Pfeil und wählen Sie **Als gelesen markieren**.

Sie können nach Worktree oder nach **Hauptsitzungen** und **Untersitzungen** filtern und nach **Aktivität**, **Erstellt**, **Name** oder **Worktree** sortieren. Die gewählte Sortierung bleibt auch nach dem Schließen der Filterleiste aktiv. In Suchergebnissen ziehen Sie über die Kontrollkästchen, um mehrere Unterhaltungen auszuwählen. **Zurück** und **Vorwärts** führen zu den besuchten.

Untersitzungen werden in der Liste aufgeklappt, sobald sie zu arbeiten beginnen. Damit sie geschlossen bleiben, deaktivieren Sie **Untersitzungen automatisch aufklappen** unter **Einstellungen → Allgemein**.

### Favoriten {#favorites}

Bewegen Sie den Mauszeiger über eine Unterhaltung und wählen Sie den Stern. Favoriten stehen zuoberst in der Liste, und die Bereinigung behält sie.

### Archivieren {#archive}

Wählen Sie **Sitzung archivieren**, um eine Unterhaltung aus der Liste zu entfernen, ohne etwas zu löschen. Um sie wiederzufinden, öffnen Sie **Sitzungen suchen...**, wählen Sie **Archivierte Sitzungen** und dann **Sitzung wiederherstellen**.

### Exportieren {#export-conversation}

Öffnen Sie die Befehlspalette und wählen Sie **Unterhaltung exportieren (JSON)**. **Vertrauliche Daten teilweise ausblenden** ist aktiviert: Es verbirgt vieles, aber nicht alles. Lesen Sie die Datei daher, bevor Sie sie weitergeben. Eine Antwort, die noch geschrieben wird, fehlt darin.

### Importieren {#import-conversation}

Wählen Sie in der Befehlspalette **Unterhaltung importieren…** und dann die exportierte Datei. Sie wird im aktuellen Projekt mit Ihren eigenen Berechtigungen, Ihrem Agenten und Ihrem Modell geöffnet. Dateien sind in beide Richtungen auf 32 MiB begrenzt.

## Was Nachrichten anzeigen {#message-display}

Antworten zeigen formatierten Text, Code, Diffs, Bilder und Mathematik. Bei Denkschritten und Werkzeugen steht, wie lange sie gedauert haben. Für mehr oder weniger Details verwenden Sie **Nachrichteninhalt**: Er blendet nur aus und löscht nie. Seine Voreinstellung **Alles** ergänzt die Tokens und Kosten jeder Antwort.

Wählen Sie eine Denk- oder Werkzeugzeile aus, um sie aufzuklappen; gruppierte Denkzeilen zeigen Gesamtdauer und Schrittanzahl. Auf dem Desktop ersetzt das Überfahren oder Fokussieren einer Werkzeugzeile Status und Dauer durch die Aktionsschaltflächen (bei laufenden Werkzeugen bleibt die Hintergrundaktion sichtbar). Auf Touchscreens, schmalen Bildschirmen oder bei schwebendem Bereich tippen Sie am Zeilenende auf **⋯** für Aktionen, während Status und Dauer sichtbar bleiben. Auf kompakten Bildschirmen zeigen abgeschlossene und laufende Werkzeugzeilen nur Symbol und Dauer; Fehler und ausstehende Zeilen behalten ihre Beschriftung.

### Diagramme {#mermaid}

Agenten können Diagramme mit Mermaid zeichnen. Mit **Quelltext anzeigen** lesen Sie den Text dahinter. Diagramme werden auf Ihrem Gerät gezeichnet. Sehr große sowie Architektur-, Kanban- und Netzwerkpaket-Diagramme zeigen nur ihren Quelltext.
