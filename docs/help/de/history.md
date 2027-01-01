# Verlauf, Suche und Bereinigung

Finden Sie alles, was früher gesagt wurde, springen Sie dorthin und räumen Sie auf, was Sie nicht brauchen. Inhalte ausblenden, komprimieren und löschen sind [drei verschiedene Dinge](#operation-reference).

Um den Verlauf zu lesen und aufzuräumen, muss CodeNomad auf demselben System wie OpenCode laufen. Läuft OpenCode in WSL oder auf einem anderen Computer, führen Sie CodeNomad auch dort aus.

## Frühere Nachrichten durchsuchen {#full-history-search}

1. Öffnen Sie oben in der Unterhaltung **Chat-Verlauf durchsuchen** oder drücken Sie Ctrl+F (Cmd+F unter macOS).
2. Wählen Sie **Gesamte Sitzung** für diese Unterhaltung oder **Gesamter Arbeitsbereich** für das Projekt.
3. Tippen Sie mindestens drei Zeichen und wählen Sie dann ein Ergebnis.

Aktivieren Sie **Werkzeuge und Denkblöcke einbeziehen**, um auch diese zu durchsuchen. Ein Ergebnis aus einer anderen Unterhaltung öffnet eine Vorschau: Wählen Sie **In Sitzung öffnen**, um dorthin zu wechseln.

### Details und Grenzen {#search-details}

- **Gesamte Sitzung** findet die exakte Wortfolge, neueste zuerst. **Weitere Ergebnisse** zeigt ältere.
- **Gesamter Arbeitsbereich** ordnet bis zu 40 Ergebnisse aus dem Projekt und seinen Worktrees nach Relevanz und verwendet bis zu sechs Wörter. Durchsucht werden die neuesten 16.384 Nachrichten jedes Ordners; **Weiter zurück suchen** prüft ältere.
- Sehen Sie **Neue Suche starten**, ist die Suche veraltet: Wählen Sie diese Schaltfläche.

## In einer langen Unterhaltung springen {#timeline-navigation}

Die **Nachrichten-Zeitleiste** zeigt die gesamte Unterhaltung. Fahren Sie mit der Maus über eine Markierung, um einen Auszug zu sehen, und klicken Sie darauf, um dorthin zu springen. Die Pfeile führen zur ersten und zur neuesten Nachricht.

- Werkzeugmarkierungen folgen **Nachrichteninhalt**: Ein ausgeblendetes Werkzeug hat keine, außer es wartet auf eine Berechtigung.
- Subagent-Markierungen nutzen ein dezentes Robotersymbol. Beim Überfahren einer Subagent-Markierung (geladen oder weiter oben im Verlauf) erscheinen Prompt und verfügbares Endergebnis; geladene Werkzeugmarkierungen zeigen Aufrufdetails und Ausgabe.
- Über das Zeitleisten-Symbol rechts in jeder Denk-, System- oder Werkzeugzeile in **Nachrichteninhalt** lassen sich die Markierungen ein- oder ausblenden. Ist die Zeile ausgeblendet oder die Zeitleiste in den Einstellungen deaktiviert, ist der Schalter deaktiviert und behält die Auswahl.
- Benutzernachrichten, Assistentenantworten, Komprimierungen und wartende Anfragen bleiben immer auf der Zeitleiste.
- Eine eingeklappte Werkzeuggruppe zeigt eine Markierung, wenn ein Mitglied aktiv ist; benannte Voreinstellungen halten alle aktiv, und eine Änderung wechselt zu **Benutzerdefiniert**, das die Auswahl speichert und wiederherstellt.
- Ist die Unterhaltung zu schmal, wird die Zeitleiste ausgeblendet.
- Um die Pfeile unter die Zeitleiste zu verschieben, verwenden Sie **Pfeile für erste/neueste Nachricht unter der Zeitleiste anzeigen** unter **Einstellungen → Allgemein**.

## Ausblenden, komprimieren oder löschen {#operation-reference}

| Ziel | Verwenden | Was passiert |
| --- | --- | --- |
| Weniger lesen | **Nachrichteninhalt** | Blendet aus oder klappt ein. Nichts wird gelöscht. |
| Kontext freigeben | [**Sitzung komprimieren**](#compact-session) | Fasst für das Modell zusammen. Alte Nachrichten bleiben lesbar. |
| Technische Ausgabe einer Antwort entfernen | **Weitere Aktionen → Tools und Denkprozesse aus dieser Antwort entfernen** | Endgültig gelöscht. Der Schlusstext bleibt. |
| Eine ganze Unterhaltung aufräumen | [**Sitzungs-Tools und Denkprozesse entfernen**](#technical-cleanup) | Endgültig gelöscht. |
| Eine Unterhaltung entfernen | [**Sitzung löschen**](#delete-scrub) | Endgültig gelöscht. |

**Nachrichteninhalt** gilt für alle Unterhaltungen. Wählen Sie **Nichts**, **Minimal**, **Ausgewogen** oder **Alles** und passen Sie dann jede Zeile an. **Werkzeuggruppen** fasst Werkzeugaufrufe zusammen. Eine sehr lange Nachricht oder Ausgabe wird auf dem Bildschirm gekürzt: **Alles anzeigen** oder **{count} weitere anzeigen** blendet sie ein.

## Prüfen, wie voll der Kontext ist {#context-usage}

Klicken Sie oben in der Unterhaltung auf die Kontextanzeige, um **Kontextnutzung** zu öffnen. **Aktualisieren** liest die Werte neu ein.

- **Fenster**: die Größe des letzten Prompts und das Limit des Modells.
- **Geschätzte Aufteilung**: was den Kontext füllt, ungefähr.
- **Cache und Komprimierung**: was aus dem Cache gelesen wurde.
- **Letzte Schritte**: wie sich die Größe verändert hat.

Liefert Ihr OpenCode diese Werte nicht, sagt das Fenster das.

## Eine Unterhaltung komprimieren {#compact-session}

Öffnen Sie die Befehlspalette und führen Sie **Sitzung komprimieren** aus oder tippen Sie `/compact`. Der Agent arbeitet ab einer Zusammenfassung weiter. Frühere Nachrichten bleiben durchsuchbar. Erscheint **Komprimierung fehlgeschlagen**, lesen Sie den Grund, bevor Sie es erneut versuchen.

## Werkzeuge und Denkprozesse entfernen {#technical-cleanup}

Damit wird eine umfangreiche Unterhaltung kleiner, indem Daten endgültig gelöscht werden. Das lässt sich nicht rückgängig machen.

1. Führen Sie **Sitzungs-Tools und Denkprozesse entfernen** über die Befehlspalette aus.
2. Lassen Sie **Denkprozesse** und **Tools** markiert oder entfernen Sie eine der beiden Markierungen.
3. Wählen Sie **Entfernen**.

**Alle Nachrichten vor den neuesten 64 MB** ist standardmäßig aus. Ist die Option aktiviert, werden auch ältere Wortwechsel gelöscht, Ihre Prompts eingeschlossen. Prüfen Sie vor der Bestätigung die Zahl der Nachrichten.

Die Schlussantworten bleiben. Unfertige, geänderte oder sehr große Nachrichten (über 16 MB) werden übersprungen. Was OpenCode für seine Zusammenfassung braucht, bleibt erhalten; es können also mehr als 64 MB übrig bleiben. Schlägt ein späterer Schritt fehl, bleibt das bereits Gelöschte gelöscht.

## Unterhaltungen löschen und aufräumen {#delete-scrub}

**Sitzung löschen** entfernt nach Ihrer Bestätigung eine Unterhaltung und ihre Untersitzungen. Das lässt sich nicht rückgängig machen. Um sie nur aus der Liste zu nehmen, [archivieren Sie sie](conversations.md#archive).

Um leere Unterhaltungen zu entfernen, führen Sie **Sitzungen bereinigen** über die Befehlspalette aus. Entfernt werden nur leere, inaktive ohne Untersitzungen; Favoriten bleiben erhalten. CodeNomad tut das auch, wenn Sie eine Unterhaltung erstellen; das können Sie in den [Einstellungen](settings.md#advanced) abschalten.

Wird eine Unterhaltung mit ungesendetem Text aufgeräumt, finden Sie Text und Dateien im Eingabefeld einer neuen Unterhaltung.

Das Löschen von Unterhaltungen macht weder Commits noch Dateiänderungen rückgängig. Um zurückzugehen, siehe [Rückgängigmachen](conversations.md#fork-errors).
