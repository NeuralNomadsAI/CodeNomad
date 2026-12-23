# Fernsteuerung

Fernsteuerung ermöglicht einem gekoppelten Browser- oder Desktop-Client die Nutzung Ihres laufenden CodeNomad-Backends ohne eingehenden Netzwerkport. Sie benötigt weder Serverpasswort, ein nicht an Loopback gebundenes `--host` noch VPN. Dies ist ein separater Zugriffsweg gegenüber [direkten Verbindungen](remote-access.md).

## Headless-Server {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Verwenden Sie `codenomad-rs` wie im Beispiel, wenn es im `PATH` liegt. Wenn Sie das Archiv selbst entpackt haben, verwenden Sie im entpackten Ordner unter macOS oder Linux `./codenomad-rs` und in PowerShell `.\codenomad-rs.exe`.

Beim Start erscheinen einmaliger Kopplungslink und QR-Code, wenn die Standardausgabe ein Terminal ist. Sonst zeigt der Server den im Terminal auszuführenden Befehl. Führen Sie für jedes Gerät auf dem Host im Terminal als Serverbenutzer `codenomad-rs pair` aus. Verwenden Sie dieselbe Konfiguration wie bei `serve`, einschließlich `--config <path>` oder `CLI_CONFIG`, falls gesetzt.

