# Dateien und Git

Lesen und bearbeiten Sie die Dateien Ihres Projekts, prüfen Sie, was Agenten geändert haben, und committen Sie es. Öffnen Sie **Dateien** im rechten Panel: **Arbeitsbereich** zeigt die Dateien, **Änderungen** alles noch nicht Committete und **Commits** den Verlauf.

## Dateien durchsehen {#browse-workspace}

1. Wählen Sie **Arbeitsbereich** und öffnen Sie Ordner.
2. Wählen Sie bei einer Datei die Augen-Schaltfläche, um sie neben der Unterhaltung zu lesen. Wählen Sie sie erneut, um die Datei zu schließen.

Um einen anderen Worktree zu lesen, wählen Sie ihn unter **Worktree ansehen**. Die Unterhaltung bleibt, wo sie ist.

Dateien und Ordner haben Aktionen wie **Pfad kopieren**. In der Desktop-App können Sie sie bei einem Projekt auf diesem Computer auch mit Ihrem System öffnen.

Eine Datei eines Projekts auf einem anderen Computer hat **Kopie öffnen**, im Browser **Kopie herunterladen**. Die Desktop-App speichert die Kopie unter **Downloads/CodeNomad**, ein Telefon öffnet das Teilen-Menü, und Änderungen an der Kopie lassen das Original unverändert.

### Details zur Dateiliste {#file-list-details}

- Änderungen auf dem Datenträger erscheinen in geöffneten Ordnern von selbst, höchstens alle fünf Sekunden. **Aktualisieren** prüft sofort.
- Von Git ignorierte Dateien werden angezeigt. Um sie auszublenden, aktivieren Sie **Einstellungen → Erweitert → .gitignore-Dateien beachten**.

## Text in Dateien suchen {#search-file-contents}

Tippen Sie im **Arbeitsbereich** in **In Dateien suchen…** und drücken Sie Enter. Wählen Sie ein Ergebnis, um die Datei an dieser Zeile zu öffnen. **Zurück zu Dateien** behält Ihre Ergebnisse, und **Ergebnisse anzeigen** holt sie wieder hervor.

Die Suche nimmt eine Zeile exakten Textes mit bis zu 512 Bytes, auf Wunsch mit **Groß-/Kleinschreibung beachten**. Sie liefert bis zu 100 passende Zeilen und sagt Ihnen, wenn Ergebnisse abgeschnitten wurden.

## Bearbeiten und speichern {#edit-save}

1. Öffnen Sie eine Textdatei. Bei Markdown, HTML oder Mermaid (`.mmd`) wählen Sie **Quellcode anzeigen**.
2. Bearbeiten Sie sie und wählen Sie dann **Speichern** oder drücken Sie Ctrl+S (Cmd+S unter macOS). Ändern können Sie das unter [Tastenkürzel](shortcuts.md).

Hat sich die Datei inzwischen auf dem Datenträger geändert, fragt CodeNomad, bevor es sie überschreibt. Wählen Sie **Abbrechen**, um Ihren Entwurf zu behalten und die Datei unangetastet zu lassen. Speichern stagt und committet nichts.

### Details zu Entwürfen {#file-drafts}

- In der Desktop-App können Sie mit **Schwebendes Fenster** lesen oder bearbeiten, während Sie chatten. **In Unterhaltung andocken** holt die Datei zurück.
- Ist **Vorherigen Zustand wiederherstellen** aktiviert, kommen nicht gespeicherte Entwürfe nach einem Neustart zurück, bis zu 32 Dateien und insgesamt 256 KiB.
- Lässt sich ein Entwurf beim Schließen eines Fensters nicht behalten, können Sie ihn in einem separaten Fenster mit **Kopieren** sichern.
- **Aktualisieren** fragt, bevor es einen Entwurf verwirft.

## Andere Dateien und Diffs ansehen {#preview-limits}

