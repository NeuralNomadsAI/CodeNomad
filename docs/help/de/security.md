# Authentifizierung und Sicherheit

Zugriff auf CodeNomad kann über OpenCode Arbeit auf dem Backend-Host ausführen. Behandeln Sie Serverpasswörter, Browsersitzungen und gekoppelte Geräte als mächtige Zugangsdaten. CodeNomad ist keine mandantenfähige Ausführungs-Sandbox.

## Serverauthentifizierung wählen {#authentication}

| Methode | Lebensdauer und Geltungsbereich |
| --- | --- |
| `--password` oder `CODENOMAD_SERVER_PASSWORD` | Laufzeitüberschreibung für diesen Backend-Prozess. Bei jedem Start erneut nötig; nicht gespeichert. Übersteuert die verwaltete Passwortdatei. |
| In Einstellungen gesetztes Passwort | Speichert einen gesalzenen scrypt-Hash in `auth.json` neben der aktiven Konfigurations-YAML. Bei späteren Starts ohne Laufzeitüberschreibung verwendet. |
| `--generate-token` | Aktiviert lokale einmalige Ersteinrichtung; ausgegebenes Token gilt 60 Sekunden. Kein wiederverwendbares API-Token und kein Fernsteuerungslink. |
| Gerätekopplung | Für andere Geräte erforderlich, direkt über HTTPS oder per [Fernsteuerung](remote-control.md). |

Der Standardbenutzername lautet `codenomad`. Die Authentifizierungsdatei behält ihren Benutzernamen. Der eigenständige Server erfordert ein Kennwort, einen Starttoken, `--remote-control` oder ausdrücklich deaktivierte lokale Authentifizierung. Mit `serve --remote-control` ohne Kennwort ist der Tunnel nach der Kopplung nutzbar. Ergänzen Sie `--generate-token` zur Verwaltung per Loopback.

Bevorzugen Sie geschützte Umgebungs-/Dienstgeheimnisse gegenüber Passwörtern in Befehlsargumenten oder Shell-Verlauf. Wer Ihre Prozessumgebung oder das Konfigurationsverzeichnis einsehen kann, kann die Bereitstellung möglicherweise dennoch kompromittieren.

## Dauerhaftes Passwort erstmalig einrichten {#bootstrap}

1. Starten Sie lokal ohne Laufzeit-Passwortüberschreibung. Verwenden Sie zur Loopback-Ersteinrichtung ohne vorherige Zertifikatseinrichtung `codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token`.
2. Öffnen Sie auf dem Backend-Rechner `<Local Connection URL>/auth/token#<token>` in einem Browser. Verwenden Sie die ausgegebene **Local Connection URL** und ersetzen Sie `<token>` durch den nach `CODENOMAD_BOOTSTRAP_TOKEN:` ausgegebenen Wert. Das Token ist 60 Sekunden gültig. Teilen Sie diese Ausgabe nicht.
3. Öffnen Sie **Einstellungen → Remote-Zugriff → Direktzugriff (lokales Netzwerk, erweitert) → Serverpasswort (nur auf diesem Computer)**.
4. Wählen Sie **Passwort festlegen**, füllen Sie **Neues Passwort** und **Passwort bestätigen** mit mindestens acht Zeichen aus und wählen Sie **Passwort speichern**.
5. Lassen Sie beim nächsten Start `--generate-token` weg und nutzen Sie das Kennwort über Loopback-HTTP. Für Fernzugriff über HTTPS richten Sie [TLS und Kopplung](remote-access.md) ein.

Ersteinrichtung wird nur vom eigenen Loopback-Listener des Hosts angenommen, nicht von LAN-Clients oder Fernsteuerungseingängen. Behalten Sie dafür die standardmäßige Loopback-Bindung. Ein abgelaufenes/verbrauchtes Token erfordert einen neuen Ersteinrichtungsstart. Existiert bereits ein dauerhaftes Passwort, erlaubt die Ersteinrichtungssitzung stattdessen **Passwort ändern**.

`auth.json` wird von der App verwaltet; bearbeiten Sie keinen Hash von Hand und veröffentlichen Sie die Datei nicht. Stammt das Passwort aus CLI/Umgebung, verweigern Einstellungen dessen Ersatz: Starten Sie ohne diese Überschreibung neu, um ein vorhandenes verwaltetes Passwort zu nutzen, oder setzen Sie eines über lokale Ersteinrichtung. Eine unlesbare/unbeschreibbare Auth-Datei benötigt eine OS-Rechte-/Pfadkorrektur, keine deaktivierte Authentifizierung.

## Browsersitzungen und Widerruf {#sessions}

