# Fragen und Berechtigungen

Native Fragen, Forms und Berechtigungsanfragen werden im Unterbrechungsdock direkt über dem Eingabefeld beantwortet, nicht in wartenden Werkzeugkarten im Verlauf.

## Anfrage finden und Quelle prüfen {#request-dock}

1. Wählen Sie eine Unterhaltung mit **Eingabe erforderlich** / **Berechtigung erforderlich** oder klicken Sie auf das Projekt-Anfrageabzeichen, um das Dock an Ort und Stelle zu öffnen.
2. Lesen Sie Anfrageart, Unterhaltungstitel und Herkunft vor dem Aufklappen oder Beantworten.
3. Verwenden Sie bei mehreren wartenden Anfragen **Vorherige Anfrage** / **Nächste Anfrage**. Verwenden Sie **Unterhaltung anzeigen** nur, wenn Sie zur Quelle navigieren möchten.

| Herkunft | Bedeutung und Verhalten |
| --- | --- |
| Geöffnete Unterhaltung | Ihre Anfrage kann normal aufgeklappt werden |
| Subagent mit **Aus …**-Elternangabe | Rekursive Nachfahren der geöffneten Unterhaltung gehören zum lokalen Kontext; die Elternherkunft bleibt sichtbar |
| Andere Unterhaltung | Beginnt als kompakte Vorschau; ausdrücklich aufklappen, um ohne Verlassen der aktuellen Unterhaltung zu antworten |
| Projektanfrage / Dienstanfrage | Ein Form kann ohne zugehörige Unterhaltung sein; es wird kein erfundener Unterhaltungslink angezeigt |

**Anfragen einklappen** verbirgt den Inhalt; es verweigert, storniert oder beantwortet nichts. Ein aufgeklappter Editor verkleinert das Eingabefeld vorübergehend auf seine Mindesthöhe, ohne gespeicherte Größe oder Entwurf zu ändern. Sein Inhalt scrollt unabhängig von den festen Antwortaktionen.

## Fragen und Forms beantworten {#answer-questions-forms}

1. Klappen Sie die gewünschte Anfrage auf und füllen Sie die Felder aus oder wählen Sie angebotene Antworten.
2. Wenn ein Auswahlfeld eigene Antworten erlaubt, erscheint ein zusätzliches Feld für Ihre eigene Antwort. Bei einer nativen Frage mit Einfachauswahl wächst es über mehrere Zeilen und behält Zeilenumbrüche sowie Kommas wie eingegeben bei. Bei einem Mehrfachauswahlfeld trennen Sie eigene Werte durch Kommas. Beantworten Sie jede Pflichtfrage.
3. Wählen Sie **Absenden**; verwenden Sie **Abbrechen** bei einer Frage oder einem Form nur, wenn Sie diesen nativen Abbruch beabsichtigen.

Native Fragen der Agenten erscheinen auch unter **Direkt** im Thread ihrer Unterhaltung: Füllen Sie dort dieselben Felder aus und wählen Sie **Absenden**. Eine Antwort oder ein Abbruch an einer Stelle schließt die Frage an beiden. Eine Frage, die bei gestopptem CodeNomad-Server gestellt wurde, erscheint nur im Dock.

Außerhalb von Textfeldern einer aufgeklappten nativen Frage wählt `1`–`9` eine Option: Bei einer einzelnen Frage mit Einfachauswahl sendet die Ziffer sofort, bei Mehrfachauswahl schaltet sie eine Option um, und die nächste Ziffer fokussiert das eigene Antwortfeld. `Umschalt+Eingabe` wählt oder schaltet ohne Absenden um, und `Eingabe` geht weiter oder sendet, sobald jede Frage beantwortet ist. Im eigenen Antwortfeld einer Frage mit Einfachauswahl fügen `Eingabe` und `Umschalt+Eingabe` eine neue Zeile ein, und `Strg+Eingabe` / `Cmd+Eingabe` sendet aus jedem Feld. Nach dem Eintreffen, Ersetzen oder erneuten Öffnen einer Frage wird das Absenden per Tastatur 800 ms lang ignoriert, sofern Sie nicht vorher bewusst im Dock interagieren. Zeigersteuerung, Berechtigungen und andere Forms bleiben unverändert.

