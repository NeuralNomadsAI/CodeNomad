# Fehlerbehebung

Finden Sie die Meldung oder das Symptom und folgen Sie dann den Schritten.

## Ein Ordner lässt sich nicht öffnen {#opencode-runtime}

### Öffnen fehlgeschlagen · Ordner oder Sitzung prüfen {#opening-failed}

1. Prüfen Sie, ob der Ordner auf dem Computer, auf dem CodeNomad läuft, noch vorhanden ist.
2. Prüfen Sie, ob OpenCode installiert ist: Wählen Sie unter **Einstellungen → OpenCode** **OpenCode installieren und starten**, falls angeboten.

Ist OpenCode nicht installiert, weist das Öffnen eines Projekts darauf hin und bietet **OpenCode-Einstellungen öffnen** an. Wählen Sie dort **OpenCode installieren und starten**, danach öffnet sich das Projekt von selbst.

### OpenCode-Update erforderlich · installiert {version}, mindestens {minimum} {#opencode-update-required}

Wählen Sie **OpenCode-Einstellungen öffnen**, aktualisieren Sie OpenCode und wählen Sie dann **Erneut versuchen**. Siehe [OpenCode einrichten](opencode.md).

### OpenCode antwortet noch immer nicht {#opencode-service}

1. Wählen Sie unter **Einstellungen → OpenCode** **Status und Updates prüfen**.
2. Wählen Sie **Verbinden und fortfahren** oder **Gemeinsamen Dienst neu starten**, je nachdem, was angeboten wird.