Die Desktop-App öffnet und erneuert ihre Sitzung auf ihrem eigenen lokalen Server ohne Nachfrage, auch wenn ein Serverpasswort gesetzt ist. Entwürfe bleiben geöffnet. Prüfen Sie vor einem erneuten Versuch, ob die Aktion ausgeführt wurde. Wenn dieser Server unerwartet beendet wird, startet das Fenster ihn neu und setzt die Unterhaltung fort.

Die lokale Anmeldung erstellt eine undurchsichtige Backend-Sitzung im Speicher und ein Cookie `codenomad_session` (oder den konfigurierten Namen) mit `HttpOnly`, `SameSite=Lax` und `Path=/`. Das separate Cookie für gekoppelte Geräte hat zusätzlich `Secure`. Das lokale Cookie gilt über Browser-Neustarts hinweg sieben Tage; ein Backend-Neustart macht die Sitzungen im Speicher ungültig. Authentifizieren Sie sich bei Aufforderung an Ort und Stelle erneut, statt fehlgeschlagene Änderungen erneut zu senden.

Eine bewusste Abmeldung widerruft die aktuelle lokale Sitzung. Eine erfolgreiche Passwortänderung auf dem Host widerruft alle lokalen Sitzungen dieses Benutzers, auch die eigene: In Browsern müssen Sie sich erneut anmelden, das Desktop-Fenster öffnet seine Sitzung von selbst wieder. Sitzungen laufen nach 24 Stunden ohne authentifizierte Anfragen oder sieben Tagen ab Erstellung ab. Setzen Sie vor dem Start des Backends `CODENOMAD_SESSION_IDLE_SECONDS` und `CODENOMAD_SESSION_ABSOLUTE_SECONDS` auf positive ganze Sekunden, um dies anzupassen. Gekoppelte Geräte werden separat widerrufen.

