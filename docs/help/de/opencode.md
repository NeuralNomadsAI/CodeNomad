# OpenCode einrichten

CodeNomad führt Ihre Agenten mit OpenCode aus, das auf dem Computer installiert ist, auf dem der CodeNomad-Server läuft. Alle Apps dieses Servers teilen sich einen OpenCode-Dienst.

## Die CLI wählen oder installieren {#select-cli}

1. Öffnen Sie **Einstellungen → OpenCode**. Wird eine Liste **Server** angezeigt, wählen Sie **Dieser Computer**.
2. Sehen Sie bei **OpenCode-Version** nach. Fehlt OpenCode, wählen Sie **OpenCode installieren und starten**.
3. Wählen Sie **Status und Updates prüfen** und dann **Verbinden und fortfahren**, falls angeboten.

Um eine andere Installation zu verwenden, öffnen Sie unter **OpenCode-Binärdatei** **Andere Binärdatei wählen…**, geben Sie ihren Pfad auf diesem Computer ein und wählen Sie **Hinzufügen**. Das funktioniert in der Desktop-App, im Browser auf diesem Computer und in einem [gekoppelten Browser](remote-control.md).

**Für den Benutzer installieren und PATH konfigurieren** ändert die Einrichtung Ihres Terminals; öffnen Sie danach ein neues Terminal.

### Ein älteres OpenCode hat Vorrang {#older-opencode}

| Angebotene Aktion | Was sie tut |
| --- | --- |
| **OpenCode {version} durch OpenCode 2 ersetzen** | Für ein mit npm installiertes 1.x. Nach Ihrer Bestätigung wird es entfernt und OpenCode 2 an derselben Stelle installiert. Ihre OpenCode-Daten bleiben erhalten, und OpenCode 2 importiert die Unterhaltungen aus 1.x. |
| **OpenCode 2 für CodeNomad installieren** | Für eine ältere, anders installierte Kopie. Sie bleibt unangetastet; Ihr Terminal startet sie möglicherweise weiterhin. |

Ist keines möglich, sagt CodeNomad, welchen Befehl oder Ordner Sie korrigieren müssen; wählen Sie dann **Status und Updates prüfen**. Eine von Ihnen gewählte eigene ausführbare Datei wird nie ersetzt.

## Aktualisieren, neu starten oder neu laden {#maintenance}

1. Wählen Sie unter **Einstellungen → OpenCode** **Status und Updates prüfen**.
2. Wählen Sie **Auf OpenCode {version} aktualisieren**, wenn angeboten, und warten Sie. Der laufende Dienst wird nicht neu gestartet.
3. Um die neue Version zu verwenden, wählen Sie **Gemeinsamen Dienst neu starten**.

| Aktion | Wirkung |
| --- | --- |
| **Gemeinsamen Dienst neu starten** oder **OpenCode-Dienst neu starten** unter **Fehlerbehebung** | Wirkt auf jede mit diesem OpenCode verbundene App und unterbricht deren Arbeit. Der Verlauf der Unterhaltungen bleibt. |
| **OpenCode-Konfiguration neu laden** unter **Fehlerbehebung** | Behält den Prozess. Verwirft offene Berechtigungsanfragen und Fragen, schließt interaktive Terminals und kann in jeder verbundenen App die Arbeit unterbrechen. Hintergrundbefehle laufen weiter. |

Laden Sie neu, wenn eine gespeicherte Einstellung oder ein installiertes Plugin nicht erscheint. Sowohl **OpenCode-Dienst neu starten** als auch **OpenCode-Konfiguration neu laden** starten, sobald Sie klicken.

Wählen Sie unter **Server** einen gespeicherten Server, um dessen OpenCode von hier aus zu verwalten.

## Erforderliche, empfohlene und ungeprüfte Versionen {#versions}

