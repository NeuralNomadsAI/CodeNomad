# Eigenständiger Server

Betreiben Sie CodeNomad auf einem Rechner ohne Desktop-App, etwa einem Heimserver, und nutzen Sie es im Browser, auf dem Smartphone oder mit der Desktop-App. Ihre Projekte und Agenten bleiben auf diesem Rechner.

## Ausführen oder installieren {#run}

1. [Installieren Sie den Server](download.md#standalone-server) und prüfen Sie, [was er braucht](#prerequisites).
2. Wechseln Sie in den Ordner mit Ihren Projekten und starten Sie ihn:

```sh
codenomad-rs serve --remote-control
```

3. Öffnen Sie den ausgegebenen Kopplungslink auf Ihrem Smartphone oder Computer.

Dabei wird die [Fernsteuerung](remote-control.md#headless-server) verwendet: kein Passwort, kein offener Port. `codenomad-rs --help` zeigt alle Optionen. Liegt `codenomad-rs` nicht in Ihrem `PATH`, starten Sie es mit dem vollständigen Pfad.

### Einen Browser auf demselben Rechner verwenden {#local-browser}

```sh
codenomad-rs serve --generate-token
```

[Legen Sie dann ein Passwort fest](security.md#bootstrap), und zwar mit dem ausgegebenen Token. Bei späteren Starts lassen Sie `--generate-token` weg oder setzen Sie jedes Mal `CODENOMAD_SERVER_PASSWORD`.

### Ihr eigenes Netzwerk verwenden {#local-network}

Ohne `--remote-control` braucht der Server ein Passwort: [Speichern Sie eines](security.md#bootstrap) oder setzen Sie `CODENOMAD_SERVER_PASSWORD`. Dann, mit der IP-Adresse Ihres Servers:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

Danach [koppeln Sie ein Gerät](remote-access.md#headless-local-network).

### Dauerhaft laufen lassen {#keep-running}

Das Schließen eines Browsers lässt den Server laufen. Das Schließen seines Terminals oder Ctrl+C stoppt ihn und damit auch die Fernsteuerung. Um ihn unbeaufsichtigt laufen zu lassen, verwenden Sie den Dienstmanager Ihres Systems und halten Sie Passwörter aus Logs und öffentlichen Dienstdateien heraus.

Unterhaltungen laufen in OpenCode weiter, während CodeNomad gestoppt ist, aber die Funktionen von CodeNomad selbst ruhen, bis es wieder läuft. Zu geplanter Arbeit siehe [Missionen](missions.md).

## Den Host vorbereiten {#prerequisites}

- OpenCode 2.6.7 oder neuer. Siehe [OpenCode einrichten](opencode.md).
- Git im `PATH` des Servers. Unter Windows reicht Git innerhalb von WSL nicht aus.
- Der Ordner `public/` neben dem Programm. Das heruntergeladene Archiv enthält ihn; wenn Sie [aus dem Quellcode bauen](support.md#build-from-source), legen Sie ihn dorthin.

Node.js wird nicht benötigt. Ohne Git können Sie Unterhaltungen nur in dem geöffneten Ordner verwenden, und Aktionen mit Git und Worktrees schlagen fehl. Starten Sie den Server nach einer Änderung von `PATH` neu.

`--workspace-root` begrenzt, welche Ordner Sie öffnen können, nicht, was [Agenten tun können](security.md#host-boundary).

## Adressen und Ports {#addresses}

Beim Start gibt der Server seine Local Connection URL und, falls vorhanden, seine Remote Connection URL aus. Verwenden Sie sie wie ausgegeben: Eine Adresse mit `127.0.0.1` oder `localhost` funktioniert nur auf dem Server selbst.

HTTPS verwendet Port 9898 und HTTP, wenn Sie es aktivieren, Port 9899. Ist der Port belegt, wird ein freier verwendet. Ein selbst gewählter Port muss frei sein; `0` wählt einen freien.

Um den Server für andere Geräte zu öffnen, siehe [Direkter Remote-Zugriff](remote-access.md).

## Wartung und Updates {#maintenance}

Auf einem aus dem Archiv installierten Server:

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` sieht nur nach und funktioniert, während der Server läuft. Stoppen Sie den Server vor dem Upgrade und starten Sie ihn danach wieder. Das Upgrade prüft die Signatur des Downloads und ersetzt das Programm und seinen Ordner `public/`.

Um die Dateien selbst zu ersetzen, siehe [Updates](updates.md). OpenCode läuft in seiner aktuellen Version weiter.

### Details und Grenzen {#upgrade-details}

- Ergänzen Sie `stable`, `preview` oder `alpha`, um den Kanal zu wählen. Ohne Angabe gilt `CODENOMAD_UPDATE_FEED`, dann der Kanal Ihrer installierten Version. `--upgrade` bewirkt dasselbe wie `upgrade`.
- Ein aus dem Quellcode gebauter Server oder eine unsignierte Vorschau kann sich nicht selbst aktualisieren. Ein Server, der zur Desktop-App gehört, wird mit der App aktualisiert.
- Eine [signierte Dienstinstallation](../../../packages/server-rs/install/README.md) hält Releases nebeneinander: Folgen Sie ihrem Verfahren und aktualisieren oder ersetzen Sie niemals das aktive oder das Rollback-Release an Ort und Stelle.
- Um zwei Server getrennt zu halten, geben Sie jedem `--config` einen eigenen Ordner. Dateien im selben Ordner teilen Status, Passwort und gekoppelte Geräte. Die Daten von OpenCode werden in jedem Fall geteilt.

## Öffentliche CLI-Referenz {#cli-reference}

Zur Desktop-App siehe [Startargumente der Desktop-App](desktop.md#desktop-cli).

Ein Flag hat Vorrang vor seiner Umgebungsvariable. Schreiben Sie Werte als `--flag <value>` oder `--flag=<value>`; Schalter nehmen keinen Wert.

| Flag oder Befehl | Umgebung | Standard und Wirkung |
| --- | --- | --- |
| `-h, --help` | | Hilfe ausgeben. |
| `-v, --version` | | Version ausgeben. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`. Eine IP-Adresse oder `localhost`. HTTP bleibt auf `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`. HTTPS oder HTTP muss aktiviert sein. |
| `--http <enabled>` | `CLI_HTTP` | `false`, oder `true` mit `--http-port`. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`; `0` wählt einen freien Port. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`; aktiviert HTTP, sofern nicht `--http=false`; `0` wählt einen freien Port. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Ihr privater PEM-Schlüssel; erfordert `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Ihr PEM-Zertifikat; erfordert `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Optionale PEM-Kette. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Zusätzliche Namen oder IPs für das erzeugte Zertifikat, durch Kommas getrennt. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Aktueller Ordner. Stammverzeichnis zum Öffnen von Projekten. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`. Die gesamte Festplatte durchsehen. |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`. Ein Ordner oder eine YAML-Datei. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (Standard), `warn` oder `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | `logs/server.log` im Konfigurationsordner; `stdout` schreibt keine Datei. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`. Ein gespeichertes Passwort behält seinen eigenen Benutzernamen. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Passwort nur für diesen Lauf; hat Vorrang vor dem gespeicherten. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`. Andere Zeichen als Buchstaben, Ziffern, `_` und `-` werden zu `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`. Ein Anmeldetoken ausgeben, einmal 60 Sekunden lang gültig. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`. Fernsteuerung starten, ohne ein Passwort zu verlangen. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`. Entfernt das Passwort: Lesen Sie zuerst [das Risiko](security.md#transport). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` neben dem Programm (`Contents/Resources/public` in einer macOS-`.app`). |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Für die Entwicklung: die Oberfläche über lokales HTTP weiterleiten (`--https=false --http=true`). |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Akzeptiert, ohne Wirkung. |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | Siehe [Updates](#maintenance). |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Gibt einen einmaligen Kopplungslink für den laufenden Server aus: über die Fernsteuerung oder direkt mit `--address` oder bei abgeschaltetem Tunnel. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Eine Tunnel-Einladung ausgeben, 7 Tage gültig (1 bis 30). |
| `pair --invites` | `CLI_CONFIG` | Einladungen auflisten. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Eine Einladung widerrufen und mit `--with-devices` auch ihr Gerät. |

`--launch` (`CLI_LAUNCH`) wird nicht unterstützt und bricht mit einem Fehler ab.

`CLI_HTTPS` und `CLI_HTTP` sind mit `1`, `true`, `yes`, `y` oder `on` eingeschaltet. `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` und `CODENOMAD_SKIP_AUTH` sind mit `1`, `true`, `yes` oder `on` eingeschaltet und mit `0`, `false`, `no`, `off`, leer oder nicht gesetzt ausgeschaltet. Groß-/Kleinschreibung und umgebende Leerzeichen werden ignoriert. Jeder andere Wert schaltet `CLI_HTTPS` oder `CLI_HTTP` aus; bei den sechs übrigen verhindert er den Start des Servers.

### Zusätzliche Umgebung für die Bereitstellung {#deployment-environment}

| Variable | Wirkung |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | Auf Releases geprüftes Repository. Standard: `NeuralNomadsAI/CodeNomad`. |
| `CODENOMAD_REMOTE_CONTROL_API` | `http`- oder `https`-Ursprung eines selbst gehosteten Relays. |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [schaltet die Fernsteuerung aus](remote-control.md#administrator-policy). Nicht gesetzt oder leer: keine Wirkung. Andere Werte verhindern den Start. |
| `CODENOMAD_LOCKED_HOST` | [Legt die Lauschadresse fest](remote-access.md#administrator-policy). Ein Wert nur aus Leerzeichen verhindert den Start. Mit einer anderen Adresse als `127.0.0.1` ist kein Start nur mit HTTP möglich. |
| `CODENOMAD_ALLOWED_ORIGINS` | [Zusätzlich akzeptierte Adressen](remote-access.md#upgrading). Ungültige Einträge verhindern den Start. |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Ablauf der Anmeldung in Sekunden. Standard: `86400` ohne Nutzung, `604800` insgesamt. |
| `NODE_EXTRA_CA_CERTS` | Zusätzliche PEM-Zertifizierungsstelle für SideCar-HTTPS, auch an einen von CodeNomad gestarteten OpenCode-Dienst weitergegeben. |

## Konfiguration und Speicherorte {#storage}

Schützen Sie den gesamten Konfigurationsordner mit den Berechtigungen Ihres Systems. Diese Pfade liegen im Home-Ordner des Benutzers, der den Server ausführt; `--config` verschiebt sie.

| Daten | Wo |
| --- | --- |
| Einstellungen | `~/.config/codenomad/config.yaml` |
| Status | `~/.config/codenomad/state.yaml` |
| Laufende Instanzen | `~/.config/codenomad/instances/` |
| Passwort (als Hash gespeichert) | `auth.json`, neben der Konfigurationsdatei |
| Zertifikate und private Schlüssel | `tls/` |
| Fernsteuerung und gekoppelte Geräte | `remote-control-devices.json` |
| Temporäre Projekte | `temporary-workspaces.json` und `temporary-workspaces/` |
| Panel-Erweiterungen und Berechtigungsprotokolle | `panel-extensions.json` und `permission-receipts/` |
| Unterhaltungen und Anbieterverbindungen | Eigener Speicher von OpenCode, nicht der Ordner von CodeNomad |
| Wiederherstellungsdaten der Desktop-App | `%LOCALAPPDATA%\CodeNomad\rune` unter Windows, `~/Library/Application Support/CodeNomad/rune` unter macOS, `~/.local/share/CodeNomad/rune` unter Linux. Siehe [Desktop](desktop.md). |

Umgebungsvariablen für die Befehle der Agenten werden unter [OpenCode einrichten](opencode.md#session-environment) festgelegt.

## Ereignisse und Wiederverbindungen {#events}

Prüfen Sie nach einem Verbindungsabbruch, ob ein Senden, Löschen oder Antworten ausgeführt wurde, bevor Sie es wiederholen. Entwürfe und offene Anfragen bleiben erhalten. Siehe [Berechtigungen](permissions.md) und [Fehlerbehebung](troubleshooting.md).
