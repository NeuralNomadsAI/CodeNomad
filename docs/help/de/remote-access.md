# Direkter Remote-Zugriff

Öffnen Sie CodeNomad von einem anderen Gerät aus über Ihr eigenes Netzwerk oder VPN, ohne das Relay. Um es von überall zu erreichen, ohne einen Port zu öffnen, verwenden Sie stattdessen die [Fernsteuerung](remote-control.md).

Ein Gerät, das sich direkt verbindet, verwendet HTTPS und muss gekoppelt sein. Lesen Sie [Sicherheit](security.md), bevor Sie den Server zugänglich machen.

## Direktzugriff aktivieren {#enable-direct-access}

1. Öffnen Sie auf dem Computer, auf dem CodeNomad läuft, **Einstellungen → Remote-Zugriff** und klappen Sie **Direktzugriff (lokales Netzwerk, erweitert)** auf.
2. Aktivieren Sie unter **Lauschmodus (Listening mode)** die Option **Verbindungen von anderen IPs zulassen** und wählen Sie **Bestätigen**.
3. Wählen Sie direkt darunter **Server neu starten**.
4. [Koppeln Sie Ihr Gerät](remote-control.md#direct-https) mit einer der **Erreichbare Adressen**.

Ein gekoppelter Browser verbindet sich erneut, indem er dieselbe HTTPS-Adresse öffnet. **QR anzeigen** zeigt diese Adresse, ohne Kopplungscode.

### Details und Grenzen {#direct-access-details}

- Um den Zugriff zu beenden, schalten Sie den Schalter aus und wählen **Server neu starten**: Bis dahin lauscht der Server weiter. Wenn Sie einen Reverse-Proxy verwenden, entfernen Sie auch dessen Route.
- Um den HTTPS-Port zu ändern, geben Sie ihn unter **Port** ein (1024 bis 65535, leer für 9898), wählen **Speichern** und dann **Server neu starten**. Über direktes HTTPS gekoppelte Geräte müssen erneut gekoppelt werden.
- Ist der Port beim Start belegt, verwendet CodeNomad einen freien und zeigt ihn unter **Erreichbare Adressen** an.
- CodeNomad richtet weder Ihre Firewall noch Portweiterleitung, DNS oder VPN ein. Lassen Sie nur die vorgesehenen Geräte den Port erreichen.

## Einen Zugriffsweg wählen {#access-paths}

| Sie möchten | So geht es |
| --- | --- |
| Einen Browser auf demselben Computer verwenden | Nichts zu ändern: Öffnen Sie die lokale Adresse. |
| Sich über Ihr Netzwerk oder VPN verbinden | [Aktivieren Sie den Direktzugriff](#enable-direct-access). |
| CodeNomad hinter Ihre eigene Domain stellen | Richten Sie einen [Reverse-Proxy](#upgrading) ein. |
| Sich von überall verbinden, ohne offenen Port | Verwenden Sie die [Fernsteuerung](remote-control.md). |
| Einen Server erreichen, auf den Sie per SSH zugreifen können | [Speichern Sie ihn als SSH-Server](#saved-servers). |

### Server ohne Bildschirm im lokalen Netzwerk {#headless-local-network}

1. [Starten Sie den Server in Ihrem Netzwerk](server.md#local-network).
2. Führen Sie in einem Terminal auf dem Server `codenomad-rs pair` als derselbe Benutzer aus, mit demselben `--config` oder `CLI_CONFIG` wie der Server. Wird der Server in einem Terminal gestartet, gibt er diesen Befehl für Sie aus.
3. Öffnen Sie den Link oder scannen Sie den QR-Code auf dem anderen Gerät.

Bei mehreren Adressen wählt `pair` eine und listet die anderen auf. Wählen Sie eine mit `--address`, zum Beispiel `codenomad-rs pair --address https://192.0.2.10:9898`. Das liefert auch einen direkten Link, während die [Fernsteuerung](remote-control.md) läuft.

### Adressen, auf denen der Server lauscht {#binding-matrix}

- `--host` legt fest, wo HTTPS lauscht. Standard ist `127.0.0.1` (nur dieser Computer); `localhost` bedeutet dasselbe.
- Einfaches HTTP lauscht immer nur auf `127.0.0.1`, auch in der Desktop-App.
- `--host` akzeptiert diesen Computer, eine private IPv4-Adresse oder eine eindeutige lokale IPv6-Adresse. Eine öffentliche Adresse können Sie nicht angeben, aber `0.0.0.0` und `::` lauschen auch auf jeder öffentlichen Adresse des Rechners: Geben Sie dort eine private Adresse an oder verwenden Sie eine Firewall.
- `0.0.0.0` lauscht auf jeder IPv4-Schnittstelle. `::` lauscht auf jeder IPv6-Schnittstelle und, wenn das System es zulässt, auch auf IPv4. IPv6-Zonenkennungen werden nicht akzeptiert.

Zu den Ports siehe [Adressen und Ports](server.md#addresses).

## Vorgabe des Administrators {#administrator-policy}

Um die Lauschadresse festzulegen, setzen Sie `CODENOMAD_LOCKED_HOST` für den ganzen Rechner und starten CodeNomad neu (auf dem Desktop **Einstellungen → Info → Fehlerbehebung → Server stoppen** wählen, beenden, dann erneut öffnen). Das hat Vorrang vor `--host`, `CLI_HOST` und **Verbindungen von anderen IPs zulassen**. Verwenden Sie eine Intranet-Adresse oder `127.0.0.1`, um nur diesen Computer zuzulassen.

Um Fernsteuerung und Kopplung zu verbieten, siehe [Vorgabe zur Fernsteuerung](remote-control.md#administrator-policy).

## Akzeptierte HTTPS-Adressen {#upgrading}

Um einen eigenen Domainnamen oder einen Reverse-Proxy zu verwenden, listen Sie die Adressen, die Geräte öffnen werden, in `CODENOMAD_ALLOWED_ORIGINS` auf:

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

1. [Legen Sie zuerst ein Passwort](security.md#bootstrap) auf dem Server fest.
2. Geben Sie dem Proxy ein Zertifikat für diesen Namen, dem Ihre Geräte vertrauen.
3. Leiten Sie den Proxy auf die HTTPS-Adresse des Servers, nicht auf die HTTP-Adresse, und behalten Sie die Header `Host` und `Origin` bei. Der Proxy muss dem Zertifikat des Servers vertrauen.
4. [Koppeln Sie über direktes HTTPS](remote-control.md#direct-https) mit dieser Adresse: Wählen Sie sie unter **HTTPS-Adresse** oder führen Sie `codenomad-rs pair --address https://code.example.test` aus.

Laden Sie nach einem Update des Servers offene Tabs und Fenster neu. Wenn Sie die Weboberfläche separat hosten, aktualisieren Sie diese und laden Sie sie neu, bevor Sie den Server aktualisieren.

### Details und Grenzen {#origin-details}

- Trennen Sie mehrere Adressen durch Kommas. Geben Sie Schema, Host und gegebenenfalls einen abweichenden Port an, ohne Pfade, Zugangsdaten oder Platzhalter. Ein ungültiger Eintrag verhindert den Start des Servers.
- Für den Direktzugriff funktionieren nur HTTPS-Adressen.
- Fügen Sie bei einem erzeugten Zertifikat den Namen oder die IP, die der Proxy verwendet, bei Bedarf zu `CLI_TLS_SANS` hinzu.
- Ein Proxy ohne ALPN-Protokoll, etwa nginx, erhält dasselbe Zertifikat wie die CodeNomad-Apps: das erste, und das läuft ab. Damit er den Server prüfen kann, [stellen Sie ein eigenes Zertifikat bereit](#custom-certificates).

## Vertrauenswürdiges TLS einrichten {#tls}

Bei einer direkten IP-Adresse prüfen die CodeNomad-Apps ein erzeugtes Zertifikat anhand des Kopplungslinks, es muss also nichts installiert werden. Browser und eigene Domainnamen brauchen ein Zertifikat, dem das Gerät vertraut: Stellen Sie eines bereit oder installieren Sie die Zertifizierungsstelle von CodeNomad. Schalten Sie die Zertifikatsprüfung nicht ab.

Bleibt eine Warnung, prüfen Sie den Namen oder die IP-Adresse, den Ablauf des Zertifikats und die vertrauenswürdigen Zertifikate des Geräts.

### Eigenes Zertifikat bereitstellen {#custom-certificates}

1. Verwenden Sie ein Zertifikat, das genau den Namen oder die IP-Adresse abdeckt, die der Browser öffnet.
2. Starten Sie den Server mit `--tls-key <path>` und `--tls-cert <path>` (PEM-Dateien) sowie bei Bedarf mit `--tls-ca <path>` für eine Zertifikatskette.
3. Starten Sie neu und koppeln Sie dann mit der passenden **HTTPS-Adresse**.

Diese Dateien erneuern Sie selbst und starten neu, um sie zu laden; CodeNomad überschreibt sie nie. `--tlsSANs` kann Ihrem Zertifikat keine Namen hinzufügen. Halten Sie den privaten Schlüssel geheim.

### Die erzeugte lokale Zertifizierungsstelle verwenden {#generated-certificates}

Ohne eigenes Zertifikat erzeugt CodeNomad eines im Ordner `tls/` seiner [Konfiguration](server.md#storage).

1. Fügen Sie die Namen oder IP-Adressen hinzu, die Geräte verwenden werden: `CLI_TLS_SANS` oder `--tlsSANs "host.example.test,192.0.2.10"`. Bei `0.0.0.0` nehmen Sie Ihre Netzwerk-IP mit auf.
2. Starten Sie CodeNomad neu.
3. Kopieren Sie `tls/ca-cert.pem` über einen vertrauenswürdigen Weg auf jedes Gerät und fügen Sie es den vertrauenswürdigen Zertifikaten hinzu.

Geben Sie `tls/ca-key.pem` und `tls/server-key.pem` niemals weiter.

Das Serverzertifikat gilt 820 Tage und wird beim Start mit demselben Schlüssel erneuert, wenn noch drei Tage oder weniger verbleiben. Über direktes HTTPS gekoppelte CodeNomad-Apps bleiben gekoppelt, und Browser, die der Zertifizierungsstelle vertrauen, brauchen nichts. Die Zertifizierungsstelle gilt zehn Jahre. Vor ihrem Ablauf stellt CodeNomad mit demselben Schlüssel eine neue aus: Kopieren Sie die neue `tls/ca-cert.pem` in jeden Browser, bevor die dort hinterlegte abläuft.

Wenn ein Schlüssel abgeflossen sein könnte, löschen Sie `tls/server-key.pem` und `tls/ca-key.pem` und starten Sie neu. [Koppeln Sie dann die Apps erneut](remote-control.md#re-pair) und ersetzen Sie in jedem Browser die alte Zertifizierungsstelle.

## Einen Remote-Server speichern {#saved-servers}

Behalten Sie andere CodeNomad-Server griffbereit und öffnen Sie deren Projekte. Fügen Sie unter **Einstellungen → Server** eine Adresse oder einen Kopplungslink in **Serveradresse oder -link** ein. Gekoppelte Geräte teilen sich diese Liste mit dem Computer.

Um Remote-Zugriff oder Chat-Apps eines gespeicherten Servers zu verwalten, wählen Sie ihn unter **Server** in **Einstellungen → Remote-Zugriff** oder **Einstellungen → Chat**.

**Server bearbeiten** ändert **URL** oder **Name**. **Entfernen** schließt nach Ihrer Bestätigung dessen Tabs in diesem Fenster; bei temporären Projekten löscht **Verwerfen** deren Dateien und Unterhaltungen, **Behalten** lässt sie bestehen.

Für einen per SSH erreichbaren Server:

1. Starten Sie CodeNomad darauf und prüfen Sie, dass dieser Computer OpenSSH, Schlüsselauthentifizierung und den Schlüssel des Servers in `known_hosts` hat.
2. Wählen Sie **SSH-Server hinzufügen**. Geben Sie unter **URL** die lokale Adresse des Servers (`http://127.0.0.1:<port>`) und unter **SSH-Host (optional)** den Host oder Alias ein. Wählen Sie **Speichern**.
3. Öffnen Sie ihn unter **Durchsuchen** und melden Sie sich mit seinem CodeNomad-Benutzernamen und -Passwort an.

### Details und Grenzen {#saved-servers-details}

- **Kein Kopplungslink für diesen Server.** bedeutet, dass der Link zu einer anderen Adresse gehört: Kopieren Sie den vollständigen Link des ausgewählten Servers.
- **TLS-Prüfung überspringen** entfernt die Prüfung, dass Sie den richtigen Server erreichen: Vermeiden Sie das. Beim Koppeln wird das Zertifikat immer geprüft.

## Ein entferntes Projekt in einem Tab öffnen {#remote-project-tabs}

1. Öffnen Sie in einem leeren Tab **Durchsuchen** und wählen Sie einen gespeicherten Server, oder fügen Sie einen neuen Kopplungslink in **Serveradresse oder -link** ein.
2. Melden Sie sich bei Aufforderung an, unter **Zuletzt verwendete Tabs**.
3. Öffnen Sie dort ein zuletzt verwendetes Projekt. Für einen anderen Ordner wählen Sie beim Server die Schaltfläche **Ordner auswählen**, gehen zum Ordner und wählen **Öffnen**.

In der Tab-Leiste kennzeichnet ein Serversymbol ein entferntes Projekt.

### Details und Grenzen {#remote-tabs-details}

- In einem entfernten Browser zeigt **Host-Computer** unter **Durchsuchen** die direkt auf dem Computer mit CodeNomad geöffneten Tabs, getrennt von jedem Browser oder gekoppelten Gerät.
- Auf einem gekoppelten Gerät oder in einem entfernten Browser zeigt **Durchsuchen** das verwendete Gerät zuerst (standardmäßig ausgewählt, auch wenn es leer ist), gefolgt vom Host-Computer und weiteren Geräten nach jüngster Aktivität. **Zuletzt verwendete Tabs** zeigt die zuletzt verwendeten und offenen Tabs des gewählten Geräts; wenn Sie einen hier öffnen, bleibt er auf diesem Gerät offen.
- Lokale Ordner verwenden auf Computern die Ordnerauswahl Ihres Systems.
- Um Tabs nach einem Neustart zurückzubekommen, siehe [Entfernte Tabs wiederherstellen](projects.md#restore-remote-tabs).

### Mit einem gespeicherten Server verbinden {#connect-server}

Ist die Kopplung abgelaufen, erstellen Sie einen neuen Link für dieselbe Adresse und fügen Sie ihn im Formular des Servers unter **Zuletzt verwendete Tabs** ein.
