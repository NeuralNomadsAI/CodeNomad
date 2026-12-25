# Panel-Erweiterungen

Eine Erweiterung fügt dem rechten Panel von CodeNomad einen Tab hinzu, während eine [Integration](integrations.md) den Agenten von OpenCode neue Werkzeuge gibt.

## Eine Erweiterung finden {#browse}

Öffnen Sie **Rechtes Panel anpassen**, klappen Sie **Erweiterungen** auf und verwenden Sie **Erweiterungen suchen**. Die Liste enthält Ihre installierten Erweiterungen und den [Online-Katalog](https://github.com/NeuralNomadsAI/CodeNomad-Panels).

## Eine installieren {#install}

1. Wählen Sie bei einem Katalogeintrag **Installieren…** oder für ein anderweitig bezogenes Paket **Aus ZIP installieren…**.
2. Prüfen Sie Autor, Repository und Berechtigungen.
3. Aktivieren Sie **Ich vertraue diesem Paket und seinem Autor** und wählen Sie dann **Installieren**.

Eine neue Erweiterung ist für alle Projekte eingeschaltet.

Eine Erweiterung führt fremden Code aus, und weder ihr Katalogeintrag noch der Autorenname beweisen, wer sie geschrieben hat. Vergleichen Sie, wenn möglich, ihren SHA-256-Wert mit einem, den eine vertrauenswürdige Quelle veröffentlicht hat.

## Desktop und Web {#rune}

Erweiterungen funktionieren in der Desktop-App und im Web-Client. In der Desktop-App löst **In schwebendes Fenster abdocken** eine aus dem rechten Panel, und **Wieder im Panel andocken** holt sie zurück.

## Eine ein- oder ausschalten {#activate-scope}

Verwenden Sie das Kontrollkästchen der Erweiterung in **Rechtes Panel anpassen**. Es gilt für alle Projekte auf dem Server, mit dem Sie verbunden sind, nicht nur für Ihr Gerät. **Zurücksetzen** stellt das Layout wieder her und lässt die Erweiterungen, wie sie sind.

## Aktualisieren oder entfernen {#replace-remove}

- **Version ändern…** oder ein ZIP mit derselben ID ersetzt die Erweiterung nach einer neuen Prüfung. Ihre Einstellungen bleiben erhalten.
- **Entfernen…** und dann **Entfernen bestätigen** löscht die Erweiterung samt Einstellungen und Notizen.

Ein Panel, das mit einer OpenCode-Integration oder einem Plugin kommt, aktualisiert sich selbst, wenn die neuere Version denselben Autor und dasselbe Repository hat und keine neue Berechtigung verlangt. Verhält sich eine Erweiterung unerwartet, schalten Sie sie zuerst aus.

## Was eine Erweiterung tun kann {#permissions-sandbox}

Eine Erweiterung läuft in einer Sandbox ohne direkten Zugriff auf Ihre Dateien, Ihr Netzwerk, Ihre Zugangsdaten oder OpenCode. Sie erhält nur, was die Prüfung auflistet, und zwar alles auf einmal, sobald sie eingeschaltet ist. Agenten und Skills, die sie mitbringt, sind etwas anderes: Sie landen in der globalen Konfiguration von OpenCode und arbeiten außerhalb der Sandbox, auch in den eigenen Apps von OpenCode.

Die Sandbox ist keine Garantie: Eine bösartige Erweiterung kann die App trotzdem stören, geben Sie ihr also nie Geheimnisse. Eine, die Bild-Prompts lesen darf, könnte sie weitergeben.

Das Einfügen von Text in das Nachrichtenfeld sendet ihn nie.

### Issues, Pull Requests und Notizen {#work-items}

- Issues und Pull Requests stammen vom Remote `upstream` des Projekts, sonst von `origin`, und werden mit Ihrem angemeldeten `gh`, `glab` oder `tea` gelesen. Öffentliche Repositorys auf github.com, gitlab.com, codeberg.org und gitea.com lassen sich ohne diese Programme lesen. CodeNomad speichert kein Token.
- Wenn eine Erweiterung einen Worktree verlangt, fragt CodeNomad Sie zuerst und verschiebt dann die Unterhaltung und ihre Unteragenten dorthin. Ein Branch `pr-N` hat keinen Upstream: Pushen Sie mit Ihrem üblichen Git-Befehl.
- Notizen werden pro Projekt auf dem Server gespeichert und brauchen Git. Klone und Worktrees desselben Repositorys teilen sie.

## Mit der Erweiterung Design Bilder erstellen {#design}

**Design** ist eine Erweiterung, mit der Sie zusammen mit einem Agenten Bilder erstellen und nebeneinander prüfen.

1. [Verbinden Sie einen Anbieter](providers.md#images), der ein Bildmodell anbietet.
2. [Installieren Sie **Design**](#install), öffnen Sie ihren Tab und wählen Sie **Design-Unterhaltung öffnen**.
3. Beschreiben Sie, was Sie brauchen, und senden Sie es. Der Agent stellt ein paar Fragen, sagt, wie viele Bilder er erstellen wird, erzeugt sie und prüft sie.

Bilder werden unter `.codenomad/design/` im Projektordner gespeichert. CodeNomad schließt sie von Git aus. Um eines zu committen, verwenden Sie `git add -f`.

Das Rückgängigmachen einer Runde oder das Überschreiben eines Bildes kann Dateien vernichten: Kopieren Sie die, die Sie behalten möchten, woandershin.

### Design-Unterhaltung {#design-conversation}

Jeder Projektordner oder Worktree hat seine eigene. Das Öffnen sendet nichts. **Neue Design-Unterhaltung** beginnt neu mit leerem Leuchttisch. Verwenden Sie ein Modell, das Bilder annimmt, damit der Agent sehen kann, was er erstellt hat.

### Leuchttisch {#design-light-table}

Der **Leuchttisch** zeigt die Bilder der angezeigten Unterhaltung, neueste zuerst. Wählen Sie eines, um es größer und in kleinen Größen zu sehen, oder verwenden Sie **Vergleichen** für zwei nebeneinander.

**Starten mit**, **Verfeinern**, **Varianten**, **Im Projekt speichern…** und die anderen Aktionen schreiben nur einen Auftrag in das Nachrichtenfeld. Nichts wird erzeugt, bevor Sie ihn senden. **Bilder pro Runde** reicht von 1 bis 4, voreingestellt ist 3.

### Ohne CodeNomad verwenden {#design-without-codenomad}

Solange Design eingeschaltet ist, sind sein Agent und seine Skills gewöhnliche Dateien in der globalen Konfiguration von OpenCode. Die Terminal- und die Desktop-App von OpenCode haben sie also auch, selbst wenn CodeNomad geschlossen ist. Schalten Sie Design aus, um sie zu entfernen. CodeNomad behält eine von Ihnen bearbeitete Datei und aktualisiert sie nicht mehr, und Ihr eigener Agent `design` oder eigene Skills `design-*` haben Vorrang.

Auf einem Computer ohne CodeNomad kopieren Sie den [Design-Inhaltsordner](https://github.com/NeuralNomadsAI/CodeNomad-Panels/tree/main/design/opencode) mitsamt `NOTICE.md` und Lizenz in den Ordner `.opencode/` eines Projekts oder nach `~/.config/opencode/` und wählen dann den Agenten **design**.

Der Agent und die Skills sind Anpassungen von [Open Design](https://github.com/nexu-io/open-design) (Apache-2.0) und [taste-skill](https://github.com/Leonxlnx/taste-skill) (MIT). Die Erweiterung verwendet Code der Erweiterung MCP Assets (MIT).
