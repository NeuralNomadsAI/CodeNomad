# Desktop-Fenster und -Daten

Wie Sie mit mehreren Fenstern arbeiten, ein Fenster schließen oder die App beenden und verwalten, was die Desktop-App speichert.

## Fenster, Tabs und der gemeinsame Dienst {#windows-tabs}

Wählen Sie **Fenster → Neues Fenster** oder drücken Sie Ctrl+Shift+N unter Windows, Ctrl+Alt+N unter Linux oder Cmd+Option+N unter macOS. Um stattdessen zum offenen Fenster zurückzukehren, wenn Sie CodeNomad erneut starten, aktivieren Sie **Einstellungen → Erweitert → Vorhandenes Fenster beim zweiten Start fokussieren**.

Jedes Fenster behält seine eigenen Tabs und sein Layout. Unterhaltungen sind gemeinsam: Jedes Fenster und auch OpenCode in Ihrem Terminal können sie sehen.

### Schließen oder beenden {#close-quit}

| Was Sie schließen | Was weiterläuft |
| --- | --- |
| [Einen Projekt-Tab](projects.md#close-stop) | Seine Unterhaltungen. Zeigt ein anderes Fenster dieselbe Projektverbindung, wird auch dessen Tab geschlossen. |
| Ein Fenster oder **CodeNomad beenden** | Der CodeNomad-Server mit Unterhaltungen, Missionen und verbundenen Smartphones. |
| **Einstellungen → Info → Fehlerbehebung → Server stoppen** | Nur OpenCode. Missionen und der Zugriff vom Smartphone warten, bis Sie CodeNomad wieder öffnen oder bis zu Ihrer nächsten Anmeldung mit aktiviertem [**Beim Systemstart starten**](opencode.md#login-start). |

Agenten mit den Desktop-Werkzeugen von CodeNomad können dessen Fenster lesen und bedienen, auch die **Einstellungen**.

## Startargumente der Desktop-App {#desktop-cli}

| Argument | Wirkung |
| --- | --- |
| `--new-window` | Öffnet ein weiteres Fenster, auch wenn **Vorhandenes Fenster beim zweiten Start fokussieren** aktiviert ist. |
| `--uninstall` (Windows) | Entfernt eine Installation pro Benutzer. Mit `--quiet` geschieht das ohne Rückfragen. |

In PowerShell:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

Lassen Sie im Feld **Ziel** einer Windows-Verknüpfung das `&` weg. Unter Linux hängen Sie das Argument an den AppImage-Namen an.

Um Projekte von anderen Computern zu öffnen, siehe [gespeicherte Server](remote-access.md#saved-servers).

## Einstellungen und Wiederherstellung beim Start {#preferences-startup}

**Einstellungen → Allgemein → Vorherigen Zustand wiederherstellen** bringt Ihre Tabs, geöffneten Unterhaltungen, nicht gesendeten Nachrichten, Scrollpositionen, Seitenleisten, Fensterposition und den Zoom zurück. Unterhaltungen bleiben erhalten, ob die Option ein oder aus ist.

Das Ausschalten löscht die gespeicherten Fenster, Tabs und nicht gesendeten Entwürfe sofort und ohne Rückfrage, und das erneute Einschalten bringt sie nicht zurück. Sichern Sie zuvor wichtige Entwürfe aus jedem Fenster.

**Gespeicherten Startzustand löschen** löscht ohne Rückfrage die gespeicherten Fenster, Tabs, Positionen und den Verlauf geschlossener [Webvorschauen](browser-sidecars.md#session-browser). Sichern Sie zuvor wichtige nicht gesendete Entwürfe aus jedem Fenster. Die Einstellungen von CodeNomad bleiben erhalten.

Das Fenster **Einstellungen** zeigt die Projekteinstellungen des Fensters, aus dem Sie es geöffnet haben. Im Browser und auf Mobilgeräten erscheinen die Einstellungen in der Hauptansicht.

## Desktop-Datenprofile {#data-profiles}

Ein Datenprofil behält einen eigenen Satz von Fenstern, Tabs, Entwürfen und Anmeldungen in der Vorschau, etwa um etwas zu testen, ohne Ihre gewohnte Einrichtung anzurühren.

1. Öffnen Sie **Einstellungen → Allgemein** und klappen Sie **Datenprofil** auf.
2. Wählen Sie ein Profil oder **Neues Profil** und benennen Sie es.
3. Wählen Sie **In … neu starten**, um sofort zu wechseln. Sonst wird es beim nächsten Start geöffnet.

| Je Profil getrennt | Von allen Profilen geteilt |
| --- | --- |
| Gespeicherte Fenster und Tabs, nicht gesendete Entwürfe | OpenCode-Unterhaltungen und Anbieteranmeldungen |
| Speicher von Webvorschau und SideCars (unter macOS eingeschränkt, siehe unten) | CodeNomad-Einstellungen, Projektdateien und Daten von Remote-Servern |

Verlassen Sie sich nicht auf Profile, um Konten zu trennen oder für die Sicherheit.

### Ein Profil von außerhalb der App wählen {#profile-variables}

Setzen Sie diese Variablen, bevor Sie CodeNomad starten:

- `CODENOMAD_PROFILE` wählt das Profil; dann können Sie in den **Einstellungen** keines wählen. Ein ungültiger Name verhindert den Start von CodeNomad.
- `CLI_CONFIG` zeigt auf eine andere CodeNomad-Konfigurationsdatei. Standard ist `~/.config/codenomad/config.yaml`.

```powershell
$env:CODENOMAD_PROFILE = "review"
```

Unter macOS verwaltet macOS den Webspeicher außerhalb des Profils. Vor macOS 14 teilen sich alle Profile den Speicher der Webvorschau, und SideCars behalten keinen.

## Ein gespeichertes Profil löschen {#delete-profiles}

1. Klappen Sie **Datenprofil** auf und wählen Sie bei einem Profil die Löschen-Schaltfläche.
2. Bestätigen Sie.

Damit werden seine Entwürfe, Tabs, sein Layout und unter Windows und Linux die Anmeldungen in der Vorschau endgültig gelöscht; sichern Sie also vorher, was Sie brauchen. OpenCode-Unterhaltungen und Projektdateien bleiben erhalten. Unter macOS bleiben auch die Anmeldungen in der Vorschau und andere Website-Daten erhalten.

Das geöffnete Profil oder ein gerade verwendetes können Sie nicht löschen: Schließen Sie seine Fenster und aktualisieren Sie die Liste. Lässt sich etwas nicht entfernen, sagt CodeNomad, was übrig ist.

## Zoom und Größe der Seitenleisten {#zoom-panels}

- Zoomen Sie von 50% bis 200% mit **Ansicht → Vergrößern**, **Verkleinern** und **Originalgröße** (Ctrl +, Ctrl -, Ctrl 0; unter macOS Cmd).
- Die Seitenleisten öffnen und schließen Sie mit **Linke Seitenleiste** und **Rechte Seitenleiste** in den Ecken der Kopfzeile.
- Wird ein Fenster schmal, schließen sich die Seitenleisten und Schaltflächen wandern in Menüs. Eine angedockte Leiste kommt zurück, wenn wieder Platz ist. Ihr Entwurf bleibt erhalten.
- Um eine breite Tabelle zu scrollen, fahren Sie mit der Maus darüber und ziehen Sie die Leiste an ihrem unteren Rand.
