# Dateien und Git

Der rechte Panel-Tab **Dateien** vereint das Durchsuchen von Checkouts, lokale Änderungen und Commit-Verlauf. Eine Zeile auszuwählen ist etwas anderes, als deren zentrale Leseansicht zu öffnen.

## Checkout durchsuchen {#browse-workspace}

1. Öffnen Sie **Dateien** und wählen Sie **Arbeitsbereich**.
2. Wählen Sie **Worktree ansehen**, wenn Sie einen anderen Checkout wünschen; klappen Sie Ordner nach Bedarf auf.
3. Klicken Sie eine Dateizeile zur Auswahl an. Verwenden Sie deren Augenaktion, um die zentrale Vorschau auch ohne aktive Sitzung zu öffnen oder zu schließen. Das Schließen der Vorschau führt zur Projektansicht zurück; das Starten oder Auswählen einer Unterhaltung schließt sie.
4. Verwenden Sie **Aktualisieren**, wenn der sichtbare Schnappschuss erneut geprüft werden soll.

| Modus | Liest | Wirkung auf die Unterhaltung |
| --- | --- | --- |
| Arbeitsbereich | Dateien im durchsuchten Checkout | Keine Sitzungsverschiebung und kein Branch-Checkout |
| Änderungen | Änderungen im Index und Arbeitsbaum | Git-Änderungen erfolgen nur über ausdrückliche Aktionen |
| Commits | Seitenweiser Commit-Verlauf und Revisionsinhalte | Schreibgeschützter Verlauf; kein Checkout |

Aufgeklappte Ordner bleiben bei Moduswechseln erhalten. Sichtbare Arbeitsbereichsordner übernehmen auf dem Backend-Host erstellte, bearbeitete, umbenannte oder gelöschte Dateien von selbst, bei andauernder Aktivität höchstens alle fünf Sekunden; eingeklappte Ordner und andere Worktrees werden erst erneut gelesen, wenn Sie sie anzeigen.

Von Git ignorierte Dateien und Ordner bleiben standardmäßig sichtbar. Aktivieren Sie **Einstellungen → Erweitert → .gitignore-Dateien beachten**, um sie im Arbeitsbereich und in der `@`-Dateisuche auszublenden. `.ignore`-Regeln (einschließlich `!`-Negationen) gelten immer für die `@`-Dateisuche und haben Vorrang vor `.gitignore`.

Zeilenaktionen umfassen **Pfad kopieren** und, soweit der Client Backend-Pfade öffnen kann, Dateimanager-/Editor-/Terminal-Aktionen wie **Mit Standardanwendung öffnen**, **Im Ordner anzeigen**, **Im Dateimanager öffnen** und **Terminal hier öffnen**. Bei wenig Platz können Aktionen unter **Weitere Aktionen für {name}** erscheinen; der Datei- oder Ordnername ersetzt `{name}`. Ein Remote-Browser darf einen Serverpfad nicht als lokalen Gerätepfad voraussetzen; siehe [Fernsteuerung](remote-control.md). Unter Android öffnen das Anhängen von Gerätedateien sowie das Speichern von Anhängen oder Diagnosen die native Android-Systemdateiauswahl (Storage Access Framework).