Für einen Headless-Server im lokalen Netzwerk ohne Tunnel siehe [Headless-Server im lokalen Netzwerk](remote-access.md#headless-local-network). Bei laufendem Tunnel nutzt `pair` standardmäßig den Tunnel, während `pair --address <address>` einen direkten HTTPS-Link ausgibt. Einladungen (`--invite`, `--invites`, `--revoke-invite`) erfordern einen laufenden Tunnel.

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

## Ein Gerät von einem gekoppelten Gerät aus hinzufügen {#add-device-from-paired-one}

1. Öffnen Sie auf dem neuen Gerät die Fernsteuerungsadresse oder eine [verifizierte direkte HTTPS-Adresse](#direct-https) im Browser oder geben Sie sie in CodeNomad unter **Durchsuchen → Serveradresse oder -link** ein. Wählen Sie **Zugriff anfragen**. Auf dem ersten Verbindungsbildschirm von CodeNomad verwenden Sie **Serveradresse oder -link**.
2. Zum Genehmigen oder Ablehnen einer Anfrage nutze CodeNomad auf dem Host (Desktop-App oder lokale Loopback-Weboberfläche) oder auf einem gekoppelten Gerät, das mit derselben Adresse verbunden ist. Öffne **Einstellungen → Remote-Zugriff → Gekoppelte Geräte**. Gib unter **Gerätezugriffsanfrage** den **Genehmigungscode** des neuen Geräts ein und wähle **Genehmigen**. Mit **Ablehnen** verweigerst du den Zugriff. Wählen Sie einen gespeicherten Server zuerst unter **Durchsuchen** aus.

Nur der Host oder ein auf derselben Verbindung gekoppeltes Gerät kann zustimmen: Entfernte Geräte müssen denselben Tunnel oder dieselbe direkte HTTPS-Adresse wie das anfragende Gerät verwenden. Anfragen laufen nach drei Minuten ab. Wählen Sie auf der Kopplungsseite oder in CodeNomad **Abbrechen**, um eine ausstehende Anfrage zurückzuziehen. Lassen Sie CodeNomad auf dem Host oder einem gekoppelten Gerät geöffnet, um die Benachrichtigung in der App zu sehen.

## Über direktes HTTPS koppeln {#direct-https}

Geräte lassen sich bei gestopptem Tunnel direkt über LAN oder Tailscale koppeln. Fügen Sie den Link in CodeNomad ein oder scannen Sie den QR-Code in CodeNomad für Android oder iOS. CodeNomad prüft das generierte Zertifikat anhand des Links. Koppeln Sie mit einem neuen Link, wenn sich das Zertifikat ändert. Wählen Sie einen gespeicherten Server unter **Durchsuchen** aus und fügen Sie den neuen Link in **Neuer Kopplungslink** ein. Browser zeigen eine Warnung, solange sie dem Zertifikat nicht vertrauen. [Konfigurierte DNS-Aliasse und Reverse-Proxys](remote-access.md#upgrading) verwenden [vertrauenswürdiges TLS](remote-access.md#tls).

Verwenden Sie unterschiedliche Hostnamen, um mehrere Kopplungen im selben Browserprofil zu behalten. Cookies gelten für alle Ports eines Hostnamens. Eine Kopplung an einem anderen Port ersetzt daher das bisherige Kopplungs-Cookie des Browsers.

1. Öffnen Sie auf dem Host **Einstellungen → Remote-Zugriff → Fernsteuerung**.
2. Wählen Sie unter **Direkte HTTPS-Kopplung** die Adresse in **HTTPS-Adresse**. Die empfohlene Netzwerkadresse steht, sofern verfügbar, an erster Stelle. Wählen Sie **HTTPS-Kopplungslink erstellen**.
3. Scannen Sie unter **Weiteres Gerät verbinden** den Kopplungs-QR-Code oder öffnen Sie den Link auf dem vorgesehenen Gerät.

Auf einem Headless-Server führen Sie stattdessen `codenomad-rs pair` (oder `codenomad-rs pair --address <address>`) im Terminal auf dem Host aus; siehe [Headless-Server im lokalen Netzwerk](remote-access.md#headless-local-network).

Für den Link gelten dieselben Regeln (fünf Minuten, einmalig); er ersetzt jeden ungenutzten Link, und wiederholte falsche Codes werden gedrosselt.

Ein solches Gerät verbindet sich nur über seine HTTPS-Adresse, nie über den Tunnel, und **Gekoppelte Geräte** zeigt diese Adresse unter seinem Namen. Das Beenden der Fernsteuerung storniert den Link nicht und trennt diese Geräte nicht; **Widerrufen**, 30 Tage ohne Nutzung, das Limit von 32 Geräten oder das Entfernen der Adresse aus der Konfiguration beenden ihren Zugriff. Direktes HTTPS erfordert ein gekoppeltes Gerät. Wenn die Gerätezugangsdaten ablaufen, widerrufen oder mit den Websitedaten gelöscht werden, koppeln Sie erneut mit einem neuen Link.

Siehe [verfügbare Funktionen](#remote-surface), einschließlich der direkten HTTPS-Ausnahme für SideCar-Inhalte. Die Kopplung erteilt keine Loopback-Rechte, auch nicht über einen Proxy auf dem Host.

## Gekoppelte Geräte verwalten {#paired-devices}

1. Kehren Sie auf dem Host zu **Einstellungen → Remote-Zugriff → Fernsteuerung** zurück.
2. Prüfen Sie **Gekoppelte Geräte** und deren **Zuletzt gesehen:**-Zeit. Native Apps übermitteln den Geräte- oder Computernamen, Browser die Plattform und den Browser wie `iPhone · Safari`, und mit **Umbenennen** lässt sich jeder Name ändern.
3. Wählen Sie **Widerrufen** für ein Gerät, das nicht länger zugreifen soll. Steht dort **Widerruf ausstehend**, wählen Sie vor dem Neustart des Hosts erneut **Widerrufen**.

Widerruf beendet aktuelle HTTP-/SSE-Verbindungen des Geräts sowie zukünftigen Zugriff. Koppeln Sie zum Wiederherstellen mit einem neuen Link. Ein Gerät verfällt nach **30 Tagen ohne Nutzung**. Bei der **Grenze von 32 Geräten** ersetzt ein regulärer Kopplungslink das am längsten nicht gesehene Gerät und schließt dessen Verbindungen. Widerrufen Sie den Zugriff eines Geräts, bevor Sie eine Einladung verwenden oder ein neues Gerät genehmigen.

Websitedaten löschen, Browserprofile wechseln oder privates Surfen kann erneute Kopplung erfordern.

Eine Änderung des lokalen Serverpassworts lässt die Gerätekopplungen bestehen. **Fernsteuerung beenden** trennt den Tunnel, behält aber die Geräteliste. Verwenden Sie **Widerrufen**, um den Zugriff zu entziehen.

### Ohne Positionsverlust erneut koppeln {#re-pair}

1. Zeigt der Browser **Dieses Gerät erneut koppeln**, lassen Sie die Seite offen. Öffnen Sie in der App das Verbindungsformular über die Zeile des gespeicherten Servers oder Projekts.
2. Wählen Sie auf dem Host für den Tunnel **Neuen Kopplungslink erstellen**. Für direktes HTTPS wählen Sie unter **Direkte HTTPS-Kopplung** die ursprüngliche **HTTPS-Adresse**, dann **HTTPS-Kopplungslink erstellen**.
3. Öffnen Sie den Link im selben Browserprofil und kehren Sie zur wartenden Seite zurück. Sobald sie wieder den Fokus erhält oder sichtbar wird, prüft sie die Verbindung automatisch. Mit **Verbindung prüfen** können Sie auch manuell prüfen. Fügen Sie im Verbindungsformular des gespeicherten Servers den Link in **Neuer Kopplungslink** ein und wählen Sie **Verbinden**. Zeigt die Android- oder iOS-App **Serveradresse oder -link**, können Sie den neuen QR-Code stattdessen mit der Schaltfläche neben dem Feld scannen.

Die Wiederherstellung bewahrt die geöffnete Seite und Entwürfe; sie wiederholt keine fehlgeschlagene Aktion. Prüfen Sie vor Wiederholung, ob Senden, Antworten oder Löschen wirksam war.

## Verfügbarkeit und Lebensdauer {#lifetime}

| Aktion/Zustand | Wirkung |
| --- | --- |
| Fernsteuerung starten | Verbindet dieses Backend und merkt die Auswahl für künftige Starts. |
| Remote-Browser schließen | Stoppt weder Host-Backend noch widerruft es das Gerät. |
| Fernsteuerung beenden | Trennt den Tunnelzugriff und löscht automatisches Fortsetzen beim Start; behält Gerätedatensätze. |
| Backend-Ende oder **Datei → Vollständig beenden** auf dem Desktop | Fernsteuerung geht offline. OpenCodes gemeinsamer Dienst kann weiterlaufen, kann diese Oberfläche aber nicht durch ein gestopptes Backend bereitstellen. |
| Start nach aktivierter Fernsteuerung | Verbindet sich im Hintergrund erneut. Verwenden Sie auf einem Server ohne Oberfläche die [Kopplungsbefehle im Terminal](#headless-server). |

Verwenden Sie für die automatische Wiederaufnahme einen Server je Konfigurationsverzeichnis. Beim Schließen der Desktop-Fenster bleibt die Fernsteuerung verfügbar. Ohne Desktop-App nutzen Sie dafür einen separat verwalteten [eigenständigen Server](server.md).

## Verfügbare und nicht verfügbare Oberflächen {#remote-surface}

Gekoppelte Geräte können normale Projekt-/Unterhaltungs-APIs verwenden, Prompts senden, Dateien prüfen und Berechtigungen/Forms unter denselben Zugehörigkeitsprüfungen beantworten. Kopplung ist mächtiger Zugriff, kein schreibgeschützter Freigabelink. Sie gewährt niemals Loopback-Rechte, auch wenn der Tunnel intern auf dem Host weiterleitet.

| Oberfläche | Über Fernsteuerung |
| --- | --- |
| Normale authentifizierte Oberfläche, Arbeitsbereiche, Unterhaltungen und SSE | Für gekoppelte Geräte verfügbar. |
| Passwortanmeldung, Passwortänderungen, lokale Token-Ersteinrichtung | Nur über Loopback auf dem Host. Andere Geräte werden gekoppelt. |
| Fernsteuerungsstatus | Gekoppelte Geräte können den Status, die Geräteliste und offene Zugriffsanfragen für ihren Tunnel oder ihre direkte HTTPS-Adresse einsehen. Das Starten und Stoppen, Erstellen von Kopplungslinks und Widerrufen von Geräten erfordert Hostzugriff. |
| Gespeicherte Server und Backend-Relay | Gekoppelte Clients können die auf dem Host gespeicherten Server nutzen und verwalten, wenn die Funktion und der Host dies erlauben. Siehe [gespeicherte Server](remote-access.md#saved-servers). |
| Verwaltung gekoppelter Server | Wähle in CodeNomad Desktop unter **Einstellungen → Info**, **Einstellungen → OpenCode**, **Einstellungen → Remote-Zugriff** oder **Einstellungen → Konfigurationsdateien** einen gekoppelten Server aus, um OpenCode-Protokolle einzusehen, gekoppelte Geräte zu verwalten (Kopplungslinks, Umbenennen, Widerrufen und Vorschauen, ohne den Tunnel zu stoppen), OpenCode-Konfigurationsdateien zu bearbeiten oder **Server aktualisieren** auf einem eigenständigen Server auszuführen. Ein gekoppelter Browser kann **Einstellungen → OpenCode** für seinen eigenen Server öffnen; die übrigen Steuerungen bleiben gesperrt. |
| Server neu starten | Von einem Smartphone, einem Browser oder einem anderen PC aus, der am Server angemeldet ist, startet **Einstellungen → Info → Server neu starten** ihn neu und trennt kurz alle Geräte. |
| Server stoppen | Von einem Smartphone, einem Browser oder einem anderen PC aus, der am Server angemeldet ist, stoppt **Einstellungen → Info → Server stoppen** ihn nach einer Bestätigung und trennt alle Geräte. Starte CodeNomad auf dem Computer des Servers erneut. |
| Desktop-Remote-Fenster und Fenster-Proxy | Nur auf dem Host (`/api/remote-proxy/`). |
| SideCar-Seiten und WebSockets (`/sidecars/`) | Der Tunnel blockiert beides. Ein über direktes HTTPS gekoppelter Browser kann beides nutzen, wenn auf dem Host [**SideCars über HTTPS öffnen**](browser-sidecars.md#register-sidecar) unter **Einstellungen → SideCars** aktiviert ist. |
| SideCar-Registrierung (`/api/sidecars`) | Für gekoppelte Geräte und lokale Clients verfügbar. |
| Inhalt der Web-Vorschau | [Sitzungsbrowser öffnen](browser-sidecars.md#session-browser) |
| Automatisierungsbrücke | Verwenden Sie für `/api/opencode-plugin/` den Loopback-Listener des Hosts. |
| WebSocket-Upgrades | Für Web-Vorschauen und auf gekoppelten Geräten für [Live-Sprachgespräche](voice.md#conversation) verfügbar. |

## Relay und Datenschutz {#relay-privacy}

CodeNomad verwendet [OpenTunnel](https://github.com/anomalyco/opentunnel) und beansprucht eine zufällige Route auf der gemeinsamen Standard-Tunnelidentität des Rechners.

TLS endet im CodeNomad-Backend. Das Relay leitet Chiffretext weiter und kann Anwendungsinhalte nicht lesen, aber Hostnamen, Verbindungszeiten und Datenmengen beobachten. Tunnelzertifikat und privater Schlüssel bleiben auf dem Host. Schützen Sie Tunnelspeicher und CodeNomad-Konfiguration des Hosts wie Zugangsdaten; eine nicht erratbare Adresse ist keine Autorisierung.

`CODENOMAD_REMOTE_CONTROL_API` wählt eine selbst gehostete OpenTunnel-API; ohne Wert gilt der gehostete Dienst. Dies ändert die Tunnelbereitstellung, nicht Kopplungsanforderungen oder blockierte Oberflächen. Zum Umgang mit Zugangsdaten und Diagnosen siehe [Sicherheit](security.md).

## Administratorrichtlinie {#administrator-policy}

Setzen Sie `CODENOMAD_REMOTE_CONTROL=disabled` systemweit und starten Sie CodeNomad neu, um den Tunnel sowie Kopplung und Zugriff gekoppelter Geräte über Tunnel und direktes HTTPS zu deaktivieren. Die Einstellungen zeigen **Vom Administrator deaktiviert**. Bereits gekoppelte Geräte bleiben zum Widerrufen aufgeführt. Eine nicht gesetzte oder leere Variable wendet keine Richtlinie an. Bei einem nicht leeren Wert entfernt das Backend führenden und nachgestellten Leerraum und vergleicht ohne Beachtung der Groß- und Kleinschreibung mit `disabled`. Jeder Wert, der dabei nicht übereinstimmt, auch reiner Leerraum, verhindert den Start des Backends. Starten Sie die Desktop-App über **Datei → Vollständig beenden** neu: Beim Schließen der Fenster läuft der Server weiter.

## Telegram-Brücke {#telegram-bridge}

Die native Telegram-Brücke spiegelt Direct-Threads bidirektional zwischen CodeNomad und gekoppelten Telegram-Chats.

Verwenden Sie **einen eigenen Telegram-Bot pro CodeNomad-Host**, getrennt von jedem anderen Telegram-Bot oder Relay: Telegram erlaubt nur einen aktiven `getUpdates`-Consumer pro Bot-Token, und ein eigener Bot vermeidet Routing-Konflikte.

1. Öffnen Sie auf dem Host oder einem gekoppelten Gerät **Einstellungen → Fernzugriff → Telegram**.
2. Wählen Sie **BotFather öffnen**, um mit `/newbot` einen eigenen Bot zu erstellen (oder nutzen Sie einen bestehenden dedizierten Bot), fügen Sie das Token in **Bot-Token** ein und wählen Sie **Prüfen und speichern**. CodeNomad prüft das Token bei Telegram, bevor es gespeichert wird (geschützt durch Windows DPAPI unter Windows, den Anmelde-Schlüsselbund unter macOS oder reine Eigentümerrechte `0600` unter Linux), und leert das Eingabefeld sofort.
3. Wählen Sie **Kopplungscode erstellen**, scannen Sie dann den QR-Code, wählen Sie **In Telegram öffnen** oder senden Sie den erzeugten Befehl `/pair <CODE>` von einem persönlichen Telegram-Konto an Ihren Bot. Jeder Code läuft nach **zehn Minuten** ab, erlaubt **zehn Versuche** und gilt **einmal**.
4. Wählen Sie unter **Verknüpfte Direct-Threads** einen **Direct-Thread**, lassen Sie **Eigenes Telegram-Thema erstellen** aktiviert, um jeden Agenten in einem eigenen benannten privaten Thema zu isolieren, und wählen Sie **Thread verknüpfen**. Prüfen Sie den Empfang mit **Test senden** und öffnen Sie das Thema direkt über **Thema öffnen**; sobald die Brücke verbunden und verknüpft ist, zeigt sie **Bereit** an.
5. Optional: Öffnen Sie **Erweitert**, um die Brücke zu pausieren oder zu aktivieren, **Neue Direct-Threads automatisch spiegeln** einzuschalten, einen **Standard-Chat** zu wählen, gekoppelte Chats zu verwalten, **Token ersetzen** zu nutzen oder den Bot zu entfernen.

Jeder gekoppelte Chat akzeptiert Antworten nur von dem Telegram-Konto, das den Kopplungscode eingelöst hat. Antworten in einem eigenen Thema, direkte Antworten und Inline-Auswahlschaltflächen werden an die zuständige Sitzung zurückgeleitet; themenübergreifende Antworten und mehrdeutige Nachrichten scheitern sicher, bis Sie direkt auf eine Nachricht antworten.

Beantworten Sie die Frage eines Agenten in Telegram über ihre Schaltflächen oder mit einer Nachricht; enthält sie einen Link oder bedingte Felder, werden Sie gebeten, CodeNomad zu öffnen. Berechtigungen und menschliche Wayfinder-Gates bleiben in CodeNomad und können nicht aus Telegram freigegeben werden. Öffnen Sie **Erweitert** und wählen Sie **Entkoppeln** oder **Bot entfernen**, um den Zugriff sofort zu widerrufen.

## Discord-Brücke {#discord-bridge}

Die native Discord-Brücke spiegelt Direct-Threads bidirektional zwischen CodeNomad und gekoppelten Discord-Direktnachrichten oder privaten Kanälen über Discord Gateway v10 ohne öffentlichen Webhook-Endpunkt.

1. Öffnen Sie auf dem Host oder einem gekoppelten Gerät **Einstellungen → Fernzugriff → Discord**.
2. Wählen Sie **Discord Developer Portal öffnen**, um einen dedizierten Discord-Bot zu erstellen, fügen Sie das Token unter **Bot-Token** ein und wählen Sie **Prüfen und speichern**. CodeNomad prüft das Token bei Discord vor dem Speichern (Windows DPAPI, macOS-Schlüsselbund oder `0600`-Dateirechte unter Linux) und leert das Feld sofort.
3. Wählen Sie **Kopplungscode erstellen**, kopieren Sie den erzeugten Befehl `!pair <CODE>` über **Befehl kopieren** und senden Sie ihn per Direktnachricht oder in einem privaten Kanal mit dem Bot. Jeder Code läuft nach **zehn Minuten** ab, erlaubt **zehn Versuche** und gilt **einmal**.
4. Wählen Sie unter **Verknüpfte Direct-Threads** einen **Direct-Thread** und klicken Sie auf **Thread verknüpfen**. Nutzen Sie **Test senden**, um die Zustellung zu prüfen; die Brücke zeigt **Bereit**, sobald sie verknüpft und aktiv ist.
5. Optional: Öffnen Sie **Erweitert**, um die Brücke zu pausieren oder zu aktivieren, **Neue Direct-Threads automatisch spiegeln** einzuschalten, einen **Standardkanal** zu wählen, gekoppelte Kanäle zu verwalten, **Token ersetzen** zu nutzen oder **Bot entfernen** zu wählen.

Beantworten Sie die Frage eines Agenten in Discord über ihre Schaltflächen oder mit einer Nachricht; enthält sie einen Link oder bedingte Felder, werden Sie gebeten, CodeNomad zu öffnen. Berechtigungen und Wayfinder-Gates bleiben in CodeNomad und können nicht über Discord bestätigt werden. Öffnen Sie **Erweitert** und wählen Sie **Entkoppeln** oder **Bot entfernen**, um den Zugriff sofort zu widerrufen.

## Slack-Brücke {#slack-bridge}

Die native Slack-Brücke spiegelt Direct-Threads bidirektional zwischen CodeNomad und gekoppelten Slack-Direktnachrichten über Socket Mode ohne öffentlichen Webhook oder offenen Port.

1. Öffnen Sie auf dem Host oder einem gekoppelten Gerät **Einstellungen → Fernzugriff → Slack**.
2. Wählen Sie **Slack Apps öffnen**, um eine Slack-App mit aktiviertem Socket Mode zu erstellen, fügen Sie **Bot-Token (xoxb-)** und **App-Token (xapp-)** ein und wählen Sie **Prüfen und speichern**. CodeNomad prüft beide Tokens bei Slack vor dem Speichern (Windows DPAPI, macOS-Schlüsselbund oder `0600`-Dateirechte unter Linux) und leert beide Felder sofort.
3. Wählen Sie **Kopplungscode erstellen**, kopieren Sie den erzeugten Befehl `pair <CODE>` über **Befehl kopieren** und senden Sie ihn per Direktnachricht an die Slack-App. Jeder Code läuft nach **zehn Minuten** ab, erlaubt **zehn Versuche** und gilt **einmal**.
4. Wählen Sie unter **Verknüpfte Direct-Threads** einen **Direct-Thread**, lassen Sie **Eigenen Slack-Thread erstellen** aktiviert, um jeden Agenten in einem eigenen Slack-Thread zu trennen, und wählen Sie **Thread verknüpfen**. Nutzen Sie **Test senden**, um die Zustellung zu prüfen; die Brücke zeigt **Bereit**, sobald sie verknüpft und aktiv ist.
5. Optional: Öffnen Sie **Erweitert**, um die Brücke zu pausieren oder zu aktivieren, **Neue Direct-Threads automatisch spiegeln** einzuschalten, eine **Standard-DM** zu wählen, gekoppelte Slack-Direktnachrichten zu verwalten, **Tokens ersetzen** zu nutzen oder **App entfernen** zu wählen.

Beantworten Sie die Frage eines Agenten in Slack über ihre Schaltflächen oder mit einer Nachricht; enthält sie einen Link oder bedingte Felder, werden Sie gebeten, CodeNomad zu öffnen. Berechtigungen und Wayfinder-Gates bleiben in CodeNomad und können nicht über Slack bestätigt werden. Öffnen Sie **Erweitert** und wählen Sie **Entkoppeln** oder **App entfernen**, um den Zugriff sofort zu widerrufen.
