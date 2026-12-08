# Direkter Fernzugriff

Der Direktzugriff über LAN oder VPN nutzt den HTTPS-Listener von CodeNomad und einen Kopplungslink für diese Adresse. Die [Fernsteuerung](remote-control.md) nutzt einen Tunnel ohne eingehenden Port.

## Zugriffsweg wählen {#access-paths}

| Weg | Was Sie verwalten |
| --- | --- |
| Browser auf dem Host | Angezeigte Loopback-HTTP-URL und lokale Anmeldung verwenden. |
| LAN oder VPN | HTTPS an eine erreichbare Schnittstelle binden, Firewall begrenzen, Zertifikatsvertrauen einrichten und Geräte koppeln. |
| SSH-Weiterleitung | Angezeigten Loopback-HTTP-Port über SSH weiterleiten und lokal anmelden. |
| Fernsteuerung | Gerät vom Host aus koppeln; eingeschränktere Oberfläche und Lebensdauer siehe [Fernsteuerung](remote-control.md). |

Eine Bindung erzeugt keine Firewallregeln, Portweiterleitung, DNS oder VPN. Veröffentlichen Sie keinen nicht authentifizierten HTTP-Listener im Internet. Ein Arbeitsbereichs-Stammverzeichnis ist keine Sicherheits-Sandbox; lesen Sie vor der Freigabe des Servers [Sicherheit](security.md).

## Direktzugriff aktivieren {#enable-direct-access}