Workspace-Dateien mit `.mmd` öffnen sich als Diagramm. Mit **Quelltext anzeigen** bearbeiten Sie den Text, mit **Diagramm anzeigen** sehen Sie den aktuellen Entwurf; Speichern bleibt ausdrücklich erforderlich. Es gelten dieselben [Mermaid-Formate und Grenzen](conversations.md#mermaid).

Workspace-Dateien mit `.html` oder `.htm` öffnen sich als gerenderte Vorschau. Mit **Quellcode anzeigen** bearbeiten Sie den Text, mit **HTML-Vorschau** sehen Sie den aktuellen Entwurf. Die Vorschau bleibt offline: Sie lädt keine externen oder benachbarten Dateien, und ihre Links verlassen die Seite nicht.

## Text in Dateien suchen {#search-file-contents}

1. Öffnen Sie **Dateien** und wählen Sie **Arbeitsbereich** für den Ordner oder das Worktree, das Sie durchsuchen möchten. Das funktioniert auch ohne aktive Sitzung.
2. Geben Sie eine einzelne Zeile literalen Unicode-Texts in **In Dateien suchen…** ein (Leerzeichen bleiben erhalten, bis zu 512 Bytes) und schalten Sie bei Bedarf **Groß-/Kleinschreibung beachten** ein.
3. Drücken Sie **Enter** oder wählen Sie **Suchen**, um die Suche zu starten. Wählen Sie während der Suche **Abbrechen**, um sie zu stoppen.
4. Wählen Sie eine Ergebniszeile aus, um die Datei im Quelltext-Reader an der passenden 1-basierten Zeile zu öffnen.

Die Ergebnisse zählen übereinstimmende Zeilen (bis zu 100 Zeilen pro Suche), nicht einzelne Vorkommen innerhalb einer Zeile. Jede Zeile hebt Treffer in einem Auszugsbudget von 400 Bytes hervor (das für einen längeren ersten Treffer erweitert werden kann); ein Auszug kann dennoch gekürzt sein, selbst wenn die Suche selbst nicht gekürzt wurde. Stoppt das Suchbudget oder das 100-Zeilen-Limit die Suche vorzeitig, zeigt CodeNomad einen Hinweis auf gekürzte Ergebnisse.

Beim Öffnen eines Ergebnisses bleiben Ihr Nachrichtenentwurf, ungespeicherte Dateientwürfe, der Dateibaum in **Arbeitsbereich** und die Suchergebnisse erhalten, wenn Sie den Reader schließen. Verwenden Sie **Zurück zu Dateien**, um zum Dateibaum zurückzukehren und die Ergebnisse über **Ergebnisse anzeigen** griffbereit zu halten, oder **Suche leeren**, um Suchanfrage und Ergebnisse zu löschen. Unterstützt der verbundene Server keine Textsuche oder ist er ausgelastet, meldet CodeNomad die Nichtverfügbarkeit ohne lokalen Fallback. Die Suche innerhalb einer geöffneten Datei (**Strg/Cmd+F**) bleibt getrennt.

## Quelltext bearbeiten und sicher speichern {#edit-save}

1. Öffnen Sie eine Textdatei im Arbeitsbereich mit ihrer Augenaktion.
2. Wählen Sie für Markdown **Quellcode anzeigen** zum Bearbeiten oder **Markdown-Vorschau** zum Lesen der Darstellung.
3. Bearbeiten Sie und wählen Sie **Speichern** oder drücken Sie **Ctrl/Cmd+S**, während der Editor fokussiert ist. Ändern oder löschen Sie **Datei speichern** unter [Tastenkürzel](shortcuts.md).
4. Wurde die Datei extern geändert, prüfen Sie die Überschreibbestätigung; wählen Sie **Abbrechen**, um den Entwurf ohne Überschreiben dieser Änderung zu behalten.

Wenn die Desktop-App ein Wiederherstellungsfenster für Entwürfe öffnet, sichern Sie die aufgeführten Änderungen vor dem Schließen mit **Kopieren**.

Speichern schreibt die tatsächliche Datei im durchsuchten Checkout einschließlich eines verknüpften Worktrees; es sendet keinen Prompt und staged/committet die Änderung nicht. Der Konfliktdialog lautet **Die Datei wurde vom Agenten geändert. Die Änderungen des Agenten überschreiben?**; behandeln Sie Änderungen jedes externen Schreibers mit derselben Sorgfalt. Beim Speichern wird die Dateiversion vor dem Ersetzen geprüft; wird dabei eine Änderung erkannt, wird das Speichern abgelehnt und Ihr Entwurf bleibt erhalten, sodass Sie **Aktualisieren** oder erneut **Speichern** können.

Wenn **Vorherigen Zustand wiederherstellen** aktiviert ist, öffnen Sie nach einem Neustart dieselbe Datei im selben Projekt und Worktree, um Ihren Entwurf wiederherzustellen. Hat sich die Datei auf dem Datenträger geändert, behält CodeNomad den Entwurf und weist auf den Konflikt hin. Das Original ändert sich nur beim ausdrücklichen Speichern. Jedes Desktop-Fenster behält bis zu 32 Dateientwürfe mit insgesamt höchstens 256 KiB. Das Schließen eines Fensters wird auch mit ungespeicherten Dateientwürfen fortgesetzt; Änderungen, die nicht gesichert werden konnten, öffnen sich in einem separaten Wiederherstellungsfenster mit **Kopieren**. **Aktualisieren** fragt nach, bevor ein Entwurf verworfen wird.

Das Schließen der Leseansicht über die abschließende Schließen-Schaltfläche führt zur Unterhaltung zurück; das Eingabefeld bleibt darunter verfügbar. Wird die Seitenleiste mit **Rechte Seitenleiste** ausgeblendet oder ist das Fenster zu schmal für sie, bleibt die Leseansicht mit der frei gewordenen Breite geöffnet; erneutes Einblenden lässt sie unverändert. Ein Sitzungs-/Worktree-Wechsel leert die ausgewählte Leseansicht und garantiert kein Speichern ihres Entwurfs. Eine Browser-Vorschau ersetzt die Leseansicht; eine Datei zu öffnen setzt diese Ansicht auf Chat-Modus zurück.

Wählen Sie unter Windows, macOS und Linux in der Symbolleiste der Leseansicht **Schwebendes Fenster**, um die Dateileseansicht auszulagern, während die Unterhaltung im Hauptfenster verfügbar bleibt. Wählen Sie **In Unterhaltung andocken** oder schließen Sie das schwebende Dokumentfenster, um die Leseansicht ohne Schreiben der Datei wieder anzudocken und denselben Entwurf zu behalten; das Schließen eines schwebenden Web-Vorschau-Fensters schließt diese Vorschau. Ein Wechsel zu einem anderen Projekt-Tab blendet das schwebende Fenster aus; die Rückkehr zu seinem zugehörigen Tab zeigt es wieder an, solange die Leseansicht geöffnet bleibt.

Das Ersetzen und Schließen der Leseansicht betrifft nur den aktuellen Projekt-Tab. Mehrere Tabs desselben Projekts können unterschiedliche Dateien lesen oder eine Datei neben Chat-, Web- oder Missionsinhalten bereithalten. Die Auswahl zwischen Quelltext und Darstellung, die Editorauswahl und die Scrollposition bleiben bei Tab-Wechseln erhalten, solange Ziel und Modell im Speicher bleiben. Der Dateien-Modus wird pro Tab wiederhergestellt; Diff- und Zeilenumbruch-Einstellungen bleiben gemeinsam.

Die Quelltextansicht merkt sich den Zeilenumbruch über Dateien und Projekt-Tabs hinweg und stellt ihn mit dem Fensterzustand wieder her.
Beim erneuten Öffnen einer kürzlich angezeigten Quelldatei im selben Projekt-Tab werden Auswahl und Scrollposition wiederhergestellt.
Beim Aktualisieren der Datei oder Ändern der Ansichtsgröße bleibt die erste sichtbare Quellzeile im Blick.

## Schreibgeschützte und begrenzte Vorschauen {#preview-limits}

Wählen Sie in der gerenderten Markdown-Vorschau die Überschrift eines Detailabschnitts, um ihn auf- oder zuzuklappen. Details sind standardmäßig eingeklappt, sofern die Datei sie nicht mit `open` kennzeichnet. Relative Links öffnen die verlinkte Datei in der Leseansicht, externe `http`/`https`- und `mailto`-Links im Systembrowser.

1. Öffnen Sie ein Bild, eine Binärdatei oder historische Änderung mit der Augenaktion.
2. Verwenden Sie bei Diffs nach Bedarf **Zur geteilten Ansicht wechseln** / **Zur einheitlichen Ansicht wechseln**, Zeilenumbruch und die Steuerung unveränderter Bereiche.
3. Schließen Sie die Leseansicht, um zum Chat zurückzukehren.

| Inhalt | Verfügbares Verhalten |
| --- | --- |
| Arbeitsbereichstext einschließlich Markdown-Quelltext | Mit explizitem Speichern bearbeitbar |
| Workspace-`.html` / `.htm` | Gerenderte Offline-Vorschau; **Quellcode anzeigen** zum Bearbeiten |
| Arbeitsbereichsbild | Schreibgeschützte Vorschau. Mit **+** und **−** zoomen, durch Ziehen verschieben und mit **An Fenster anpassen** die Ansicht zurücksetzen. |
| Andere Binärinhalte | Schreibgeschützter Hinweis auf nicht verfügbare Vorschau |
| Text-Diff aus Änderungen/Commits | Schreibgeschützter Vergleich, kein Editor für eine der Seiten |
| Git-Bild-Diff | Vorher-/Nachher-Bilder aus exakt den verglichenen Revisionen |

Vorschaulesevorgänge sind begrenzt; große/nicht unterstützte Inhalte sind gegebenenfalls nicht verfügbar, statt unbegrenzt geladen zu werden. Für historische Bildvorschauen wird niemals ersatzweise die aktuelle Worktree-Datei verwendet. Öffnen Sie die Datei gegebenenfalls mit einer geeigneten externen Anwendung, ohne nur für eine Vorschau ihre Revision zu ändern.

## Stagen, Unstagen und Committen {#stage-commit}

1. Wählen Sie **Änderungen** und prüfen Sie **Gestagte Änderungen** und **Änderungen**.
2. Verwenden Sie **Datei stagen** / **Datei unstagen**, wählen Sie mehrere Zeilen für die entsprechende Auswahlaktion oder ziehen Sie Zeilen zwischen den Abschnitten.
3. Geben Sie oben in **Gestagte Änderungen** eine Nachricht ein und wählen Sie **Commit erstellen**.

Wählen Sie **Ersetzen**, um den daneben angezeigten Commit im angegebenen Branch zu ändern. **Ersetzen** überspringt die Git-Commit-Hooks und ist bei einem losgelösten HEAD nicht verfügbar. Ändert sich HEAD, aktualisiert CodeNomad den Worktree und behält den Nachrichtenentwurf. Prüfen Sie das aktualisierte Ziel, bevor Sie erneut **Ersetzen** wählen.

Tabs für das Wurzelverzeichnis eines Worktrees und seine Unterordner nutzen denselben Git-Index. Liegen gestagte Änderungen außerhalb des geöffneten Ordners, wird **Commit erstellen** abgelehnt. Öffnen Sie das Wurzelverzeichnis des Worktrees, um die Änderungen zu prüfen und zu committen.

Eingeklappte Abschnittsköpfe bleiben Ablageziele. Einklappen oder Moduswechsel bewahren deren Zustand und den Commit-Nachrichtenentwurf. Ein langer Abschnitt zeigt seine ersten 200 Dateien, dann eine Zeile wie **480 Dateien nicht angezeigt** mit **200 weitere anzeigen**, um die nächsten an Ort und Stelle einzublenden; die Abschnittszähler bleiben vollständige Summen, und die aktuelle, in der Vorschau geöffnete und ausgewählte Dateien bleiben angezeigt. Umschalt-Klick-Bereiche umfassen nur angezeigte Zeilen, sodass eine Sammelaktion nie eine Datei einschließt, die Sie nicht sehen. Stagen/Unstagen ändert den Index im durchsuchten Worktree; Committen erfasst ausschließlich gestagte Inhalte. Unstagen verwirft die Änderung im Worktree nicht.

Prüfen Sie gestagte Dateien vor dem Commit, besonders wenn Agenten oder andere Clients dort ebenfalls schreiben.

Jeder Worktree behält seinen eigenen Entwurf für die Commit-Nachricht. Beim Verwerfen vorgemerkter Änderungen nennt die Bestätigung auch betroffene nicht vorgemerkte Änderungen, die der Leerzeichenfilter ausblendet.

## Commit-Verlauf lesen {#commit-history}

1. Wählen Sie **Commits** und einen Commit, um dessen Nachricht und geänderte Dateien zu lesen.
2. Verwenden Sie **Geladene Commits filtern…** für die geladene Menge oder **Ältere Commits laden** für eine weitere Seite.
3. Öffnen Sie eine geänderte Datei mit ihrer Augenaktion.

Der Textverlauf vergleicht den Commit mit seinem ersten Eltern-Commit oder einer leeren Basis beim Wurzel-Commit. HEAD und Sitzungszuordnung bleiben erhalten. Der Filter durchsucht die bereits geladenen Commits. Aktualisieren Sie nach neuen Commits, um vom aktuellen Verlauf auszugehen; bestehende Seiten behalten ihren Ausgangspunkt.

## Leerraum und Zeilenenden {#whitespace-line-endings}

1. Öffnen Sie **Einstellungen → Erweitert → Reine Leerraumänderungen ausblenden**.
2. Deaktivieren Sie dies, wenn Sie nicht gestagte reine Leerraumänderungen prüfen müssen, die in Änderungen fehlen.
3. Prüfen Sie vor dem Commit den tatsächlichen Diff und die gestagten Inhalte.

Die Einstellung ist standardmäßig aktiviert. Sie blendet hauptsächlich passende nicht gestagte Änderungen verfolgter Textdateien aus der Änderungsliste, Zählung, Auswahl, Sammel-Staging und Ziehaktionen aus. Ausgeblendete Dateien bleiben ungestagt. Gestagte Dateien bleiben sichtbar, ebenso nicht verfolgte, hinzugefügte/gelöschte/umbenannte und binäre Dateien.

Gits Listenerkennung kann innere Leerzeichen, reine CRLF-Änderungen und hinzugefügte oder entfernte abschließende Zeilenumbrüche ignorieren. Bei aktiviertem **Reine Leerraumänderungen ausblenden** ignoriert der Diff-Betrachter Einrückungen und nachgestellte Leerzeichen oder Tabs. Ist die Option aus, vergleicht CodeNomad die ungekürzten Zeilen: Wird ein nachgestelltes Leerzeichen durch einen Tab ersetzt, markiert CodeNomad die Zeile als geändert. Staging und Commit verwenden unabhängig von der Anzeige den tatsächlichen Inhalt.

Der Diff-Betrachter normalisiert Zeilenenden und entfernt vor dem Zeilenvergleich eine anfängliche Byte-Reihenfolge-Markierung, unabhängig von der Leerzeicheneinstellung. Haben sich nur diese Bytes geändert, zeigt CodeNomad einen Hinweis statt hervorgehobener Zeilen. Prüfen Sie die Dateibytes, wenn es auf die genauen Unterschiede ankommt.

## Git initialisieren {#initialize-git}

1. Öffnen Sie **Änderungen** oder **Commits** in einem Ordner ohne Repository.
2. Wählen Sie **Git initialisieren**; dies erfolgt sofort ohne Bestätigung.
3. Warten Sie auf die Projekt-/Sitzungsaktualisierung und stagen/committen Sie anschließend ausdrücklich, wenn Sie bereit sind.

Die Initialisierung erstellt `.git` im ausdrücklich geöffneten Ordner; sie initialisiert kein übergeordnetes Verzeichnis und erstellt keinen ersten Commit. Fehlt Git im Backend, bleiben verzeichnisgebundene Unterhaltungen und das Durchsuchen des Arbeitsbereichs möglich, aber Initialisierung und Git-Vorgänge sind nicht verfügbar. Siehe [Projekte](projects.md).
