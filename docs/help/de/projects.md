# Projekte und Worktrees

- Ein Projekt ist ein Ordner, den Sie in einem CodeNomad-Tab geöffnet haben. Seine Unterhaltungen lesen und ändern die Dateien in diesem Ordner.
- Ein Worktree ist eine zweite Kopie der Dateien eines Git-Repositorys, in einem eigenen Ordner und auf einem eigenen Branch. Unterhaltungen in verschiedenen Worktrees können gleichzeitig arbeiten, ohne die Dateien der anderen anzurühren.

## Ein Projekt öffnen {#open-project}

Wählen Sie in einem leeren Tab einen dieser Wege:

- Wählen Sie unter **Durchsuchen** den Computer, dann einen Ordner und **Öffnen**.
- Wählen Sie ein Projekt unter **Zuletzt verwendete Tabs**.
- Wählen Sie **Git-Repo klonen**, um eines von einer Git-Adresse zu kopieren.
- Wählen Sie **Temporärer Tab**, um [etwas ohne Ordner auszuprobieren](#temporary-workspaces).

Einen leeren Tab erhalten Sie mit **+** oder Ctrl+N (Cmd+N unter macOS).

Wenn Sie unter **Durchsuchen** einen Server wählen, sehen Sie dessen Ordner, nicht die Ihres Geräts. Siehe [Ein entferntes Projekt in einem Tab öffnen](remote-access.md#remote-project-tabs). **Git-Repo klonen** und **Temporärer Tab** arbeiten dann auch auf diesem Server.

### Eine verschobene Unterhaltung finden {#moved-conversation}

Wenn ein Agent die Unterhaltung in ein geöffnetes Projekt oder einen seiner Worktrees verschiebt, wählen Sie **Unterhaltung öffnen**, um sie im Tab dieses Projekts fortzusetzen. Sehen Sie **Ordner auswählen**, öffnen Sie den Zielordner selbst und wählen Sie die Unterhaltung aus. Ihr Entwurf und seine Anhänge bleiben im ursprünglichen Tab.

### Ein Repository klonen {#clone-repository}

Geben Sie die **Repository-URL** ein, prüfen Sie den von CodeNomad vorgeschlagenen **Zielordner** und wählen Sie dann **Klonen**.

Die Option **Zielordner zuerst entfernen, falls er bereits existiert.** löscht alles in diesem Ordner. Lassen Sie die Option aus, wenn Sie nicht sicher sind.

### Details zu zuletzt verwendeten Tabs {#recent-details}

- **Zuletzt verwendete Tabs durchsuchen** filtert nach Name oder Pfad. Die Liste behält die letzten 200.
- **Zuletzt verwendete Tabs** aktualisiert die Zeit eines Projekts, wenn Sie es öffnen, eine Unterhaltung öffnen oder erstellen oder darin eine Nachricht senden.
- Klicken Sie bei einem bereits geöffneten Projekt auf seine Zeile, um einen zweiten Tab zu öffnen, oder wählen Sie **Öffnen**, um zum ersten zu wechseln.
- **Anderswo geöffnet** bedeutet, dass das Projekt auch außerhalb dieses Fensters offen ist.
- **Projektaktionen** bietet **Arbeitsbereich umbenennen** und **Aus Liste entfernen**. Das Entfernen löscht keine Datei und keine Unterhaltung.

## Den Starter für neue Tabs verwenden {#new-instance-launcher}

Um ein zuletzt verwendetes Projekt oder ein SideCar zu öffnen, ohne Ihren Tab zu verlassen, klicken Sie mit der rechten Maustaste auf **+**, drücken Sie lange darauf oder klicken Sie auf den kleinen Pfeil in seiner Ecke. Per Tastatur fokussieren Sie **+** und drücken Alt+Down. Tippen Sie zum Filtern, verwenden Sie die Pfeiltasten und dann Enter. Esc schließt den Starter. In einem Tab eines gespeicherten Servers zeigt er die Projekte und SideCars dieses Servers und öffnet sie dort.

## Jeder Unterhaltung einen eigenen Worktree geben {#select-create-worktree}

Tun Sie das, bevor Sie zwei Agenten dasselbe Repository ändern lassen.

1. Wählen Sie **Neue Sitzung**.
2. Öffnen Sie neben dem Eingabefeld die Worktree-Auswahl. **Arbeitsbereich** ist Ihr ursprünglicher Ordner.
3. Wählen Sie **+ Worktree erstellen**, füllen Sie das Feld **Name** aus und wählen Sie dann **Worktree erstellen und verwenden**.
4. Senden Sie Ihre Anfrage. Wiederholen Sie das für jede Aufgabe, die parallel läuft.

Um einen vorhandenen Worktree zu verwenden, wählen Sie ihn in derselben Liste.

### Details und Grenzen {#worktree-details}

- Der Name ist zugleich der Name des Branches. Ein neuer Branch beginnt beim neuesten Commit des aktuellen Worktrees der Unterhaltung, das Repository braucht also mindestens einen Commit. Ein vorhandener Branch wird unverändert verwendet, sofern er nicht bereits woanders ausgecheckt ist.
- Nicht committete Änderungen bleiben, wo sie sind; der neue Worktree erhält sie nicht.
- Neue Worktrees liegen unter `.codenomad/worktrees` im Repository.
- Eine Unterhaltung wird zusammen mit ihren Untersitzungen verschoben, und nur solange keine davon arbeitet.
- Ist Ihr Projekt ein Ordner innerhalb eines Repositorys, muss Git diesen Ordner verfolgen, bevor Sie einen Worktree erstellen können.
- **Worktree ansehen** unter [Dateien](files.md#browse-workspace) ändert nur, was Sie lesen, nicht, wo eine Unterhaltung arbeitet.

## Einen Worktree entfernen {#remove-worktree}

1. Wählen Sie in der Worktree-Auswahl in seiner Zeile **Worktree löschen**.
2. Lassen Sie **Löschen erzwingen (lokale Änderungen verwerfen)** deaktiviert, außer Sie nehmen den Verlust der Änderungen in Kauf.
3. Bestätigen Sie.

Der Ordner wird gelöscht, einschließlich der Dateien, die Git ignoriert, etwa `.env`, und das lässt sich nicht rückgängig machen. Seine Unterhaltungen wechseln zurück zu **Arbeitsbereich**.

Das Löschen wird abgelehnt, solange der Worktree nicht committete Änderungen hat (außer erzwungen), eine arbeitende Unterhaltung oder ein laufendes Terminal enthält oder in einem anderen Tab geöffnet ist. Verwendet ein Programm den Ordner noch, schließen Sie Editoren, Terminals und Dateiüberwachungen und versuchen Sie es erneut. **Bereinigten Fehler kopieren** kopiert den Fehler, um ihn weiterzugeben; lesen Sie ihn vorher.

## Einen Projekt-Tab schließen {#close-stop}

Wählen Sie die Schließen-Schaltfläche des Tabs oder drücken Sie Ctrl+W (Cmd+W unter macOS). Ihre Unterhaltungen laufen weiter, und Ihre Dateien bleiben erhalten. Öffnen Sie den Ordner erneut, um sie wiederzufinden. Um einen Agenten zu stoppen, verwenden Sie **Sitzung stoppen** in seiner Unterhaltung.

Nicht gesendeter Text und Anhänge kommen wieder, wenn Sie den Ordner im selben Fenster erneut öffnen, und zwar für die letzten 16 geschlossenen Projekte.

## Entfernte Tabs wiederherstellen {#restore-remote-tabs}

Ist **Vorherigen Zustand wiederherstellen** aktiviert, kommen Tabs von anderen Servern zusammen mit Ihren Entwürfen zurück.

- Antwortet ein Server nicht, wartet sein Tab. Wählen Sie **Erneut versuchen**, wenn der Server wieder erreichbar ist.
- Ist die Kopplung abgelaufen, fügen Sie unter **Neuer Kopplungslink** einen neuen Link ein und wählen Sie **Verbinden**.
- **Server nicht gefunden** bedeutet, dass der gespeicherte Server nicht mehr vorhanden ist.

Sehen Sie in der Unterhaltung nach, bevor Sie etwas erneut senden: Vielleicht ist es schon beim ersten Mal angekommen.

## Temporäre Tabs {#temporary-workspaces}

Wählen Sie **Temporärer Tab**, um in einem leeren Ordner zu arbeiten, den CodeNomad ohne Git anlegt. Wenn Sie ihn schließen, wählen Sie:

| Wahl | Was passiert |
| --- | --- |
| **Behalten** | Ordner und Unterhaltungen bleiben, und das Projekt kommt zu **Zuletzt verwendete Tabs**. |
| **Verwerfen** | Seine Unterhaltungen, Dateien und Entwürfe werden gelöscht. Das lässt sich nicht rückgängig machen. |
| **Abbrechen** | Der Tab bleibt offen. |

Ein temporärer Tab, den Sie nie benutzt haben, wird ohne Rückfrage verworfen. **Als Projekt behalten** im Menü des Tabs behält ihn jederzeit. **Verwerfen** wird abgelehnt, solange eine Unterhaltung arbeitet oder der Ordner woanders geöffnet ist.

## Git initialisieren oder ohne Git arbeiten {#initialize-git}

Ohne Git oder in einem Ordner, der kein Repository ist, können Sie trotzdem mit Agenten sprechen und Dateien lesen und bearbeiten. Worktrees, Änderungen und Commits brauchen beides: siehe [Git initialisieren](files.md#initialize-git).