| Datei | Was Sie sehen |
| --- | --- |
| Markdown | Eine formatierte Seite. Wie in einer Unterhaltung können Sie [wählen, wo sich Links öffnen](browser-sidecars.md#links). |
| HTML | Auf dem Desktop und im Browser eine offline gerenderte Seite: Sie lädt keine weitere Datei, und ihre Links führen nicht aus ihr heraus. |
| Mermaid | Ein Diagramm mit [denselben Grenzen wie in Antworten](conversations.md#mermaid). |
| Bild | **+** und **-** zoomen, Ziehen verschiebt, **An Fenster anpassen** setzt zurück. |
| Video | Öffnen Sie die Datei in einer Antwort oder in der Dateiliste. Wählen Sie **Abspielen**, verschieben Sie den Regler oder schalten Sie den Ton aus. Die unterstützten Formate hängen vom Gerät ab. |
| Andere Binärdatei | Keine Vorschau. |

Videos werden während der Wiedergabe geladen, auch von einem anderen Computer. Nach einem Verbindungsabbruch öffnet sich das unveränderte Video pausiert an derselben Stelle. Für andere Vorschauen gilt eine Grenze von 5 MiB.

Wenn die Wiedergabe fehlschlägt, wählen Sie **Aktualisieren** oder bei lokalen Dateien **Mit Standardanwendung öffnen**. Die Linux-App verwendet GStreamer. Installieren Sie für MP4 mit H.264 und AAC unter Ubuntu `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good` und `gstreamer1.0-libav`.

## Änderungen prüfen und committen {#stage-commit}

**Änderungen** und **Commits** brauchen eine geöffnete Unterhaltung.

1. Wählen Sie **Änderungen** und dann bei einer Datei die Augen-Schaltfläche, um ihr Diff zu lesen.
2. Wählen Sie **Datei stagen**, um sie in den nächsten Commit aufzunehmen, oder ziehen Sie sie nach **Gestagte Änderungen**. **Datei unstagen** nimmt sie heraus, ohne Ihre Änderung zu verlieren.
3. Schreiben Sie oben unter **Gestagte Änderungen** eine Nachricht und wählen Sie **Commit erstellen**. Nur gestagter Inhalt wird committet.

Um eine Änderung zu verwerfen, öffnen Sie das Menü der Datei und wählen Sie **Änderungen verwerfen**. Das lässt sich nicht rückgängig machen, und eine neue Datei wird gelöscht. Das Verwerfen einer gestagten Datei verwirft auch ihre übrigen Änderungen; die Rückfrage weist darauf hin.

Prüfen Sie vor dem Commit die gestagten Dateien, besonders während Agenten arbeiten.

### Details und Grenzen {#commit-details}

- Um mehrere Dateien gemeinsam zu stagen, wählen Sie sie mit Ctrl oder Shift und Klick aus (Cmd unter macOS).
- **Ersetzen** ändert den letzten Commit des daneben angezeigten Branches (Amend). Dabei werden Git-Hooks übersprungen; nötig ist ein Branch, kein Detached HEAD.
- Eine lange Liste zeigt 200 Dateien und dann **200 weitere anzeigen**. Sammelaktionen erfassen nur die sichtbaren Dateien.
- Jeder Worktree behält seine eigene Commit-Nachricht.
- Ist Ihr Projekt ein Ordner innerhalb eines Repositorys, wird **Commit erstellen** abgelehnt, solange Dateien außerhalb davon gestagt sind. Öffnen Sie das ganze Repository, um sie zu committen.

## Commit-Verlauf lesen {#commit-history}

Wählen Sie **Commits**, dann einen Commit und bei einer seiner Dateien die Augen-Schaltfläche. Jede Datei wird mit dem ersten Eltern-Commit verglichen. Es wird nichts ausgecheckt.

**Geladene Commits filtern…** durchsucht nur die bereits aufgelisteten Commits. **Ältere Commits laden** lädt weitere, und **Aktualisieren** zeigt neue.

## Leerraum und Zeilenenden {#whitespace-line-endings}

**Einstellungen → Erweitert → Reine Leerraumänderungen ausblenden** ist aktiviert. **Änderungen** lässt dann nicht gestagte Dateien weg, die sich nur in Leerraum oder Zeilenenden unterscheiden, und Diffs ignorieren Einrückungen und Leerzeichen am Zeilenende. Deaktivieren Sie die Option, um sie zu sehen. Gestagte, neue, gelöschte, umbenannte und binäre Dateien werden immer aufgeführt, und Commits verwenden immer den echten Inhalt.

Diffs heben weder Zeilenenden noch eine Byte-Order-Mark hervor. Hat sich sonst nichts geändert, weist ein Hinweis darauf hin.

## Git initialisieren {#initialize-git}

Öffnen Sie in einem Ordner, der kein Repository ist, **Änderungen** oder **Commits** und wählen Sie **Git initialisieren**. Es läuft sofort im geöffneten Ordner und erstellt keinen ersten Commit.

Dafür muss [Git auf dem Computer installiert](install.md#requirements) sein, auf dem Ihr Projekt liegt.
