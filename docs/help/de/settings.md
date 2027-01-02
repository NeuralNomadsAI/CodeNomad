# Einstellungen und Layout

Finden Sie eine Einstellung: was sie bewirkt und wo sie erklärt wird.

## Eine Einstellung öffnen und finden {#open-settings}

1. Wählen Sie das Zahnrad **Einstellungen öffnen** in der Tab-Leiste. Ein erneuter Klick schließt sie.
2. Wählen Sie einen Abschnitt. Um von überall zu einem beliebigen Abschnitt außer **Allgemein** zu springen, öffnen Sie die Befehlspalette (`Ctrl+Shift+P` oder `Cmd+Shift+P` unter macOS) und tippen Sie seinen Namen.

Die meisten Änderungen gelten sofort. Eigene Farben, Schriftarten, Sprachanbieter und **Konfigurationsdateien** haben ihr eigenes **Speichern**. Das **i** neben einer Einstellung erklärt sie.

| Abschnitt | Was Sie dort einstellen | Mehr |
| --- | --- | --- |
| **Allgemein** | Sprache, Aussehen, Start, Schalter für Unterhaltungen, Gedächtnis | [Sprache](#language-appearance), [Gedächtnis](#agent-memory) |
| **Chat** | Telegram, Discord und Slack | [Chat-Apps](direct.md#chat-apps) |
| **Tastenkürzel** | Eigene Tastenbelegungen | [Tastenkürzel](shortcuts.md#customize) |
| **Benachrichtigungen** | Was Sie benachrichtigt und wo | [Benachrichtigungen](#notifications) |
| **Sprachfunktionen** | Diktat, Wiedergabe und Sprachgespräch | [Sprachfunktionen](voice.md#configure) |
| **Remote-Zugriff** | Zugriff von Ihren anderen Geräten | [Fernsteuerung](remote-control.md#start-and-pair), [direkter Zugriff](remote-access.md#enable-direct-access) |
| **Server** | Andere gespeicherte CodeNomad-Server | [Gespeicherte Server](remote-access.md#saved-servers) |
| **OpenCode** | Welches OpenCode läuft, seine Updates und Logs, Start beim Hochfahren | [OpenCode](opencode.md) |
| **Anbieter** | Konten, Modelle, Websuche und Bilder | [Anbieter](providers.md#connect) |
| **Missionen** | Vorgaben für neue Missionen, Tiefe der Unteragenten | [Missionen](missions.md#agents-models) |
| **Statistik** | Von OpenCode erfasste Tokens und Kosten | [Geltungsbereich](#settings-scope) |
| **SideCars** | Eigene Webwerkzeuge, in einem Tab geöffnet | [SideCars](browser-sidecars.md#register-sidecar) |
| **Konfigurationsdateien** | Die globalen Konfigurationsdateien von OpenCode | [Konfigurationsdateien](opencode.md#configuration-files) |
| **Erweitert** | Seltener gebrauchte Schalter und Umgebungsvariablen | [Erweitert](#advanced) |
| **Info** | Version, Updates, Diagnose, Neustart des Servers und Unterstützung | [Updates](updates.md), [Fehler melden](support.md#report-a-bug) |

### Details und Grenzen {#settings-scope}

- Manche Abschnitte und Schalter erscheinen nur, wenn Ihr Server und Ihr Gerät sie unterstützen.
- Aus einem Projekt auf einem gespeicherten Server geöffnet, zeigen die Einstellungen diesen Server. Wo es eine Auswahl **Server** gibt, können Sie einen anderen wählen. Die Einstellungen Ihres Geräts wie Sprache, Aussehen, Tastenkürzel und Benachrichtigungen bleiben bei jedem Server gleich.
- **Statistik** zeigt zu Beginn alles auf dem verbundenen OpenCode aus den letzten 7 Tagen. Sie ist weder die Rechnung Ihres Anbieters noch das Kontingent Ihres Tarifs.

## Sprache und Aussehen {#language-appearance}

Unter **Allgemein**:

- **Sprache**: Englisch, Spanisch, Französisch, Russisch, Japanisch, vereinfachtes Chinesisch, Hebräisch, Deutsch, Nepali, Türkisch oder brasilianisches Portugiesisch. Nur die Oberfläche ändert sich. Nachrichten und Antworten der Agenten behalten ihre Sprache. Bei brasilianischem Portugiesisch öffnet sich die Hilfe auf Englisch.
- **Farbschema**: Steht es auf **Auto**, folgt **Modus** Ihrem System. **Kontrast** tut das standardmäßig auch; wählen Sie **Ein**, wenn Farben schlecht lesbar sind. Hell und Dunkel behalten jeweils ihre eigene Palette.
- Eigene Farben und **Schriftarten** (durch Kommas getrennte Namen) müssen Sie mit **Speichern** sichern. **Zurücksetzen** stellt sie wieder her.

Die Web-App folgt der Sprache des Browsers, bis Sie eine wählen. Hängen Sie `?locale=fr` an ihre Adresse an, hat das Vorrang.

## Den Computer wach halten {#keep-computer-awake}

**Allgemein → Computer wach halten, solange CodeNomad läuft** gibt es in der Desktop-App und ist standardmäßig aus.

- Ein: Der Computer geht nicht in den Ruhezustand, solange sein CodeNomad-Server läuft, auch wenn alle Fenster geschlossen sind.
- Aus: Er bleibt nur wach, während eine Unterhaltung, eine Mission oder eine Hintergrund-Shell arbeitet.

Der Bildschirm kann trotzdem ausgehen.

## Berechtigungen neuer Unterhaltungen {#new-conversation-permissions}

**Allgemein → Autonome Berechtigungen für neue Unterhaltungen** ist standardmäßig aktiviert. Neue Unterhaltungen folgen dann den Berechtigungsregeln von OpenCode, die einem Agenten erlauben können, ohne Nachfrage Dateien zu bearbeiten und Befehle auszuführen. Deaktivieren Sie die Option, damit neue Unterhaltungen **Beaufsichtigt** beginnen. Bestehende Unterhaltungen behalten ihren Modus: [Ändern Sie ihn dort](permissions.md#conversation-mode).

## Dauerhaftes Gedächtnis der Agenten {#agent-memory}

Mit dem Gedächtnis behalten Agenten nützliche Fakten und Vorlieben von einer Unterhaltung zur nächsten. Es ist standardmäßig aus.

1. Aktivieren Sie unter **Allgemein** das **Gedächtnis**.
2. Wählen Sie **Über Sie** (alle Projekte) oder **Projekt** (das ausgewählte Projekt und seine Worktrees) und öffnen Sie dann die Anzahl der Einträge, um sie aufzulisten.
3. Wählen Sie einen Eintrag, ändern Sie **Titel**, **Typ** oder **Text** und wählen Sie **Speichern**. Um ihn zu entfernen, wählen Sie in seinem Menü **Vergessen**.

**Aufräumen** fragt nach Bestätigung und öffnet dann eine neue Unterhaltung, die die Einträge prüft und Duplikate zusammenführt.

- **Vergessen** verhindert, dass Agenten einen Eintrag verwenden, aber der lokale Git-Verlauf behält seinen Text.
- Ein neuer Eintrag mit passendem Titel oder sehr ähnlichem Text ersetzt den älteren. Git behält den früheren Text.
- Beim Ausschalten des Gedächtnisses bleiben die Einträge erhalten. Anweisungen zum Gedächtnis, die eine Unterhaltung bereits erhalten hat, können bestehen bleiben, wenn ihr Entfernen fehlschlägt.
- **Prüfung erforderlich** markiert einen Eintrag, der Schutzmaßnahmen umgehen oder Zugangsdaten preisgeben könnte. Agenten sehen ihn erst, wenn Sie ihn korrigieren oder vergessen.

### Details und Grenzen {#agent-memory-details}

- Bis zu 60 Einträge über Sie und 200 pro Projekt, mit Titeln bis zu 60 Zeichen und Text bis zu 2.000. Ist es voll, führen Sie Einträge zusammen oder vergessen Sie welche.
- **Neu** und **Geändert** zeigen, was sich seit Ihrem letzten Besuch geändert hat.
- Das Gedächtnis bleibt auf dem CodeNomad-Server und wird nicht synchronisiert. Ohne Git dort ist es schreibgeschützt.
- In einem über einen gespeicherten Server geöffneten Projekt ist es das Gedächtnis dieses Servers.

## Panels und Status-Abschnitte {#panels-status}

Die Seitenleisten blenden Sie mit **Linke Seitenleiste** und **Rechte Seitenleiste** in den Ecken der Kopfzeile ein oder aus; ziehen Sie am inneren Rand, um die Breite zu ändern. In einem schmalen Fenster öffnet sich eine Seitenleiste über der Unterhaltung.

**Rechtes Panel anpassen** bestimmt die Tabs und die Abschnitte von **Status**. Ziehen Sie Tabs, um sie neu zu ordnen (auf einem Touchscreen zuerst gedrückt halten, wenn nicht alle hineinpassen), ziehen Sie einen Abschnitt an seinem Griff, um ihn zu verschieben, und stellen Sie mit **Zurücksetzen** das mitgelieferte Layout wieder her. Neue Projekt-Tabs öffnen den ersten sichtbaren Tab (standardmäßig **Status**).

- Das Ausblenden eines Abschnitts schaltet seinen Dienst nicht ab und entzieht keine Berechtigungen.
- Das Kontrollkästchen **Missionen** [schaltet außerdem die Missionen ab](missions.md#activation), und das Kontrollkästchen einer Erweiterung [führt ihren Code für alle Projekte aus](extensions.md#activate-scope).

## Detailgrad des Verlaufs und Größe des Eingabefelds {#transcript-composer}

**Nachrichteninhalt** in einer Unterhaltung bestimmt, [wie viel Detail Sie sehen](history.md#operation-reference). Ausblenden löscht nichts und gibt keinen Kontext frei. Um das Eingabefeld höher zu machen, ziehen Sie seinen Größenregler.

Unter **Allgemein**:

| Schalter | Standard | Wirkung, wenn ein |
| --- | --- | --- |
| **Nachrichten-Zeitleiste anzeigen** | Ein | Zeigt die [Zeitleiste](history.md#timeline-navigation). |
| **Pfeile für erste/neueste Nachricht unter der Zeitleiste anzeigen** | Aus | Verschiebt die beiden Pfeile. |
| **Diffs von Tool-Aufrufen geteilt anzeigen** | Ein | Zeigt Änderungen nebeneinander statt in einer Spalte. |
| **Untersitzungen automatisch aufklappen** | Ein | Klappt einen Zweig der Liste auf, wenn seine Untersitzungen zu arbeiten beginnen oder Ihre Hilfe brauchen. |
| **Gesendete Prompts in die Warteschlange stellen** | Aus | Eine während der Arbeit des Agenten gesendete Nachricht [wartet, bis sie an der Reihe ist](conversations.md#follow-ups), statt in die laufende Arbeit eingeschoben zu werden. |

## Benachrichtigungen und Abzeichen {#notifications}

Wählen Sie unter **Benachrichtigungen** für jede Art von Ereignis, wo es erscheint: **Auf dem Bildschirm** (eine kurze Einblendung), **Verlauf** (die Glocke in der Tab-Leiste) und **System** (Ihr Betriebssystem). Fehler erscheinen immer auf dem Bildschirm und im Verlauf.

| Standardmäßig | Erscheint |
| --- | --- |
| **Eine Sitzung wartet auf Ihre Antwort**, **Eine Sitzung ist beendet**, **Direktnachrichten** | System |
| **Updates** | Auf dem Bildschirm, im Verlauf und als Systemmeldung |
| **Git und Dateien**, **Projekte und Tabs**, **Meldungen von OpenCode und Plugins** | Auf dem Bildschirm und im Verlauf |
| Die anderen | Auf dem Bildschirm |

- Die ersten beiden Ereignisse betreffen Hauptunterhaltungen, nicht Unteragenten. Eine Unterhaltung, die Sie selbst stoppen, wird nicht gemeldet.
- Systembenachrichtigungen brauchen Ihre Erlaubnis; **Berechtigung anfordern** fragt erneut. Sie erscheinen, wenn CodeNomad nicht im Fokus ist, oder immer mit **Benachrichtigen, wenn die App im Fokus ist**.
- Die Android- und die iOS-App zeigen Systembenachrichtigungen, solange sie verbunden sind; ein Tippen auf eine Direkt-Meldung öffnet ihren Thread auf dessen Server. Bei ruhender App kommen nur die [**Push-Benachrichtigungen**](#notification-details) im Browser oder in der Web-App auf dem Home-Bildschirm an.

### Smartphone-Meldungen und App-Symbol {#notification-details}

- **Push-Benachrichtigungen** sendet Meldungen zu **Direktnachrichten**, **Eingabe erforderlich** und **Sitzung abgeschlossen** über HTTPS an einen kompatiblen Browser oder eine installierte Web-App; unter iOS fügen Sie CodeNomad zuerst zum Home-Bildschirm hinzu. Die Meldungen enthalten keinen Nachrichtentext. Entkoppeln oder Widerrufen des Geräts beendet sie.
- Das App-Symbol zählt ungelesene Einträge im Verlauf. Mit **Status der Unterhaltungen anzeigen** zählt es Unterhaltungen, die auf Sie warten oder fertig und noch nicht gesehen sind; unter Windows zeigt die Taskleiste außerdem einen gelben Balken, solange eine wartet, und einen laufenden Balken, solange eine arbeitet.

## Erweiterte Optionen {#advanced}

| Option | Standard | Wirkung |
| --- | --- | --- |
| **Automatische Bereinigung leerer Sitzungen** | Ein | Beim Erstellen einer Unterhaltung werden [die leeren des Projekts gelöscht](history.md#delete-scrub). |
| **Statusanzeigen von Unteragenten beibehalten** | Ein | Eine ungesehene Markierung bleibt, bis Sie hinsehen, statt nur fünf Sekunden lang. |
| **Vorhandenes Fenster beim zweiten Start fokussieren** | Aus | Nur Desktop-App. |
| **Anbieterguthaben** | Aus | Ergänzt Guthaben in der **Nutzung**. |
| **Reine Leerraumänderungen ausblenden** | Ein | Nicht gestagte Dateien mit nur [Leerraumänderungen](files.md#whitespace-line-endings) fehlen unter **Änderungen**, und die Sammelaktionen dort überspringen sie. |
| **.gitignore-Dateien beachten** | Aus | Blendet ignorierte Dateien im Dateien-Panel und in der `@`-Dateisuche aus. |
| **Lange Assistentenantworten anhalten** | Ein | Hört auf, einer Antwort zu folgen, die höher als die Ansicht wird. |
| **Regionale Systemeinstellungen verwenden** | Aus | Behält die gewählte Oberflächensprache bei, während Datum, Uhrzeit, Zahlen und Systemstimme den System- oder Browsereinstellungen folgen. |
| **Umgebungsvariablen** | Leer | Werden vor jedem gesendeten Prompt oder Befehl [angewendet](opencode.md#session-environment). |

Das Wiederherstellen des vorherigen Zustands und die Desktop-Datenprofile finden Sie unter [Desktop-Fenster und -Daten](desktop.md#preferences-startup).
