# Fragen und Berechtigungen

Ein Agent hält an, wenn er Ihre Antwort braucht: eine Frage, ein Formular zum Ausfüllen oder eine Berechtigung zum Freigeben. Die Anfrage erscheint direkt über dem Eingabefeld.

## Eine Anfrage finden {#request-dock}

1. Wählen Sie eine Unterhaltung, die mit **Eingabe erforderlich** oder **Berechtigung erforderlich** markiert ist, oder klicken Sie auf die offenen Anfragen des Projekts.
2. Lesen Sie, was gefragt wird und welche Unterhaltung fragt.
3. Beantworten Sie sie. Bei mehreren Anfragen verwenden Sie **Vorherige Anfrage** und **Nächste Anfrage**.

Eine Anfrage aus einer anderen Unterhaltung ist zunächst eingeklappt: Klappen Sie sie auf, um zu antworten, ohne Ihre zu verlassen, oder wählen Sie **Unterhaltung anzeigen**, um dorthin zu wechseln. **Anfragen einklappen** blendet sie nur aus: Nichts wird beantwortet oder abgelehnt.

## Eine Frage oder ein Formular beantworten {#answer-questions-forms}

1. Füllen Sie die Felder aus oder wählen Sie eine Option. Bei manchen Fragen können Sie eine eigene Antwort eintippen.
2. Wählen Sie **Absenden**. **Abbrechen** sagt dem Agenten, dass Sie nicht antworten werden.

