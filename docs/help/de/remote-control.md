# Fernsteuerung

Fernsteuerung ermöglicht einem gekoppelten Browser- oder Desktop-Client die Nutzung Ihres laufenden CodeNomad-Backends ohne eingehenden Netzwerkport. Sie benötigt weder Serverpasswort, ein nicht an Loopback gebundenes `--host` noch VPN. Dies ist ein separater Zugriffsweg gegenüber [direkten Verbindungen](remote-access.md).

## Headless-Server {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Verwenden Sie `codenomad-rs` wie im Beispiel, wenn es im `PATH` liegt. Wenn Sie das Archiv selbst entpackt haben, verwenden Sie im entpackten Ordner unter macOS oder Linux `./codenomad-rs` und in PowerShell `.\codenomad-rs.exe`.

Beim Start erscheinen einmaliger Kopplungslink und QR-Code, wenn die Standardausgabe ein Terminal ist. Sonst zeigt der Server den im Terminal auszuführenden Befehl. Führen Sie für jedes Gerät auf dem Host im Terminal als Serverbenutzer `codenomad-rs pair` aus. Verwenden Sie dieselbe Konfiguration wie bei `serve`, einschließlich `--config <path>` oder `CLI_CONFIG`, falls gesetzt.

Führen Sie `./codenomad-rs pair --invite --name Ada` in einem Terminal aus, um eine benannte Einladung zu erstellen.

### Jemanden einladen {#invite-someone}

Eine Einladung koppelt ein Gerät über den Tunnel und ist standardmäßig sieben Tage gültig (`--days N`: 1–30). Teilen Sie den Link vertraulich wie ein Passwort. Die eingeladene Person kann den QR-Code scannen oder den Link in CodeNomad einfügen. Sind bereits 32 Geräte gekoppelt, widerrufen Sie eines, bevor die Einladung genutzt wird.

Mit `pair --invites` sehen Sie, welche Einladungen wann genutzt wurden. Mit `pair --revoke-invite Ada` widerrufen Sie eine Einladung. Mit `--with-devices` widerrufen Sie auch den Zugriff des damit gekoppelten Geräts.

## Starten und koppeln {#start-and-pair}

1. Öffnen Sie auf dem Host **Einstellungen → Remote-Zugriff**.
2. Wählen Sie **Fernsteuerung starten**. Warten Sie auf **Bereit für Remote-Verbindungen**; erstmalige Bereitstellung von Tunnelidentität und Zertifikat kann dauern. Wählen Sie bei **Verbindung wird hergestellt…** **Fernsteuerung beenden**, um den Start abzubrechen.
3. Scannen Sie unter **Weiteres Gerät verbinden** den QR-Code oder wählen Sie **Link kopieren** und öffnen Sie diesen Einmallink auf dem vorgesehenen Gerät.
4. Behalten Sie die Websitedaten des gekoppelten Browsers. Öffnen Sie die Tunneladresse erneut zur Wiederverbindung, solange das Backend läuft.

Der Link gilt **fünf Minuten** und funktioniert **einmal**. Behandeln Sie ihn als Zugangsdaten: Wer ihn einlöst, kann ein gekoppeltes Gerät werden. Der Code steht im URL-Fragment, nicht in der Abfragezeichenfolge. **Neuen Kopplungslink erstellen** macht den vorherigen ungenutzten Link sofort ungültig. Das Backend-Ende storniert den offenen Kopplungslink; Stop und Tunnelfehler stornieren einen Tunnel-Link.

Fügen Sie auf dem anderen Computer den Kopplungslink in **Einstellungen → Server → Serveradresse oder -link** ein.

Fügen Sie zum erneuten Koppeln den neuen Link in das Anmeldeformular des Servers oder Projekts ein.

## Über direktes HTTPS koppeln {#direct-https}