Native Fragetexte stellen einfaches, schreibgeschütztes Markdown (Hervorhebungen, Listen, Zitate, Inline-Code und einfache Codeblöcke) bis 10.000 Zeichen dar; der Text bleibt zum Kopieren als Klartext auswählbar, ohne interaktive Links, Kontrollkästchen oder externe Medien. Texte mit Links, Bildern, Tabellen, rohem HTML, Diagrammen oder größerem Umfang erscheinen vollständig als Klartext; andere Forms bleiben Klartext.

Teilantworten und Ablehnungsentwürfe überstehen Warteschlangenaktualisierungen und Unterhaltungsnavigation im laufenden Client. Sie sind keine übermittelte Entscheidung und garantieren keine Wiederherstellung nach dem Löschen von Client-Daten.

Einige Forms bieten **Externes Formular öffnen** für einen Browser-Ablauf. Folgen Sie den Anweisungen und kehren Sie zum Status zurück, statt eine geöffnete Seite als erfolgreiche Antwort zu betrachten. Beliebige Anbieter-/Authentifizierungs-Forms sind nicht zwangsläufig Unterhaltungsartefakte.

Abgeschlossene native Fragewerkzeuge zeigen Frage, ausgewählte Antwort, Optionsbeschreibungen und unveränderten eigenen Text im Verlauf. **Andere Optionen** hält nicht ausgewählte Alternativen verfügbar. Diese abgeschlossenen Ergebnisse sind vom aktiven Dock getrennt.

## Berechtigung erlauben oder ablehnen {#permission-decisions}

1. Lesen Sie den angeforderten Vorgang, die Ressourcen und gegebenenfalls **Angefordertes Diff**. Prüfen Sie, welche Unterhaltung die Entscheidung erhält.
2. Geben Sie optional eine Begründung für die Ablehnung oder eine sicherere Alternative ein.
3. Wählen Sie **Einmalig erlauben** oder **Ablehnen**. **Immer erlauben** erscheint, wenn die Anfrage das Speichern einer Genehmigung zulässt.

| Auswahl | Native Wirkung | Sicherheitsgrenze |
| --- | --- | --- |
| Einmalig erlauben | Genehmigt diese Berechtigungsanfrage | Keine pauschale Genehmigung unabhängiger zukünftiger Vorgänge |
| Immer erlauben | Sendet die native dauerhafte Genehmigung für passende Anfragen im geltenden Sitzungskontext | Kein CodeNomad- oder betriebssystemweiter Vertrauensschalter; prüfen Sie die autorisierte Ressource/das Muster |
| Ablehnen | Verweigert die Anfrage mit optionalem Feedback | Macht vor dieser Anfrage ausgeführte Arbeit nicht rückgängig |

Eine Genehmigung kann die Werkzeugausführung sofort freigeben. Diff-/Lesegrenzen und die Prüfung der Quellenidentität können eine Genehmigung verhindern, wenn der angeforderte Inhalt nicht überprüft werden kann. Aktualisieren und prüfen Sie die tatsächliche Anfrage vor der Genehmigung.

Erledigt ein anderer Client eine Anfrage, kann sie hier verschwinden. Warten Sie nach einer Zeitüberschreitung oder fehlgeschlagenen Antwort, bis das Dock die offene Anfrage aktualisiert hat, bevor Sie entscheiden, ob Sie noch einmal antworten.

### Geschützte Automatisierungs- und Veröffentlichungsdetails prüfen {#protected-permission-details}

Geschützte Anfragen für geplante unbeaufsichtigte Automatisierungen und Artefakt-Veröffentlichungen zeigen zunächst nur ihre Zusammenfassung (Vorgang, Ressourcen und gegebenenfalls **Bereich für „Immer erlauben“**). Klappen Sie das Dock auf und wählen Sie **Details laden** (oder nach einem Ladefehler **Erneut versuchen**), um die vollständigen Prüfdetails bei Bedarf abzurufen. Beim Einklappen des Docks, Wechseln der Anfrage, Aktualisieren, Trennen der Verbindung oder Ablehnen werden die geladenen Details wieder entfernt.

