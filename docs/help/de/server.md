# Eigenständiger Server

Betreiben Sie `codenomad-rs` dort, wo Ihre Projekte und Werkzeuge liegen, und verbinden Sie sich dann über einen WebAssembly-Browser-Arbeitsbereich, die Android- oder iOS-App oder einen Desktop-Client.

Browser- und Mobilzugriff verlagern die Ausführung nicht vom Host.

## Host vorbereiten {#prerequisites}

1. Entpacken Sie das vollständige Serverarchiv oder [bauen Sie den Server aus dem Quellcode](support.md#build-from-source) und legen Sie `public/` (WebAssembly-Oberfläche) und `plugins/` (mitgelieferte OpenCode-Plug-ins) neben `codenomad-rs` ab. Zum Ausführen von `codenomad-rs` ist auf dem Host keine Node.js-Laufzeit erforderlich.
2. Stellen Sie Git im **PATH des Backend-Prozesses** bereit. Git allein in WSL genügt für ein Windows-Backend nicht.
3. Installieren oder wählen Sie OpenCode: **2.4.3** ist das erforderliche Minimum (**2.6.7** empfohlen). Siehe [OpenCode-Einrichtung](opencode.md).
4. Wählen Sie den Startordner des Servers oder übergeben Sie `--workspace-root` ausdrücklich.

Ohne Git bleiben Unterhaltungen nur im ausdrücklich geöffneten physischen Ordner verfügbar; Git- und Worktree-Vorgänge schlagen fehl. Installieren Sie Git und starten Sie das Backend nach einer PATH-Änderung neu. Das Arbeitsbereichs-Stammverzeichnis begrenzt Öffnen/Durchsuchen, nicht Agentenausführung: siehe [Sicherheit](security.md).

## Ausführen oder installieren {#run}

Wie Sie einen Headless-Server mit gekoppelten Geräten betreiben, erfahren Sie unter [Fernsteuerung](remote-control.md#headless-server) oder [Headless-Server im lokalen Netzwerk](remote-access.md#headless-local-network).

Starten Sie die entpackte Programmdatei aus Ihrem Arbeitsbereichsverzeichnis über ihren vollständigen Pfad mit einem einmaligen lokalen Ersteinrichtungstoken. Ersetzen Sie den Beispielpfad unten; verwenden Sie in Windows PowerShell `& "C:\path\to\codenomad-rs.exe"`:

```sh
"/path/to/codenomad-rs" serve --generate-token
```

Standardmäßig liefert `codenomad-rs` das WebAssembly-UI-Bundle aus `public/` neben der Programmdatei aus (oder aus `Contents/Resources/public` innerhalb eines macOS-`.app`-Bundles). Übergeben Sie `--ui-dir <path>`, um auf ein anderes UI-Bundle-Verzeichnis zu verweisen.

1. Öffnen Sie `<Local Connection URL>/auth/token#<token>` in einem Browser auf dem Host. Verwenden Sie die ausgegebene **Local Connection URL** und ersetzen Sie `<token>` durch den Wert hinter `CODENOMAD_BOOTSTRAP_TOKEN:`. [Speichern Sie anschließend ein dauerhaftes Serverpasswort](security.md).
2. Lassen Sie bei späteren Starts `--generate-token` weg; alternativ übergeben Sie bei jedem Start `CODENOMAD_SERVER_PASSWORD`.
3. Rufen Sie die Programmdatei über denselben Pfad mit `--help` auf, um ihre Optionen zu sehen.

`codenomad-rs` läuft im Vordergrund. Terminal-Schließen oder Ctrl+C stoppt dieses Backend und dessen Fernsteuerungsverbindung. Für unbeaufsichtigte Verfügbarkeit führen Sie denselben Befehl über Ihre OS-Prozess-/Dienstverwaltung mit expliziter Konfiguration, Arbeitsverzeichnis, Umgebung und Neustartrichtlinie aus. Schreiben Sie keine Geheimnisse in Dienstlogs oder öffentliche Unit-Dateien.

Beim Schließen des Browsers läuft der eigenständige Server weiter. Beim Schließen eines Projekt-Tabs wird er sofort getrennt, und CodeNomad versucht im Hintergrund, seinen Arbeitsbereichseintrag auf dem Server zu löschen. **Vorherigen Zustand wiederherstellen** öffnet Tabs anhand des gespeicherten Clientzustands. Beim Verlassen einer Browserseite kann CodeNomad diesen Zustand speichern und im Hintergrund die Löschung alter Arbeitsbereichseinträge anfordern. OpenCode-Sitzungen laufen auch weiter, wenn das CodeNomad-Backend beendet wird. Backendabhängige Funktionen sind erst wieder verfügbar, wenn CodeNomad zurückkehrt; zur unabhängigen nativen Planung siehe [Missionen](missions.md).

## Adressen und Ports {#addresses}

Beim Start werden **Local Connection URL** und **Remote Connection URL** ausgegeben. Im reinen HTTP-Betrieb ist **Remote Connection URL** ein `localhost`-Alias für den Loopback-Listener. Verwenden Sie das ausgegebene Schema und den Port. Loopback-Adressen sind nur auf dem Host erreichbar; LAN-Adressen benötigen Routing und Firewallzugriff.

HTTPS bevorzugt Port **9898**. Der private HTTP-Listener verwendet standardmäßig einen vom Betriebssystem zugewiesenen Port und bevorzugt **9899** nur, wenn HTTP ausdrücklich aktiviert ist. Ohne Portvorgabe weist das Betriebssystem einen anderen Port zu, wenn der bevorzugte belegt ist. Ein ausdrücklich angegebener Port ungleich null hat keinen Ersatz; `0` fordert einen vom Betriebssystem zugewiesenen Port an. Zulässig sind Ganzzahlen von 0 bis 65535.

Informationen zur Bindung, zu Zertifikaten und zur Gerätekopplung finden Sie unter [Direkter Fernzugriff](remote-access.md). Verwenden Sie für den Zugriff ohne eingehenden Port die [Fernsteuerung](remote-control.md).

## Öffentliche CLI-Referenz {#cli-reference}

Starten Sie die Desktop-App (`CodeNomad`)? Siehe [Desktop-Startargumente](desktop.md#desktop-cli) für `--new-window`, Desktop-Profile und Programmbeispiele. Die folgende Tabelle beschreibt die Programmdatei des eigenständigen Servers `codenomad-rs`.

Flags übersteuern ihre Umgebungsentsprechungen. Flags mit Wert akzeptieren `--flag <value>` oder `--flag=<value>`; Schalter nehmen keinen Wert an. HTTPS-/HTTP-Werte erkennen `1`, `true`, `yes`, `y` und `on` unabhängig von Groß-/Kleinschreibung als aktiviert; verwenden Sie zur Klarheit explizites `true`/`false`.

**Strikt boolesche Umgebungsvariablen** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` und `CODENOMAD_SKIP_AUTH`) aktivieren ihre Schalter mit `1`, `true`, `yes` oder `on`; Groß-/Kleinschreibung und umgebende Leerzeichen werden ignoriert. `0`, `false`, `no`, `off`, leere oder nur aus Leerzeichen bestehende Werte sowie nicht gesetzte Variablen lassen die Schalter aus. Jeder andere Wert verhindert den Serverstart, auch mit dem entsprechenden CLI-Flag. Ein CLI-Flag aktiviert seinen Schalter trotz eines gültigen Aus-Werts; andernfalls gelten die folgenden `false`-Standards.

| Flag oder Befehl | Umgebung | Standard und Wirkung |
| --- | --- | --- |
| `-h, --help` | — | Hilfe ausgeben und beenden. |
| `-v, --version` | — | Serverversion ausgeben und beenden. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost` wird auf IPv4-Loopback normalisiert. Muss eine IP-Adresse sein; IPv6-Zonenkennungen werden abgelehnt. HTTP bindet immer nur an `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`; HTTPS-Listener. Mindestens eines der Protokolle HTTPS oder HTTP muss aktiviert sein. |
| `--http <enabled>` | `CLI_HTTP` | `false`, mit `--http-port` `true`; mit `true` lässt sich der Loopback-HTTP-Port wählen. Andernfalls weist das Betriebssystem dem privaten Listener einen Port zu. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` bevorzugt; `0` automatisch. |
| `--http-port <number>` | `CLI_HTTP_PORT` | Legt den Loopback-HTTP-Port fest und aktiviert HTTP, außer bei `--http=false`; `9899` bevorzugt, `0` automatisch. Ein ungültiger Wert verhindert den Start auch mit `--http=false`. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Nicht gesetzt; privater PEM-Schlüssel, benötigt `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Nicht gesetzt; PEM-Zertifikat, benötigt `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Nicht gesetzt; optionale PEM-CA-Kette für bereitgestellte Zertifikate. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Nicht gesetzt; zusätzliche kommaseparierte DNS-Namen/IPs für erzeugte Zertifikate. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Prozessarbeitsverzeichnis; lokales absolutes Verzeichnis als Wurzel zum Öffnen von Arbeitsbereichen. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; erlaubt das Durchsuchen des gesamten Dateisystems. Keine Agenten-Sandbox-Einstellung. |
| `--config <path>` | `CLI_CONFIG` | Aufgelöster aktiver Standard: `~/.config/codenomad/config.yaml`. Akzeptiert Verzeichnis oder YAML-Datei für expliziten Speicherort. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | Mindeststufe für das Serverprotokoll: `trace`, `debug`, `info` (Standard), `warn`, `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Serverprotokolldatei; standardmäßig `logs/server.log` im Konfigurationsverzeichnis. `stdout` deaktiviert die Dateiprotokollierung. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; Laufzeit-Authentifizierungsbenutzername. Eine gespeicherte Auth-Datei behält ihren Benutzernamen ohne Laufzeit-Passwortüberschreibung. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Nicht gesetzt; reines Laufzeitpasswort mit Vorrang vor der verwalteten Auth-Datei. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; Zeichen außer Buchstaben, Ziffern, `_` und `-` werden `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; einmaliges lokales Ersteinrichtungstoken mit 60 Sekunden Gültigkeit ausgeben. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; startet die Fernsteuerung ohne Passwort. Gibt einen einmalig nutzbaren Kopplungslink und einen QR-Code aus, wenn die Standardausgabe mit einem Terminal verbunden ist. |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Gibt einen neuen einmaligen Kopplungslink und einen QR-Code im Terminal auf dem Host des laufenden Servers unter demselben Benutzerkonto aus. Nutzt standardmäßig den laufenden Fernsteuerungs-Tunnel oder ohne Tunnel die empfohlene direkte HTTPS-Adresse; `--address` wählt eine direkte HTTPS-Adresse und erzwingt auch bei laufendem Tunnel die direkte Kopplung. Verwenden Sie dieselbe Konfiguration wie bei `serve`. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Gibt einen einmal nutzbaren Tunnel-Einladungslink und einen QR-Code im Terminal aus. Standard: 7 Tage, zulässig: 1–30. |
| `pair --invites` | `CLI_CONFIG` | Listet Namen, Erstellungs- und Ablaufdaten, Nutzungsstatus und letzte Nutzung der Einladungen auf. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Widerruft eine Einladung. Mit `--with-devices` wird auch der Zugriff des damit gekoppelten Geräts widerrufen. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; umgeht die Passwortauthentifizierung nur bei Loopback-HTTP. Direktes HTTPS und OpenTunnel erfordern weiterhin ein gekoppeltes Gerät. Siehe [Sicherheit](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` neben der Programmdatei (oder `Contents/Resources/public` in einem macOS-`.app`-Bundle); eine explizite Überschreibung liefert dieses WebAssembly-UI-Bundle aus. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Nicht gesetzt; UI über den lokalen HTTP-Listener weiterleiten. Für Entwicklung `--https=false --http=true` verwenden; der HTTPS-Listener leitet die Entwicklungs-UI nicht weiter. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Aus CLI-Kompatibilitätsgründen akzeptiert; `codenomad-rs` liefert seine gebündelte oder per `--ui-dir` angegebene UI direkt aus. |

`--launch` (`CLI_LAUNCH`) wird von `codenomad-rs` nicht unterstützt und beendet sich bei Angabe mit einem Fehler. Verwenden Sie `--upgrade [stable|preview|alpha]` (oder `codenomad-rs upgrade [stable|preview|alpha] [--check]`) für ein portables Serverarchiv. Das Update ersetzt die Programmdatei, `public/` und `plugins/` im Verzeichnis der Programmdatei. `--check` ist bei laufendem Server möglich. Stoppen Sie den Server vor dem Update und starten Sie ihn danach erneut. Beide Modi benötigen den beim Build eingebetteten öffentlichen Update-Schlüssel (`TAURI_UPDATER_PUBKEY`); ein aus Quellcode erstellter oder unsignierter Preview-Build ohne diesen Schlüssel bricht vor der Prüfung ab. Für stabile Versionen ist die separate Manifestsignatur `latest-rune.json.sig` erforderlich; bei Vorabversionen wird sie geprüft, wenn sie vorhanden ist. Die Archivsignatur wird auf jedem Kanal vor der Installation geprüft.

### Zusätzliche Bereitstellungsumgebung {#deployment-environment}

| Variable | Standard und Geltungsbereich |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; Repository für Release-Angebote. |
| `CODENOMAD_REMOTE_CONTROL_API` | Nicht gesetzt: gehostete OpenTunnel-API. Setzen Sie einen `http`-/`https`-Ursprung für ein selbst gehostetes Relay. |
| `CODENOMAD_REMOTE_CONTROL` | Nicht gesetzt oder leer: keine Administratorrichtlinie. `disabled` deaktiviert die Fernsteuerung ([Richtlinie](remote-control.md#administrator-policy)); Groß-/Kleinschreibung und Leerraum am Anfang oder Ende werden ignoriert. Andere Werte, auch reiner Leerraum, verhindern den Start. |
| `CODENOMAD_LOCKED_HOST` | Nicht gesetzt oder leer: keine Adressvorgabe; reiner Leerraum verhindert den Start. Eine fest vorgegebene Adresse hat Vorrang vor `--host`, `CLI_HOST` und dem Schalter für die Listener-Adresse ([Richtlinie](remote-access.md#administrator-policy)). HTTP bleibt auf `127.0.0.1`; eine Vorgabe außerhalb der Loopback-Adresse wie `0.0.0.0` verhindert den Start des eigenständigen Servers im reinen HTTP-Betrieb. |
| `CODENOMAD_ALLOWED_ORIGINS` | Kommagetrennte exakte HTTP(S)-Ursprünge; ungültige Einträge verhindern den Start. Nur geeignete HTTPS-Einträge fügen Kopplungsadressen hinzu. Siehe [Erlaubte Ursprünge](remote-access.md#upgrading). |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Positive Ganzzahlen in Sekunden für den Ablauf direkter Sitzungen (Standard: `86400` bei Inaktivität, `604800` absolut). |
| `NODE_EXTRA_CA_CERTS` | Optionale zusätzliche PEM-CA-Datei, die für die Upstream-HTTPS-Prüfung von SideCars geladen und beim Start eines fehlenden OpenCode-Daemons übergeben wird. Ändert keinen bereits laufenden Daemon. |

## Konfiguration und Speicherzuständigkeit {#storage}

Die folgenden Standardpfade verwenden das Home des Backend-Benutzers. Ein explizites `--config`-Verzeichnis ändert die Konfigurationsbasis; ein YAML-Dateiname wählt diese Datei mit benachbartem Zustand/Speicher. Verwenden Sie eine bewusste Konfigurationsidentität pro Bereitstellung und schützen Sie das ganze Verzeichnis mit OS-Rechten.

| Eigentümer/Daten | Standardort oder Regel |
| --- | --- |
| Stabile CodeNomad-Einstellungen | `~/.config/codenomad/config.yaml` |
| Veränderlicher CodeNomad-Zustand | `~/.config/codenomad/state.yaml` |
| CodeNomad-Instanzmetadaten | `~/.config/codenomad/instances/` |
| Passwort-Hash | `auth.json` neben der aktiven YAML-Konfiguration; appverwaltet. |
| Erzeugte TLS-Zertifikate und private Schlüssel | `tls/` unter der Konfigurationsbasis. |
| Fernsteuerungsroute, Aktivierungsauswahl und Geräte-Hashes | `remote-control-devices.json` unter der Konfigurationsbasis. |
| Register und Ordner temporärer Arbeitsbereiche | `temporary-workspaces.json` und `temporary-workspaces/` unter dieser Basis. |
| Installierte HTML-Panel-Erweiterungen und Berechtigungsbelege | `panel-extensions.json` und `permission-receipts/` unter dieser Basis. |
| OpenCode-Unterhaltungen, Nachrichten, Dienstregistrierung und Anbieterverbindungen | OpenCodes eigener globaler Speicher auf dem Ausführungshost, nicht das CodeNomad-Instanzverzeichnis. |
| Desktop-Wiederherstellungszustand | `<localData>/CodeNomad/rune/` (`%LOCALAPPDATA%\CodeNomad\rune` unter Windows, `~/Library/Application Support/CodeNomad/rune` unter macOS, `~/.local/share/CodeNomad/rune` unter Linux); Profil-/Fensterumfang siehe [Desktop](desktop.md). |

Die Startumgebung betrifft nur einen neu gestarteten Daemon. Separat wird die konfigurierte vollständige Sitzungsumgebung vor jedem Prompt, benutzerdefinierten Befehl oder Sitzungs-Shell-Aufruf angewandt, nicht beim bloßen Ansehen/Bearbeiten von Einstellungen. Siehe [OpenCode-Einrichtung](opencode.md).

## Ereignisse und Wiederverbindungen {#events}

Wiederverbindung erlaubt kein erneutes Senden, Löschen, Antworten oder andere Änderungen mit verlorener Antwort. Prüfen Sie zuerst den Ergebniszustand. Bekannte offene Anfragen und Entwürfe bleiben bei unvollständiger Wiederherstellung erhalten; siehe [Berechtigungen](permissions.md) und [Fehlerbehebung](troubleshooting.md).

## Wartung und Updates {#maintenance}

Verwenden Sie für `--config` ein eigenes Verzeichnis, um CodeNomad-Daten zu trennen. Verschiedene YAML-Dateinamen im selben Verzeichnis verwenden gemeinsam `state.yaml`, `instances/`, `auth.json` und `remote-control-devices.json`. Der OpenCode-Speicher bleibt gemeinsam. **Einstellungen → Info → Updates → Update-Kanal** steuert die Update-Angebote in der App. Der eigenständige Befehl `upgrade` verwendet zuerst sein Kanalargument, dann einen gültigen Wert aus `CODENOMAD_UPDATE_FEED` und schließlich die installierte Versionsbezeichnung.

Stoppen Sie für ein manuelles Update eines portablen Servers den laufenden Prozess. Ersetzen Sie die Programmdatei `codenomad-rs` und ihre Verzeichnisse `public/` und `plugins/` gemeinsam durch die Dateien derselben Version, oder bauen Sie alle drei Komponenten aus demselben Quellcode-Stand. Starten Sie den Server mit der vorgesehenen Konfiguration und den gewünschten Optionen. Der gemeinsame OpenCode-Dienst läuft mit seiner aktuellen Version weiter. Verwenden Sie bei einer [signierten Benutzerdienstinstallation](../../../packages/server-rs/install/README.md) das Update-Verfahren des Dienstes, das Versionen nebeneinander installiert. Lassen Sie die aktive Version und das Rollback-Ziel unverändert: Führen Sie dort keine direkten Updates durch und ersetzen Sie keine Dateien manuell.

Siehe [Updates](updates.md) für Desktop- und Android-Wartung, [Aus Quellcode bauen](support.md#build-from-source) für Build-Befehle und [Anbieter](providers.md) für die Anbieterplannutzung.
