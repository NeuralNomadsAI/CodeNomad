# Direkter Fernzugriff

Andere Geräte werden direkt oder per [Fernsteuerung](remote-control.md) über HTTPS gekoppelt. Unverschlüsseltes HTTP und die Anmeldung mit Serverpasswort sind auf die Loopback-Verbindung des Hosts beschränkt.

## Zugriffsweg wählen {#access-paths}

| Weg | Was Sie verwalten |
| --- | --- |
| Browser auf demselben Rechner | Loopback-Bindung beibehalten; ausgegebene lokale URL verwenden. |
| LAN oder VPN | Eine erreichbare HTTPS-Schnittstelle binden, den Firewallzugang einschränken und das Gerät koppeln. |
| Reverse-Proxy | Vertrauenswürdiges TLS für die öffentliche Adresse verwenden und den Server über [HTTPS](#upgrading) anbinden. Das Gerät an der öffentlichen Adresse koppeln. |
| Fernsteuerung | Das Gerät über den Tunnel koppeln; ein eingehender Port ist nicht nötig. |
| Gespeicherter SSH-Server | Leiten Sie die Verbindung an die Loopback-Schnittstelle des Zielservers weiter und melden Sie sich dort an. Siehe [Entfernten Server speichern](#saved-servers). |

Eine Bindung erzeugt keine Firewallregeln, Portweiterleitung, DNS oder VPN. Veröffentlichen Sie keinen nicht authentifizierten HTTP-Listener im Internet. Ein Arbeitsbereichs-Stammverzeichnis ist keine Sicherheits-Sandbox; lesen Sie vor der Freigabe des Servers [Sicherheit](security.md).

## Direktzugriff aktivieren {#enable-direct-access}

1. Öffnen Sie auf dem Host **Einstellungen → Remote-Zugriff** und klappen Sie **Direktzugriff (lokales Netzwerk, erweitert)** auf.
2. Aktivieren Sie **Verbindungen von anderen IPs zulassen** unter **Abhörmodus (Listening mode)**, wählen Sie **Bestätigen**, wählen Sie dann **Datei → Vollständig beenden** und öffnen Sie CodeNomad erneut.
3. Verwenden Sie eine LAN- oder Tailscale-Adresse unter **Erreichbare Adressen** oder [richten Sie einen DNS-Alias ein](#upgrading). Bei einer direkten Adresse mit generiertem Zertifikat prüft CodeNomad das Zertifikat anhand des Kopplungslinks oder QR-Codes. Browser und konfigurierte Aliase nutzen [vertrauenswürdiges TLS](#tls).
4. Wählen Sie unter **Fernsteuerung** → **Direkte HTTPS-Kopplung** diese Adresse in **HTTPS-Adresse** und dann **HTTPS-Kopplungslink erstellen**. Scannen Sie unter **Weiteres Gerät verbinden** den Kopplungs-QR-Code oder öffnen Sie den Einmal-Link auf dem anderen Gerät. Der Tunnel kann gestoppt bleiben.
5. Öffnen Sie zum Wiederverbinden die HTTPS-Adresse im selben gekoppelten Browser. Unter **Erreichbare Adressen** zeigt **QR anzeigen** die Adresse ohne Kopplungscode zum Scannen an.

Der Bereich öffnet sich automatisch, sobald der Server außerhalb von `localhost` lauscht. Damit der Server nicht mehr auf Netzwerkschnittstellen lauscht, schalten Sie die Option aus, wählen Sie **Datei → Vollständig beenden** und öffnen Sie CodeNomad erneut, oder starten Sie den Server mit Loopback-Bindung. Bis dahin lauscht der Server weiter. Wenn Sie auch einen Reverse-Proxy verwenden, entfernen Sie dessen Route, um den Zugriff darüber zu beenden.

Um einen anderen HTTPS-Port zu verwenden, geben Sie ihn unter **Abhörmodus (Listening mode)** in **Port** ein (1024 bis 65535; leer für 9898), wählen Sie **Speichern**, dann **Datei → Vollständig beenden**, und öffnen Sie CodeNomad erneut. Ist der Port beim Start belegt, verwendet CodeNomad einen freien Port und zeigt ihn unter **Erreichbare Adressen** an. Über direktes HTTPS gekoppelte Geräte müssen nach einer Portänderung neu gekoppelt werden.

### Headless-Server im lokalen Netzwerk {#headless-local-network}

1. Starten Sie den Server auf einer erreichbaren Schnittstelle. Ein eigenständiges `serve` ohne `--remote-control` erfordert weiterhin ein Passwort (`CODENOMAD_SERVER_PASSWORD`, `--password` oder eine gespeicherte `auth.json`), `--generate-token` oder `--dangerously-skip-auth` (siehe [Authentifizierung](security.md#authentication)). Übergeben Sie beim generierten Zertifikat `--tlsSANs` mit der IP-Adresse oder dem Hostnamen, die Clients verwenden:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

2. Beim Start in einem Terminal mit einer zulässigen direkten HTTPS-Adresse gibt der Server den auszuführenden Befehl `codenomad-rs pair` aus (beim Start werden keine Kopplungszugangsdaten ausgegeben). Führen Sie `codenomad-rs pair` in einem Terminal auf dem Server-Host als Serverbenutzer mit derselben Konfiguration aus (`--config <path>` oder `CLI_CONFIG`, falls gesetzt).
3. Hat der Server mehrere direkte HTTPS-Adressen, verwendet `pair` die empfohlene Adresse und listet die übrigen auf. Übergeben Sie `--address <address>` (z. B. `codenomad-rs pair --address 192.0.2.10` oder `codenomad-rs pair --address https://192.0.2.10:9898`), um eine bestimmte Adresse zu wählen oder auch bei laufendem [Fernsteuerungs](remote-control.md)-Tunnel einen direkten Link zu erstellen.
4. Öffnen Sie den Einmallink oder scannen Sie den QR-Code auf dem Zielgerät. CodeNomad-Apps prüfen das generierte Zertifikat anhand des Links. Browser zeigen eine Zertifikatswarnung, bis dem Zertifikat vertraut wird; siehe [Vertrauenswürdiges TLS konfigurieren](#tls).

### Listener-Bindungsmatrix {#binding-matrix}

`--host` ist standardmäßig `127.0.0.1`; `localhost` wird auf diese Adresse normalisiert. Für aktivierte Listener gelten folgende Regeln:

| Start/Modus | HTTP bindet an | HTTPS bindet an |
| --- | --- | --- |
| Eigenständig, nur HTTPS (Standard) | Nur privater Loopback-Listener | `--host` |
| Eigenständig, nur HTTP | Nur `127.0.0.1` | Nicht aktiviert |
| Eigenständig, beide Listener | `127.0.0.1` unabhängig von `--host` | `--host` |
| Natives Desktop-Backend | Sein HTTP-Listener bleibt auf `127.0.0.1`, einschließlich des hostinternen Listeners | `--host`, wenn HTTPS aktiviert ist |

Eine explizite HTTPS-Bindeadresse muss eine Loopback-Adresse, eine private IPv4-Adresse oder eine Unique-Local-IPv6-Adresse sein. Der Server lehnt explizite öffentliche Adressen ab. `0.0.0.0` lauscht auf allen IPv4-Schnittstellen; `::` lauscht auf allen IPv6-Schnittstellen und akzeptiert IPv4 nur, wenn die Dual-Stack-Einrichtung gelingt. Verwenden Sie im Browser eine erreichbare Adresse. IPv6-Zonenkennungen werden in `--host` nicht unterstützt.

Ein eigenständiger HTTPS-Start ohne `--remote-control` erfordert ein konfiguriertes Passwort oder ein Bootstrap-Token (siehe [Authentifizierung](security.md#authentication)); anschließend können Sie Geräte im Terminal mit `codenomad-rs pair` oder über die lokale Oberfläche koppeln. Ersetzen Sie bei einem generierten Zertifikat `192.0.2.10` durch die angezeigte Adresse, die der Client verwendet:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs 192.0.2.10
```

Für reines Loopback-HTTP:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

Setzen Sie Port 9898 oder 9899 nicht voraus: Nicht angegebene Ports können bei Belegung ausweichen. Ein expliziter von null verschiedener `--https-port` oder ein `--http-port` bei aktiviertem HTTP legt den Port fest und schlägt bei fehlgeschlagener Bindung fehl; `0` fordert eine OS-Zuweisung an. Die ausgegebenen **Local Connection URL** und **Remote Connection URL** sowie aktualisierte **Erreichbare Adressen** sind für diesen Lauf maßgeblich. Siehe die vollständige [Server-CLI-Referenz](server.md).

## Administratorrichtlinie {#administrator-policy}

Ein Administrator kann die Bindung mit `CODENOMAD_LOCKED_HOST` systemweit vorgeben und CodeNomad neu starten. Die Variable hat Vorrang vor `--host`, `CLI_HOST` und **Verbindungen von anderen IPs zulassen**. Verwenden Sie für direktes HTTPS eine Intranet-Adresse oder für lokalen Zugriff `127.0.0.1`. `CODENOMAD_REMOTE_CONTROL=disabled` schaltet den Tunnel ab und sperrt neue Kopplungen und bestehende Gerätekennungen, auch für direktes HTTPS. Siehe [Administratorrichtlinie](remote-control.md#administrator-policy). Starten Sie die Desktop-App über **Datei → Vollständig beenden** neu: Beim Schließen der Fenster läuft der Server weiter.

## Akzeptierte HTTPS-Adressen {#upgrading}

Geben Sie für einen DNS-Alias oder Reverse-Proxy unter `CODENOMAD_ALLOWED_ORIGINS` kommagetrennte exakte Origins an, etwa `https://code.example.test,https://vpn.example.test:8443`. Verwenden Sie Schema, Host und gegebenenfalls den vom Standard abweichenden Port, ohne Pfade, Zugangsdaten oder Platzhalter. Das Backend entfernt Leerraum an den Rändern, überspringt leere Einträge und verweigert bei einem ungültigen Eintrag den Start. Nur HTTPS-Einträge erweitern die akzeptierten Origins des Direkt-Listeners; Einträge ohne Loopback- oder unspezifizierte Adresse können zudem zur Kopplung dienen. Wählen Sie nach dem Neustart den vom Gerät verwendeten Origin unter **HTTPS-Adresse** oder führen Sie `codenomad-rs pair --address <origin>` aus, um [über direktes HTTPS zu koppeln](remote-control.md#direct-https).

Für dieses Beispiel mit einem Proxy auf demselben Host muss bereits ein Serverpasswort eingerichtet sein. Richten Sie ein neues Profil zuerst [beim ersten Start auf dem Host](security.md#bootstrap) ein.

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

Der Proxy braucht ein Zertifikat für `code.example.test`, dem die Clients vertrauen. Verbinden Sie den Proxy mit der ausgegebenen HTTPS-Adresse des Servers und leiten Sie den ursprünglichen `Host`-Header und einen vorhandenen `Origin`-Header unverändert weiter. Der Proxy muss dem Serverzertifikat vertrauen und dessen Namen oder IP-Adresse prüfen. Fehlt bei einem generierten Zertifikat der Servername oder die IP-Adresse, ergänzen Sie ihn über `CLI_TLS_SANS`.

Stellen Sie eine separat gehostete Oberfläche zuerst bereit und laden Sie offene Tabs und Fenster neu, bevor Sie den Server aktualisieren. Stellt der Server die Oberfläche bereit, laden Sie sie nach dem Update neu.

Verwenden Sie Host-Loopback für die Fernsteuerungsverwaltung (`/api/remote-control/`), die Plugin-Brücke (`/api/opencode-plugin/`), Remote-Fensterproxys (`/api/remote-proxy/`), Passwortänderungen und den Token-Bootstrap. SideCar-Seiten (`/sidecars/`) und WebSockets verwenden standardmäßig Host-Loopback. Aktivieren Sie auf dem Host **SideCars über HTTPS öffnen** unter **Einstellungen → SideCars**, um beides in [über direktes HTTPS gekoppelten Browsern](remote-control.md#direct-https) freizugeben, auch bei konfigurierten Aliasen. Der Tunnel blockiert beides.

Die Registrierungs-APIs `/api/sidecars` stehen lokalen Clients und gekoppelten Geräten zur Verfügung. Web-Vorschauen (`/previews/`) erfordern ein gültiges Berechtigungstoken und die Host-Einstellung **Web-Vorschauen**. Hinweise zur Serververwaltung: [Remote-Server speichern](#saved-servers).

## Vertrauenswürdiges TLS konfigurieren {#tls}

### Eigenes Zertifikat bereitstellen {#custom-certificates}

1. Verwenden Sie ein Zertifikat, dessen Subject Alternative Names (SANs) die im Browser geöffnete Adresse abdecken: die angezeigte IP oder den Hostnamen eines [konfigurierten HTTPS-Alias](#upgrading). Verwenden Sie für eine private LAN-IP die [generierte lokale CA](#generated-certificates) oder eine andere CA, der der Browser vertraut.
2. Geben Sie sowohl `--tls-key <path>` als auch `--tls-cert <path>` als PEM-Dateien an. Ergänzen Sie bei Bedarf `--tls-ca <path>` für die Zertifikatskette. Terminiert ein Reverse-Proxy die TLS-Verbindung des Browsers, hinterlegen Sie das Browser-Zertifikat am Proxy und konfigurieren Sie das Backend-Zertifikat für die HTTPS-Verbindung des Proxys separat.
3. Starten Sie CodeNomad neu, wählen Sie die passende **HTTPS-Adresse** für die Kopplung und öffnen Sie den Link in einem Browser, der dem Zertifikat für diese Adresse vertraut. Starten Sie die Desktop-App über **Datei → Vollständig beenden** neu: Beim Schließen der Fenster läuft der Server weiter.

Eigene Zertifikatsdateien werden beim Start gelesen und niemals von CodeNomad umgeschrieben. Erneuerung und erforderlicher Neustart zum Laden erneuerter Dateien liegen bei Ihnen. `--tlsSANs` konfiguriert erzeugte Zertifikate; es kann einem bereitgestellten Zertifikat keine Namen hinzufügen. Schützen Sie private Schlüssel und vertrauen Sie nur Zertifikaten mit überprüfter Hostidentität.

### Erzeugte lokale CA verwenden {#generated-certificates}

Bei aktiviertem HTTPS ohne bereitgestelltes Schlüssel-/Zertifikatspaar erstellt CodeNomad lokale CA und Serverzertifikat unter der Konfigurationsbasis:

| Datei | Zweck |
| --- | --- |
| `tls/ca-cert.pem` | Öffentliches CA-Zertifikat zur sicheren Verteilung an von Ihnen verwaltete Clients. |
| `tls/ca-key.pem` | Privater CA-Schlüssel; niemals verteilen. |
| `tls/server-cert.pem` | Serverzertifikat. |
| `tls/server-key.pem` | Privater Serverschlüssel; niemals verteilen. |

1. Tragen Sie die DNS-Namen oder IP-Adressen für den TLS-Zugriff auf das Backend vor dem Start von CodeNomad kommagetrennt in `CLI_TLS_SANS` ein, oder übergeben Sie einem eigenständigen Server `--tlsSANs "host.example.test,192.0.2.10"`. Geben Sie bei einer Wildcard-Bindung die angezeigte LAN-IP ausdrücklich an, wenn Clients sie verwenden.
2. Starten Sie das Backend neu, um das Zertifikat zu erzeugen/erneut zu prüfen.
3. Prüfen Sie Host/CA über einen vertrauenswürdigen Kanal und importieren Sie dann **nur das CA-Zertifikat** in den Vertrauensspeicher jedes vorgesehenen Clients/Browsers. Alternativ verwenden Sie ein öffentlich vertrauenswürdiges Zertifikat.

Verwenden Sie für die Browserkopplung die angezeigte IP oder den konfigurierten HTTPS-Alias und stellen Sie sicher, dass der Browser dem empfangenen Zertifikat vertraut. Bei einem generierten Zertifikat für eine direkte LAN- oder Tailscale-Adresse [koppeln Sie CodeNomad per Link oder QR-Code](remote-control.md#direct-https); CodeNomad prüft das Zertifikat anhand des Fingerabdrucks im Link. Konfigurierte Aliase und bereitgestellte Zertifikate verwenden die normale TLS-Vertrauensprüfung.

Das generierte Serverzertifikat gilt 30 Tage. Der Server erneuert es beim Start innerhalb von drei Tagen vor Ablauf, bei fehlenden SANs, fehlgeschlagenen Prüfungen oder fehlender Schlüsseldatei. Die CA gilt 365 Tage und wird beim Start bei Ablauf, fehlgeschlagenen Prüfungen oder fehlender Schlüsseldatei ersetzt. Dabei wird auch das Serverzertifikat neu ausgestellt. Browser müssen der neuen CA vertrauen. Planen Sie vor Ablauf einen Neustart.

Prüfen Sie bei einer Zertifikatswarnung Hostname, SANs, Truststore und Ablaufdatum. Nutzen Sie vertrauenswürdiges HTTPS für Browserzugriff und [Mikrofon](mobile.md#secure-context).

## Remote-Server speichern {#saved-servers}

Gekoppelte und lokale Clients können dieselben gespeicherten Server nutzen und verwalten. Verwenden Sie für die direkte Netzwerkverbindung den HTTPS-Kopplungslink des Zielservers. Für dessen Loopback-HTTP-Listener verwenden Sie einen gespeicherten SSH-Server.

Wenn CodeNomad **Kein Kopplungslink für diesen Server.** meldet, kopieren Sie den vollständigen Kopplungslink für den ausgewählten Server.

Öffnen Sie **Einstellungen → Server**: Fügen Sie eine Adresse oder einen Kopplungslink in **Serveradresse oder -link** ein oder bestätigen Sie die Eingabe mit Enter. Das speichert den Server, ohne ein Projekt zu öffnen. **Server bearbeiten** ändert **URL** oder den optionalen **Name**; Umbenennen bei gleicher URL und TLS-Richtlinie funktioniert offline. Nach der Bestätigung schließt **Entfernen** die Tabs des Servers in diesem Fenster und entfernt seine Einträge aus der Liste der zuletzt verwendeten Projekte. Bei temporären Projekten wählen Sie **Behalten** oder **Verwerfen**; **Verwerfen** löscht ihre Dateien und Unterhaltungen. Andere Projekte und Unterhaltungen bleiben auf dem Server.

Auf dem CodeNomad-Host muss OpenSSH installiert sein, und am Ziel muss CodeNomad bereits laufen. Wählen Sie unter **Einstellungen** → **Server** die Option **SSH-Server hinzufügen**. Geben Sie unter **URL** die am Ziel angezeigte **Local Connection URL** (`http://127.0.0.1:<port>`) und unter **SSH-Host (optional)** den SSH-Host oder Alias ein. Wählen Sie **Speichern**. OpenSSH erfordert Schlüsselauthentifizierung und einen geprüften Hostschlüssel in `known_hosts`.

Öffnen Sie den gespeicherten Server über **Durchsuchen** und geben Sie bei Aufforderung den CodeNomad-Benutzernamen und das Passwort dieses Servers ein. Die SSH-Weiterleitung erreicht den Loopback-HTTP-Listener des Zielservers, an dem die Passwortanmeldung verfügbar ist.

Der Servereditor enthält das Kontrollkästchen **TLS-Prüfung überspringen**. Das Feld **Serveradresse oder -link** bietet die Option erst nach einem Zertifikatsfehler für diese Adresse an; eine neue Adresse setzt die Auswahl zurück. Bei der Kopplung wird TLS immer geprüft.

## Ein Remote-Projekt in einem Tab öffnen {#remote-project-tabs}

In der Tableiste steht ein Serversymbol für ein Remote-Projekt und ein App-Fenster für einen SideCar.

Auf einem gekoppelten Smartphone oder in einem gekoppelten Browser zeigt **Zuletzt verwendete Tabs** zuerst die dort geöffneten Tabs. Um die Tabs des Hostcomputers oder eines anderen Geräts zu sehen, wählen Sie es unter **Durchsuchen** aus. Um mehrere Geräte gemeinsam aufzulisten, aktivieren Sie ihre Kontrollkästchen. Jedes Gerät merkt sich seine eigene Auswahl.

Unter **Durchsuchen** erscheinen Name und Symbol des ausgewählten Geräts in der Akzentfarbe des Designs. Beim Scrollen bleiben die Felder für Serveradresse und Suche über der jeweiligen Liste. **SideCars** bleibt unten unter der Trennlinie.

Wählen Sie in einem leeren Tab eine Quelle unter **Durchsuchen**, wo **Dieser Computer** und Ihre gespeicherten Server sichtbar bleiben. Fügen Sie zum Koppeln eines neuen Servers den Link in **Serveradresse oder -link** ein. Die Auswahl eines gespeicherten Servers schaltet **Zuletzt verwendete Tabs** auf diesen Server um; erforderliche Anmelde- oder Gerätefreigabe-Steuerelemente erscheinen direkt in **Zuletzt verwendete Tabs**. Sobald der Server verbunden ist, klicken Sie erneut auf den aktiven Server, wählen Sie seine Schaltfläche **Ordner auswählen** oder drücken Sie `Ctrl+O`, um **Zu einem Ordner wechseln** zu öffnen, navigieren Sie zum Zielordner und wählen Sie **Öffnen**.

Gekoppelte Telefone bleiben sichtbar, wenn Sie einen Server durchsuchen. Wählen Sie das Serversymbol in der Kopfzeile **Zuletzt verwendete Tabs**, um Name und Adresse anzuzeigen. Nur mit dem Server gekoppelte Telefone erscheinen unter **Zuletzt verwendete Tabs** des Servers.

Die Ordnerauswahl öffnet sich an der Serverzeile. Ein Klick außerhalb oder `Esc` schließt sie. Für lokale Ordner verwendet die Desktop-App unter Windows, macOS und Linux die Ordnerauswahl des Betriebssystems. Lässt sich diese nicht öffnen, erscheint stattdessen die eigene Ordnerauswahl der App.

**Zuletzt verwendete Tabs** gruppiert Ordner und SideCars nach dem Gerät, auf dem sie geöffnet wurden. Remote-Ordner bleiben im Verlauf dieses Computers, wenn Sie sie hier öffnen. Wählen Sie ein gekoppeltes Telefon, um seine letzten und bei der letzten Synchronisierung offenen Tabs zu sehen. Sie bleiben beim Öffnen hier auf dem Telefon geöffnet. [Remote-Tabs wiederherstellen](projects.md#restore-remote-tabs).

Unter Android und iOS hat jede Kopplung einen eigenen Verlauf, ob in der nativen App, im Browser oder in der installierten Web-App.

Unter **Einstellungen → Server** wählt **Öffnen** den Server in **Durchsuchen** und verwendet einen bereits geöffneten leeren Tab, falls vorhanden.

### Gespeicherten Server erneut verbinden {#connect-server}

Ist die Kopplung abgelaufen, fügen Sie einen neuen Link für dieselbe Adresse in das Verbindungsformular in **Zuletzt verwendete Tabs** oder in der Projektzeile ein.
