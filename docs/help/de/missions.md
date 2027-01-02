# Missionen

Eine Mission ist für Arbeit, die für eine Unterhaltung zu groß ist. Sie geben ein Ziel vor, ein Koordinator-Agent teilt es in Aufgaben für andere Agenten auf und berichtet, wenn die Arbeit erledigt ist.

Zum Beispiel lief eine Mission „Offline-Modus hinzufügen“ mit zehn Aufgaben, vier davon parallel. Sie bat um eine Berechtigung, `npm run preview` auszuführen, und fügte eine Korrekturaufgabe hinzu, als die Prüfung einen Fehler fand.

## Eine Mission erstellen {#create}

1. Öffnen Sie im rechten Panel **Missionen** und wählen Sie **Mission erstellen**.
2. Schreiben Sie unter **Ziel**, welches Ergebnis Sie möchten und wie es geprüft wird.
3. Aktivieren Sie **Automatisch starten** und wählen Sie dann **Erstellen**.

Alles andere hat eine Vorgabe. Sie können auch [Optionen setzen](#mission-instructions) oder die Mission [nach Zeitplan ausführen](#daily-schedules).

Sie können auch in einer beliebigen Unterhaltung des Projekts einen Agenten bitten, eine Mission zu erstellen. Sie startet sofort, außer sie hat einen Zeitplan: Bitten Sie den Agenten, sie noch nicht zu starten, wenn Sie sie zuerst prüfen möchten. Sie erhält eine eigene Unterhaltung oder verwendet auf Wunsch die aktuelle. Agenten können die Missionen des Projekts außerdem auflisten, ändern, pausieren, fortsetzen, stoppen und löschen.

## Die Mission starten {#automatic-start}

Ist **Automatisch starten** aus, was die Voreinstellung ist, wartet die Mission als **Vorbereitet**. Prüfen Sie sie, wählen Sie sie aus und wählen Sie **Starten**.

Kann CodeNomad eine Erstellung nicht bestätigen, wählen Sie **Status prüfen**, bevor Sie es erneut versuchen.

## Die Mission verfolgen {#tracking}

Die Liste zeigt die neuesten Missionen zuerst; mit **Missionen filtern** finden Sie eine. Klicken Sie auf eine Mission, um ihre Aufgaben zu sehen. Ist sie ausgewählt:

- **Zusammenfassung** zeigt, was erreicht wurde, die Hindernisse und den Schlussbericht des Koordinators.
- **Knotenansicht**, oben in der Zusammenfassung, zeigt Mission, Aufgaben, Schleifen und Untermissionen in einem zoombaren Graphen (Ziehen zum Verschieben, **Bereich zoomen** mit Umschalt+Ziehen, **Graphen einpassen**). Die Kopfleiste bietet **Mermaid kopieren** und **SVG exportieren**. Mehrstufige Schleifen lassen sich **Zugeklappt** oder **Aufgeklappt** anzeigen; Untermissionen lassen sich direkt im Graphen aufklappen oder über die Navigationsleiste öffnen. Ein Klick öffnet den seitlichen oder unteren Inspektor mit Status, Urteil, Profil und genauer Zuweisung; dort lassen sich anstehende Schritte (Titel, Beschreibung und Rolle) bearbeiten, offene Anfragen beantworten (**Antworten**), blockierte Arbeit freigeben und fortsetzen, abgeschlossene oder fehlgeschlagene Schritte erneut ausführen und kurze Anweisungen an den Koordinator senden. Enter oder Doppelklick öffnet die vollständige Aufgabenseite.
- **Unterhaltung öffnen** zeigt den Koordinator. Dort können Sie ihm schreiben.
- Wählen Sie bei einer Aufgabe **Unterhaltung der Aufgabe öffnen**.

In der Knotenansicht zeigt eine Aufgabe, an der gearbeitet wird, „Zugewiesen“. „Als Nächstes“ kann starten, „Wartet“ hängt von einer anderen Aufgabe ab, und „Zurückgezogen“ wurde aus dem Plan genommen.

Lädt die Liste nicht, wählen Sie **Erneut versuchen**.

## Der Mission antworten {#questions}

Eine Mission stellt Ihnen unterwegs keine Fragen, außer ihr **Ziel** oder ihre **Notizen** verlangen es. Der Koordinator entscheidet und nennt Ihnen am Ende die wichtigen Entscheidungen.

Die Agenten der Mission können trotzdem eine [Berechtigung](permissions.md) brauchen. Wählen Sie die Mission oder die wartende Aufgabe aus, um die Anfrage zu öffnen, und beantworten Sie sie.

Im **Unbeaufsichtigten Modus** (im Missions- oder Zeitplaneditor) pausiert eine offene Berechtigung oder ein Formular die Mission als wartend auf Eingabe, ohne ihre Agenten zu unterbrechen, und setzt sie nach Ihrer Antwort automatisch fort (außer bei manueller Pause). Wenn nur noch blockierte Arbeit offen ist, wartet sie im Inspektor auf **Freigeben & fortsetzen**.

Eine Entscheidungsaufgabe sagt, ob Sie oder der Koordinator entschieden haben. Wählen Sie sie aus, um Ergebnis und Belege zu lesen.

## Pausieren oder beenden {#controls-recovery}

Verwenden Sie die Schaltflächen über der Liste:

- **Pausieren** lässt die laufende Arbeit zu Ende gehen und startet nichts Neues. Wählen Sie **Fortsetzen**, um weiterzumachen.
- **Jetzt unterbrechen**, unter **Weitere Aktionen**, stoppt die laufenden Unterhaltungen sofort. Prüfen Sie, was halb erledigt zurückblieb.
- **Mission endgültig stoppen** beendet die Mission nach Ihrer Bestätigung. Eine während eines Laufs gestoppte geplante Mission startet nicht wieder.
- **Zeitplanung endgültig stoppen**, zwischen zwei Läufen, beendet den Zeitplan. Die Mission bleibt in der Liste.

Wenn Sie eine Mission pausieren oder stoppen, werden auch die von ihr gestarteten Untermissionen pausiert oder gestoppt.

Wird eine Aktion nicht bestätigt, wählen Sie **Status prüfen**, statt einen Ersatz zu erstellen. Eine fehlgeschlagene Mission kann **Unterbrochene Mission wiederherstellen** anbieten.

## Die Optionen festlegen {#mission-instructions}

- **Titel**: optional, bis zu 60 Zeichen. Ohne Titel zeigt die Liste den ersten Satz des Ziels.
- **Notizen**: Kontext für den Koordinator. Eine Grenze, die jede Aufgabe einhalten muss, gehört ins **Ziel**.
- **Übergeordnete Mission**: macht diese zu einer [Untermission](playbooks.md#sub-missions).

Um eine Mission später zu ändern, wählen Sie **Weitere Aktionen → Ausgewählte Mission bearbeiten** und dann **Speichern**.

### Ein Playbook wählen {#playbooks}

**Playbook** ist die Arbeitsweise des Koordinators: standardmäßig **Flexible Mission**, sonst **Fehlersuche**, **Erkundung**, **Produktumsetzung** oder **Zwei Modelle vergleichen**. Siehe [Playbooks](playbooks.md).

Aufgaben erhalten die Anweisung, nicht zu committen, nicht zu pushen, keine Pull Requests zu öffnen und keine Issues zu ändern, außer das **Ziel** verlangt es. Das ist eine Anweisung, keine Sperre: Was Agenten tun können, entscheiden die [Berechtigungen](permissions.md).

### Agenten und Modelle wählen {#agents-models}

Öffnen Sie **Agenten und Modelle**, um für jede Rolle **Agent**, **Modell** und die Stufe **Denken** festzulegen. Die Kopfzeile zeigt die aktive Auswahl und beim Bearbeiten `aktuell → neu`, wenn das Speichern sie ändert.

- Ihre Vorgaben legen Sie unter **Einstellungen → Missionen** fest, für **Global** oder für ein Playbook. Felder auf **Erben** folgen dem Playbook und dann **Global**. Wählen Sie **Auswahl einfrieren**, um die aufgelösten Werte in diese Mission zu übernehmen.
- Beim Speichern einer bearbeiteten Mission werden künftige Aufgaben aktualisiert und, wenn der Koordinator eine eigene Unterhaltung hat, diese im Leerlauf angepasst. Eine geteilte Unterhaltung behält ihre Auswahl.
- **Zwei Modelle vergleichen** braucht zwei verschiedene Modelle; **Modell A** und **Modell B** übernehmen das globale Modell nicht. Der blinde Gutachter verwendet das Modell des Koordinators, wenn Sie kein anderes wählen.

### Eine Konfiguration speichern {#saved-briefs}

**Konfiguration speichern** behält Ziel, Notizen, Playbook, Agenten und **Automatisch starten**, nicht den Zeitplan. **Konfiguration auswählen** füllt das Formular mit einer gespeicherten.

Um eine zu aktualisieren, speichern Sie unter demselben Namen und wählen **Ersetzen**. Entfernen können Sie Konfigurationen unter **Einstellungen → Missionen**.

### Tiefe der Unteragenten begrenzen {#profiles}

Unter **Einstellungen → Missionen** legt **Tiefe der Unteragenten** fest, wie viele Ebenen von Unteragenten Agenten starten können. Das gilt für alle OpenCode-Unterhaltungen des Projekts, nicht nur für Missionen.

Wählen Sie **Erben** oder eine Zahl bis 10. Die Wahl wird sofort gespeichert, und laufende Unterhaltungen ändern sich nicht. Eine Zahl erlaubt außerdem General-Unteragenten, bis zu dieser Tiefe eigene zu starten, selbst wenn eine andere Konfigurationsdatei das verbietet. Die Info-Schaltfläche zeigt die wirksame Tiefe und die beteiligten Dateien.

## Nach Zeitplan ausführen {#daily-schedules}

Eine Mission kann immer wieder laufen oder dann, wenn sich in einem Projekt etwas ändert.

1. Wählen Sie im Formular unter **Starten, wenn** die Option **Zeitplan**. Der Zeitplan ist zunächst jeden Tag um 09:00 Uhr.
2. Ändern Sie den Zeitplan, aktivieren Sie **Automatisch starten** und wählen Sie dann **Erstellen**.

Ist **Automatisch starten** aktiviert, wartet die Mission auf ihren ersten Termin. Ist es aus, wird sie pausiert erstellt.

Sie bleibt eine Zeile in der Liste und behält eine Koordinator-Unterhaltung. Wählen Sie sie aus, um den nächsten Start, **Frühere Läufe** (die letzten 20, mit dem Grund eines Fehlschlags), **Pausieren**, **Fortsetzen** und **Ausgewählte Mission bearbeiten** zu sehen.

Der Computer und der CodeNomad-Server müssen laufen. Siehe [Was weiterläuft](#lifetime).

### Wählen, wann sie startet {#native-scheduling}

Zur Wahl stehen **Jeden Tag**, **Alle N Stunden**, **Alle N Minuten**, **Ausgewählte Wochentage**, **Tag jedes Monats**, **Einmal, an einem Datum** und **Erweitert (cron)**.

- Prüfen Sie **Gespeicherte Zeitzone (IANA)**: Zunächst ist Ihre lokale eingetragen.
- **Tag jedes Monats** überspringt Monate, die diesen Tag nicht haben.
- **Einmal, an einem Datum** lässt sich nicht mit einem Ereignis kombinieren.
- **Kriterium hinzufügen** ergänzt einen weiteren Zeitplan oder ein weiteres Ereignis.

### Bei einem Ereignis starten {#scheduling-conditions}

Wählen Sie als Art eines Kriteriums ein Ereignis:

- **Änderung expliziter Dateien**: Dateien des Projekts, ein Pfad pro Zeile, bis zu 128.
- **Neue Commits auf einem lokalen Branch** oder **Neue Commits auf einem Remote-Branch**.
- **Repository-Aktivität**: ein neuer oder gemergter Pull Request (Merge Request) oder ein neues Issue auf GitHub, GitLab oder Gitea.
- **Neuer GitHub-Pull-Request**, **Neues GitHub-Issue**, **Neue GitHub-Benachrichtigung** oder **Neue Dependabot-Warnung**.

Ereignisse allein werden alle 15 Minuten geprüft. Ein Ereignis nach einem Zeitplan ist dessen Bedingung („wenn“): Zu jedem Termin startet die Mission nur, wenn sich etwas geändert hat. Kriterien gleicher Art sind mit „oder“ verknüpft.

Die erste Prüfung hält nur den aktuellen Stand fest, sodass frühere Änderungen nichts auslösen.

Um eine Forge zu lesen, verwendet CodeNomad `gh`, `glab` oder `tea` auf dem Computer, auf dem der Server läuft. Öffentliche Repositorys auf github.com, gitlab.com, codeberg.org und gitea.com lassen sich ohne diese Programme lesen. GitHub-Benachrichtigungen und Dependabot-Warnungen brauchen ein angemeldetes `gh` mit Zugriff darauf.

### Läufe, Warten und Grenzen {#scheduling-limits}

Unter **Koordinator-Sitzung** gibt **Neue Sitzung** der Mission eine eigene Unterhaltung. **Vorhandene Sitzung** nutzt eine des Projekts, die ihren Verlauf, ihr Modell und ihre Berechtigungen behält. Missionen, die sich eine Unterhaltung teilen, kommen nacheinander dran.

- Läufe überschneiden sich nie. Ein Start, der fällig wird, während die Mission arbeitet oder pausiert ist, wartet auf das Ende dieses Laufs.
- Starts, die verpasst wurden, während der Server gestoppt war, werden einmal nachgeholt. Termine, die verstrichen sind, während Sie die Mission pausiert hatten, werden übersprungen, außer bei einem einmaligen Start.
- Jeder Start plant die Arbeit neu und behält die noch unerledigten Aufgaben.

Ein Zeitplan, den das Formular nicht darstellen kann, erscheint als **Gespeicherte Zeitplanung** und bleibt unverändert, bis Sie ihn ersetzen.

## Die Markierungen verstehen {#status-colours}

Die Zeile einer Mission sagt, wo sie steht: „In Arbeit“, „Pausiert“, „Vorbereitet“, „Wartet auf geplanten Durchlauf“, „Unterbrochen“, „Abgeschlossen“, „Fehlgeschlagen“ oder „Gestoppt“. Eine geplante Mission hat ein Wiederholungssymbol.

Um die Markierung einer fertigen Aufgabe zu entfernen, wählen Sie sie aus oder wählen Sie **Als gelesen markieren**.

## Die Berichte lesen {#briefings}

**Zusammenfassung** listet die festgehaltenen Ergebnisse, die gemeldeten Hindernisse und den Schlussbericht auf. Eine geplante Mission ergänzt **Frühere Läufe**.

## Wenn sich eine Mission selbst pausiert {#coordinator-goal}

Die Zahl der Runden ist nicht begrenzt. CodeNomad pausiert eine Mission, wenn Sie ihren Koordinator unterbrechen oder nach fünf Runden ohne Fortschritt. Nach einer fehlgeschlagenen Runde versucht CodeNomad es nach 1, 4, 16 und 64 Minuten erneut und pausiert dann. Wählen Sie **Fortsetzen**, um weiterzumachen.

## Früheren Kontext mitgeben {#context-flow}

Eine neue Mission kennt Ihre anderen Unterhaltungen nicht. Schreiben Sie das Wichtige in **Ziel** oder **Notizen**.

### Agenten frühere Unterhaltungen durchsuchen lassen {#context-search}

Während CodeNomad läuft, können Agenten die gespeicherten Unterhaltungen des Projekts durchsuchen. Bitten Sie darum, wenn frühere Schlussfolgerungen wichtig sind.

## Was weiterläuft {#lifetime}

Missionen laufen weiter, wenn Sie ein Projekt oder alle Fenster schließen, solange der Computer eingeschaltet bleibt. **Einstellungen → Allgemein → Computer wach halten, solange CodeNomad läuft** verhindert außerdem den Ruhezustand zwischen geplanten Läufen.

Wird der CodeNomad-Server gestoppt, beendet ein bereits arbeitender Agent seine Runde. Die Mission läuft weiter, sobald der Server zurück ist, und was Sie pausiert oder gestoppt haben, bleibt so. Zum Wechsel zurück auf eine frühere Version siehe [Updates](updates.md).

## Eine Mission löschen {#cleanup}

Wählen Sie die Mission aus, dann **Ausgewählte Mission löschen…**, und bestätigen Sie. Das stoppt ihre Arbeit und entfernt auch ihre Untermissionen. **Nicht mehr fragen** überspringt die Rückfrage, bis Sie **Vor dem Löschen einer Mission nachfragen** unter **Einstellungen → Allgemein** wieder aktivieren.

Die Unterhaltungen der Mission bleiben erhalten. Um die von CodeNomad dafür erstellten samt Untersitzungen zu löschen, aktivieren Sie **Beim Löschen einer Mission werden auch die Unterhaltungen ihrer Aufgaben gelöscht** unter **Einstellungen → Missionen**. Eine Unterhaltung, die Sie selbst ausgewählt haben oder die eine andere unfertige Mission verwendet, bleibt erhalten.

## Missionen ein- oder ausblenden {#activation}

Deaktivieren Sie unter **Rechtes Panel anpassen** das Kontrollkästchen **Missionen** und bestätigen Sie. Das schaltet Missionen auf dem Server aus: Nichts wird gestartet, und Agenten verlieren die Missionswerkzeuge. Es wird nichts gelöscht. Aktivieren Sie es wieder, um dort weiterzumachen, wo Sie waren.
