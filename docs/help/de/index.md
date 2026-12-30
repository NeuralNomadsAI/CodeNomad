# CodeNomad

CodeNomad ist eine App für die Arbeit mit OpenCode-Agenten. Halten Sie mehrere Projekte und Unterhaltungen nebeneinander offen: auf Ihrem Computer, im Browser oder auf dem Smartphone.

[CodeNomad herunterladen](download.md)

{{tour-video}}

## Die erste Antwort erhalten {#read-this-first}

1. [Installieren Sie CodeNomad](install.md) und öffnen Sie es. Fehlt OpenCode, installieren Sie es unter **Einstellungen → OpenCode**.
2. Wählen Sie im leeren Tab **Durchsuchen** und dann den Ordner Ihres Projekts.
3. Öffnen Sie **Einstellungen → Anbieter** und [verbinden Sie einen Modellanbieter](providers.md#connect).
4. Wählen Sie zurück im Projekt **Neue Sitzung** und dann unter dem Eingabefeld ein Modell.
5. Schreiben Sie, was Sie möchten, und drücken Sie Enter.

Der Agent arbeitet in dem Ordner, den Sie geöffnet haben: Er kann dort Dateien lesen und ändern und Befehle ausführen. Wenn Sie Änderungen und Befehle erst freigeben möchten, stellen Sie die Unterhaltung auf [Beaufsichtigt](permissions.md#conversation-mode) um.

## Sie nutzen OpenCode schon? {#from-opencode}

Öffnen Sie denselben Ordner: Ihre Unterhaltungen, Anbieter und Ihre Konfiguration sind schon da. CodeNomad nutzt denselben OpenCode-Dienst wie Ihr Terminal. Eine Unterhaltung, die Sie in einem beginnen, läuft also im anderen weiter. Dafür ist OpenCode 2.6.7 oder neuer nötig. Unter [OpenCode einrichten](opencode.md) legen Sie fest, welche Installation verwendet wird.

## Finden, was Sie brauchen {#explore-by-task}

- **Mit einem Agenten sprechen**: [Unterhaltungen, Modelle, Rückgängigmachen und Befehle](conversations.md)
- **Seine Anfragen beantworten**: [Berechtigungen und Fragen](permissions.md)
- **Seine Arbeit prüfen**: [Dateien, Änderungen und Commits](files.md), [Webvorschau](browser-sidecars.md)
- **Mehrere Agenten ohne Konflikte laufen lassen**: [Projekte und Worktrees](projects.md)
- **Alte Unterhaltungen finden oder aufräumen**: [Verlauf](history.md)
- **Modelle und Werkzeuge verbinden**: [Anbieter](providers.md), [MCP, Plugins und Skills](integrations.md), [Erweiterungen](extensions.md)
- **Alles anpassen**: [Einstellungen](settings.md), [Tastenkürzel](shortcuts.md), [Sprachfunktionen](voice.md)
- **Auf einem Server betreiben**: [eigenständiger Server](server.md), [Netzwerk und TLS](remote-access.md), [Sicherheit](security.md)
- **Ein Problem lösen**: [Fehlerbehebung](troubleshooting.md), [Fehler melden](support.md)

## Lange Arbeit an Missionen übergeben {#missions}

Beschreiben Sie einmal das Ergebnis. Ein Koordinator teilt die Arbeit in Aufgaben auf, gibt sie an andere Agenten weiter und berichtet Ihnen. Eine Mission kann einmal laufen, nach Zeitplan oder wenn sich in Ihrem Projekt etwas ändert. Siehe [Missionen](missions.md) und [Playbooks](playbooks.md).

## Vom Smartphone aus weiterarbeiten {#phone-access}

Scannen Sie einen QR-Code, um ein Smartphone, ein Tablet oder einen anderen Computer mit CodeNomad auf Ihrem Computer zu verbinden. Sie können Unterhaltungen verfolgen, Fragen beantworten und neue Anfragen senden. Die Arbeit bleibt dabei auf Ihrem Computer. Siehe [Fernsteuerung](remote-control.md) und [Mobiler Zugriff](mobile.md).

## Sich in langen Verläufen zurechtfinden {#large-histories}

Durchsuchen Sie alles, was in einer Unterhaltung oder im ganzen Projekt gesagt wurde, und springen Sie mit der Zeitleiste an jede Stelle. Siehe [Verlauf](history.md).

## Was beim Schließen weiterläuft {#state-and-scope}

- **Ein Tab**: Seine Unterhaltungen laufen weiter. Öffnen Sie den Ordner erneut, um sie wiederzufinden.
- **Das Fenster**: Unterhaltungen, Missionen und verbundene Smartphones laufen weiter.
- **Alles**: Wählen Sie **Einstellungen → Info → Fehlerbehebung → Server stoppen**, um auch den CodeNomad-Server zu stoppen, und beenden Sie dann CodeNomad. Missionen und der Zugriff vom Smartphone warten dann bis zum nächsten Start. OpenCode selbst läuft weiter.

## Wo Sie CodeNomad nutzen {#choose-your-client}

- **Desktop-App**: kann alles, auf dem Computer, auf dem Ihre Projekte liegen.
- **Browser**: verbindet sich mit einem Computer, auf dem CodeNomad läuft, ohne etwas auf Ihrem zu installieren.
- **Smartphone**: die [App für Android oder iPhone](mobile.md) oder der Browser dort, genauso verbunden.