Direktes HTTPS erfordert einen [gekoppelten Browser](remote-control.md#direct-https), und Schreibzugriffe müssen den passenden HTTPS-`Origin` verwenden. Nutzen Sie für Passwortänderungen, Verwaltung der Fernsteuerung und Desktop-Fensterproxys Host-Loopback. SideCar-Seiten und WebSockets verwenden standardmäßig ebenfalls Loopback. **SideCars über HTTPS öffnen** unter **Einstellungen → SideCars** erlaubt auf dem Host beides für über direktes HTTPS gekoppelte Browser. Aktivieren Sie die Option nur für Benutzer, die Ihre SideCar-Dienste nutzen dürfen. Der Tunnel blockiert SideCar-Seiten und WebSockets. [Verbinden Sie Reverse-Proxys mit dem HTTPS-Listener](remote-access.md#upgrading), damit die Kopplungs- und Ursprungsprüfungen gelten. Ein Proxy mit Zugriff auf den Loopback-HTTP-Listener hat Host-Rechte und braucht eigene Zugriffskontrollen. Siehe [Remote-Server speichern](remote-access.md#saved-servers) für Verwaltung und sichere Eingabe von Zugangsdaten.

Bei Kompromittierungsverdacht:

1. Begrenzen Sie die Netzwerkfreigabe und setzen Sie auf dem Host ein neues Passwort oder ändern Sie Ihr Laufzeitgeheimnis und starten neu.
2. Starten Sie das Backend neu, um vorhandene lokale Sitzungen ungültig zu machen. Starten Sie die Desktop-App über **Datei → Vollständig beenden** neu: Beim Schließen der Fenster läuft der Server weiter.
3. Verwenden Sie unter **Fernsteuerung → Gekoppelte Geräte** separat **Widerrufen** für unbekannte Geräte. Stoppen Sie Fernsteuerung, wenn Sie deren gesamten Zugriffsweg sofort abschneiden müssen.
4. Prüfen Sie betroffene Dateien, Anbieterkonten und OpenCode-Aktivitäten. Suchen Sie nach Änderungen durch Arbeit, für die der Zugriff vor der Sperre zugelassen war.

Siehe [Fernsteuerung](remote-control.md) für das Ablaufdatum nach 30 Tagen Inaktivität und die fünf Minuten gültigen Kopplungslinks. Die Liste gekoppelter Geräte bleibt nach einer Kennwortänderung oder dem Stoppen des Tunnels erhalten.

## Transport und Listenerfreigabe schützen {#transport}

Verwenden Sie für direkten Fernzugriff vertrauenswürdiges HTTPS. Unverschlüsseltes HTTP bleibt auf Loopback beschränkt; Geräte im LAN oder VPN koppeln sich über HTTPS.

`--dangerously-skip-auth` / `CODENOMAD_SKIP_AUTH` umgeht die Passwortauthentifizierung nur bei Loopback-HTTP. Wer diesen Listener erreichen kann, auch über einen Reverse-Proxy, kann ihn ohne Passwort nutzen. Lassen Sie die Passwortauthentifizierung aktiviert, solange nicht jeder Zugriffsweg geschützt ist. Direktes HTTPS und OpenTunnel erfordern weiterhin ein gekoppeltes Gerät.

Siehe [Vertrauenswürdiges TLS konfigurieren](remote-access.md#tls). Beheben Sie Zertifikatsfehler niemals durch deaktivierte Prüfung.

**`CODENOMAD_SKIP_AUTH=false` lässt die Authentifizierung aktiviert, sofern `--dangerously-skip-auth` nicht angegeben wird.** `1`, `true`, `yes` oder `on` aktivieren die Authentifizierungsumgehung; Groß-/Kleinschreibung und umgebende Leerzeichen werden ignoriert. `0`, `false`, `no`, `off`, leere oder nur aus Leerzeichen bestehende Werte sowie eine nicht gesetzte Variable lassen sie aus. Jeder andere Wert verhindert den Serverstart, auch mit dem CLI-Flag. Das Flag hat Vorrang vor einem gültigen Aus-Wert; siehe [CLI-Referenz](server.md#cli-reference).

## Host-Grenze verstehen {#host-boundary}

`--workspace-root` begrenzt die zu öffnenden Arbeitsbereiche, `--unrestricted-root` lockert die Ordnersuche. Keines ist OS-Gefängnis, Container, Dateisystem-Sandbox oder Einschränkung autorisierter nativer Werkzeuge. Agenten, Shell-Befehle, Plugins und MCP-Werkzeuge handeln mit den Rechten des Ausführungshosts und ihren konfigurierten Zugangsdaten.

[SideCars](browser-sidecars.md) sind vertrauenswürdige Ergänzungen. CodeNomad hält seine Anmelde- und Geräte-Cookies vom SideCar-Dienst zurück, aber die SideCar-Seite lädt im selben Origin wie CodeNomad, und ihre Skripte können mit Ihrer angemeldeten Sitzung handeln. Registrieren Sie nur Dienste, denen Sie ebenso vertrauen wie CodeNomad selbst.

Verwenden Sie für echte Isolation OS-Konten, Container/VMs und vorgelagerte Berechtigungskonfiguration. Gewähren Sie einem Gerät nicht nur deshalb Zugriff, weil es Ihrer Erwartung nach nur einen Tab sehen wird. Serverkonfiguration und gemeinsamer OpenCode-Dienst können andere Unterhaltungen/Projekte betreffen; deren separate Grenzen erläutern [OpenCode-Einrichtung](opencode.md), [Berechtigungen](permissions.md) und [Erweiterungen](extensions.md).

## Zugangsdaten und Diagnosen privat halten {#privacy}

OpenCode verwaltet Anbieterverbindungen und seinen globalen Unterhaltungsspeicher. CodeNomad liest Verbindungsmetadaten und ausgewählte Zugangsdaten serverseitig für unterstützte Nutzungsintegrationen; Browser-APIs liefern keine geheimen Anbieterwerte zurück. Siehe [Anbieter](providers.md).

| Material | Umgang |
| --- | --- |
| Passwörter, Ersteinrichtungstokens, Kopplungslinks, Cookies | Niemals in Issues, Screenshots, Shell-Mitschnitte oder geteilte Logs einfügen. |
| `auth.json`, `runtime.json`, private TLS-Schlüssel, Tunnelidentität, Konfigurationsgeheimnisse | Mit OS-Rechten und verschlüsselten Sicherungen schützen; keine vollständigen Verzeichnisse für Support hochladen. |
| Unterhaltungstext, Anhänge, Arbeitsbereichspfade und Remote-Adressen | Vor Teilen prüfen/schwärzen; sie können Personen, Projekte oder Infrastruktur identifizieren. |
| Anbieterschlüssel und Sprachzugangsdaten | Nur in den vorgesehenen Einstellungen/beim Zugangsdatenverwalter eingeben; prüfen, welcher Anbieter Daten erhält. Siehe [Sprache](voice.md). |
| Debug-/Trace-Logs und Netzwerkmitschnitte | Nur Nötiges sammeln, lokal prüfen und vor Meldung schwärzen. Nicht voraussetzen, dass jede nachgelagerte Werkzeugausgabe frei von Geheimnissen ist. |

**Einstellungen → Info → Fehler melden** bereitet begrenzte Diagnosen vor, ohne Listener, Adressen, Pfade, Zugangsdaten oder Unterhaltungsinhalte vorauszufüllen. Prüfen Sie vor dem Absenden alles selbst Ergänzte. Siehe [Fehlerberichte und Quellcode-Builds](support.md#report-a-bug).
