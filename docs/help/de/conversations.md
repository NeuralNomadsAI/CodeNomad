# Unterhaltungen

Nachrichten stellen Markdown, Unicode-LaTeX-Mathematik, Code, Diffs und unterstützte Bilder aus Werkzeugergebnissen dar. Inline- (`$...$`, `\(...\)`) und Block-LaTeX-Formeln (`$$...$$`, `\[...\]`) werden als lesbare Unicode-Typografie gerendert, während Währungsbeträge, Shell-Variablen und Code unverändert bleiben. Patches mit mehreren Dateien zeigen Änderungen pro Datei bis zur Anzeigegrenze; beim Kopieren der Werkzeugausgabe werden alle Dateien berücksichtigt. **Nachrichteninhalt** ändert die Sichtbarkeit, ohne gespeicherte Teile zu löschen; [Verlauf](history.md#operation-reference) unterscheidet Anzeigeeinstellungen und Bereinigung.

Kopfzeilen von Denkprozessen und Werkzeugen zeigen, wie lange jeder Schritt gedauert hat, und zählen live mit, solange er läuft; Dauern unter einer Sekunde werden nicht angezeigt. Wenn **Tokens** in **Nachrichteninhalt** angezeigt wird (die Voreinstellung **Alles** zeigt sie), endet jede Agentennachricht nach ihrem letzten Text mit einer Token- und Kostenzeile. Diese Zeile summiert die Nachricht und die Nachrichten mit den Werkzeugen und Denkprozessen, die ihre Aktion **Tools und Denkprozesse aus dieser Antwort entfernen** abdeckt, innerhalb des geladenen Verlaufs; klappen Sie sie für Denk- und Cache-Zähler auf.

## Mermaid-Diagramme {#mermaid}

Breite Flussdiagramme können von oben nach unten angeordnet werden, damit sie in die verfügbare Breite passen.

CodeNomad zeichnet `mermaid`- und `mmd`-Blöcke, sobald vollständige Zeilen eintreffen. Lässt sich eine Zeile nicht zeichnen, kann bis zum Ende des Blocks das letzte gültige Diagramm sichtbar bleiben. **Quelltext anzeigen** / **Diagramm anzeigen** im Codekopf wechselt die Ansicht; Kopieren übernimmt den Quelltext. Architektur-, Kanban- und Paketdiagramme zeigen ihren Quelltext. Die lokale Darstellung ohne Netzwerk ist auf 50.000 Zeichen und 500 Kanten begrenzt.

## Unterhaltungen finden und navigieren {#navigate-conversations}

1. Wählen Sie eine Zeile unter **Sitzungen** oder verwenden Sie **Neue Sitzung**, um eine übergeordnete Unterhaltung zu beginnen.
2. Klicken Sie auf den Pfeil einer übergeordneten Sitzung, um deren Untersitzungen auf- oder einzuklappen und ihre Abzeichen beizubehalten. Ob auf- oder eingeklappt, zeigt der Pfeil den dringendsten Zustand seiner Nachfahren: wartet auf Eingabe, arbeitet, wird komprimiert oder ist inaktiv; seine zugängliche Beschriftung zählt sie. Klicken Sie ihn mit der rechten Maustaste an und wählen Sie **Als gelesen markieren**, um die Abzeichen **Bereit** und **Unterbrochen** der Unterhaltung und aller Untersitzungen auf einmal zu entfernen.
3. Grenzen Sie die Liste mit **Sitzungen suchen...**, **Hauptsitzungen** / **Untersitzungen**, dem Worktree-Filter und der Sortierung nach **Aktivität**, **Name** oder **Worktree** ein. Ziehen Sie in Suchergebnissen über die Kontrollkästchen der Zeilen, um mehrere Unterhaltungen auf einmal aus- oder abzuwählen.
4. Verwenden Sie **Zurück** und **Vorwärts** in der Seitenleiste, um zuvor angezeigte Unterhaltungen erneut aufzurufen.

Klicken Sie auf **Bereit** oder **Unterbrochen** (**Ausblenden**), um das Abzeichen zu bestätigen, ohne die Unterhaltung zu öffnen; mit Tastaturfokus genügt Eingabe/Leertaste. Halten Sie mit Maus oder Stift ein Abzeichen gedrückt und ziehen Sie über weitere, um mehrere auszublenden; Touch-Ziehen scrollt weiterhin. Arbeit und ausstehende Eingabe-/Berechtigungsanfragen bleiben sichtbar. Beim Anzeigen wird **Bereit** ausgeblendet; **Unterbrochen** erfordert eine ausdrückliche Ausblendgeste. Bestätigungen werden mit dem Sitzungszustand dieses Fensters gespeichert; eine neue Unterbrechung zeigt das Abzeichen erneut.

Normales Durchsuchen ist hierarchisch; Such-/Filterergebnisse sind flache Einträge mit eigener Identität und eigenem Worktree jeder Unterhaltung. Unter **Einstellungen → Allgemein** ist **Untersitzungen automatisch aufklappen** standardmäßig aktiviert. Sichtbare Zweige der ausgewählten Unterhaltung öffnen sich, wenn Untersitzungen zu arbeiten, zu komprimieren oder auf Eingabe zu warten beginnen. Deaktivieren Sie die Option, damit Aktivität keine Zweige öffnet; manuelles Aufklappen und ausdrückliche Navigation bleiben verfügbar. Geöffnete Zweige, auch automatisch geöffnete, werden zur Wiederherstellung gespeichert.

Zurück/Vorwärts ist ein Besuchsverlauf pro Projekt-Tab und Fenster, nicht die Reihenfolge der Liste. **Vorherige Sitzung** / **Nächste Sitzung** in der Palette durchlaufen stattdessen die sichtbare Liste.

## Unterhaltungen als Favoriten behalten {#favorites}

Bewegen Sie den Mauszeiger über eine Sitzungszeile oder fokussieren Sie sie, um ihre Aktionen anzuzeigen. Auf Touchscreens sind sie direkt sichtbar. Verwenden Sie die Sterntaste oder wählen Sie bei wenig Platz unter **Weitere Aktionen** (⋯) **Zu Favoriten hinzufügen** oder **Aus Favoriten entfernen**.

Im Sitzungsbaum stehen Anfragen, die auf Ihre Eingabe warten, zuerst. Favoriten rücken nur unter Sitzungen derselben Ebene mit derselben übergeordneten Sitzung nach vorn. Jeder Zweig bleibt auf- oder eingeklappt. In der Suche zeigt **Aktivität** passende Favoriten zuerst, auch eingeblendete Untersitzungen. **Name** und **Worktree** folgen ihrer eigenen Reihenfolge.

Wählen Sie in der Sitzungssuche **Nur Favoriten**. **… ausgeblendete Treffer anzeigen** aktiviert beide Sitzungstypen, ohne Suchtext, Worktree oder andere Filter zu ändern. **Zurücksetzen** stellt die voreingestellten Filter und die Sortierung wieder her.

Fenster am selben CodeNomad-Backend teilen die Favoriten für denselben geöffneten Ordner. Die Sitzungsbereinigung behält Favoriten und ihre übergeordneten Sitzungen; explizites Löschen bleibt möglich.

## Unterhaltung exportieren {#export-conversation}

Öffne die Unterhaltung und wähle in der **Befehlspalette** den Befehl **Unterhaltung exportieren (JSON)**. **Vertrauliche Daten teilweise ausblenden** ist standardmäßig aktiviert. IDs, Teilpfade und Berechtigungen können sichtbar bleiben. Prüfe die Datei vor der Weitergabe. Wenn du die Option deaktivierst, kann die Datei private Nachrichten, Befehle und geheime Zugangsdaten enthalten.

Wähle **Exportieren** und dann einen Speicherort oder im Web **JSON herunterladen**. Die Datei enthält auch Nachrichten, die außerhalb des sichtbaren Verlaufs liegen. OpenCode lässt laufende Antworten, Shell-Befehle und Komprimierungen aus. Exporte über 32 MiB werden abgelehnt.

## Unterhaltung importieren {#import-conversation}

Wähle in der **Befehlspalette** den Befehl **Unterhaltung importieren…** und dann eine exportierte JSON-Datei. Die Unterhaltung wird im aktuellen Projekt mit deinen Einstellungen für neue Unterhaltungen geöffnet: Die in der Datei gespeicherten Berechtigungen, Agent und Modell werden ignoriert. Eine bereits vorhandene Unterhaltung bleibt unverändert. Dateien über 32 MiB werden abgelehnt.

## Archivieren und wiederherstellen {#archive}

Wählen Sie **Sitzung archivieren** in den Zeilenaktionen, um den Verlauf zu behalten und den inaktiven Zweig aus der normalen Ansicht auszublenden. Die ausgewählte Unterhaltung sowie laufende Arbeit und offene Fragen bleiben erreichbar. Archivieren beendet keine Arbeit, löscht keine Nachrichten und ändert nicht die eigenen Archivkennzeichen der Untersitzungen.

Öffnen Sie die Sitzungssuche und wählen Sie **Archivierte Sitzungen** oder **Alle Sitzungen**. Die Zeilen zeigen **Archiviert** und bieten **Sitzung wiederherstellen**. Aktivieren Sie Untersitzungen, um Kinder auch unter archivierten Eltern unabhängig zu finden. **Nicht archivierte Sitzungen** filtert nach dem eigenen Kennzeichen jeder Unterhaltung. Stellen Sie einen archivierten Vorfahren wieder her, um seinen inaktiven Zweig wieder normal anzuzeigen.

## Agent, Modell und Denkaufwand wählen {#agent-model-thinking}

1. Verwenden Sie vor dem Senden die Agenten- und Modellauswahl in der Fußzeile des Eingabefelds.
2. Falls das Modell Varianten anbietet, wählen Sie den Aufwand unter **Denken**; **Standard** verwendet weiterhin den nativen Standard. Die Stufe gilt für dieses Gespräch in allen Tabs. Neue Unteragenten übernehmen sie, sofern ihnen kein eigenes Modell zugewiesen ist.
3. Senden Sie den nächsten Prompt und prüfen Sie zur Diagnose eines Ergebnisses die Agenten-/Modellmetadaten der Antwort.

Eine neue Unterhaltung beginnt mit dem Agenten, den OpenCode als Standard auflöst und den ein Plugin festlegen kann, sofern Sie keinen anderen wählen. Unteragenten-Profile tragen in der Agentenauswahl und im `@`-Auswahlmenü das Abzeichen **Unteragent**. Die Tooltips der Auswahlfelder zeigen ihre Tastenkürzel.

Dies sind Ausführungsentscheidungen für spätere Eingaben, keine Änderungen an früheren Antworten. Das Lesen einer alten Timeline-Passage ersetzt die aktuelle Auswahl im Eingabefeld nicht durch historische Metadaten. Modellsichtbarkeit, Favoriten und Anbieterverbindungen werden unter [Anbieter](providers.md) verwaltet.

## Entwürfe und Anhänge {#drafts-attachments}

Markieren Sie Text in einer Nachricht und klicken Sie mit der rechten Maustaste auf die Auswahl. Auf dem Smartphone erscheinen die Aktionen automatisch. **Als Zitat hinzufügen** und **Als Code hinzufügen** fügen den Text an der Cursorposition ein oder ersetzen die Auswahl im Entwurf. **Kopieren** legt nur den markierten Text in die Zwischenablage.

Bei aktivierter Startwiederherstellung stellt die Desktop-App Dateien und eingefügte Bilder in gespeicherten Entwürfen innerhalb der Anhangsgrenzen wieder her.

Das Überfahren eines Bildanhangs zeigt eine Vorschau; mit **Bild vergrößern** öffnen Sie einen Bildanhang oder ein Tool-Bild in einer größeren Ansicht.
Mit **+** und **−** zoomen Sie, und über die Prozentangabe passen Sie das Bild ans Fenster an. Bei angepasster Größe wechseln Sie mit **←** und **→** zwischen Bildern derselben Antwort oder Anhangsgruppe. **Esc** setzt zuerst den Zoom zurück und schließt dann die Vorschau.

1. Schreiben Sie in der ausgewählten Unterhaltung. Ein Unterhaltungswechsel behält deren Entwurf, statt ihn zu senden.
2. Wählen Sie für Dateien dieses Geräts **Datei anhängen…** im Menü **Weitere Aktionen** des Eingabefelds oder legen Sie sie ab bzw. fügen Sie sie ein; oder geben Sie `@` ein, um Projektdateien, Agenten oder Skills auszuwählen.
3. Prüfen Sie die Anhang-Chips und entfernen Sie alles, was nicht zur nächsten Eingabe gehören soll.

| Eingabe | Quelle und Wirkung |
| --- | --- |
| Geräteanhang | Auswahl, Ablegen oder Zwischenablage liest Bytes vom Gerät mit der Oberfläche; dies ist kein Serverpfad. Geben Sie `@` ein, um bereits im aktuellen Entwurf angehängte Bild-, Audio- oder Videodateien unter **Anhänge** zu erwähnen und eine Markierung wie `[Image #1]` einzufügen, ohne den Anhang zu duplizieren |
| Projekt-`@`-Referenz | Wird im Projekt/der Location der Unterhaltung auf dem Backend aufgelöst, einschließlich ihres Worktrees. Das Anhängen von `#7` oder `#10-25` und die Auswahl des Ergebnisses hängen eine UTF-8-Textaufnahme dieser Zeilen an (bis zu 5 MiB Lesegröße, zählt zum Anhangsbudget); **Tab** vervollständigt ohne Lesen und **Shift+Enter** behält nur den Pfad |
| Agentenerwähnung | Hängt die ausgewählte Agentenreferenz an, statt vergangene Nachrichten zu ändern |
| Skill | Durchsucht die Skills der Location nach Name/Beschreibung und hängt eine entfernbare Skill-Auswahl an |

Gerätedateien müssen lesbar sein und ins Anhangsbudget passen: höchstens je 20 MiB, 10 Dateien und insgesamt 20 MiB. Eine abgelehnte Datei wird nicht angehängt; prüfen Sie den Hinweis, statt den Erfolg der gesamten Auswahl anzunehmen.

Auch ein Thread unter **Direkt** nimmt Dateien an, mit denselben Grenzen: Fügen Sie sie in sein Antwortfeld ein oder ziehen Sie sie dorthin, oder verwenden Sie **Datei anhängen…**. Schlägt eine Nachricht mit Dateien fehl, erscheint ihre Schaltfläche **Erneut versuchen** nur, solange die App die Dateien noch hat. Ein gesendetes Bild erscheint in seiner Nachricht; wählen Sie es aus, um es zu vergrößern. Nach einem Neustart oder auf einem anderen Gerät muss dafür das Projekt des Threads geöffnet sein; sonst erscheint nur der Dateiname.

Die Auswahl eines Skills entfernt das `@query`-Token und fügt einen Chip hinzu. Senden leert diese Auswahl im Eingabefeld, nicht die von OpenCode bereits mit der gesendeten Nachricht gespeicherten Anweisungen. Historische Nachrichten behalten Skill-Bezeichnungen.

Beim Senden springt die Unterhaltung ans Ende, auch wenn Sie nach oben gescrollt hatten. Auf dem Desktop verschiebt Senden den Tastaturfokus in die Unterhaltung, sodass Pfeiltasten, Bildlauftasten und Leertaste sie scrollen; das Tippen eines Zeichens kehrt mit diesem Zeichen zum Eingabefeld zurück. **Prompt-Text löschen** in **Weitere Aktionen** (Standard **Ctrl/Cmd+K**) leert den Entwurf des Eingabefelds.

Entwürfe sind clientseitiger Arbeitszustand, keine gemeinsamen nativen Nachrichten. Die Startwiederherstellung kann unterstützten Eingabezustand behalten; behandeln Sie einen ungesendeten Entwurf oder Anhang aber nicht als Sicherung und nehmen Sie nicht an, dass er auf einem anderen Gerät erscheint. Sichern Sie wichtigen Text vor dem Löschen von Startdaten oder dem Schließen eines Clients mit deaktivierter Wiederherstellung; siehe [Desktop](desktop.md).

## Dateien aus Antworten öffnen {#open-files-from-replies}

1. Agent-Antworten verlinken Projektdateien mit relativen und absoluten Pfaden.
2. Auch ein als einfacher Text oder in Inline-Code geschriebener Pfad wird zu einem Link, sobald bekannt ist, dass der Worktree der Unterhaltung die Datei enthält – auch Dateinamen in jedem Schriftsystem; nicht vorhandene Pfade bleiben einfacher Text. In der Desktop-App werden bei einem Projekt auf diesem Computer auch Ordner zu Links.
3. Ein einfacher Klick öffnet die verlinkte Datei in der Dateivorschau, gelesen aus dem Worktree der Unterhaltung.
4. In der Desktop-App behält die Dateivorschau bei einem Projekt auf diesem Computer die Textdateien und Bilder, die sie anzeigen kann. Ordner, andere Dateien (Videos, PDFs …), Pfade außerhalb des Worktrees und `file:`-Links werden mit Ihrem System geöffnet, wie immer bei Strg/⌘-Klick und Mittelklick; kann etwas nicht geöffnet werden, erscheint ein Fehler.
5. Anderswo behalten Klicks mit Zusatztasten (Strg/⌘-Klick, Umschalt-Klick, Mittelklick) und Links außerhalb des Session-Worktrees das normale Linkverhalten.

## Befehle und Shell-Modus {#commands-shell}

1. Geben Sie `/` ein, wählen Sie einen benutzerdefinierten Befehl und geben Sie dessen Argumente an. Um einen Entwurf als Argumente zu verwenden, geben Sie am Anfang des Entwurfs `/` ein und wählen Sie den Befehl. Der Text hinter dem Cursor bleibt erhalten.
2. Für einen direkten Shell-Befehl geben Sie `!` am Anfang eines leeren Eingabefelds ein — oder beim Lesen der Unterhaltung bei leerem Eingabefeld —, um es zu fokussieren und den **Shell-Modus** zu aktivieren.
3. Senden Sie den Befehl. Der Befehl und seine Ausgabe erscheinen wie ein Shell-Aufruf des Agents im Gespräch. Verlassen Sie den Shell-Modus ohne Ausführung mit Escape oder mit Backspace im leeren Feld.

Nur bekannte Slash-Befehlsnamen nehmen den Weg für benutzerdefinierte Befehle; unbekanntes `/text` ist ein normaler Prompt. Datei-/Bildanhänge werden auf diesem Weg nicht gesendet und bleiben für einen späteren Prompt erhalten; eingefügter Text in Argumenten wird in diese aufgelöst.

Der Shell-Modus führt eine native Sitzungs-Shell-Anfrage aus, statt das Modell um einen Befehlsvorschlag zu bitten. Er kann Dateien ändern und Prozesse auf dem Ausführungshost starten. Profil-Umgebungseinstellungen gelten vor dem nächsten Prompt, benutzerdefinierten Befehl oder Shell-Aufruf; sie starten keinen vorhandenen Dienst neu. Siehe [Integrationen](integrations.md) und [OpenCode-Einrichtung](opencode.md).

## Folgeprompts steuern, einreihen und bearbeiten {#follow-ups}

1. Aktivieren Sie unter **Einstellungen → Allgemein** die Option **Gesendete Prompts in die Warteschlange stellen**, um während einer beschäftigten Sitzung gesendete Folgeprompts einzureihen; lassen Sie sie deaktiviert (Standard), um die laufende Aufgabe zu steuern.
2. Senden Sie während einer beschäftigten Sitzung einen Folgeprompt mit diesem Verhalten. Für das andere Verhalten wählen Sie **Nachricht einreihen** oder **Jetzt einschieben** im Menü **Weitere Aktionen** des Eingabefelds oder verwenden das alternative Sendetastenkürzel (Standard **Alt+Enter** unter Windows und Linux, **Cmd+Shift+Return** unter macOS; siehe [Tastenkürzel](shortcuts.md)).
3. Verwenden Sie in der Prompt-Warteschlange **Kopieren**, **Jetzt einschieben**, **In Warteschlange verschieben**, **Prompt bearbeiten** oder **Prompt entfernen**, solange der Eintrag noch wartet. Ein Prompt, den CodeNomad noch nicht an OpenCode übergeben hat, bietet dieselben Aktionen außer dem Bearbeiten.

| Zustellung | Wirkung |
| --- | --- |
| Steuern | Native steuernde Eingabe für die laufende Ausführung |
| Warteschlange | Nativer Folgeprompt in der Warteschlange, zurückgehalten für spätere Verarbeitung |

Im Ruhezustand verwendet normales Senden unabhängig von diesem Schalter den unmittelbaren Standardweg, und die Alternative in **Weitere Aktionen** ist nicht verfügbar. Bearbeiten stellt einen wartenden Prompt samt entfernbaren Anhängen im Eingabefeld wieder her; **Bearbeitung abbrechen** verlässt die Bearbeitung. Ein bereits von OpenCode verarbeiteter Prompt ist kein bearbeitbarer wartender Eintrag mehr. Das Entfernen eines Eintrags macht bereits ausgeführte Arbeit nicht rückgängig.

Bleibt die Sendung nach dem Sendeversuch unbestätigt, wähle **Als Entwurf behalten**. CodeNomad prüft einmalig: Ist die Sitzung inaktiv und meldet OpenCode, dass die Nachricht mit genau dieser ID fehlt, kannst du den Entwurf erneut senden. Läuft die Sitzung noch, wurde die Nachricht gefunden oder schlägt die Prüfung fehl, nennt CodeNomad den Grund für die Sperre. Nichts wird automatisch gesendet. Die ursprüngliche Nachricht kann noch ankommen oder bereits verarbeitet worden sein. Prüfe vor dem erneuten Senden die Unterhaltung und die Prompt-Warteschlange.

## Nebenfrage mit /btw stellen {#side-question}

1. Senden Sie `/btw your question` in einer vorhandenen Unterhaltung oder `/btw`, um das Nebenfragefenster zu öffnen.
2. Lesen Sie die Antwort, verwenden Sie **Antwort kopieren** oder wählen Sie während der Wartezeit **Frage abbrechen**.
3. Schließen Sie das Fenster anschließend.

Dies ist eine separate Modellanfrage mit dem Sitzungskontext. Sie führt keine Werkzeugschleife und keine Aktionen aus und hängt Frage/Antwort nicht an die Unterhaltung an. Datei-/Bildanhänge bleiben im Eingabefeld; eingefügter Text in der Frage wird als Text einbezogen.

Das Zwischenfrage-Fenster schwebt als nicht-modales Overlay über der Unterhaltung, ohne das Eingabefeld zu verschieben; drücken Sie **Escape** zum Schließen und senden Sie `/btw` erneut, um die letzte Antwort ohne neue Modellanfrage wieder zu öffnen. Schließen bricht eine wartende Nebenanfrage ab, ohne die Hauptsitzung zu unterbrechen. Das Verlassen der aktiven Unterhaltung leert dieses flüchtige Fenster; kopieren Sie benötigte Inhalte vorher.

## Mit /goal auf ein Ziel hinarbeiten {#goal}

1. Senden Sie `/goal` gefolgt von einem Ziel, zum Beispiel `/goal Make every test pass`. Die Sitzung arbeitet Runde um Runde weiter, bis der Zielprüfer von OpenCode das Ziel als erreicht beurteilt.
2. Solange die Unterhaltung ein Ziel hat, zeigt **Status** es in einer Zeile über **Tokens**: seinen Zustand (**Aktiv**, **Pausiert** oder **Erreicht**), das Ziel und die verbrauchten Runden vom erlaubten Maximum. Zeigen Sie auf das Ziel oder fokussieren Sie es, um es vollständig zu lesen, mit dem Grund der letzten Änderung, etwa warum das Ziel pausiert oder erreicht wurde.
3. Verwenden Sie **Ziel pausieren** oder **Ziel fortsetzen** in dieser Zeile oder senden Sie `/goal pause` oder `/goal resume`. Mit **Ziel entfernen** oder `/goal clear` entfernen Sie das Ziel.

Ein Ziel gehört zu seiner Unterhaltung: Untersitzungen und Abzweigungen beginnen ohne Ziel. OpenCode pausiert ein Ziel auch selbst, wenn Sie die Sitzung stoppen, ein Lauf fehlschlägt, kein Fortschritt mehr entsteht, das Rundenlimit erreicht ist oder der Dienst neu startet; setzen Sie es fort, um weiterzumachen. Pausieren oder Entfernen macht bereits erledigte Arbeit nicht rückgängig. Ohne Ziel oder mit einem OpenCode-Dienst ohne Zielunterstützung erscheint die Zeile nicht.

## Sitzungsautomationen mit /automation verfolgen {#automations}

1. Erstellen oder verwalten Sie zeit- oder ereignisgesteuerte Automationen in einer Unterhaltung mit `/automation` (oder über die Automationswerkzeuge des Agenten).
2. Solange die Unterhaltung Automationen hat, zeigt **Status** sie über **Tokens** (unter **Ziel**, falls eines gesetzt ist): Jede Zeile zeigt ihren Zustand (**Aktiv**, **Pausiert** oder **Erledigt**), den Namen, die nächste Ausführung oder den Auslöser sowie die Anzahl der Ausführungen. Abgeschlossene Automationen bleiben unter **Erledigt (N)** eingeklappt.
3. Zeigen Sie auf eine Zeile oder fokussieren Sie sie, um Auslöser, Zeitplan und letzte Ausgabe zu lesen, oder klicken Sie darauf, um das Detailfenster zu öffnen. Verwenden Sie **Jetzt ausführen** (für aktive zeitgesteuerte Automationen, sofern OpenCode dies unterstützt), **Automation pausieren**, **Automation fortsetzen** oder **Automation löschen** in einer Zeile zur direkten Steuerung. Während eine Ausführung läuft, zeigt die Zeile **Läuft** und blendet **Jetzt ausführen** aus.
4. **Automation bearbeiten** ändert Name, Zeitplan, Prompt und Ablauf einer zeitgesteuerten Prompt-Automation; ihr Verlauf bleibt erhalten. Zeiten schreibst du wie `2027-01-31T09:00` oder `in 8 hours`; ein leeres Feld **Läuft ab** entfernt den Ablauf. Shell-, Code- und ereignisgesteuerte Automationen änderst du über den Agenten. Wurde die Automation inzwischen geändert, wird nichts gespeichert.

Es werden nur Automationen der aktiven Unterhaltung angezeigt. Das Löschen kann nicht rückgängig gemacht werden und macht bereits erledigte Arbeit nicht rückgängig. Ohne Automationen oder mit einem OpenCode-Dienst ohne Automations-API erscheint der Block nicht.

## Hintergrundaufgaben der Sitzung verfolgen {#background-jobs}

1. Öffnen Sie **Status** im rechten Panel während einer aktiven Unterhaltung und klappen Sie **Hintergrundaufgaben** aus, getrennt von den Worktree-gebundenen **Hintergrund-Shells**.
2. Jede Zeile zeigt eine Hintergrundaufgabe ohne Shell (**Subagent**, **Bild**, **Video** oder **Code Mode**) mit ihrem Zustand (**Läuft**, **Abgeschlossen**, **Fehlgeschlagen** oder **Abgebrochen**), Titel, echtem Fortschrittsbalken sofern gemeldet, Phase oder Statusmeldung sowie geschätzter Restzeit während der Ausführung. Zeigen Sie auf eine Zeile, fokussieren Sie sie, drücken Sie `Eingabe` oder `Leertaste` oder tippen Sie darauf, um die vollständigen begrenzten Details zu lesen.
3. Bei mehr als 32 Aufgaben blättern Sie über **Vorherige Seite** und **Nächste Seite** durch alle Einträge. Klappen Sie **Hintergrundaufgaben** ein, blenden Sie den Abschnitt aus oder ordnen Sie ihn über **Rechtes Panel anpassen** neu an.

Jede laufende Zeile hat eine Schaltfläche **Stoppen**, die diese Aufgabe ohne Rückfrage beendet; die Zeile zeigt dann den Zustand, den OpenCode meldet. Kann OpenCode Aufgaben nicht abbrechen, fehlt die Schaltfläche. Der Abschnitt startet eingeklappt, lädt erst nach dem Ausklappen für die aktive Unterhaltung, klappt beim Wechsel der Unterhaltung wieder ein, aktualisiert sich im ausgeklappten Zustand bei Aufgaben-Ereignissen, zeigt **Keine Hintergrundaufgaben.** bei leerer Liste und **Erneut versuchen**, falls ein vorübergehender Lesefehler auftritt. Stellt ein OpenCode-Dienst diese Route nicht bereit, bleibt der Abschnitt ausgeblendet.

## Abzweigen, rückgängig machen und Fehler beheben {#fork-errors}

Rückgängig entfernt die gewählte Nachricht und alles danach und setzt ihren Text anstelle des Entwurfs ins Eingabefeld. Eine laufende Antwort wird zuvor gestoppt. In einem Git-Repository werden auch die Dateien zurückgesetzt: Von den entfernten Antworten geänderte Dateien erhalten wieder ihren früheren Stand und verlieren, was Sie oder eine andere Unterhaltung im selben Ordner seitdem daran geändert haben. Von Git ignorierte Dateien und neue Dateien über 2 MiB bleiben, wie sie sind, ebenso alle Dateien in einem Ordner ohne Git. Solange Sie keine neue Nachricht senden und die Unterhaltung nicht komprimieren, stellt **Letzte Nachricht wiederherstellen** über der Unterhaltung die Nachrichten und die Dateien wieder her und ersetzt dabei alle späteren Änderungen an diesen Dateien. Um zurückzugehen, ohne Dateien anzurühren, wählen Sie **Nach dieser Nachricht abzweigen (Fork)** bei der letzten Antwort, die Sie behalten möchten. Rückgängig und das Entfernen von Tools und Denkprozessen benötigen Serverunterstützung.

1. Wählen Sie **Nach dieser Nachricht abzweigen (Fork)**, um ab dieser Stelle eine eigene Unterhaltung zu beginnen. Die Kopie erscheint auf der obersten Ebene der Sitzungsliste. Das Original bleibt erhalten. Das Kopieren einer langen Unterhaltung dauert eine Weile: Die Schaltfläche zeigt, dass es läuft, und Sie können weiterarbeiten. Die fertige Kopie öffnet sich, wenn Sie noch im Original sind; andernfalls erscheint sie in der Sitzungsliste.
2. Prüfen Sie zum Rückgängigmachen **Änderungen bis hierhin rückgängig machen (löscht Nachrichten)** sorgfältig. Die Palette bietet **Letzte Nachricht rückgängig machen** beim neuesten Gesprächsbeitrag an, wenn eine Benutzernachricht rückgängig gemacht werden kann, und **Letzte Nachricht wiederherstellen**, wenn eine Rücknahme vorgemerkt ist.
3. Prüfen Sie bei fehlgeschlagener Ausführung vor erneutem Senden den Antwortfehler und gegebenenfalls Details unter **Senden fehlgeschlagen**.

Abzweigen kopiert den Unterhaltungskontext bis zum ausgewählten Punkt; es erzeugt keinen Git-Worktree und isoliert keine Dateien. Nutzen Sie einen Fork für eine alternative Diskussion ohne Umschreiben des ursprünglichen Verlaufs.

Ein Status **Wiederholung** mit Countdown bedeutet, dass OpenCode einen Anbieterfehler selbstständig erneut versucht; warten Sie darauf oder stoppen Sie die Sitzung, statt erneut zu senden. Ein fehlgeschlagener Lauf kann bereits Werkzeuge ausgeführt haben: Prüfen Sie vor dem Wiederholen [Dateien](files.md), offene [Anfragen](permissions.md) und native Aktivität. **Sitzung stoppen** unterbricht die Ausführung, macht aber keine Datei- oder externen Dienständerungen rückgängig.

**Verbindung wird hergestellt** kann bedeuten, dass CodeNomad den Ereignisstream wiederherstellt oder den Gesprächsverlauf aktualisiert. In einer bereits geladenen Unterhaltung kannst du nach dem Wiederverbinden normale Nachrichten senden, während der Verlauf aktualisiert wird, sofern beim Verbindungsabbruch keine Anfrage für ältere Nachrichten lief. Aktionen, die den Verlauf verwenden, etwa `/undo`, warten auf die Aktualisierung. Wird ein Versand abgelehnt, bleibt der Entwurf erhalten und eine Fehlermeldung erscheint. Bleibt ein Prompt unbestätigt, prüfe ihn mit [**Als Entwurf behalten**](#follow-ups). Ein unbestätigter Slash-Befehl wartet auf seine Bestätigung. Beim Wiederverbinden wird nichts automatisch erneut gesendet.

Beim automatischen Speichern können die ältesten ausstehenden Bestätigungen für Prompts oder Befehle in geschlossenen Unterhaltungen entfallen. Sie blockieren das Senden nach einem Neustart dann nicht mehr.
