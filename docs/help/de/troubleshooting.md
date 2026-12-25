# Fehlerbehebung

## Desktop-Startprobleme {#desktop-launch}

### macOS-Quarantäne {#macos-quarantine}

macOS kann den ersten Start eines Downloads unter Quarantäne blockieren, etwa ohne Apple-Notarisierung. Vergleichen Sie das Archiv mit der offiziellen Veröffentlichung, bevor Sie es freigeben.

1. Prüfen Sie Download-Herkunft und installierten App-Pfad.
2. Ist die App unter `/Applications/CodeNomad.app` installiert, entfernen Sie ihr Quarantäneattribut:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

3. Starten Sie erneut. Bei der Meldung **Not Opened** können Sie nach dem blockierten Start stattdessen in **System Settings → Privacy & Security** für CodeNomad **Open Anyway** wählen und mit Ihrem Administratorpasswort bestätigen.

Dies ändert das macOS-Quarantäneattribut dieser Anwendung. Es repariert keinen beschädigten Download und macht keine unbekannte Programmdatei vertrauenswürdig.

### Linux-Grafik und FUSE {#linux-graphics}

Kann das AppImage wegen fehlendem FUSE nicht eingebunden werden, verwenden Sie den Entpacken-und-Ausführen-Modus (ersetzen Sie `x64` auf ARM64-Hosts durch `arm64`); siehe [Linux-Installation](install.md#linux-install):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Wenn sich das Linux-Fenster nicht öffnet oder leer bleibt, prüfen Sie die Grafiktreiber. Installieren Sie unter Debian oder Ubuntu den Vulkan-Loader und passende Mesa-Treiber (`libvulkan1`, `mesa-vulkan-drivers`). Starten Sie CodeNomad zur Diagnose mit bevorzugtem CPU-Start:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Geeignete undurchsichtige Fenster bleiben beim CPU-Renderer, bis ein Bild eine GPU-Funktion benötigt. Transparente Fenster können die GPU weiterhin verwenden. Startet der lokale `codenomad-rs` nicht, öffnen Sie das AppImage im Terminal, lesen Sie die Startfehler und prüfen Sie Architektur und glibc-Version.

## Git und Arbeitsbereichsverfügbarkeit {#git-and-workspaces}

1. Prüfen Sie Git im `PATH` des Backend-Kontos, nicht nur in der Agenten-Shell.
2. Installieren Sie fehlendes Git für diesen Host/dieses Konto und starten Sie das CodeNomad-Backend neu, damit es die aktualisierte Umgebung erbt.
3. Öffnen/aktualisieren Sie den Arbeitsbereich erneut und prüfen Sie den Repository-Status.

Verzeichnisgebundene Unterhaltungen bleiben ohne Git verfügbar, Worktree-/Git-Steuerungen nicht. Unter Windows genügt nur in WSL installiertes Git nicht für das Windows-Backend. Ein bekannter Ordner ohne Repository kann **Git initialisieren** anbieten; eine fehlende Git-Programmdatei ist ein anderer Zustand und muss zuerst behoben werden. Siehe [Anforderungen](install.md#requirements) und [Dateien](files.md).

Lässt sich ein zugehöriger Worktree oder Unterhaltungsort nicht überprüfen, öffnen Sie ausdrücklich dessen physischen Ordner, statt beliebige Pfade zu versuchen oder nativen Speicher zu bearbeiten. Erzwungenes Worktree-Entfernen kann nicht committete Dateien zerstören; verwenden Sie es nicht zur Verbindungsreparatur.

## OpenCode-Laufzeit und WSL {#opencode-runtime}

Nutzen Sie für Umgebungsvariablen **Erweitert → Umgebungsvariablen**.

1. Öffnen Sie **Einstellungen → OpenCode**. Prüfen Sie unter **OpenCode-Version** die installierte Version und den Dienststatus, dann unter **OpenCode-Binärdatei** die ausgewählte Programmdatei.
2. Verwenden Sie die unterstützte Installation/Aktualisierung, falls die erforderliche Laufzeit fehlt. Aktuelles Minimum: **2.6.7**.
3. Weicht die installierte CLI vom laufenden Dienst ab, entscheiden Sie ausdrücklich über einen Neustart des gemeinsamen Dienstes.

Ist OpenCode nicht installiert, weist das Öffnen eines Projekts darauf hin und bietet **OpenCode-Einstellungen öffnen** an. Wählen Sie dort **OpenCode installieren und starten**, danach öffnet sich das Projekt von selbst.

Ist OpenCode älter als das Minimum, zeigt das Öffnen eines Projekts beide Versionen und bietet **OpenCode-Einstellungen öffnen** an. Nach dem Update bietet dieselbe Meldung **Gemeinsamen Dienst neu starten** an, danach öffnet sich das Projekt von selbst.

**OpenCode-Dienst neu starten** unter **Fehlerbehebung** startet sofort neu. Der Neustart unterbricht laufende Arbeit in allen verbundenen Clients und erhält den Sitzungsverlauf. **OpenCode-Konfiguration neu laden** wird ebenfalls sofort ausgeführt; der Prozess läuft weiter, geladene Locations werden neu aufgebaut, offene Fragen und Berechtigungsanfragen abgebrochen. Planen Sie eine Arbeitsunterbrechung ein, bevor Sie eine der Aktionen auslösen.

Prüfen Sie für WSL-Programmdateien vorgesehene Distribution und Windows-Localhost-Weiterleitung. Dienstlebenszyklus läuft in Linux; CodeNomad muss dessen Loopback-Endpunkt weiterhin von Windows erreichen. Bearbeiten Sie niemals Dienstregistrierung/Datenbank und senden Sie aus Windows keine Signale an geratene Linux-Prozess-IDs.

## Anmeldung, TLS und direkte Verbindung {#login-and-tls}

| Symptom | Sichere Prüfung und Wiederherstellung |
| --- | --- |
| **Erneut bei CodeNomad anmelden** | Geben Sie unter Loopback-HTTP die Anmeldedaten ein und wählen Sie **Anmelden**. [Koppeln Sie erneut](remote-control.md#re-pair), wenn die Verbindung gekoppelt war. Die offene Seite behält Entwürfe. |
| Server nicht erreichbar | Backend-Lauf prüfen und ausgegebene Adresse/tatsächlichen Port verwenden. |
| Zertifikatsnamen-/Vertrauensfehler | Prüfen Sie im Browser IP oder Hostnamen gegen die SANs des Zertifikats und vertrauen Sie der ausstellenden CA. Ändert sich in CodeNomad ein angeheftetes generiertes Zertifikat, koppeln Sie erneut mit einem neuen Link. Siehe [Generierte lokale CA](remote-access.md#generated-certificates). |
| Direktverbindung verweigert | Effektive HTTP-/HTTPS-Bindung, Firewall und Routing prüfen. |

Laufzeitpasswörter müssen bei jedem Backend-Start angegeben werden; über Einstellungen gespeicherte Passwörter bleiben erhalten. Siehe [Sicherheit](security.md), [TLS-/Bindungsregeln](remote-access.md) und [Server-Referenz](server.md).

## Fernsteuerungskopplung {#pairing}

1. Erstellen Sie auf dem Host einen neuen Link für die ursprüngliche Verbindung ([Fernsteuerung](remote-control.md#start-and-pair) oder [direktes HTTPS](remote-control.md#direct-https)). Scannen Sie den QR-Code oder öffnen Sie den Link vor Ablauf auf dem vorgesehenen Gerät.
2. Zeigt der Client **Dieses Gerät erneut koppeln**, koppeln Sie vom Host aus und wählen dann **Verbindung prüfen** im Client.

Widerrufene oder wegen Inaktivität abgelaufene Gerätezugangsdaten benötigen erneute Kopplung. Beim Schließen der Desktop-Fenster laufen Server und Fernsteuerung weiter; **Datei → Vollständig beenden** stoppt beide, und ein aktivierter Dienst setzt beim nächsten App-Start fort. Nur auf dem Host verfügbare Oberflächen und Widerruf erläutert [Fernsteuerung](remote-control.md).

## Anbieter-, Plugin- und Erweiterungszustand {#providers-and-addons}

- Hinzugefügtes Plugin fehlgeschlagen oder **Nicht bestätigt** — Prüfen Sie Paketname, Version und Registry-Zugriff des OpenCode-Hosts. Suchen Sie im OpenCode-Protokoll nach der Fehlerreferenz aus dem Plugin-Tooltip. **Nicht bestätigt** erscheint auch für ein deaktiviertes Plugin.
- Installierte Erweiterung fehlt — Aktivieren Sie sie in der Panel-Anpassung.
- **Vollständige Zeitleiste nicht verfügbar** — Wählen Sie **Erneut versuchen**.

Siehe [Anbieter](providers.md), [Integrationen](integrations.md) und [Erweiterungen](extensions.md).

## Verlauf, offene Anfragen und Bereinigung {#history-and-requests}

Vollverlaufssuche ist nicht auf aktuell geladene Verlaufszeilen begrenzt. Ein Anzeigefilter verbirgt Inhalte ohne Löschung; [Verlauf](history.md) unterscheidet Suche, Komprimierung, technische Bereinigung und Löschung.

Lesen Sie bei abgebrochener/teilweiser Bereinigung Fortschritt/Belege vor weiterer Löschung. Abbrechen macht bereits versandte Stapel nicht rückgängig. Reparieren Sie Verlauf nicht durch Bearbeitung der nativen Datenbank.

- **Verlauf nicht lesbar: CodeNomad muss auf demselben System wie OpenCode laufen.** OpenCode läuft in WSL oder auf einem anderen Computer: Starten Sie CodeNomad in demselben System.
- **Verlauf nicht lesbar: Aktualisieren Sie CodeNomad für diese OpenCode-Version.** Dieses OpenCode speichert Unterhaltungen in einer Form, die Ihr CodeNomad nicht liest: Aktualisieren Sie CodeNomad.

In beiden Fällen werden nur die neuesten Nachrichten angezeigt.

## Logs und sichere Diagnosen {#diagnostics}

1. Öffnen Sie **Einstellungen → OpenCode → OpenCode-Protokolle anzeigen**. Das Fenster zeigt bis zu 128 KiB am Ende des globalen Logs des gewählten Ausführungshosts. Wählen Sie **Aktualisieren**, um es neu zu laden.
2. Für mehr Details öffnen Sie **OpenCode Log-Level** unter **Einstellungen → OpenCode**. Zur Serverprotokollierung siehe [CLI-Referenz](server.md#cli-reference).
3. Öffnen Sie **Einstellungen → Info → Diagnose** und verwenden Sie **Fehler melden**, **In Zwischenablage kopieren** oder **.txt herunterladen**.

Ausführliche Logs können Pfade, Ausgaben und Anwendungsdaten offenlegen. Schwärzen Sie Zugangsdaten, Kopplungslinks, Netzwerkadressen, private Pfade und Unterhaltungsinhalte vor Teilen von Logs/Aufnahmen. Der vollständige Diagnosebericht enthält Pfade/Adressen; das vorausgefüllte Fehlerformular schließt sie bewusst aus. Siehe [Fehler melden](support.md#report-a-bug).
