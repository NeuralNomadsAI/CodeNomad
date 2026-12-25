# Integrationen

Eine Integration gibt den Agenten von OpenCode neue Werkzeuge, während eine [Erweiterung](extensions.md) CodeNomad ein Panel hinzufügt.

## Was Sie hinzufügen können {#integration-scopes}

| Sie möchten | So fügen Sie es hinzu | Hier nutzen Sie es |
| --- | --- | --- |
| Die Steuerung einer Anwendung, etwa Blender | [**Integration hinzufügen…**](#integration-rows) | **Status → Plugins** |
| Ein OpenCode-Plugin | [**Plugin hinzufügen…**](#plugin-sources) | **Status → Plugins** |
| Werkzeuge aus einem MCP-Server | [Die Konfiguration von OpenCode](#mcp) | **Status → MCP-Server** |
| Eigene Skills und Befehle | Die Konfiguration von OpenCode | [`@`](#skills) und [`/`](#commands) im Eingabefeld |

Anders als Erweiterungen laufen diese nicht in einer Sandbox: Sie laufen auf dem Computer, auf dem OpenCode läuft, mit Ihren Rechten und im Rahmen der Berechtigungen von OpenCode.

## Eine Integration hinzufügen {#integration-rows}

1. Öffnen Sie unter **Status → Plugins** das **+** und wählen Sie **Integration hinzufügen…**.
2. Wählen Sie eine aus der geprüften Liste, legen Sie den Geltungsbereich fest und wählen Sie **Installieren**. Manche funktionieren nur als **Global**.
3. Bietet ihre Zeile **In Blender installieren** oder den Namen einer anderen Anwendung an, [installieren Sie den Teil in der Anwendung](#application-installation).
4. Wählen Sie bei geöffnetem Dokument in der Anwendung **Verbinden…**, um die Unterhaltung damit zu verknüpfen.

Das Menü **…** der Integration zeigt ihre Verbindung, die Dokumentation, Updates und das Entfernen. Um die Unterhaltung zu trennen, wählen Sie das verbundene Dokument: Die Anwendung bleibt geöffnet, und andere Unterhaltungen behalten ihre Verknüpfung.

## Den Teil in der Anwendung installieren {#application-installation}

Manche Integrationen brauchen zusätzlich einen Teil innerhalb der Anwendung. Wählen Sie im Menü **…** **In Anwendung installieren…**, **Anwendung aktualisieren…** oder **In Anwendung neu installieren…** und bestätigen Sie.

Er wird auf dem Computer installiert, auf dem OpenCode läuft; das muss nicht Ihrer sein. Möglich ist das nicht, wenn OpenCode in WSL läuft.

Ist das Ergebnis ungewiss, prüfen Sie die Anwendung, bevor Sie es erneut versuchen.

## Ein Plugin hinzufügen oder entfernen {#plugin-sources}

1. Öffnen Sie unter **Status → Plugins** das **+** und wählen Sie **Plugin hinzufügen…**.
2. Geben Sie ein npm-Paket ein, etwa `name` oder `name@1.2.3`, oder ein Git-Repository, etwa `github:owner/repo`.
3. Behalten Sie **Global** bei oder wählen Sie **Projekt** nur für diesen Ordner, und wählen Sie dann **Hinzufügen**.

Der Code eines Plugins läuft mit Ihren Rechten in OpenCode: Fügen Sie nur Code hinzu, dem Sie vertrauen. Ein Plugin im **Projekt** läuft immer dann, wenn dieser Ordner in OpenCode geöffnet wird.

Um ein lokales Plugin hinzuzufügen, tragen Sie es in die Konfigurationsdatei von OpenCode ein.

Um eines zu entfernen, öffnen Sie das Menü neben seinem Namen und wählen Sie **Aus Global entfernen** oder **Aus Projekt entfernen**. Das Entfernen kann Unterhaltungen unterbrechen, die es verwenden, und das Entfernen aus **Global** wirkt auch auf andere Projekte.

## Ein Plugin ein- oder ausschalten {#plugins}

Verwenden Sie unter **Status → Plugins** den Schalter **Global** oder **Projekt**. Eine Projekteinstellung hat Vorrang vor der globalen.

Das Menü neben einem Plugin aus einem Paket bietet **Updates für … prüfen** und danach **… aktualisieren**. Ein Update gilt für alle Projekte, die das Paket verwenden.

Wirkt der Status falsch, verwenden Sie **Plugin-Steuerung aktualisieren**. Fahren Sie mit der Maus über den Namen, um zu sehen, woher das Plugin kommt und warum es fehlgeschlagen ist.

## MCP-Server {#mcp}

1. Fügen Sie den Server zur Konfiguration von OpenCode hinzu, wie in der [MCP-Dokumentation von OpenCode](https://opencode.ai/v2/docs/mcp-servers/) beschrieben.
2. Öffnen Sie **Status → MCP-Server** und verbinden oder trennen Sie ihn mit seinem Schalter.

Das Trennen entfernt oder deinstalliert den Server nicht. Andere Clients, die im selben Ordner arbeiten, sehen die Änderung.

Bei einem Server mit dem Status **Anmeldung erforderlich** wählen Sie **Anmelden** und schließen den Vorgang in Ihrem Browser ab. Bei **Client-Registrierung erforderlich** korrigieren Sie die Konfiguration des Servers.

## Skills anhängen {#skills}

Tippen Sie `@` und wählen Sie einen Skill, um ihn an Ihre nächste Nachricht anzuhängen; entfernen Sie ihn vor dem Senden, wenn Sie es sich anders überlegen. Die Liste enthält die Skills, die OpenCode für den Ordner der Unterhaltung findet. Wie Sie einen schreiben, steht unter [OpenCode-Skills](https://opencode.ai/v2/docs/skills/).

## Benutzerdefinierte Befehle {#commands}

Tippen Sie `/`, wählen Sie Ihren Befehl und ergänzen Sie seine Argumente. Wie Sie einen schreiben, steht unter [OpenCode-Befehle](https://opencode.ai/v2/docs/commands/). Fehlt ein neuer Skill oder Befehl, [laden Sie die Konfiguration neu](opencode.md#maintenance): Das kann laufende Arbeit unterbrechen.
