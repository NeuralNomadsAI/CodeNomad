# Was ist CodeNomad?

CodeNomad ist eine App zum Arbeiten mit Coding-Agenten: Sie sehen alle Agenten aus allen Projekten, am Computer oder auf dem Smartphone. [OpenCode](https://opencode.ai/v2/docs/) führt die Agenten aus, und CodeNomad ist der Ort, an dem Sie mit ihnen arbeiten.

## CodeNomad und OpenCode {#codenomad-and-opencode}

| | Aufgabe |
| --- | --- |
| **OpenCode** | Führt die Agenten aus: spricht mit dem Modell, liest und ändert Dateien, führt Befehle aus und speichert Unterhaltungen und Anbieteranmeldungen. |
| **CodeNomad-Server** | Verbindet die App mit OpenCode. Er führt außerdem Missionen aus, öffnet den Zugriff vom Smartphone und verknüpft Ihre Chat-Apps. Die Desktop-App enthält ihn. |
| **CodeNomad-App** | Was Sie sehen: auf dem Desktop, im Browser oder auf dem Smartphone. |

Weil OpenCode die Unterhaltungen speichert, finden Sie in CodeNomad und in Ihrem Terminal dieselben. Ihre Projektdateien bleiben auf dem Computer, auf dem der CodeNomad-Server läuft. Der gewählte Modellanbieter erhält, was der Agent ihm sendet, wie bei OpenCode allein. Eine verbundene Chat-App oder ein Sprachanbieter erhält, was darüber läuft.

## Vier Begriffe {#four-words}

{{concept-map}}

### Projekt {#project}

Ein Ordner, den Sie in einem CodeNomad-Tab geöffnet haben. Sie können mehrere offen halten, auch von anderen Computern. Siehe [Projekte](projects.md).

### Unterhaltung {#conversation}

Hier bitten Sie einen Agenten um etwas und verfolgen seine Arbeit. Sie hat ihren eigenen Agenten, ihr eigenes Modell und ihren eigenen Entwurf und arbeitet in einem Ordner. Die App nennt sie auch Sitzung. Gibt der Agent einen Teil der Arbeit an einen anderen Agenten weiter, erhält dieser eine Untersitzung, die unter der Unterhaltung angezeigt wird. Siehe [Unterhaltungen](conversations.md).

### Worktree {#worktree}

Eine zweite Kopie der Dateien eines Git-Repositorys, in einem eigenen Ordner und auf einem eigenen Branch. Geben Sie jeder Unterhaltung einen eigenen, dann können zwei Agenten am selben Projekt arbeiten, ohne sich in die Quere zu kommen. Danach prüfen und mergen Sie wie gewohnt. Siehe [Jeder Unterhaltung einen eigenen Worktree geben](projects.md#select-create-worktree).

### Mission {#mission}

Ein Ziel, für das mehr als ein Agent nötig ist. Ein Koordinator teilt es in Aufgaben auf, verteilt sie und berichtet Ihnen. Eine Mission kann sofort starten, nach Zeitplan oder wenn sich etwas ändert. Siehe [Missionen](missions.md).

## Was brauche ich? {#choose}

| Sie möchten | Nutzen Sie |
| --- | --- |
| Eine Frage stellen oder eine Sache ändern | Eine Unterhaltung |
| Zwei Aufgaben gleichzeitig im selben Repository erledigen | Zwei Unterhaltungen, jede in ihrem eigenen Worktree |
| Ein Ziel übergeben und später ein Ergebnis abholen | Eine Mission |
| Nur gefragt werden, wenn Sie gebraucht werden | [Direkt](direct.md) oder [Ihr Smartphone](remote-control.md) |

Bereit? [Holen Sie sich Ihre erste Antwort](index.md#read-this-first).
