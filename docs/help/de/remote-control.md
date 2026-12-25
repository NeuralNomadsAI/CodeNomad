# Fernsteuerung

Nutzen Sie CodeNomad von Ihrem Smartphone oder einem anderen Computer aus, von überall. Kein offener Port, kein Passwort und kein VPN sind nötig: Sie koppeln jedes Gerät mit einem Link. Ihr Computer muss eingeschaltet bleiben und CodeNomad muss laufen; das Fenster darf geschlossen sein.

Um sich ohne Relay über Ihr eigenes Netzwerk zu verbinden, verwenden Sie [direktes HTTPS](#direct-https).

## Starten und koppeln {#start-and-pair}

1. Öffnen Sie auf Ihrem Computer **Einstellungen → Remote-Zugriff** und wählen Sie **Fernsteuerung starten**. Warten Sie auf **Bereit für Remote-Verbindungen**. Beim ersten Mal kann das eine Weile dauern.
2. Scannen Sie unter **Weiteres Gerät verbinden** den QR-Code oder wählen Sie **Link kopieren** und öffnen Sie ihn auf dem anderen Gerät.

Der Link gilt einmal, fünf Minuten lang. Behandeln Sie ihn wie ein Passwort: Wer ihn verwendet, erhält Zugriff. **Neuen Kopplungslink erstellen** macht den vorherigen ungültig.

Auf einem anderen Computer mit CodeNomad fügen Sie den Link unter **Einstellungen → Server → Serveradresse oder -link** ein. Behalten Sie die Website-Daten des Browsers, damit die Kopplung bestehen bleibt.

## Ein Gerät von einem gekoppelten aus hinzufügen {#add-device-from-paired-one}

Genehmigen Sie ein neues Gerät, ohne ihm einen Link zu übertragen. Mindestens ein Gerät muss bereits auf dieselbe Weise gekoppelt sein (Tunnel oder direkte Adresse).

1. Öffnen Sie auf dem neuen Gerät die CodeNomad-Adresse in einem Browser oder geben Sie sie unter **Durchsuchen → Serveradresse oder -link** ein und wählen Sie dann **Zugriff anfragen**.
2. Öffnen Sie auf Ihrem Computer oder einem gekoppelten Gerät, das dieselbe Adresse verwendet, **Einstellungen → Remote-Zugriff → Gekoppelte Geräte**. Geben Sie unter **Gerätezugriffsanfrage** den auf dem neuen Gerät angezeigten **Genehmigungscode** ein und wählen Sie **Genehmigen** oder **Ablehnen**.

Eine Anfrage läuft nach drei Minuten ab. Es kann immer nur eine warten.

## Über direktes HTTPS koppeln {#direct-https}

Verwenden Sie das in Ihrem eigenen Netzwerk oder VPN, etwa Tailscale, ohne Relay. [Aktivieren Sie zuerst den Direktzugriff](remote-access.md#enable-direct-access). Dann:

1. Öffnen Sie **Einstellungen → Remote-Zugriff → Fernsteuerung**.
2. Wählen Sie unter **Direkte HTTPS-Kopplung** eine **HTTPS-Adresse** und dann **HTTPS-Kopplungslink erstellen**.
3. Scannen Sie den QR-Code oder öffnen Sie den Link auf dem anderen Gerät.

Auf einem Server ohne Bildschirm führen Sie stattdessen `codenomad-rs pair` aus: siehe [Server ohne Bildschirm im lokalen Netzwerk](remote-access.md#headless-local-network).

### Details und Grenzen {#direct-https-details}

- Für den Link gilt dieselbe Regel: einmalig, fünf Minuten, und er ersetzt jeden unbenutzten Link.
- Die CodeNomad-Apps prüfen ein erzeugtes Zertifikat anhand des Links. Ändert sich das Zertifikat, koppeln Sie erneut. Browser brauchen ein [vertrauenswürdiges Zertifikat](remote-access.md#tls), sonst zeigen sie eine Warnung.
- Diese Geräte verwenden nur ihre HTTPS-Adresse. **Fernsteuerung beenden** trennt sie nicht.
- Ein Browser behält pro Hostname eine Kopplung: Das Koppeln eines anderen Ports unter demselben Namen ersetzt sie.

## Gekoppelte Geräte verwalten {#paired-devices}

**Einstellungen → Remote-Zugriff → Fernsteuerung** listet **Gekoppelte Geräte** mit der Angabe **Zuletzt gesehen** auf. Wählen Sie **Umbenennen** oder **Widerrufen**, um ein verlorenes Smartphone oder ein anderes Gerät sofort auszusperren.

- Ein Gerät läuft nach 30 Tagen ohne Nutzung ab.
- Höchstens 32 Geräte können gekoppelt sein. Ein neuer Kopplungslink ersetzt dann das am längsten unbenutzte Gerät. Für Einladungen und Zugriffsanfragen müssen Sie zuerst eines widerrufen.
- Zeigt ein Gerät **Widerruf ausstehend**, wählen Sie vor einem Neustart erneut **Widerrufen**.
- Das Ändern des Serverpassworts oder das Beenden der Fernsteuerung entfernt kein Gerät: Wählen Sie **Widerrufen**.

### Erneut koppeln, ohne den Stand zu verlieren {#re-pair}

1. Zeigt ein Browser **Dieses Gerät erneut koppeln**, lassen Sie die Seite offen: Sie behält Ihre Entwürfe.
2. Erstellen Sie auf Ihrem Computer einen neuen Link (bei direktem HTTPS für dieselbe Adresse).
3. Öffnen Sie den Link im selben Browser und kehren Sie zur Seite zurück. **Verbindung prüfen** prüft sofort.

Öffnen Sie in einer CodeNomad-App das Verbindungsformular des Servers und fügen Sie den Link unter **Neuer Kopplungslink** ein oder scannen Sie ihn. Eine fehlgeschlagene Aktion wird nicht wiederholt: Prüfen Sie, ob sie ausgeführt wurde, bevor Sie sie wiederholen.

## Verfügbarkeit und Dauer {#lifetime}

- Die Fernsteuerung bleibt aktiv und startet mit CodeNomad erneut, bis Sie **Fernsteuerung beenden** wählen.
- Das Schließen eines entfernten Browsers ändert nichts. Das Schließen des Desktop-Fensters erhält den Zugriff.
- [Vollständiges Beenden](desktop.md#windows-tabs) oder Stoppen des Servers nimmt sie bis zum nächsten Start offline.
- Um sie ohne die Desktop-App zu betreiben, verwenden Sie einen [eigenständigen Server](server.md).

## Was verfügbar ist und was nicht {#remote-surface}

Ein gekoppeltes Gerät hat weitreichenden Zugriff, nicht nur Lesezugriff: Es kann Prompts senden, Dateien lesen und Berechtigungen erteilen.

| Von einem gekoppelten Gerät | |
| --- | --- |
| Projekte, Unterhaltungen, Dateien, Berechtigungen, Fragen | Ja |
| [Webvorschauen](browser-sidecars.md#session-browser) | Solange **Web-Vorschauen** aktiviert ist |
| [Live-Gespräche](voice.md#conversation) | Ja |
| [Gespeicherte Server](remote-access.md#saved-servers) | Ja, wenn der Host es erlaubt |
| **Server neu starten** und **Server stoppen** unter **Einstellungen → Info** | Ja. Alle Geräte werden getrennt. Nach einem Stopp starten Sie CodeNomad auf seinem Computer erneut. |
| Seiten eines [SideCar](browser-sidecars.md#register-sidecar) | Nicht über die Fernsteuerung. Ein über direktes HTTPS gekoppelter Browser kann sie mit **SideCars über HTTPS öffnen** nutzen. |
| Passwortanmeldung, Starten oder Beenden der Fernsteuerung, Kopplungslinks, Widerrufen | Nur am Computer, außer wie unten beschrieben |

Aus der Desktop-App können Sie auch einen damit gekoppelten Server verwalten: OpenCode-Logs, gekoppelte Geräte und deren Links, Konfigurationsdateien und bei einem eigenständigen Server Updates.

## Server ohne Bildschirm {#headless-server}

```sh
codenomad-rs serve --remote-control
```

In einem Terminal gibt das einen Kopplungslink und einen QR-Code aus. Für einen neuen Link führen Sie auf dem Server `codenomad-rs pair` aus, als derselbe Benutzer und mit demselben `--config` oder `CLI_CONFIG` wie `serve`. Liegt `codenomad-rs` nicht in Ihrem `PATH`, starten Sie es aus seinem Ordner als `./codenomad-rs` (`.\codenomad-rs.exe` in PowerShell).

Während der Tunnel läuft, liefert `pair` einen Tunnel-Link; `pair --address <address>` liefert einen direkten HTTPS-Link.

### Jemanden einladen {#invite-someone}

Eine Einladung ist ein Link für ein Gerät, der mehrere Tage gültig bleibt: `codenomad-rs pair --invite --name Ada`. Sie gilt sieben Tage oder mit `--days` 1 bis 30. Geben Sie sie privat weiter.

- `pair --invites` listet Einladungen und ihre Verwendung auf.
- `pair --revoke-invite Ada` widerruft eine; mit `--with-devices` wird auch das gekoppelte Gerät widerrufen.

Diese Befehle brauchen einen laufenden Tunnel.

## Relay und Datenschutz {#relay-privacy}

Die Fernsteuerung verwendet [OpenTunnel](https://github.com/anomalyco/opentunnel) mit einer zufälligen Adresse. Der Datenverkehr ist bis zu Ihrem Computer verschlüsselt, das Relay kann ihn also nicht lesen. Es sieht Hostnamen, Zeitpunkte und Größen. Eine nicht erratbare Adresse ersetzt die Kopplung nicht.

`CODENOMAD_REMOTE_CONTROL_API` wählt ein selbst gehostetes OpenTunnel. Schützen Sie die Konfiguration von CodeNomad wie ein Passwort: siehe [Sicherheit](security.md).

## Vorgabe des Administrators {#administrator-policy}

Um die Fernsteuerung auf einem Computer zu verbieten, setzen Sie `CODENOMAD_REMOTE_CONTROL=disabled` für den ganzen Rechner, [beenden Sie CodeNomad dann vollständig](desktop.md#windows-tabs) und starten Sie neu. Das sperrt auch die Kopplung und über direktes HTTPS gekoppelte Geräte. Die Einstellungen zeigen **Vom Administrator deaktiviert**, und Geräte können Sie weiterhin widerrufen.

Ein nicht gesetzter oder leerer Wert bewirkt nichts. Jeder andere Wert als `disabled` (Groß-/Kleinschreibung und umgebende Leerzeichen werden ignoriert) verhindert den Start des Servers.

## Telegram-Anbindung {#telegram-bridge}

Siehe [Aus Telegram antworten](direct.md#telegram).

## Discord-Anbindung {#discord-bridge}

Siehe [Aus Discord antworten](direct.md#discord).

## Slack-Anbindung {#slack-bridge}

Siehe [Aus Slack antworten](direct.md#slack).
