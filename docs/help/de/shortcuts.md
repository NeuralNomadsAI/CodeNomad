# Tastenkürzel

## Befehle entdecken und Hilfe öffnen {#discover-commands}

1. Öffnen Sie die **Befehlspalette** mit `Ctrl+Shift+P` unter Windows/Linux oder `Cmd+Shift+P` unter macOS oder über deren sichtbare Schaltfläche/Menüpunkt.
2. Geben Sie einen Teil einer Bezeichnung, ein Stichwort, mehrere Wörter, einen Dateipfad oder eine Sitzungs-ID `ses_…` ein (z. B. findet `uber` auch `Über`). Exakte Treffer und Präfixtreffer stehen zuerst, eine leere Suche zeigt nur Befehle in Kategoriereihenfolge, die Verfügbarkeit hängt von der aktiven Ansicht, offenen Bestätigungen und den Serverfähigkeiten ab, und Befehle mit einem aktiven Tastenkürzel zeigen es neben der Aktion an, wenn der Platz ausreicht (auch im Überlaufmenü der Kopfzeile):
   - **Befehle und Einstellungen**: Anwendungsaktionen und direkte Navigation zu **Benachrichtigungseinstellungen**, **Spracheinstellungen**, **Remote-Zugriff**, **Anbieter**, **SideCars**, **OpenCode-Protokolle** und **Über CodeNomad**; eine nicht leere Suche zeigt zudem **Chat**, **Tastenkürzel**, **Missionen**, **Erweitert** sowie, sofern vom Server unterstützt, **Server**, **Statistik** und **Konfigurationsdateien** unter **Einstellungen**. Benutzerdefinierte Befehle befinden sich im `/`-Menü des Eingabefelds.
   - **Offene Sitzungen**: bei einer nicht leeren Suche Sitzungen, die in den offenen autorisierten Projekttabs dieses Fensters bereits geladen sind (bis zu 100 pro Suche, ohne geschlossene Projekte zu öffnen oder ungeladene Verläufe abzurufen).
   - **Dateien**: bei einer nicht leeren Suche passende Pfade aus dem ausgewählten **Arbeitsbereich**-Checkout des aktiven Projekts (bis zu 100 am Ende der Liste, auch bei ausgeblendetem Bereich **Dateien** oder ohne aktive Sitzung, ohne Ordner und `.git`-Pfade, die ohne Erstellen einer Sitzung im **Arbeitsbereich**-Reader geöffnet werden).
3. Führen Sie **Hilfe öffnen** aus, um diese Anleitung in der aktuellen Oberflächensprache in einem externen Browserkontext zu öffnen. Natives **Hilfe → CodeNomad-Hilfe** öffnet dieselbe Anleitung. **CodeNomad unterstützen** (natives **Hilfe → CodeNomad unterstützen**) öffnet ebenso die Seite [CodeNomad unterstützen](sponsor.md).

Hilfe lässt Anwendungsansicht und Entwurf unangetastet. Ein auffindbarer Befehl hat nicht zwangsläufig ein anpassbares Tastenkürzel: Die Verwaltung umfasst 69 konfigurierbare Kernaktionen über alle Clients sowie 7 lokale Desktop-Aktionen (Ordnerauswahl, Projektordner, Terminal und Editoren), insgesamt 76, nicht jede Palette- oder Menüaktion. Sie enthält Palettenbefehle wie **Sitzung komprimieren**, **Sitzungs-Tools und Denkprozesse entfernen**, **Letzte Nachricht rückgängig machen**, **Letzte Nachricht wiederherstellen**, **Hilfe öffnen**, **CodeNomad unterstützen** und **Über CodeNomad**, die mit **Kein Tastenkürzel** beginnen.

## Aufzeichnen, deaktivieren und zurücksetzen {#customize}

1. Öffnen Sie **Einstellungen → Tastenkürzel** und finden Sie die Aktion oder eine Tastenkombination mit **Tastenkürzel filtern**.
2. Wählen Sie **Bearbeiten** und drücken Sie unter **Tastenkombination drücken** die gewünschte Kombination. Aufzeichnen speichert diese Belegung.
3. **Tastenkürzel löschen** (×) entfernt die Renderer-Belegung dieser Aktion, **Zurücksetzen** stellt deren Standard wieder her, **Alle zurücksetzen** alle Renderer-Belegungen.
4. Beheben Sie Warnungen an jeder Konfliktzeile; Konflikte werden gemeldet, nicht stillschweigend deaktiviert.