Koppeln Sie den Browser über eine angezeigte HTTPS-IP-Adresse außerhalb von Loopback. Richten Sie zuerst das [Zertifikatsvertrauen](remote-access.md#tls) im Browser ein. Der Tunnel kann ausgeschaltet bleiben.

1. Öffnen Sie auf dem Host **Einstellungen → Remote-Zugriff → Fernsteuerung**.
2. Wählen Sie unter **Direkte HTTPS-Kopplung** in der Zeile der gewünschten Adresse **HTTPS-Kopplungslink erstellen**.
3. Öffnen Sie den Link auf dem Gerät wie einen Tunnel-Link. Sie können ihn auf einer anderen Seite anklicken.

Der Link gilt fünf Minuten, funktioniert einmal und ersetzt einen ungenutzten Link. Wiederholte Fehlversuche werden begrenzt.

Das Gerät nutzt unabhängig vom Tunnel die HTTPS-Adresse unter seinem Namen in **Gekoppelte Geräte**. Bei Ablauf, Widerruf oder einem Adresswechsel koppeln Sie es erneut. Siehe [Verfügbare und nicht verfügbare Oberflächen](#remote-surface).

## Gekoppelte Geräte verwalten {#paired-devices}

1. Kehren Sie auf dem Host zu **Einstellungen → Remote-Zugriff → Fernsteuerung** zurück.
2. Prüfen Sie **Gekoppelte Geräte** und deren **Zuletzt gesehen:**-Zeit. Jedes Gerät ist nach der Plattform und dem Browser benannt, die es gekoppelt haben, etwa `iPhone · Safari`.
3. Wählen Sie **Widerrufen** für ein Gerät, das nicht länger zugreifen soll. Steht dort **Widerruf ausstehend**, wählen Sie vor dem Neustart des Hosts erneut **Widerrufen**.

Widerruf beendet aktuelle HTTP-/SSE-Verbindungen des Geräts sowie zukünftigen Zugriff. Koppeln Sie zum Wiederherstellen mit einem neuen Link. Ein Gerät verfällt nach **30 Tagen ohne Nutzung**. Bei der **Grenze von 32 Geräten** ersetzt ein regulärer Kopplungslink das am längsten nicht gesehene Gerät und schließt dessen Verbindungen. Einladungen werden abgelehnt, bis Sie den Zugriff eines Geräts widerrufen.

Websitedaten löschen, Browserprofile wechseln oder privates Surfen kann erneute Kopplung erfordern.

Eine Änderung des Direktzugriffspassworts widerruft Geräte **nicht**. **Fernsteuerung beenden** trennt den Tunnel, behält aber die Geräteliste; verwenden Sie **Widerrufen**, um die Berechtigung zu entfernen.

### Ohne Positionsverlust erneut koppeln {#re-pair}

1. Zeigt der Browser **Dieses Gerät erneut koppeln**, lassen Sie die Seite offen. Öffnen Sie in der App das Verbindungsformular über die Zeile des gespeicherten Servers oder Projekts.
2. Wählen Sie auf dem Host für den Tunnel **Neuen Kopplungslink erstellen**. Für direktes HTTPS wählen Sie unter **Direkte HTTPS-Kopplung** in der Zeile der ursprünglichen Adresse **HTTPS-Kopplungslink erstellen**.
3. Öffnen Sie den Link im selben Browserprofil, kehren Sie zur wartenden Seite zurück und wählen Sie **Verbindung prüfen**. Fügen Sie im Verbindungsformular des gespeicherten Servers den Link in **Neuer Kopplungslink** ein und wählen Sie **Verbinden**. Zeigt die Android-App **Serveradresse oder -link**, können Sie den neuen QR-Code stattdessen mit der Schaltfläche neben dem Feld scannen.

Die Wiederherstellung bewahrt die geöffnete Seite und Entwürfe; sie wiederholt keine fehlgeschlagene Aktion. Prüfen Sie vor Wiederholung, ob Senden, Antworten oder Löschen wirksam war. Ein Direktzugriffspasswort kann die Fernsteuerungskopplung nicht wiederherstellen.

## Verfügbarkeit und Lebensdauer {#lifetime}

| Aktion/Zustand | Wirkung |
| --- | --- |
| Fernsteuerung starten | Verbindet dieses Backend und merkt die Auswahl für künftige Starts. |
| Remote-Browser schließen | Stoppt weder Host-Backend noch widerruft es das Gerät. |
| Fernsteuerung beenden | Trennt den Tunnelzugriff und löscht automatisches Fortsetzen beim Start; behält Gerätedatensätze. |
| Backend-Ende / letztes Desktop-Fenster schließt und App endet | Fernsteuerung geht offline. OpenCodes gemeinsamer Dienst kann weiterlaufen, kann diese Oberfläche aber nicht durch ein gestopptes Backend bereitstellen. |
| Start nach aktivierter Fernsteuerung | Verbindet sich im Hintergrund erneut. Verwenden Sie auf einem Server ohne Oberfläche die [Kopplungsbefehle im Terminal](#headless-server). |

Verwenden Sie für die automatische Wiederaufnahme einen Server je Konfigurationsverzeichnis. Damit die Fernsteuerung nach dem Beenden der Desktop-App erreichbar bleibt, starten Sie einen [eigenständigen Server](server.md) und lassen Sie ihn laufen.

## Verfügbare und nicht verfügbare Oberflächen {#remote-surface}

Gekoppelte Geräte können normale Projekt-/Unterhaltungs-APIs verwenden, Prompts senden, Dateien prüfen und Berechtigungen/Forms unter denselben Zugehörigkeitsprüfungen beantworten. Kopplung ist mächtiger Zugriff, kein schreibgeschützter Freigabelink. Sie gewährt niemals Loopback-Rechte, auch wenn der Tunnel intern auf dem Host weiterleitet.

| Oberfläche | Über Fernsteuerung |
| --- | --- |
| Normale authentifizierte Oberfläche, Arbeitsbereiche, Unterhaltungen und SSE | Für gekoppelte Geräte verfügbar. |
| Gerätezugriff | Koppeln Sie das Gerät, um eine Verbindung herzustellen. Mit **Widerrufen** auf dem Host entziehen Sie den Zugriff. Löschen Sie in diesem Browser die Websitedaten, um die lokale Gerätekennung zu entfernen. Kennwortverwaltung und Starttoken verwenden Loopback-HTTP. |
| Fernsteuerungsstatus | Für gekoppelte Geräte lesbar; Verwaltung nicht verfügbar. Start/Stop, Kopplungserstellung, Geräteliste und Widerruf bleiben auf dem Host-Zugriffsweg. |
| Gespeicherte Server und Relay | Gekoppelte Browser können [gespeicherte Server](remote-access.md#saved-servers) nutzen und verwalten, wenn der Host dies erlaubt. |
| SideCar-Inhalte und WebSockets | Verwenden Sie Loopback-HTTP. SideCars gespeicherter Server können, sofern unterstützt, als [Webvorschau](browser-sidecars.md#register-sidecar) geöffnet werden. |
| SideCar-Registrierung (`/api/sidecars`) | Für gekoppelte Geräte verfügbar. |
| Inhalt der Web-Vorschau | [Sitzungsbrowser öffnen](browser-sidecars.md#session-browser) |
| Automatisierungsbrücke | Verwenden Sie für `/api/opencode-plugin/` den Loopback-Listener des Hosts. |
| WebSocket-Upgrades | Für Web-Vorschauen und auf gekoppelten Geräten für [Live-Sprachgespräche](voice.md#conversation) verfügbar. |

Für Kennwörter, SideCar-Inhalte und Fernsteuerungsverwaltung gelten beim HTTPS-Direktzugriff dieselben Host-Grenzen.

## Relay und Datenschutz {#relay-privacy}

CodeNomad verwendet [OpenTunnel](https://github.com/anomalyco/opentunnel) und beansprucht eine zufällige Route auf der gemeinsamen Standard-Tunnelidentität des Rechners.

TLS endet im CodeNomad-Backend. Das Relay leitet Chiffretext weiter und kann Anwendungsinhalte nicht lesen, aber Hostnamen, Verbindungszeiten und Datenmengen beobachten. Tunnelzertifikat und privater Schlüssel bleiben auf dem Host. Schützen Sie Tunnelspeicher und CodeNomad-Konfiguration des Hosts wie Zugangsdaten; eine nicht erratbare Adresse ist keine Autorisierung.

`CODENOMAD_REMOTE_CONTROL_API` wählt eine selbst gehostete OpenTunnel-API; ohne Wert gilt der gehostete Dienst. Dies ändert die Tunnelbereitstellung, nicht Kopplungsanforderungen oder blockierte Oberflächen. Zum Umgang mit Zugangsdaten und Diagnosen siehe [Sicherheit](security.md).

## Administratorrichtlinie {#administrator-policy}

Setzen Sie `CODENOMAD_REMOTE_CONTROL=disabled` systemweit und starten Sie CodeNomad neu, um den Tunnel sowie Kopplung und Zugriff gekoppelter Geräte über Tunnel und direktes HTTPS zu deaktivieren. Die Einstellungen zeigen **Vom Administrator deaktiviert**. Bereits gekoppelte Geräte bleiben zum Widerrufen aufgeführt. Eine nicht gesetzte oder leere Variable wendet keine Richtlinie an. Bei einem nicht leeren Wert entfernt das Backend führenden und nachgestellten Leerraum und vergleicht ohne Beachtung der Groß- und Kleinschreibung mit `disabled`. Jeder Wert, der dabei nicht übereinstimmt, auch reiner Leerraum, verhindert den Start des Backends.
