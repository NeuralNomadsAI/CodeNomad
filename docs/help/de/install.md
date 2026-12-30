# CodeNomad installieren

Installieren Sie die App, prüfen Sie, ob OpenCode bereit ist, und öffnen Sie Ihren ersten Ordner. Die Datei für Ihr System finden Sie unter [Download](download.md).

**Sie möchten nur den Server und seine Weboberfläche?** Gehen Sie direkt zu [Eigenständiger Server](server.md).

## Die App installieren {#desktop-downloads}

| Ihr System | Was zu tun ist |
| --- | --- |
| Windows | Führen Sie das Installationsprogramm aus. |
| macOS | Entpacken Sie das Archiv und öffnen Sie `CodeNomad.app`. Blockiert macOS die App, siehe [Probleme beim Start der Desktop-App](troubleshooting.md#desktop-launch). |
| Linux | [Machen Sie das AppImage ausführbar](#linux-install) und starten Sie es. |
| Android | [Installieren Sie die APK](mobile.md#android-app) und koppeln Sie sie dann mit einem Computer, auf dem CodeNomad läuft. |
| iPhone, iPad | Sie brauchen iOS 16 oder neuer. [Installieren Sie die App per Sideload](mobile.md#ios-app) und koppeln Sie sie auf dieselbe Weise. |

Unter Windows, macOS und Linux enthält die App ihren CodeNomad-Server und braucht weder Node.js noch npm. OpenCode und Git werden getrennt installiert. [Webvorschauen und Browser-Aktionen der Agenten](browser-sidecars.md#signins-automation) unterscheiden sich von System zu System.

## Unter Linux installieren {#linux-install}

Führen Sie im Download-Ordner Folgendes aus und setzen Sie dabei Ihren Prozessor (`x64` oder `arm64`) und die Version ein:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

Ohne FUSE starten Sie es so:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Bei Anzeige- oder FUSE-Fehlern siehe [Linux-Grafik und FUSE](troubleshooting.md#linux-graphics).

## Erster Start {#first-launch}

1. **OpenCode prüfen.** Öffnen Sie **Einstellungen → OpenCode**. Fehlt OpenCode, wählen Sie **OpenCode installieren und starten**. Ist Ihres älter als 2.6.7, verwenden Sie die dort angebotene Aktualisierung oder Ersetzung.
2. **Git installieren**, falls Sie es nicht haben (siehe [was Sie brauchen](#requirements)).
3. **Einen Modellanbieter verbinden** unter **Einstellungen → Anbieter**: siehe [einen Anbieter verbinden](providers.md#connect).
4. **Einen Ordner öffnen.** Wählen Sie im leeren Tab unter **Durchsuchen** **Dieser Computer**, dann den Ordner Ihres Projekts und **Öffnen**.

Wählen Sie dann **Neue Sitzung**, um eine [Unterhaltung](conversations.md) zu beginnen.

Lässt sich ein Ordner nicht öffnen, weil OpenCode zu alt ist, wählen Sie **OpenCode-Einstellungen öffnen**, aktualisieren Sie und wählen Sie dann **Erneut versuchen**. Um eine bestimmte Installation zu wählen oder den OpenCode-Dienst neu zu starten, siehe [OpenCode einrichten](opencode.md).

## Was Sie brauchen {#requirements}

- **OpenCode 2.6.7 oder neuer** auf dem Computer, auf dem Ihre Ordner liegen. Neuere [Versionen](opencode.md#versions) funktionieren auch.
- **Git** auf demselben Computer und in dessen `PATH`, für Worktrees, Änderungen und Commits. CodeNomad enthält es nicht. Ohne Git können Sie trotzdem [mit Agenten sprechen](projects.md#initialize-git).

Um Git unter Windows zu installieren, verwenden Sie [Git for Windows](https://gitforwindows.org/) und erlauben Sie, dass Git auch von der Befehlszeile und von anderer Software aus genutzt werden kann. Eine nur innerhalb von WSL installierte Kopie zählt nicht. Unter macOS und Linux folgen Sie der [Anleitung von Git](https://git-scm.com/downloads).

Wählen Sie unter Windows nach der Installation von Git oder nach einer Änderung von `PATH` **Einstellungen → Info → Fehlerbehebung → Server neu starten**. Unter macOS und Linux braucht ein Git in einem Ordner, der bereits in `PATH` steht, keinen Neustart; nach einer Änderung von `PATH` wählen Sie dort **Server stoppen**, melden sich vom Computer ab, wieder an und öffnen CodeNomad.

Um CodeNomad selbst zu kompilieren, siehe [Aus dem Quellcode bauen](support.md#build-from-source).

## Stattdessen einen Browser verwenden {#browser-install}

Auf einem Server ohne Desktop-App betreiben Sie den [eigenständigen Server](server.md), mit OpenCode und Git auf demselben Rechner. Um einen Computer mit CodeNomad von einem anderen Gerät aus zu erreichen, verwenden Sie die [Fernsteuerung](remote-control.md) oder den [Direktzugriff](remote-access.md).

## Umstieg von CodeNomad 1.x {#upgrade-v1}

CodeNomad 2 übernimmt Ihre Desktop-Tabs und Einstellungen, ohne Ihre Daten zu löschen. Unter Windows schließt das Installationsprogramm ein laufendes 1.x und ersetzt es samt seiner Verknüpfungen: Speichern Sie zuerst Ihre Arbeit. Einen portablen 1.x-Ordner löschen Sie selbst, sobald CodeNomad 2 funktioniert.

Kommen Sie von 2.0.x, lesen Sie [Von CodeNomad 2.0.x aktualisieren](updates.md#from-2-0).
