# Authentifizierung und Sicherheit

Wer Zugriff auf CodeNomad hat, kann über OpenCode Befehle auf dem Computer ausführen, auf dem es läuft. Schützen Sie Passwörter, Kopplungslinks und gekoppelte Geräte wie die Schlüssel zu diesem Computer.

## Was ein gekoppeltes Gerät tun kann {#paired-device-access}

Ein gekoppeltes Gerät hat dieselben Rechte wie die App auf dem Computer: Es kann Ihre Agenten ausführen, Dateien lesen, Einstellungen und das Serverpasswort ändern sowie Geräte koppeln oder widerrufen. Koppeln Sie nur Geräte und Personen, denen Sie den ganzen Computer anvertrauen. Siehe [was verfügbar ist](remote-control.md#remote-surface).

Um ein Gerät auszusperren, öffnen Sie **Einstellungen → Remote-Zugriff → Fernsteuerung → Gekoppelte Geräte** und wählen Sie **Widerrufen**.

## Wählen, wie sich der Server authentifiziert {#authentication}

Andere Geräte werden [gekoppelt](remote-control.md). Auf dem Computer selbst meldet sich die Desktop-App von allein an; ein Browser verwendet ein Passwort.

| Methode | Wirkung |
| --- | --- |
| In den Einstellungen festgelegtes Passwort | Wird als Hash in `auth.json` gespeichert und bei jedem Start verwendet. |
| `CODENOMAD_SERVER_PASSWORD` oder `--password` | Gilt für einen Lauf und hat Vorrang vor dem gespeicherten Passwort. |
| `--generate-token` | Gibt ein Token aus, mit dem man sich einmal, vom Computer selbst, innerhalb von 60 Sekunden anmeldet. |

Der Standardbenutzername ist `codenomad`. Setzen Sie das Passwort lieber über die Umgebungsvariable in einer geschützten Diensteinstellung, statt es in einen Befehl zu tippen, denn ein Befehl bleibt in Ihrem Shell-Verlauf.

Ein eigenständiger Server braucht eines davon oder `--remote-control`, um zu starten. Mit `--remote-control` allein fügen Sie `--generate-token` hinzu, wenn Sie sich auch von einem Browser auf diesem Computer anmelden möchten.

## Ein dauerhaftes Passwort einrichten {#bootstrap}

1. Starten Sie auf dem Server ohne Passwortvariable oder -option:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token
```

2. Öffnen Sie in einem Browser auf demselben Computer `<Local Connection URL>/auth/token#<token>`, mit der ausgegebenen Adresse und dem Wert nach `CODENOMAD_BOOTSTRAP_TOKEN:`. Geben Sie diese Ausgabe nicht weiter.
3. Öffnen Sie **Einstellungen → Remote-Zugriff → Direktzugriff (lokales Netzwerk, erweitert) → Serverpasswort**.
4. Wählen Sie **Passwort festlegen** oder, falls eines vorhanden ist, **Passwort ändern**. Geben Sie es zweimal ein, mindestens acht Zeichen, und wählen Sie **Passwort speichern**.

Das Token gilt einmal, 60 Sekunden lang und nicht von einem anderen Gerät. Ist es abgelaufen, starten Sie den Server neu, um ein neues zu erhalten.

Bearbeiten oder veröffentlichen Sie `auth.json` nicht. Lässt sich die Datei nicht lesen oder schreiben, korrigieren Sie ihre Berechtigungen, statt die Authentifizierung auszuschalten. Ein beim Start übergebenes Passwort können die Einstellungen nicht ersetzen: Starten Sie zuerst ohne es neu.

## Browser-Anmeldungen und Widerruf {#sessions}

Eine Browser-Anmeldung endet nach 24 Stunden ohne Nutzung, nach insgesamt sieben Tagen oder beim Neustart des Servers. Abmelden beendet sie. Das Ändern des Passworts meldet jeden Browser dieses Benutzers ab. Gekoppelte Geräte sind davon getrennt: Widerrufen Sie sie einzeln.

Prüfen Sie nach erneutem Anmelden, ob Ihre letzte Aktion ausgeführt wurde, bevor Sie sie wiederholen.

Wenn Sie glauben, dass jemand eingedrungen ist:

1. Trennen Sie den Netzwerkzugriff und legen Sie ein neues Passwort fest.
2. Starten Sie den Server neu (auf dem Desktop **Einstellungen → Info → Fehlerbehebung → Server neu starten**), um alle Browser abzumelden.
3. **Widerrufen** Sie unbekannte Geräte unter **Gekoppelte Geräte**.
4. Entfernen Sie, was ein widerrufenes Gerät hinterlassen haben könnte: unbekannte Chats und Bots in [Ihren Chat-Apps](direct.md#chat-apps) und unbenutzte [Einladungen](remote-control.md#invite-someone). Wählen Sie **Fernsteuerung beenden**, wenn Sie auch den Tunnel schließen möchten.
5. Prüfen Sie Ihre Dateien, Anbieterkonten und die Aktivität in OpenCode: Vor der Trennung gestartete Arbeit kann trotzdem gelaufen sein.

## Transport und Erreichbarkeit absichern {#transport}

Andere Geräte verbinden sich nur über HTTPS. Umgehen Sie Zertifikatswarnungen nicht durch Abschalten der Prüfungen: [Richten Sie vertrauenswürdiges TLS ein](remote-access.md#tls).

`--dangerously-skip-auth` oder `CODENOMAD_SKIP_AUTH` entfernt das Passwort bei lokalem HTTP: Jeder, der es erreicht, auch über einen Reverse-Proxy, kommt hinein. Lassen Sie diese Option aus.

[Leiten Sie einen Reverse-Proxy auf die HTTPS-Adresse](remote-access.md#upgrading). Ein Proxy, der die lokale HTTP-Adresse verwendet, erhält dieselben Rechte wie der Computer selbst und braucht eine eigene Zugriffskontrolle.

## Die Grenze des Hosts verstehen {#host-boundary}

CodeNomad ist keine Sandbox und kein Mittel, mehrere Benutzer zu trennen. `--workspace-root` und `--unrestricted-root` ändern nur, welche Ordner Sie öffnen können. Agenten, Befehle, Plugins und MCP-Werkzeuge handeln mit den Rechten des Benutzers, der den Server ausführt, und mit ihren eigenen Zugangsdaten. Servereinstellungen und der gemeinsame OpenCode-Dienst wirken sich auch auf Ihre anderen Projekte aus. Für echte Isolation verwenden Sie getrennte Systemkonten, Container oder virtuelle Maschinen und [Berechtigungen](permissions.md).

Eine [SideCar](browser-sidecars.md)-Seite läuft als Teil von CodeNomad und kann mit Ihrer angemeldeten Sitzung handeln: Fügen Sie nur Dienste hinzu, denen Sie so sehr vertrauen wie CodeNomad. **SideCars über HTTPS öffnen** unter **Einstellungen → SideCars** lässt auch gekoppelte Browser sie nutzen. Die Desktop-App öffnet manche Werkzeuge ihres eigenen Computers [ohne diesen Zugriff](browser-sidecars.md#register-sidecar).

Prüfen Sie [Erweiterungen](extensions.md), bevor Sie sie installieren.

## Zugangsdaten und Diagnosen vertraulich halten {#privacy}

OpenCode speichert Ihre Anbieterverbindungen und Unterhaltungen. CodeNomad sendet Anbieterschlüssel nicht an den Browser. Wer Ihre Daten erhält, steht unter [Anbieter](providers.md) und [Sprachfunktionen](voice.md#privacy).

- Fügen Sie niemals Passwörter, Tokens, Kopplungslinks oder Cookies in Issues, Screenshots oder geteilte Logs ein.
- Laden Sie Ihren Konfigurationsordner nicht hoch: `auth.json`, `runtime.json`, private Schlüssel und die Tunnel-Identität sind Geheimnisse. Verschlüsseln Sie dessen Sicherungen.
- Entfernen Sie Schlüssel, Pfade, Adressen und Namen, bevor Sie Logs, Netzwerkmitschnitte oder Unterhaltungen weitergeben.

[Fehler melden](support.md#report-a-bug) trägt weder Adressen, Pfade, Zugangsdaten noch Unterhaltungen in das Formular ein. Prüfen Sie, was Sie selbst hinzufügen.
