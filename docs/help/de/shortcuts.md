# Tastenkürzel

`Mod` bedeutet `Ctrl` unter Windows und Linux und `Cmd` unter macOS. Dies sind die Voreinstellungen: Sie können [sie ändern](#customize).

## Kürzel für den Alltag {#renderer-defaults}

| Aktion | Tasten |
| --- | --- |
| Eine beliebige Aktion finden (Befehlspalette) | `Mod+Shift+P` |
| Eine Unterhaltung starten | `Ctrl+Alt+N` in der Windows-App, sonst `Mod+Shift+N` |
| Einen [neuen Tab](projects.md#new-instance-launcher) öffnen | `Mod+N` |
| Vorherige oder nächste Unterhaltung | `Mod+Shift+[` oder `Mod+Shift+]` |
| Vorheriger oder nächster Projekt-Tab | `Mod+[` oder `Mod+]` |
| Die Nachricht senden | `Enter` |
| Eine neue Zeile beginnen | `Shift+Enter` oder `Mod+Enter` |
| Den Agenten stoppen | zweimal `Escape` innerhalb einer Sekunde |
| Den Verlauf der Unterhaltung durchsuchen | `Mod+F` |
| Zum Eingabefeld wechseln | `Mod+P` |
| Das Modell wählen | `Mod+Shift+M` |
| Diktieren | `Mod+Shift+D`: antippen zum Starten und Stoppen oder gedrückt halten zum Sprechen |
| Die Ansicht der Unterhaltung schließen (nichts wird gelöscht) | `Mod+Shift+W` |
| [Den Projekt-Tab schließen](projects.md#close-stop) | `Mod+W` |

### Weitere Voreinstellungen {#more-shortcuts}

| Aktion | Tasten |
| --- | --- |
| Projekt-Tab 1 bis 9 | `Mod+1` bis `Mod+9` |
| Unterhaltung 1 bis 9 in der Liste | `Mod+Shift+1` bis `Mod+Shift+9` |
| Den fokussierten Projekt-Tab umbenennen | `F2` |
| Ihre vorherige oder nächste Nachricht | `Alt+ArrowUp` oder `Alt+ArrowDown`; unter macOS `Mod+Alt+ArrowUp` oder `Mod+Alt+ArrowDown` |
| Vorheriges oder nächstes Suchergebnis | `Shift+Enter` oder `Enter` |
| Den Agenten oder die Modellvariante wählen | `Mod+Shift+A` oder `Mod+Shift+T` |
| Die OpenCode-Einstellungen öffnen | `Mod+Shift+L` |
| Vorheriger oder nächster Prompt im Eingabefeld | `ArrowUp` oder `ArrowDown` |
| Die gerade geschriebene Nachricht löschen | `Mod+K` |
| Das Eingabefeld oder den Shell-Modus verlassen | `Escape` |
| [Auf die andere Art](conversations.md#follow-ups) senden (einreihen oder einschieben) | `Alt+Enter` oder `Mod+Shift+Enter`; unter macOS nur `Cmd+Shift+Enter` |
| Blockierende Werkzeuge in den Hintergrund verschieben | `Mod+B` |
| Eine Nebenfrage senden (`/btw`) | `Mod+Enter` |
| Die geöffnete Datei speichern | `Mod+S` |

Steht in Ihrer Konfiguration `promptSubmitOnEnter` auf `false`, sendet `Mod+Enter`, und `Enter` beginnt eine neue Zeile.

## Eine beliebige Aktion finden {#discover-commands}

Öffnen Sie die Befehlspalette und tippen Sie einen Teil eines Namens. Sie findet Aktionen, Einstellungsabschnitte, bereits geladene Unterhaltungen Ihrer offenen Projekte und Dateien des aktuellen Projekts. Selbst definierte Befehle stehen im `/`-Menü des Eingabefelds.

**Hilfe öffnen**, auch unter **Hilfe → CodeNomad-Hilfe**, öffnet diese Anleitung in Ihrem Browser.

## Aufzeichnen, deaktivieren und zurücksetzen {#customize}

1. Öffnen Sie **Einstellungen → Tastenkürzel** und finden Sie die Aktion mit **Tastenkürzel filtern**.
2. Wählen Sie **Bearbeiten** und drücken Sie dann die Tasten. Sie werden sofort gespeichert.
3. **Tastenkürzel löschen** entfernt es, **Zurücksetzen** stellt die Voreinstellung wieder her, und **Alle zurücksetzen** entfernt all Ihre Änderungen.

Eine Warnung erscheint, wenn zwei Aktionen dieselben Tasten haben: Ändern Sie eine davon. Aktionen wie **Sitzung komprimieren** haben kein Kürzel, bis Sie ihnen eines geben.

Ihre Kürzel gelten überall, wo dieselbe CodeNomad-Konfiguration verwendet wird. Sie ändern weder die eigenen Kürzel von OpenCode noch die Menükürzel unten. `F6` und `Shift+F6` sind für den Wechsel zwischen den Bereichen des Fensters reserviert.

## Menükürzel {#native-keys}

Die Desktop-Menüs haben feste Kürzel, die Sie nicht ändern können.

| Menüaktion | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Neues Fenster | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Fenster schließen | Menü / Schließen-Schaltfläche | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Minimieren | Fensterschaltfläche | Fensterschaltfläche | `Cmd+M` |
| **Neu laden** und **Neu laden erzwingen** | `Ctrl+R`, `Ctrl+Shift+R` | `Ctrl+R`, `Ctrl+Shift+R` | `Cmd+R`, `Cmd+Shift+R` |
| **Originalgröße**, **Vergrößern**, **Verkleinern** | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Cmd+0`, `Cmd++`, `Cmd+-` |
| **Vollbild** | `F11` | `F11` | `Ctrl+Cmd+F` |
| **Entwicklerwerkzeuge** | `Ctrl+Alt+I` | `Ctrl+Alt+I` | Keines |

In einem Browser-Tab behält der Browser manche Tasten für sich, etwa `Mod+N`, `Mod+W` oder `Mod+Shift+N`: Zeichnen Sie andere auf oder installieren Sie die Web-App. Erreicht ein Kürzel CodeNomad nie, wählen Sie ein anderes, statt systemweite Tasten oder Sicherheitseinstellungen zu ändern.

## Tastaturlayouts und Texteingabe {#layouts-ime}

Zahlen- und Klammerkürzel folgen der Position der Taste, funktionieren also auch auf AZERTY- und QWERTZ-Tastaturen. Die Apps für Windows, macOS und Linux sowie Chrome und Edge zeigen das Zeichen auf jeder Taste, etwa `Ctrl+&` für den ersten Tab auf französischem AZERTY. Anderswo sehen Sie das US-Zeichen.

Ist die Unterhaltung oder nichts fokussiert, landet Getipptes im Eingabefeld. Während Sie Zeichen mit einer Eingabemethode zusammensetzen, geben die Tasten Text ein.