Ein [Neustart unterbricht die Arbeit in jeder verbundenen App](opencode.md#maintenance).

Unter Windows kann CodeNomad kein in WSL installiertes OpenCode ausführen: [Führen Sie CodeNomad innerhalb von WSL aus](opencode.md#execution-host) oder installieren Sie OpenCode unter Windows.

## Git fehlt {#git-and-workspaces}

**Git ist für CodeNomad nicht verfügbar.** [Installieren Sie Git](install.md#requirements) auf dem Computer, auf dem Ihre Ordner liegen, wählen Sie dann **Datei → Vollständig beenden** und öffnen Sie CodeNomad erneut. Ein nur in WSL installiertes Git zählt unter Windows nicht.

**Dieser Ordner ist kein Git-Repository.** Wählen Sie [**Git initialisieren**](files.md#initialize-git), wenn Sie Worktrees, Änderungen und Commits möchten. Unterhaltungen funktionieren auch ohne.

Lässt sich ein Worktree nicht öffnen, öffnen Sie seinen Ordner direkt. Löschen Sie ihn nicht erzwungen, um das Problem zu beheben: Sie würden seine nicht committeten Dateien verlieren.

## Anmeldung und Verbindung {#login-and-tls}

| Was Sie sehen | Was zu tun ist |
| --- | --- |
| **Verbindung fehlgeschlagen · Adresse und Passwort prüfen** | Prüfen Sie Adresse und Passwort des Servers und ob der Server läuft. |
| **Keine Verbindung zum Server auf diesem Computer · Wählen Sie Datei → Vollständig beenden und öffnen Sie CodeNomad erneut** | Folgen Sie der Meldung. Der nächste Start kann bis zu einer Minute dauern. Erscheint sie wieder, starten Sie den Computer neu. |
| **Erneut bei CodeNomad anmelden** | Geben Sie Benutzername und Passwort ein und wählen Sie **Anmelden**. Lassen Sie die Seite offen, um Ihre Entwürfe zu behalten. |
| **Dieses Gerät erneut koppeln** | Siehe [Kopplung](#pairing). |
| **Instanz getrennt** | Wählen Sie **Tab schließen**, prüfen Sie den Server und öffnen Sie dann den Ordner erneut. |
| Fehler zu Zertifikatsname oder Vertrauen | Prüfen Sie die Adresse gegen das Zertifikat und vertrauen Sie seinem Aussteller. Wurde der Schlüssel des von CodeNomad erzeugten Zertifikats ersetzt, koppeln Sie erneut. Siehe [Zertifikate](remote-access.md#generated-certificates). |
| Verbindung abgelehnt | Prüfen Sie Adresse, Port, HTTP- oder HTTPS-Einstellung und Firewall. |

## Kopplung der Fernsteuerung {#pairing}

1. [Erstellen Sie auf dem Computer, auf dem CodeNomad läuft, einen neuen Link](remote-control.md#start-and-pair).
2. Öffnen Sie ihn oder scannen Sie seinen QR-Code auf dem anderen Gerät, bevor er abläuft. Jeder Link gilt einmal.
3. Wählen Sie **Verbindung prüfen**.

Ein Gerät, das widerrufen oder zu lange nicht genutzt wurde, muss [erneut gekoppelt](remote-control.md#re-pair) werden.

## Die App startet nicht {#desktop-launch}

### macOS-Quarantäne {#macos-quarantine}

macOS kann einen heruntergeladenen Build beim ersten Mal blockieren. Prüfen Sie, ob er aus dem offiziellen Release stammt, bevor Sie ihn zulassen.

Erscheint die Meldung **Nicht geöffnet**, öffnen Sie **Systemeinstellungen → Datenschutz & Sicherheit**, wählen Sie bei CodeNomad **Dennoch öffnen** und bestätigen Sie. Oder entfernen Sie das Quarantäne-Kennzeichen:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

Das repariert keinen beschädigten Download und macht eine unbekannte Datei nicht sicher.

### Linux-Grafik und FUSE {#linux-graphics}

Ohne FUSE starten Sie das AppImage so (auf ARM-Computern `arm64` verwenden):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Öffnet sich das Fenster nicht oder bleibt es leer, prüfen Sie Ihre Grafiktreiber (unter Debian oder Ubuntu `libvulkan1` und `mesa-vulkan-drivers`) oder versuchen Sie, ohne Grafikkarte zu zeichnen:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Starten Sie das AppImage aus einem Terminal, um Fehler zu lesen. Prüfen Sie, ob die Datei zu Ihrem Prozessor passt. Siehe [Unter Linux installieren](install.md#linux-install).

## CodeNomad wurde im Browser unerwartet beendet {#web-crash}

**CodeNomad wurde unerwartet beendet** bedeutet, dass die Weboberfläche abgestürzt ist. Wählen Sie **Neu laden**: Laufende Arbeit geht auf dem Server weiter. Wenn es erneut passiert, melden Sie es mit dem Fehler unter der Meldung. Siehe [Protokolle und Diagnose](#diagnostics).

## Ein Plugin, eine Erweiterung oder die Zeitleiste fehlt {#providers-and-addons}

| Was Sie sehen | Was zu tun ist |
| --- | --- |
| Ein hinzugefügtes Plugin ist fehlgeschlagen oder zeigt **Nicht bestätigt** | Prüfen Sie Name, Version und den Zugriff auf die Registry vom Computer, auf dem OpenCode läuft, und suchen Sie dann im Log nach der Referenz aus seinem Tooltip. **Nicht bestätigt** erscheint auch bei einem deaktivierten Plugin. |
| Eine installierte Erweiterung fehlt | Schalten Sie sie in der [Panel-Anpassung](extensions.md) ein. |
| **Vollständige Zeitleiste nicht verfügbar** | Wählen Sie **Erneut versuchen**. |

Siehe auch [Anbieter](providers.md) und [Integrationen](integrations.md).

## Der Verlauf lässt sich nicht lesen {#history-and-requests}

- **Verlauf nicht lesbar: CodeNomad muss auf demselben System wie OpenCode laufen.** Betreiben Sie CodeNomad auf demselben System, zum Beispiel innerhalb von WSL.
- **Verlauf nicht lesbar: Aktualisieren Sie CodeNomad für diese OpenCode-Version.** [Aktualisieren Sie CodeNomad](updates.md).

Bis dahin werden nur die neuesten Nachrichten angezeigt.

Wurde eine Bereinigung abgebrochen oder nur teilweise ausgeführt, lesen Sie ihren Fortschritt, bevor Sie eine neue starten: Das Abbrechen macht bereits Gesendetes nicht rückgängig. Bearbeiten Sie niemals die Datenbank von OpenCode. Siehe [Verlauf](history.md).

## Logs und sichere Diagnosen {#diagnostics}

- **Einstellungen → OpenCode → OpenCode-Protokolle anzeigen** zeigt das Ende des Logs. **OpenCode Log-Level** zeichnet mehr Details auf.
- **Einstellungen → Info → Diagnose** bietet **Fehler melden**, **In Zwischenablage kopieren** und **.txt herunterladen**.

Entfernen Sie Passwörter, Kopplungslinks, Netzwerkadressen, private Pfade und Unterhaltungstext, bevor Sie Logs oder einen Bericht weitergeben. Siehe [Fehler melden](support.md#report-a-bug).