- Erforderlich: OpenCode 2.6.7 oder neuer. Von früheren Versionen gespeicherte Unterhaltungen bleiben lesbar.
- Empfohlen: unter **Versionsdetails** angezeigt, wenn sie von der erforderlichen Version abweicht.
- Neuere oder eigene Versionen: werden akzeptiert, solange sie bieten, was CodeNomad braucht.

**Laufender Dienst** erscheint neben **Installierte Version**, wenn beide voneinander abweichen.

## Beim Systemstart starten {#login-start}

**Einstellungen → OpenCode → Beim Systemstart starten** startet den CodeNomad-Server und OpenCode, wenn Sie sich an Ihrem Computer anmelden, auch wenn CodeNomad geschlossen ist. Es ist standardmäßig aus und wirkt ab Ihrer nächsten Anmeldung. Auf einem [eigenständigen Server](server.md) startet nur OpenCode.

| System | Was den Start übernimmt | Nach einem Absturz |
| --- | --- | --- |
| Windows | Eine versteckte geplante Aufgabe, ohne Administratorrechte | Neustart, außer beim OpenCode eines eigenständigen Servers |
| macOS | Ein LaunchAgent | Neustart |
| Linux | Ein systemd-Benutzerdienst, der bei Ihrer Anmeldung startet | Neustart |

Das Ausschalten entfernt diesen Eintrag; was läuft, läuft weiter. **Auf diesem System nicht verfügbar.** erscheint, wo dies nicht unterstützt wird, etwa innerhalb von WSL.

## Umgebung der Sitzung {#session-environment}

Legen Sie Variablen für die Befehle fest, die Agenten ausführen.

1. Öffnen Sie **Einstellungen → Erweitert → Umgebungsvariablen**.
2. Fügen Sie eine Variable hinzu oder ändern Sie einen Wert und wählen Sie **Speichern**.
3. Senden Sie Ihre nächste Nachricht. Ab dann verwendet die Unterhaltung die neuen Werte.

Das Entfernen einer Variable stellt den eigenen Wert des Computers wieder her. Laufende Prozesse behalten die Werte, mit denen sie gestartet wurden. Diese Variablen konfigurieren weder Anbieter noch MCP- oder LSP-Server, separate Terminals oder Hintergrundbefehle. Sie gelten auch, wenn CodeNomad einen gestoppten OpenCode-Dienst startet, nicht für einen bereits laufenden.

## Native Konfigurationsdateien bearbeiten {#configuration-files}

1. Öffnen Sie **Einstellungen → Konfigurationsdateien** und wählen Sie eine **Datei**: die globale `opencode.json` oder `opencode.jsonc`. Standardmäßig wählt CodeNomad die vorhandene Datei (`opencode.jsonc`, wenn beide oder noch keine vorhanden sind) und merkt sich die zuletzt gewählte Datei.
2. Prüfen Sie den angezeigten Pfad, bearbeiten Sie die Datei und wählen Sie **Speichern**.

Legen Sie vor größeren Änderungen eine Kopie an. Ein Syntaxfehler wird mit seiner Zeile angezeigt, verhindert das Speichern aber nicht, und anderswo vorgenommene Änderungen werden nicht zusammengeführt. Meldet ein Speichern einen Konflikt oder ein unvollständiges Schreiben, bleibt Ihr Entwurf erhalten: Kopieren Sie Ihre Änderungen, bevor Sie **Neu laden** wählen; das liest die Datei neu ein, ohne OpenCode neu zu laden.

## Windows und WSL {#execution-host}

Unter Windows braucht CodeNomad ein OpenCode für Windows: Ein in WSL installiertes kann es nicht ausführen. Um in WSL zu arbeiten, betreiben Sie dort den [CodeNomad-Server](server.md).

Die einzige Ausnahme: Ein eigenständiger Windows-Server kann mit **Beim Systemstart starten** eine ausführbare Datei in WSL starten, wenn `server.opencodeBinary` bereits ihren Pfad enthält.

Siehe auch [Anbieter](providers.md), [Integrationen](integrations.md) und die [OpenCode-Dokumentation](https://opencode.ai/v2/docs/).