Fragen erscheinen auch unter **Direkt** sowie in Telegram, Discord oder Slack, wenn diese [verbunden](direct.md#chat-apps) sind. Eine Antwort an einer Stelle schließt die Frage überall. Eine Frage, die gestellt wurde, während der CodeNomad-Server getrennt war, bleibt nur in CodeNomad. Manche Formulare haben **Externes Formular öffnen**; das führt in Ihrem Browser weiter.

### Tastenkürzel und Details {#question-keys}

- Außerhalb eines Textfelds wählt `1` bis `9` eine Option. Bei einer einzelnen Frage mit Einfachauswahl wird damit abgesendet.
- `Shift+Enter` wählt aus, ohne abzusenden. `Enter` geht weiter oder sendet ab, sobald alles beantwortet ist.
- In der eigenen Antwort fügt `Enter` eine Zeile ein, und `Ctrl+Enter` (`Cmd+Enter` unter macOS) sendet ab.
- Direkt nach dem Erscheinen einer Frage reagieren die Sendetasten erst nach einem Moment, damit Sie nicht versehentlich antworten.
- Bei Mehrfachauswahl trennen Sie eigene Werte mit Kommas.

## Eine Berechtigung erteilen oder ablehnen {#permission-decisions}

Aus einem Direkt-Thread oder einer Chat-App lässt sich keine Berechtigung erteilen.

1. Lesen Sie den Befehl oder die Aktion und bei einer Dateiänderung den Bereich **Angefordertes Diff**.
2. Wählen Sie **Einmalig erlauben** oder **Ablehnen**. Bei **Ablehnen** können Sie schreiben, was stattdessen zu tun ist.

| Wahl | Wirkung |
| --- | --- |
| **Einmalig erlauben** | Erlaubt nur diese Anfrage. |
| **Immer erlauben** | Erlaubt auch spätere passende Anfragen, so wie OpenCode sie speichert. Wird nur angezeigt, wenn möglich. Lesen Sie, was davon abgedeckt ist. |
| **Ablehnen** | Lehnt diese Anfrage ab. Bereits Erledigtes wird nicht rückgängig gemacht. |

Hat die Anfrage den Fokus, erlaubt `y` einmalig, `Shift+A` immer, und `n` oder `Esc` lehnt ab.

Ein langes Diff hat mehrere Seiten: Zustimmen können Sie erst, wenn Sie bis zur letzten gelesen oder alles kopiert haben. Schlägt eine Antwort fehl, warten Sie, bis die Anfrage aktualisiert ist, bevor Sie erneut antworten.

### Geplante Aufgaben und Veröffentlichungen {#protected-permission-details}

Manche Anfragen zeigen nur eine Zusammenfassung: die einer geplanten Aufgabe, die unbeaufsichtigt läuft, und die zum Veröffentlichen eines Artefakts. Wählen Sie **Details laden** und prüfen Sie dann:

- bei einer geplanten Aufgabe den Zeitplan und den genauen Befehl oder Code mit seinen Werkzeugen;
- bei einer Veröffentlichung die **Sichtbarkeit** (**Lokal**, **Privat** oder **Öffentlich**), den Titel, den Anbieter und das Ziel.

Sie können zustimmen, sobald die Details geladen sind und Sie bei einem langen Befehl die letzte Seite erreicht haben. Sind die Details nicht verfügbar, können Sie nur **Ablehnen**.

## Frühere Entscheidungen prüfen {#permission-receipts}

Suchen Sie **Berechtigungsentscheidungen** neben der betreffenden Antwort oder **Berechtigungsentscheidungen der Sitzung** für die übrigen. Wählen Sie **Weitere Entscheidungen laden**, solange es angezeigt wird.

Wenn Sie zu einer Unterhaltung zurückkehren, behält CodeNomad beim Laden der Entscheidungen Ihre Leseposition bei. Wenn Sie scrollen, bleibt die neue Position erhalten.

Diese Einträge sind nur zum Lesen. Suche, Kopieren und Export lassen sie aus, und mit dem Löschen der Unterhaltung werden sie entfernt. Entscheidungen, die fielen, während CodeNomad nicht lief, können fehlen.

## Festlegen, wie oft gefragt wird {#conversation-mode}

Öffnen Sie **Status → Berechtigungen** und wählen Sie einen Modus für die Unterhaltung:

- **Autonom**: folgt den Berechtigungsregeln von OpenCode.
- **Beaufsichtigt**: fragt zusätzlich, bevor der Agent Dateien bearbeitet oder Shell-Befehle ausführt.

Der beaufsichtigte Modus ist keine Sandbox. Für das Lesen von Dateien, den Zugriff außerhalb des Projekts und MCP-Werkzeuge gelten weiter eigene Regeln, Ablehnungsregeln bleiben wirksam, und gespeicherte Freigaben mit **Immer erlauben** zählen weiterhin.

Der Modus gilt auch im OpenCode-Terminal. Ihre OpenCode-Konfigurationsdateien ändern sich nicht.

- Unteragenten teilen den Modus ihrer Hauptunterhaltung. Bereits laufende behalten ihre Regeln.
- Eine Abzweigung hat ihren eigenen Modus.
- Ist der Modus nicht bestätigt, wählen Sie **Berechtigungen neu laden**.

Den Modus neuer Unterhaltungen legen Sie in den [Einstellungen](settings.md#new-conversation-permissions) fest.

## Ihre „Immer erlauben“-Regeln ansehen {#saved-rules}

Öffnen Sie unter **Status → Berechtigungen** die **Regeln für „Immer erlauben“**, um zu lesen, was Sie für das Projekt freigegeben haben. Die Liste lässt sich dort nicht bearbeiten. **Gespeicherte Regeln neu laden** liest sie erneut ein. Das geht auch ohne geöffnete Unterhaltung und folgt sonst dem Worktree der geöffneten.

## Wenn eine Anfrage fehlt {#request-recovery}

1. Prüfen Sie, ob CodeNomad mit demselben Server und Projekt verbunden ist.
2. Warten Sie: CodeNomad fragt OpenCode von selbst erneut nach offenen Anfragen.
3. Erscheint **Wartende Fragen fehlen möglicherweise**, starten Sie CodeNomad neu.

Anfragen liegen in OpenCode: Ein Neustart oder Neuladen kann sie verwerfen. Siehe [Fehlerbehebung](troubleshooting.md).