Belegungen werden in CodeNomads UI-Konfiguration gespeichert und betreffen Clients derselben Konfiguration. Sie bearbeiten weder OpenCodes CLI-/TUI-Belegungen noch native Menü-Tastenkürzel. Unter Windows und Linux zeigen Anwendungsmenüs im Fenster aktive Tastenkürzel neben passenden Aktionen an, wenn genügend Platz vorhanden ist. Aufzeichnen unterdrückt App-Renderer-Kürzel, aber nicht Betriebssystem oder natives Menü. **Abbrechen**, Fokusverlust, Abschnittsschließen oder Verlassen des Fensters beendet die Aufzeichnung. Reine Modifikatortasten und IME-Komposition werden ignoriert; Tab/Shift+Tab ohne weitere Tasten bewegt den Fokus, und `F6`/`Shift+F6` ohne weitere Modifikatoren sind für den Fokuswechsel zwischen UI-Bereichen und schwebenden Panels reserviert.

## Renderer-Standards {#renderer-defaults}

`Mod` bedeutet `Ctrl` unter Windows/Linux und `Cmd` unter macOS. Dies sind Vorgaben, keine Garantie, dass OS/nativer Host die Taste durchreichen. Der Kontext zählt: Dieselbe Taste kann in einem leeren Tab, im Eingabefeld oder in der Suche andere Aktionen bedienen.

| Aktion | Standard |
| --- | --- |
| Befehlspalette öffnen | `Mod+Shift+P` |
| **Neuer Tab** (Projekt-Tab) / **Ordner auswählen** (bereiter leerer Tab) | `Mod+N` |
| App-Tab schließen | `Mod+W` |
| Vorheriger / nächster App-Tab | `Mod+[` / `Mod+]` |
| App-Tab 1–9 | `Mod+1` bis `Mod+9` |
| Tab umbenennen (Tab-Kontext) | `F2` |
| Neue Sitzung | `Ctrl+Alt+N` (Windows-Desktop-App); `Mod+Shift+N` (Browser und andere Desktop-Builds) |
| Sitzung schließen | `Mod+Shift+W` |
| Vorherige / nächste Sitzung | `Mod+Shift+[` / `Mod+Shift+]` |
| Sitzungs-Tab 1–9 | `Mod+Shift+1` bis `Mod+Shift+9` |
| OpenCode | `Mod+Shift+L` |
| Sitzungsverlauf durchsuchen | `Mod+F` |
| **Vorherige Benutzernachricht** / **Nächste Benutzernachricht**, auch im Eingabemenü **Weitere Aktionen** | `Alt+ArrowUp` / `Alt+ArrowDown` (Windows, Linux) oder `Mod+Alt+ArrowUp` / `Mod+Alt+ArrowDown` (macOS) |
| Nächstes / vorheriges Suchergebnis (Suche fokussiert) | `Enter` / `Shift+Enter` |
| Eingabe fokussieren / leeren | `Mod+P` / `Mod+K` |
| Modell- / Agentenauswahl öffnen | `Mod+Shift+M` / `Mod+Shift+A` |
| Modellvariante wählen | `Mod+Shift+T` |
| Diktieren (tippen zum Starten oder Beenden, halten zum Sprechen) | `Mod+Shift+D` |
| Blockierende Werkzeuge in Hintergrund verschieben (Eingabefeld) | `Mod+B` |
| Eingabe senden | `Enter` |
| Mit alternativem Folgeprompt-Verhalten senden | `Alt+Enter` (Windows, Linux) oder `Mod+Shift+Enter` |
| Neue Zeile einfügen | `Shift+Enter` oder `Mod+Enter` |
| Vorheriger / nächster Prompt (Eingabefeld) | `ArrowUp` / `ArrowDown` |
| Eingabefokus verlassen / Shell-Modus verlassen | `Escape`, je nach Eingabekontext |
| Sitzung stoppen | Zweimal `Escape`; erstes Drücken zeigt Bestätigung |
| Nebenfrage senden (`/btw`-Fenster) | `Mod+Enter` |
| Datei speichern (Arbeitsbereichseditor) | `Mod+S` |

Bei deaktiviertem Senden mit Enter ist **Eingabe senden** standardmäßig `Mod+Enter` und **Neue Zeile einfügen** `Enter` oder `Shift+Enter`. Eine explizite Kürzelüberschreibung ersetzt diese Vorgabe. Die Verwaltung zeigt die wirksame Belegung. Unter macOS bleibt `Option+Return` ein Zeilenumbruch, sodass nur `Cmd+Shift+Return` mit dem alternativen Verhalten sendet; das Menü **Weitere Aktionen** des Eingabefelds bietet dieselbe Wahl (**Nachricht einreihen** oder **Jetzt einschieben**), während eine Sitzung arbeitet. Aktionen in **Weitere Aktionen** mit einem aktiven Tastenkürzel zeigen es neben der Aktion an, wenn der Platz ausreicht. **Eingabe leeren** führt die eigene Leeren-Aktion des Eingabefelds aus, auch im ersten Entwurf einer neuen Unterhaltung. Vorherige/nächste Sitzung durchläuft die Sitzungsliste; dies ist nicht der browserartige **Zurück**-/ **Vorwärts**-Verlauf der Seitenleiste, der kein Tastenkürzel hat.

