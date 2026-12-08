# Eigenständiger Server

Betreiben Sie `codenomad-rs` dort, wo Ihre Projekte und Werkzeuge liegen, und verbinden Sie sich dann über einen WebAssembly-Browser-Arbeitsbereich, die Android-App oder einen Desktop-Client.

Browser- und Mobilzugriff verlagern die Ausführung nicht vom Host.

## Host vorbereiten {#prerequisites}

1. Bauen oder beschaffen Sie die `codenomad-rs`-Programmdatei zusammen mit ihrem `public/`-WebAssembly-UI-Bundle (siehe [Aus Quellcode bauen](support.md#build-from-source)). Zum Ausführen von `codenomad-rs` ist auf dem Host keine Node.js-Laufzeit erforderlich.
2. Stellen Sie Git im **PATH des Backend-Prozesses** bereit. Git allein in WSL genügt für ein Windows-Backend nicht.
3. Installieren oder wählen Sie OpenCode: **2.4.2** ist das erforderliche Minimum (**2.4.5** empfohlen). Siehe [OpenCode-Einrichtung](opencode.md).
4. Wählen Sie den Startordner des Servers oder übergeben Sie `--workspace-root` ausdrücklich.

Ohne Git bleiben Unterhaltungen nur im ausdrücklich geöffneten physischen Ordner verfügbar; Git- und Worktree-Vorgänge schlagen fehl. Installieren Sie Git und starten Sie das Backend nach einer PATH-Änderung neu. Das Arbeitsbereichs-Stammverzeichnis begrenzt Öffnen/Durchsuchen, nicht Agentenausführung: siehe [Sicherheit](security.md).

## Ausführen oder installieren {#run}

Wie Sie einen Headless-Server mit gekoppelten Geräten betreiben, erfahren Sie unter [Fernsteuerung](remote-control.md#headless-server).

Starten Sie `codenomad-rs` im Vordergrund mit einem einmaligen lokalen Ersteinrichtungstoken, statt ein Passwort im Shell-Verlauf zu hinterlassen:

```sh
codenomad-rs serve --generate-token
```

Standardmäßig liefert `codenomad-rs` das WebAssembly-UI-Bundle aus `public/` neben der Programmdatei aus (oder aus `Contents/Resources/public` innerhalb eines macOS-`.app`-Bundles). Übergeben Sie `--ui-dir <path>`, um auf ein anderes UI-Bundle-Verzeichnis zu verweisen.

1. Öffnen Sie die ausgegebene **Local Connection URL** in einem Browser auf dem Host. Schließen Sie die [lokale Ersteinrichtung](security.md) mit dem ausgegebenen `CODENOMAD_BOOTSTRAP_TOKEN` ab und speichern Sie dann ein dauerhaftes Serverpasswort.
2. Lassen Sie bei späteren Starts `--generate-token` weg; alternativ übergeben Sie bei jedem Start `CODENOMAD_SERVER_PASSWORD`.
3. Prüfen Sie mit `codenomad-rs --help` die Optionen der installierten Programmdatei.

`codenomad-rs` läuft im Vordergrund. Terminal-Schließen oder Ctrl+C stoppt dieses Backend und dessen Fernsteuerungsverbindung. Für unbeaufsichtigte Verfügbarkeit führen Sie denselben Befehl über Ihre OS-Prozess-/Dienstverwaltung mit expliziter Konfiguration, Arbeitsverzeichnis, Umgebung und Neustartrichtlinie aus. Schreiben Sie keine Geheimnisse in Dienstlogs oder öffentliche Unit-Dateien.

Browser-Schließen stoppt kein separat laufendes eigenständiges Backend. Das Schließen eines Projekt-Tabs entfernt die CodeNomad-Verbindung dieses Projekts, aber Sitzungen laufen in OpenCode weiter; öffnen Sie das Projekt erneut, um sie wiederzufinden. Das Schließen eines ganzen Fensters, Beenden oder Neuladen bewahrt Projektverbindungen für die Wiederherstellung. Auch Backend-Ende lässt den OpenCode-Dienst laufen. Backend-abhängige Funktionen fehlen bis zur Rückkehr von CodeNomad; die separate Lebensdauer nativer Planung erläutert [Missionen](missions.md).

## Adressen und Ports {#addresses}

Beim Start werden **Local Connection URL** und **Remote Connection URL** ausgegeben. Verwenden Sie ausgegebenes Schema und Port, keine geratene Adresse. Eine Loopback-URL (`127.0.0.1` / `localhost`) ist nur auf diesem Rechner erreichbar; eine ausgegebene LAN-Adresse benötigt weiterhin Routing und Firewallzugriff.

HTTPS bevorzugt Port **9898**, HTTP **9899**. Ohne Portüberschreibung wird bei belegtem bevorzugtem Port ein OS-zugewiesener Port verwendet. Ein expliziter Nichtnull-Port weicht nicht aus; `0` fordert einen OS-zugewiesenen Port. Ports akzeptieren Ganzzahlen von 0 bis 65535.

Informationen zur Bindung, zu Zertifikaten und zur Gerätekopplung finden Sie unter [Direkter Fernzugriff](remote-access.md). Verwenden Sie für den Zugriff ohne eingehenden Port die [Fernsteuerung](remote-control.md).

## Öffentliche CLI-Referenz {#cli-reference}

Starten Sie die Desktop-App (`codenomad-rune`)? Siehe [Desktop-Startargumente](desktop.md#desktop-cli) für `--new-window`, Desktop-Profile und Programmbeispiele. Die folgende Tabelle beschreibt die Programmdatei des eigenständigen Servers `codenomad-rs`.

Flags übersteuern ihre Umgebungsentsprechungen. Flags mit Wert akzeptieren `--flag <value>` oder `--flag=<value>`; Schalter nehmen keinen Wert an. HTTPS-/HTTP-Werte erkennen `1`, `true`, `yes`, `y` und `on` unabhängig von Groß-/Kleinschreibung als aktiviert; verwenden Sie zur Klarheit explizites `true`/`false`.

**Strikt boolesche Umgebungsvariablen** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` und `CODENOMAD_SKIP_AUTH`) aktivieren ihre Schalter mit `1`, `true`, `yes` oder `on`; Groß-/Kleinschreibung und umgebende Leerzeichen werden ignoriert. `0`, `false`, `no`, `off`, leere oder nur aus Leerzeichen bestehende Werte sowie nicht gesetzte Variablen lassen die Schalter aus. Jeder andere Wert verhindert den Serverstart, auch mit dem entsprechenden CLI-Flag. Ein CLI-Flag aktiviert seinen Schalter trotz eines gültigen Aus-Werts; andernfalls gelten die folgenden `false`-Standards.

| Flag oder Befehl | Umgebung | Standard und Wirkung |
| --- | --- | --- |
| `-h, --help` | — | Hilfe ausgeben und beenden. |
| `-v, --version` | — | Serverversion ausgeben und beenden. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost` wird auf IPv4-Loopback normalisiert. Muss eine IP-Adresse sein; IPv6-Zonenkennungen werden abgelehnt. HTTP bindet immer nur an `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`; HTTPS-Listener. |
| `--http <enabled>` | `CLI_HTTP` | `false`; Loopback-HTTP-Listener (nur `127.0.0.1`). Mindestens ein Listener muss aktiviert sein. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` bevorzugt; `0` automatisch. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899` bevorzugt; `0` automatisch. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Nicht gesetzt; privater PEM-Schlüssel, benötigt `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Nicht gesetzt; PEM-Zertifikat, benötigt `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Nicht gesetzt; optionale PEM-CA-Kette für bereitgestellte Zertifikate. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Nicht gesetzt; zusätzliche kommaseparierte DNS-Namen/IPs für erzeugte Zertifikate. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Prozessarbeitsverzeichnis; lokales absolutes Verzeichnis als Wurzel zum Öffnen von Arbeitsbereichen. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; erlaubt das Durchsuchen des gesamten Dateisystems. Keine Agenten-Sandbox-Einstellung. |
| `--config <path>` | `CLI_CONFIG` | Aufgelöster aktiver Standard: `~/.config/codenomad/config.yaml`. Akzeptiert Verzeichnis oder YAML-Datei für expliziten Speicherort. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | Aus CLI-Kompatibilitätsgründen akzeptiert (`trace`, `debug`, `info`, `warn`, `error`). |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Aus CLI-Kompatibilitätsgründen akzeptiert. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; Laufzeit-Authentifizierungsbenutzername. Eine gespeicherte Auth-Datei behält ihren Benutzernamen ohne Laufzeit-Passwortüberschreibung. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Nicht gesetzt; reines Laufzeitpasswort mit Vorrang vor der verwalteten Auth-Datei. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; Zeichen außer Buchstaben, Ziffern, `_` und `-` werden `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; einmaliges lokales Ersteinrichtungstoken mit 60 Sekunden Gültigkeit ausgeben. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; startet die Fernsteuerung ohne Passwort. Gibt einen einmalig nutzbaren Kopplungslink und einen QR-Code aus, wenn die Standardausgabe mit einem Terminal verbunden ist. |
| `pair [--config <path>]` | `CLI_CONFIG` | Gibt einen neuen Kopplungslink für die Fernsteuerung und einen QR-Code aus. Führen Sie den Befehl im Terminal auf dem Host des laufenden Servers unter demselben Benutzerkonto und mit derselben Konfiguration wie `serve` aus. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Gibt einen einmal nutzbaren Einladungslink und einen QR-Code im Terminal aus. Standard: 7 Tage, zulässig: 1–30. |
| `pair --invites` | `CLI_CONFIG` | Listet Namen, Erstellungs- und Ablaufdaten, Nutzungsstatus und letzte Nutzung der Einladungen auf. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Widerruft eine Einladung. Mit `--with-devices` wird auch der Zugriff des damit gekoppelten Geräts widerrufen. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; überspringt die Anmeldung über Loopback. Direktes HTTPS und Fernsteuerung erfordern weiterhin Gerätekopplung. Siehe [Sicherheit](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` neben der Programmdatei (oder `Contents/Resources/public` in einem macOS-`.app`-Bundle); eine explizite Überschreibung liefert dieses WebAssembly-UI-Bundle aus. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Nicht gesetzt; UI über den lokalen HTTP-Listener weiterleiten. Für Entwicklung `--https=false --http=true` verwenden; der HTTPS-Listener leitet die Entwicklungs-UI nicht weiter. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Aus CLI-Kompatibilitätsgründen akzeptiert; `codenomad-rs` liefert seine gebündelte oder per `--ui-dir` angegebene UI direkt aus. |

`--launch` (`CLI_LAUNCH`) wird von `codenomad-rs` nicht unterstützt und beendet sich bei Angabe mit einem Fehler. Verwenden Sie `--upgrade [stable|preview|alpha]` (oder `codenomad-rs upgrade [stable|preview|alpha] [--check]`), um eine eigenständige `codenomad-rs`-Installation direkt über die signierte `latest-rune.json` zu aktualisieren.

### Zusätzliche Bereitstellungsumgebung {#deployment-environment}

| Variable | Standard und Geltungsbereich |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; Repository für Release-Angebote. |
| `CODENOMAD_REMOTE_CONTROL_API` | Nicht gesetzt: gehostete OpenTunnel-API. Setzen Sie einen `http`-/`https`-Ursprung für ein selbst gehostetes Relay. |
| `CODENOMAD_REMOTE_CONTROL` | Nicht gesetzt: Benutzer können die Fernsteuerung starten. `disabled`: von einem Administrator ausgeschaltet ([Richtlinie](remote-control.md#administrator-policy)); nicht gesetzt oder leer bedeutet keine Richtlinie, jeder andere Wert (auch Leerzeichen) verhindert den Start. |
| `CODENOMAD_LOCKED_HOST` | Nicht gesetzt oder leer: `--host` gilt; nur Leerzeichen verhindern den Start. Eine IP-Adresse: Der Server lauscht dort, unabhängig von `--host`, `CLI_HOST` oder dem Abhörschalter ([Richtlinie](remote-access.md#administrator-policy)). |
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
| Installierte Panel-Erweiterungen und Berechtigungsbelege | `panel-extensions/` und `permission-receipts/` unter dieser Basis. |
| OpenCode-Unterhaltungen, Nachrichten, Dienstregistrierung und Anbieterverbindungen | OpenCodes eigener globaler Speicher auf dem Ausführungshost, nicht das CodeNomad-Instanzverzeichnis. |
| Desktop-Wiederherstellungszustand | `<localData>/CodeNomad/rune/` (`%LOCALAPPDATA%\CodeNomad\rune` unter Windows, `~/Library/Application Support/CodeNomad/rune` unter macOS, `~/.local/share/CodeNomad/rune` unter Linux); Profil-/Fensterumfang siehe [Desktop](desktop.md). |

Die Startumgebung betrifft nur einen neu gestarteten Daemon. Separat wird die konfigurierte vollständige Sitzungsumgebung vor jedem Prompt, benutzerdefinierten Befehl oder Sitzungs-Shell-Aufruf angewandt, nicht beim bloßen Ansehen/Bearbeiten von Einstellungen. Siehe [OpenCode-Einrichtung](opencode.md).

## Ereignisse und Wiederverbindungen {#events}

Wiederverbindung erlaubt kein erneutes Senden, Löschen, Antworten oder andere Änderungen mit verlorener Antwort. Prüfen Sie zuerst den Ergebniszustand. Bekannte offene Anfragen und Entwürfe bleiben bei unvollständiger Wiederherstellung erhalten; siehe [Berechtigungen](permissions.md) und [Fehlerbehebung](troubleshooting.md).

## Wartung und Updates {#maintenance}

Verwenden Sie bewusst einen separaten `--config`-Pfad, wenn Sie isolierte CodeNomad-Einstellungen benötigen; eine andere Programmdatei auszuführen isoliert keinen gemeinsamen OpenCode-Speicher. **Einstellungen → Info → Updates → Update-Kanal** steuert angebotene Releases, nicht die Backend-Datenidentität oder die installierte Programmdatei.

Um eine eigenständige `codenomad-rs`-Bereitstellung zu aktualisieren, stoppen Sie den laufenden Prozess, ersetzen die `codenomad-rs`-Programmdatei und ihr `public/`-WebAssembly-UI-Bundle (oder bauen beides aus dem Quellcode neu) und starten mit Ihrer vorgesehenen Konfiguration und Ihren Flags neu. Das Aktualisieren von `codenomad-rs` startet oder aktualisiert den gemeinsamen OpenCode-Dienst nicht.

Siehe [Updates](updates.md) für Desktop- und Android-Wartung, [Aus Quellcode bauen](support.md#build-from-source) für Build-Befehle und [Anbieter](providers.md) für die Anbieterplannutzung.