- **Unbeaufsichtigte Automatisierungen** zeigen den Hinweis **Geplante unbeaufsichtigte Ausführung**, den Namen unter **Automatisierung**, den **Auslöser** (`at`, `every` oder `cron` samt Zeitzone, sofern gesetzt) sowie entweder den genauen **Shell-Befehl** oder den genauen **Code** zusammen mit allen angegebenen **Werkzeugen**. Lange Befehle oder langer Code werden in Seiten aufgeteilt (**Vorherige Seite** / **Nächste Seite**) mit eigener Aktion **Befehl kopieren** / **Code kopieren**, getrennt von jedem **Angefordertes Diff**. Drücken Sie `Tab`, um den Fokus auf den Befehl, den Code, eine lange Werkzeugliste oder das Diff zu setzen, und scrollen Sie die angezeigte Seite mit den Pfeiltasten oder `Page Up`/`Page Down`.
- **Artefakt-Veröffentlichungen** zeigen **Sichtbarkeit** (**Lokal**, **Privat** oder **Öffentlich**), **Titel**, **Anbieter** und **Ziel**.

Sobald die Details geladen sind, werden **Einmalig erlauben** und **Immer erlauben** verfügbar. Wenn Befehl, Code oder Diff mehrere Seiten umfassen, gehen Sie zuerst bis zur letzten Seite oder kopieren Sie den vollständigen Text. Wenn Details nicht verfügbar sind, können Sie nur **Ablehnen**, mit optionalem Feedback.

## Berechtigungsbelege lesen {#permission-receipts}

1. Suchen Sie **Berechtigungsentscheidungen** neben dem zugehörigen Verlaufsinhalt, auch bei ausgeblendeten nativen Werkzeugkarten.
2. Öffnen Sie für Entscheidungen ohne Quellnachricht **Berechtigungsentscheidungen der Sitzung**.
3. Wählen Sie **Weitere Entscheidungen laden**, solange die Schaltfläche angezeigt wird, auch wenn eine Seite keine Belege hinzufügt. Verwenden Sie nach einem Lesefehler **Erneut versuchen**.

Belege erfassen bekannte Anfragen und Ressourcen, die bestätigte Entscheidung sowie verfügbare Gründe und Herkunft. **Entscheidung in CodeNomad** und **Automatische Entscheidung** kennzeichnen Antworten aus diesen Quellen. **Native Entscheidung** erfasst eine in OpenCode beobachtete Antwort auf eine Berechtigungsanfrage.

Belege sind schreibgeschützte CodeNomad-Anmerkungen, keine nativen Nachrichten oder Berechtigungsregel-Editoren. Sie sind von nativer Vollverlaufssuche, Nachrichtenkopie und Export ausgeschlossen. Sie können während CodeNomads Offline-Zeit verpasste Entscheidungen nicht rekonstruieren; ein erfolgreiches Werkzeugergebnis ersetzt keinen fehlenden Beleg. Eine Sitzungslöschung entfernt deren Belege.

## Berechtigungsmodus für Unterhaltungen {#conversation-mode}

Wählen Sie eine Unterhaltung, öffnen Sie **Status → Berechtigungen** und klicken Sie auf einen Modus. Der eingeklappte Abschnitt zeigt den zuletzt bekannten Modus an.

- **Autonom** — Befolgt die Berechtigungsregeln von OpenCode.
- **Beaufsichtigt** — Fragt vor Dateiänderungen und Shell-Befehlen des Agenten nach. Globale Verbote sowie Verbote für das Projekt und die Unterhaltung bleiben für diese Aktionen wirksam; Erlaubnisregeln führen zu einer Anfrage. Passende, von OpenCode gespeicherte Genehmigungen über **Immer erlauben** gelten weiterhin.