## Native Tasten und Abfangen durch die Plattform {#native-keys}

Native Tasten sind fest und bleiben auch nach dem Ändern oder Deaktivieren der Oberflächenkürzel aktiv. In der Windows-Desktop-App verwendet **Neues Fenster** `Ctrl+Shift+N`, daher gilt für **Neue Sitzung** standardmäßig `Ctrl+Alt+N`. Im Browser unter Windows gilt für **Neue Sitzung** standardmäßig `Ctrl+Shift+N`. `Mod+W` bleibt **App-Tab schließen** zugewiesen, während **Fenster schließen** unter Linux `Ctrl+Alt+W` und unter macOS `Cmd+Option+W` verwendet. `F6` und `Shift+F6` ohne weitere Tasten bleiben für die Fokusnavigation zwischen Bereichen reserviert.

| Native Aktion | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Neues Fenster | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Fenster schließen | Menü / Fenster schließen | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Minimieren | Fenstersteuerung | Fenstersteuerung | `Cmd+M` |
| **Aktualisieren** / **Aktualisierung erzwingen** (Windows); **Neu laden** / **Neu laden erzwingen** (Linux, macOS) | `Ctrl+R` / `Ctrl+Shift+R` | `Ctrl+R` / `Ctrl+Shift+R` | `Cmd+R` / `Cmd+Shift+R` |
| Originalgröße / Zoom | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Cmd+0` / `Cmd++` / `Cmd+-` |
| Vollbild | `F11` | `F11` | `Ctrl+Cmd+F` |
| Entwicklerwerkzeuge | `Ctrl+Alt+I` | `Ctrl+Alt+I` | — |

In einem normalen Browser-Tab bleiben vom Browser reservierte Kürzel (`Mod+N`, `Mod+W`, `Mod+Shift+N`, `Mod+Shift+W`, `Mod+1`–`9`, `F5`, `F12` und `Mod+V`) beim Browser, sofern Sie sie nicht in **Einstellungen → Tastenkürzel** umbelegen oder CodeNomad in einem installierten App-Fenster ausführen; im Web-Eingabefeld bleiben druckbare Tasten ohne Modifikator oder nur mit Alt bei der Texteingabe. Erreicht eine Belegung CodeNomad nie, wählen Sie eine andere Kombination, statt Sicherheit abzuschalten oder OS-weite Tasten zu ändern.

## Tastaturlayouts und Texteingabe {#layouts-ime}

Unter Windows zeigt die Übersicht das aktive Tastaturlayout. Bei Ziffern und eckigen Klammern erscheint die zu drückende Taste, etwa `Ctrl+&` für den ersten Projekt-Tab auf einer französischen AZERTY-Tastatur.

Klicken Sie auf einen anderen Projekt-Tab mit offener Unterhaltung. Die Pfeiltasten scrollen durch die Unterhaltung, Tippen bearbeitet den Entwurf. In der Sitzungsliste springt ein Buchstabe zu einer Sitzung mit diesem Anfangsbuchstaben. Mit `Mod+P` kehren Sie zur Eingabe zurück.

Kürzel der Ziffernreihe und eckigen Klammern verwenden physische Tastenpositionen für Aufzeichnen, Ausführen und Konfliktprüfung, auch bei AZERTY/QWERTZ. Andere Tasten verwenden logische Werte. Zeichnen Sie auf der vorgesehenen Tastatur auf und prüfen Sie das angezeigte Ergebnis.

Während IME-Komposition hat Texteingabe Vorrang. Prompt-Verlauf und Escape-Aktionen hängen ebenfalls von Fokus, Auswahl-/Shell-Zustand und aktuellem Vorgang ab; nehmen Sie nicht an, dass jedes ArrowUp oder Escape bedingungslos global wirkt. Auf dem Desktop verschiebt Senden den Fokus in die Unterhaltung, sodass Pfeiltasten, Bildlauftasten und Leertaste sie scrollen; das Tippen eines Zeichens kehrt mit diesem Zeichen zum Eingabefeld zurück, und **Eingabe fokussieren** kehrt dorthin zurück, bevor Sie den Prompt-Verlauf nutzen.

[Neuer Tab](projects.md#new-instance-launcher).