1. Öffnen Sie in den Einstellungen des Hosts **Remote-Zugriff** und **Direktzugriff (lokales Netzwerk, erweitert)**.
2. Aktivieren Sie unter **Abhörmodus (Listening mode)** den Schalter **Verbindungen von anderen IPs zulassen**, wählen Sie **Bestätigen** und schließen Sie alle Profilfenster.
3. Setzen Sie vor dem Neustart `CLI_TLS_SANS` auf die tatsächlichen LAN-IPs der Browser, durch Kommas getrennt. Nutzen Sie z. B. `$env:CLI_TLS_SANS = "192.168.1.10"` in PowerShell oder `export CLI_TLS_SANS="192.168.1.10"` in einer POSIX-Shell. Starten Sie das Desktop-Programm aus demselben Terminal, prüfen Sie **Erreichbare Adressen** und richten Sie [Zertifikatsvertrauen](#tls) im Browser ein.
4. Wählen Sie auf dem Host unter **Fernsteuerung → Direkte HTTPS-Kopplung** die Aktion **HTTPS-Kopplungslink erstellen** und öffnen Sie den Link auf diesem Gerät. Siehe [Über direktes HTTPS koppeln](remote-control.md#direct-https).

Dieser Schalter gilt für den Desktop-Server. Setzen Sie beim eigenständigen Server `--host` beim Start. Für Loopback den Schalter ausschalten und neu starten oder `--host 127.0.0.1` setzen. Verwalten Sie Tunnel und gekoppelte Geräte unter [Fernsteuerung](remote-control.md).

### Listener-Bindungsmatrix {#binding-matrix}

`--host` ist standardmäßig `127.0.0.1`; `localhost` wird auf diese Adresse normalisiert. Für aktivierte Listener gelten folgende Regeln:

| Start/Modus | HTTP bindet an | HTTPS bindet an |
| --- | --- | --- |
| Eigenständig, nur HTTPS (Standard) | Nur privater Loopback-Listener | `--host` |
| Eigenständig, nur HTTP | `127.0.0.1` (Standard und einzige zulässige Bindung) | — |
| Eigenständig, beide Listener | `127.0.0.1` unabhängig von `--host` | `--host` |
| Natives Desktop-Backend | Sein HTTP-Listener bleibt auf `127.0.0.1`, einschließlich des hostinternen Listeners | `--host`, wenn HTTPS aktiviert ist |

Der HTTPS-Listener akzeptiert Loopback, private IPv4-Adressen, eindeutige lokale IPv6-Adressen und Wildcard-Bindungen. Geben Sie für `--host` eine IP-Adresse oder `localhost` an. `0.0.0.0` bindet alle IPv4-Schnittstellen. `::` bindet IPv6 und, falls das System Dual Stack erlaubt, auch IPv4. Verwenden Sie die angezeigte erreichbare Adresse.

Richten Sie bei eigenständigem HTTPS zunächst die lokale Verwaltung über die [Ersteinrichtung](security.md#bootstrap) ein. Ersetzen Sie im Beispiel `192.168.1.10` durch die tatsächliche LAN-IP des Servers:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs "192.168.1.10"
```

Verwenden Sie für Loopback-HTTP ein eingerichtetes Kennwort. Fügen Sie bei der Ersteinrichtung `--generate-token` hinzu und folgen Sie der [Ersteinrichtung](security.md#bootstrap).

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

Setzen Sie Port 9898 oder 9899 nicht voraus: Nicht angegebene Ports können bei Belegung ausweichen. Ein expliziter von null verschiedener `--https-port` oder ein `--http-port` bei aktiviertem HTTP legt den Port fest und schlägt bei fehlgeschlagener Bindung fehl; `0` fordert eine OS-Zuweisung an. Die ausgegebenen **Local Connection URL** und **Remote Connection URL** sowie aktualisierte **Erreichbare Adressen** sind für diesen Lauf maßgeblich. Siehe die vollständige [Server-CLI-Referenz](server.md).

## Administratorrichtlinie {#administrator-policy}

Ein Administrator kann die Bindung mit `CODENOMAD_LOCKED_HOST` systemweit vorgeben und CodeNomad neu starten. Die Variable hat Vorrang vor `--host`, `CLI_HOST` und **Verbindungen von anderen IPs zulassen**. Verwenden Sie für direktes HTTPS eine Intranet-Adresse oder für lokalen Zugriff `127.0.0.1`. `CODENOMAD_REMOTE_CONTROL=disabled` schaltet den Tunnel ab und sperrt neue Kopplungen und bestehende Gerätekennungen, auch für direktes HTTPS. Siehe [Administratorrichtlinie](remote-control.md#administrator-policy).

## Akzeptierte HTTPS-Adressen {#upgrading}

Die direkte Kopplung verwendet die angezeigte HTTPS-IP und den Port genau wie im Link. Der Server leitet zulässige Origins aus der gebundenen IP oder bei einer Wildcard-Bindung aus den Schnittstellen-IPs ab. Zertifikats-SANs kennzeichnen Hosts für TLS; Browser-Schreibzugriffe müssen vom passenden Origin kommen.

Verwenden Sie Loopback-HTTP für Kennwörter, Starttoken, Fernsteuerungsverwaltung und direkte [SideCar-Inhalte](browser-sidecars.md#register-sidecar). Siehe [Verfügbare und nicht verfügbare Oberflächen](remote-control.md#remote-surface).

## Vertrauenswürdiges TLS konfigurieren {#tls}

### Eigenes Zertifikat bereitstellen {#custom-certificates}

1. Verwenden Sie ein Zertifikat, dessen SANs die angezeigte IP enthalten. Verwenden Sie für private LAN-IPs die [erzeugte lokale CA](#generated-certificates) oder eine andere vom Browser akzeptierte CA; öffentliche CAs stellen keine Zertifikate für private IPs aus.
2. Geben Sie sowohl `--tls-key <path>` als auch `--tls-cert <path>` als PEM-Dateien an. Ergänzen Sie `--tls-ca <path>`, falls Ihre Bereitstellung eine CA-Kette/ein Bundle benötigt.
3. Starten Sie CodeNomad neu und öffnen Sie den direkten Kopplungslink mit dieser IP in einem Browser, der dem Zertifikat vertraut.

Eigene Zertifikatsdateien werden beim Start gelesen und niemals von CodeNomad umgeschrieben. Erneuerung und erforderlicher Neustart zum Laden erneuerter Dateien liegen bei Ihnen. `--tlsSANs` konfiguriert erzeugte Zertifikate; es kann einem bereitgestellten Zertifikat keine Namen hinzufügen. Schützen Sie private Schlüssel und vertrauen Sie nur Zertifikaten mit überprüfter Hostidentität.

### Erzeugte lokale CA verwenden {#generated-certificates}

Bei aktiviertem HTTPS ohne bereitgestelltes Schlüssel-/Zertifikatspaar erstellt CodeNomad lokale CA und Serverzertifikat unter der Konfigurationsbasis:

| Datei | Zweck |
| --- | --- |
| `tls/ca-cert.pem` | Öffentliches CA-Zertifikat zur sicheren Verteilung an von Ihnen verwaltete Clients. |
| `tls/ca-key.pem` | Privater CA-Schlüssel; niemals verteilen. |
| `tls/server-cert.pem` | Serverzertifikat. |
| `tls/server-key.pem` | Privater Serverschlüssel; niemals verteilen. |

1. Eine Wildcard-Bindung zeigt Schnittstellen-IPs an. Geben Sie diese für das erzeugte Zertifikat ausdrücklich an: vor dem Start über `CLI_TLS_SANS` für die Desktop-App oder mit `--tlsSANs "192.168.1.10,192.168.1.11"` bei `codenomad-rs serve`. Verwenden Sie die tatsächlichen LAN-IPs der Browser.
2. Starten Sie das Backend neu, um das Zertifikat zu erzeugen/erneut zu prüfen.
3. Prüfen Sie Host und CA über einen vertrauenswürdigen Kanal und importieren Sie **nur das CA-Zertifikat** in den Truststore der gewünschten Browser.

Vertrauen Sie zur Kopplung im privaten LAN der erzeugten CA im Browser und verwenden Sie die angezeigte IP. Native Apps nutzen integrierte WebPKI-Wurzeln und ignorieren Geräte-CAs. Koppeln Sie native Apps über den [Fernsteuerungstunnel](remote-control.md#start-and-pair).

Das generierte Serverzertifikat gilt 30 Tage. Der Server erneuert es beim Start innerhalb von drei Tagen vor Ablauf, bei fehlenden SANs, fehlgeschlagenen Prüfungen oder fehlender Schlüsseldatei. Die CA gilt 365 Tage und wird beim Start bei Ablauf, fehlgeschlagenen Prüfungen oder fehlender Schlüsseldatei ersetzt. Dabei wird auch das Serverzertifikat neu ausgestellt. Browser müssen der neuen CA vertrauen. Planen Sie vor Ablauf einen Neustart.

Prüfen Sie bei einer Zertifikatswarnung Hostname, SANs, Truststore und Ablaufdatum. Nutzen Sie vertrauenswürdiges HTTPS für Browserzugriff und [Mikrofon](mobile.md#secure-context).

## Remote-Server speichern {#saved-servers}

Nutzen Sie **Server** in den lokalen Einstellungen oder im gekoppelten Browser, wenn der Host dies erlaubt.

Öffnen Sie **Einstellungen → Server**: Fügen Sie eine Adresse oder einen Kopplungslink in **Serveradresse oder -link** ein oder bestätigen Sie die Eingabe mit Enter. Das speichert den Server, ohne ein Projekt zu öffnen. **Server bearbeiten** ändert **URL** oder den optionalen **Name**; Umbenennen bei gleicher URL und TLS-Richtlinie funktioniert offline. Nach der Bestätigung schließt **Entfernen** die Tabs des Servers in diesem Fenster und entfernt seine Einträge aus der Liste der zuletzt verwendeten Projekte. Bei temporären Projekten wählen Sie **Behalten** oder **Verwerfen**; **Verwerfen** löscht ihre Dateien und Unterhaltungen. Andere Projekte und Unterhaltungen bleiben auf dem Server.

Auf dem CodeNomad-Host muss OpenSSH installiert sein, und am Ziel muss CodeNomad bereits laufen. Wählen Sie unter **Einstellungen → Server** die Option **SSH-Server hinzufügen**. Geben Sie die CodeNomad-**URL** aus Sicht des SSH-Hosts und den **SSH-Host (optional)** oder Alias ein, dann **Speichern**. Das Profil lässt sich offline speichern. OpenSSH benötigt Schlüsselauthentifizierung und einen geprüften Hostschlüssel in `known_hosts`. Melden Sie sich am CodeNomad-Server an; HTTPS-Zertifikate werden geprüft.

Der Servereditor enthält das Kontrollkästchen **TLS-Prüfung überspringen**. Das Feld **Serveradresse oder -link** bietet die Option erst nach einem Zertifikatsfehler für diese Adresse an; eine neue Adresse setzt die Auswahl zurück. Bei der Kopplung wird TLS immer geprüft.

## Ein Remote-Projekt in einem Tab öffnen {#remote-project-tabs}

Wählen Sie in einem leeren Tab **Durchsuchen** und dann einen Server. Fügen Sie zum Speichern eine Adresse oder einen Kopplungslink in **Serveradresse oder -link** ein. Melden Sie sich bei Aufforderung an. Klicken Sie zum Navigieren auf einen Ordner; zum Öffnen drücken Sie Enter im Pfadfeld oder wählen **Öffnen** (den Pfeil). **Zurück zu Durchsuchen** führt zur Serverliste zurück.

Lokale und entfernte Projekte teilen sich das Fenster. **Zuletzt verwendete Tabs** zeigt beim Durchsuchen die Einträge des ausgewählten Servers. In der gemischten Liste stehen Serversymbol und Servername bei den hier geöffneten Projekten. [Remote-Tabs wiederherstellen](projects.md#restore-remote-tabs).

Unter **Einstellungen → Server** wählt **Öffnen** den Server in **Durchsuchen** und verwendet einen bereits geöffneten leeren Tab, falls vorhanden.

### Gespeicherten Server erneut verbinden {#connect-server}

Ist die Kopplung abgelaufen, fügen Sie einen neuen Link für dieselbe Adresse in das Verbindungsformular des Servers oder Projekts ein.