Beide Modi nutzen die Sitzungsregeln von OpenCode, auch in dessen Terminaloberfläche, wenn Sie dort dieselbe Unterhaltung im selben Dienst öffnen. Der Wechsel zu **Autonom** entfernt nur die für die Beaufsichtigung hinzugefügten Regeln. Die OpenCode-Konfigurationsdateien bleiben unverändert. CodeNomad genehmigt in keinem Modus Anfragen automatisch.

Im Modus **Beaufsichtigt** gelten für Lesevorgänge, Zugriffe außerhalb des Projekts und MCP-Werkzeuge weiterhin eigene Regeln. Offene Anfragen behalten die Regeln, mit denen sie erstellt wurden.

Bei einem Subagenten zeigt und ändert **Berechtigungen** den Modus der Hauptunterhaltung. Bestehende Subagenten behalten bei einem Moduswechsel ihre Regeln. Startet ein Subagent einen weiteren, übernimmt dieser die Regeln seines unmittelbaren Elternagenten.

Eine verzweigte Unterhaltung übernimmt die Regeln ihrer Quelle und hat einen eigenen Modus. Kann CodeNomad nicht prüfen, welche Regeln zu entfernen sind, bleiben diese erhalten und Sie können weiterhin Nachrichten senden.

Ist der Modus nicht bestätigt, wählen Sie **Berechtigungen neu laden**. Zum Festlegen des Startmodus siehe [Autonome Berechtigungen für neue Unterhaltungen](settings.md#new-conversation-permissions).

## Gespeicherte Regeln für „Immer erlauben“ anzeigen {#saved-rules}

Öffnen Sie **Status → Berechtigungen** und klappen Sie **Regeln für „Immer erlauben“** auf, um die gespeicherten **Immer erlauben**-Genehmigungen des Projekts schreibgeschützt anzuzeigen. Diese Ansicht funktioniert für jedes geöffnete Projekt, auch ohne ausgewählte Unterhaltung.

- Die Liste wird erst geladen, wenn Sie **Regeln für „Immer erlauben“** aufklappen. Durch das Einklappen wird ein laufender Lesevorgang abgebrochen. Verwenden Sie **Gespeicherte Regeln neu laden** (oder **Erneut versuchen** nach einem Fehler) zum Aktualisieren.
- Ist eine Unterhaltung einem verknüpften Worktree zugeordnet, liest CodeNomad die gespeicherten Regeln genau dieses Worktrees statt auf den Haupt-Checkout zurückzufallen.
- **Keine gespeicherten Regeln für dieses Projekt.** erscheint nur nach einer bestätigten leeren Antwort. Verweigerter Zugriff, Authentifizierungsfehler, fehlende Serverunterstützung, geschlossene Projekte, zu große Listen und Lesefehler zeigen jeweils eigene Zustände an und leeren zuvor angezeigte Regeln.

## Fehlende oder veraltete Anfragen wiederherstellen {#request-recovery}

1. Prüfen Sie die Verbindungsanzeige und verbinden Sie sich erneut mit demselben Backend/Projekt.
2. Lassen Sie die Wiederherstellung offene native Anfragen abgleichen; bekannte Anfragen und Entwürfe bleiben bei unvollständiger Abdeckung erhalten.

Vorübergehende Wiederherstellungsfehler werden im Hintergrund ohne Benachrichtigung erneut versucht. Wenn das mitgelieferte OpenCode-Plugin wartende Anfragen nicht auflisten kann, erscheint pro Backend ein Hinweis im Browser-Tab, bis die Wiederherstellung gelingt.

Eine unvollständige Antwort ist keine maßgebliche leere Warteschlange, und ein Hinweis auf ein fehlendes Plugin erlaubt keine Wiederholung eines Prompts, einer Antwort oder Freigabe. Konfigurationsneuladen kann native Forms/Berechtigungen abbrechen; verwenden Sie es nicht als routinemäßige Anfrageaktualisierung. Siehe [Fehlerbehebung](troubleshooting.md) und [OpenCode-Einrichtung](opencode.md).
