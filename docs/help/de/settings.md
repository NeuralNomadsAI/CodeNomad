# Einstellungen und Layout

Das Desktop-Fenster **Einstellungen** verwendet für Projekteinstellungen, Anbieter und Statistiken den Server des gewählten Projekts. **Gedächtnis** und **Aufräumen** nutzen diesen Server bei lokalen und direkten Verbindungen. Über die Weiterleitung für gespeicherte Server sind sie nicht verfügbar. Ist der Server nicht erreichbar, bleiben die Projektfunktionen inaktiv. Geräteeinstellungen und SideCars bleiben lokal. Bild- und Websucheinstellungen folgen dem Projektserver samt globalen Vorgaben.

## Einstellungen öffnen und Geltungsbereich erkennen {#open-settings}

1. Verwenden Sie das Zahnrad **Einstellungen öffnen** in der Tab-Leiste. Klicken Sie erneut auf das Zahnrad, um das Fenster zu schließen. Die Desktop-App öffnet ein natives Fenster, auch aus einem gespeicherten entfernten Projekt. Browser- und Mobil-Apps zeigen Einstellungen in der Hauptansicht.
2. Wählen Sie einen Abschnitt. **Anbieter verwalten** in der Modellauswahl und das Zahnrad im Benachrichtigungsverlauf öffnen direkt ihre Abschnitte. Das Zahnrad im Missionspanel öffnet die **Einstellungen**; wählen Sie dort **Missionen**.
3. Prüfen Sie vor dem Verlassen den Geltungsbereich und mögliche **Speichern**-Aktionen.

Die meisten Auswahlen wirken sofort, auch die Missionsvorgaben, die jede Änderung sofort speichern. Sprachanbieter, Stimmennamen, eigene Palettenfarben und Konfigurationsdateien erfordern **Speichern**. Klicken oder tippen Sie auf das **i** neben dem Einstellungstitel oder drücken Sie Eingabe für eine kurze Erklärung; ein erneuter Klick schließt sie. Hat die Einstellung einen eigenen Hilfeabschnitt, öffnet das **i** diesen Abschnitt in der Oberflächensprache im Systembrowser oder in einem separaten Tab. **Einstellungen → Info** enthält außerdem die Karte **CodeNomad unterstützen**: **Sponsern oder mitwirken** öffnet die Seite [CodeNomad unterstützen](sponsor.md).

| Zustand | Was er steuert |
| --- | --- |
| CodeNomad-Konfiguration | Gemeinsame UI-Einstellungen und als **Server-Einstellung** gekennzeichnete Optionen, darunter Sprachanbieter und Sprachauswahl, SideCars, Fernsteuerung und Umgebungsvariablen. |
| Sprach-Engines | Die [Diktier-Engine der Desktop-App](voice.md#desktop-dictation) gilt für alle Projekte auf diesem Gerät. Die [Gesprächs-Engine](voice.md#conversation) gilt für das Desktop-Profil bzw. das Browserprofil und den verbundenen Server. |
| Fenster-/Projekt-Tab-Layout | CodeNomad-Ansichtszustand: offene Panels, ausgewählte Tabs, Zustand des Lesebereichs sowie wiederherstellbare Entwürfe und Layout. |
| Globale/projektbezogene OpenCode-Einstellungen | Native Plugin-/Konfigurationsänderungen im angezeigten Umfang. Projektsteuerung benötigt ein aktives Projekt/eine Location. |
| Desktop-Datenprofil | Native Fenster, Wiederherstellungszustand und Browserspeicher, unabhängig von Konfigurationsdatei und gemeinsamem OpenCode-Dienst. Siehe [Desktop-Fenster und Daten](desktop.md). |

Der ausgewählte Tab im rechten Panel und der Dateien-Modus werden für jeden Projekt-Tab getrennt gespeichert. Ihre letzten ausdrücklichen Auswahlen liefern die Vorgaben für neue Tabs; Panel-Größen, Tab-Reihenfolge, Anpassung und Erscheinungsbild bleiben gemeinsame Layout- und Einstellungsvorgaben.

**Statistik** zeigt standardmäßig **Gesamter Dienst** (alle Projekte, unabhängige Klone und Untersitzungen im verbundenen OpenCode-Dienst) mit **Werkzeuge** auf **Keine** für die letzten 7, 30, 90 oder 365 Tage. Nutzen Sie **Bereich** zum Filtern auf **Aktuelles Projekt** (das OpenCode-Projekt des geöffneten Arbeitsbereichs; Arbeitsbereiche im geteilten globalen Bereich melden einen Fehler statt auf den Dienst zurückzufallen), **Werkzeuge** für **Übersicht**-Summen oder **Details** pro Werkzeug (einschließlich Mediandauer) sowie **Vorheriger Zeitraum**, **Nächster Zeitraum** und **Aktuell**, um durch nahtlos anschließende, nicht überlappende Zeitfenster mit ihren genauen Gültigkeitsdaten zu blättern (**Nächster Zeitraum** bleibt am Ausgangsfenster ausgerichtet, bis Sie **Aktuell** wählen). Die Ansicht benötigt ein geöffnetes Projekt und zeigt die von OpenCode erfassten Tokens und Kosten, keine Anbieterrechnungen oder Abonnementkontingente; zuvor gespeicherte Summen erscheinen nur beim Aktualisieren der Standard-Dienstansicht. Lange Modell- oder Werkzeugtabellen blättern in Seiten zu 25 Zeilen über alle zurückgegebenen Einträge mit **Anfang**, **Zurück**, **Weiter** und **Ende**, und Fenster oberhalb der Server-Größenbegrenzung verlangen einen kürzeren Zeitraum oder weniger Werkzeugdetails. Plankontingente gehören in den Statusabschnitt **Nutzung**.

## Sprache und Darstellung {#language-appearance}

1. Wählen Sie unter **Allgemein** die **Sprache**: Englisch, Spanisch, Französisch, Russisch, Japanisch, vereinfachtes Chinesisch, Hebräisch, Deutsch, Nepali oder Türkisch.
2. Wählen Sie unter **Farbschema** den **Modus**: **Auto**, **Dunkel** oder **Hell**. Auto folgt dem Betriebssystem.
3. Wählen Sie neben **Modus** den **Kontrast**: **Auto** (Standard) folgt der Kontrasteinstellung des Systems; **Ein** erhöht den Kontrast jeder Palette; **Aus** verwendet normalen Kontrast.
4. Wählen Sie eine Palette für die angezeigte Darstellung. Helle und dunkle Auswahl werden getrennt gespeichert; Auto verwendet die passende.
5. Verwenden Sie für eigene Farben die Farbfelder und **Speichern**; **Zurücksetzen** stellt die Farben einer integrierten Palette wieder her. Mit **Neu** benennen Sie eine separate Palette, mit **Löschen** entfernen Sie eine selbst erstellte.
6. Geben Sie unter **Schriftarten** optional durch Kommas getrennte Schriftartnamen für **Oberflächenschrift** und **Festbreitenschrift** ein und wählen Sie **Speichern** (oder drücken Sie die Eingabetaste). **Zurücksetzen** stellt die Standardschriften wieder her.

Kontrast wird sofort angewendet und gespeichert, unabhängig vom **Speichern** der Farben. Die Darstellung wird angepasst; ausgewählte Palette, bearbeitbare Farben und Unterhaltungsentwurf bleiben erhalten. Das **i** zeigt bei Auto den aktuellen Kontrastzustand.

Die Oberfläche aktualisiert sich ohne Unterhaltungsneustart. Hebräisch verwendet Rechts-nach-links-Layout; Code und technische Werte bleiben in ihrer eigenen Richtung lesbar. Die Sprachauswahl ändert Oberflächentexte, nicht die Sprache vorhandener Nachrichten oder Agentenanweisungen. Native Desktop-Menüs wechseln in die Oberflächensprache, sobald ein CodeNomad-Fenster geladen ist. In der Web-App folgt die Oberfläche der Browsersprache, bis in den Einstellungen eine Sprache gewählt wird; die Wahl ist schon vor der Anmeldung möglich und bleibt auf dem Gerät, bis die Einstellungen eines verbundenen Servers gelten, und ein angehängtes `?locale=<code>` in der Adresse setzt dies außer Kraft.

Werden Farben schwer lesbar, wählen Sie **Kontrast → Ein**. Sie können auch eine integrierte Palette wählen oder die bearbeitete zurücksetzen. Ein Palettenwechsel kann zum Verwerfen ungespeicherter Farbänderungen auffordern; Ihr Unterhaltungsentwurf bleibt erhalten.

## Computer wach halten {#keep-computer-awake}

In der lokalen Desktop-App ist **Einstellungen → Allgemein → Computer wach halten, solange CodeNomad läuft** standardmäßig deaktiviert. Aktivieren Sie die Option, um den System-Ruhezustand unter Windows, macOS und Linux zu verhindern, solange der lokale Desktop-Server läuft, auch bei geschlossenen Fenstern oder nach dem Start bei der Anmeldung, bis Sie den Server vollständig beenden. Ist sie deaktiviert, verhindern aktive Agenten-Sitzungen, laufende Missionen und eine Hintergrund-Shell in der angezeigten Unterhaltung weiterhin den Ruhezustand; nach Abschluss der Arbeit geht das System normal in den Ruhezustand. Der Bildschirm kann sich in beiden Fällen abschalten.

## Autonome Berechtigungen für neue Unterhaltungen {#new-conversation-permissions}

Unter **Einstellungen → Allgemein** ist **Autonome Berechtigungen für neue Unterhaltungen** standardmäßig aktiviert, sodass neue Hauptunterhaltungen in CodeNomad im Modus **Autonom** starten. Deaktivieren Sie die Option, um neue Unterhaltungen im Modus **Beaufsichtigt** zu starten. Bestehende Unterhaltungen bleiben unverändert. Zum Ändern öffnen Sie in der jeweiligen Unterhaltung [Status → Berechtigungen](permissions.md#conversation-mode).

## Dauerhaftes Agentengedächtnis {#agent-memory}

Prüfen und bearbeiten Sie das Gedächtnis über eine lokale oder direkte Verbindung. Gekoppelte Browser und installierte PWAs benötigen bei Fernsteuerung oder direktem HTTPS `ui.settings.multiBackend: true` in der `config.yaml` des Hosts.

Öffnen Sie unter **Einstellungen → Allgemein** den Bereich **Gedächtnis**. Das Gedächtnis ist standardmäßig deaktiviert. Aktivieren Sie es, damit der Agent nützliche Fakten und Präferenzen über Gespräche hinweg speichern kann. Der Schalter gilt für die verbundene CodeNomad-Konfiguration; beim Deaktivieren bleiben Einträge und Verlauf erhalten. Bei ausgeschaltetem Gedächtnis können Agenten das Werkzeug nicht verwenden. Änderungen gelten nach wenigen Sekunden ohne Neustart. Beim nächsten Prompt versucht CodeNomad, bereits an das Gespräch angehängte Gedächtnisanweisungen zu entfernen. Schlägt das fehl, können sie angehängt bleiben.

- **Über Sie**: bis zu 60 Einträge, gemeinsam für Projekte dieser Konfiguration.
- **Projekt**: bis zu 200 Einträge. Dieser Bereich nutzt das gewählte Projekt im Desktop-Fenster **Einstellungen** oder das aktive Projekt des Hauptfensters bei eingebetteten Einstellungen. Der Server identifiziert das Repository anhand der normalisierten Git-Remote-Adresse, ersatzweise des lokalen Pfads. Worktrees teilen diesen Speicher. Öffnen Sie ein Projekt, um den Bereich auszuwählen.

1. Wählen Sie einen Bereich, klappen Sie seine Eintragsanzahl auf (zum Beispiel **7/200**) und wählen Sie einen Eintrag. **Neu** und **Geändert** kennzeichnen Änderungen seit der letzten Anzeige der Einträge dieses Bereichs in dieser Browser- oder Desktop-Ansicht; die eingeklappte Zählerzeile zeigt sie ebenfalls, und sie bleiben während des aktuellen Besuchs sichtbar.
2. Bearbeiten Sie **Titel**, **Typ** (**Fakt**, **Vorliebe** oder **Referenz**) und **Text**, dann **Speichern**. Titel erlauben 60 Zeichen, Texte 2.000. **Abbrechen** stellt den gespeicherten Inhalt wieder her. Wurde der Eintrag anderswo geändert, wählen Sie **Neu laden** und prüfen ihn vor erneutem Speichern.
3. Öffnen Sie zum Entfernen das Aktionsmenü des Eintrags und bestätigen Sie **Vergessen**. Der Eintrag verlässt das aktive Gedächtnis; Git behält den lokalen Verlauf samt altem Text. Vergessen beendet die Agentennutzung und ist keine sichere Datenlöschung.
4. Ist das Gedächtnis voll, führen Sie Einträge zusammen oder vergessen Sie welche. Gleiche Titel oder stark überlappende Texte ersetzen einen vorhandenen Eintrag; Git erhält dessen vorherigen Text.

**Prüfung erforderlich** markiert verdächtige Anweisungen, die Schutzmaßnahmen umgehen oder Zugangsdaten offenlegen könnten. Diese Einträge bleiben hier bearbeitbar, zählen zum Limit und werden aus Agententiteln und -lesezugriffen ausgeschlossen. Die Prüfung läuft bei jedem Lesen; korrigieren und speichern Sie den Inhalt oder wählen Sie **Vergessen**.

**Aufräumen** fragt nach Bestätigung und öffnet im Projekt unter **Einstellungen** ein neues Gespräch, um den gewählten Bereich zu prüfen und zusammenzuführen. Nicht überprüfbare Einträge und externe Verweise bleiben erhalten, Änderungen werden gemeldet. Erforderlich sind ein geöffnetes Projekt und ein aktiver, les- und schreibbarer Speicher mit mindestens einem unmarkierten Eintrag.

Das Gedächtnis wird vom Agenten gepflegt. Führt er bereits anderswo eines, etwa `.claude/…/MEMORY.md`, speichert er eine **Referenz** darauf; externe Gedächtnisdateien bleiben eigenständig verwaltet. Die Speicherung bleibt lokal, ohne Remote-Synchronisierung. Konfigurations- und Profilgrenzen beschreibt [Desktop-Fenster und Daten](desktop.md).

## Panels und Statusabschnitte {#panels-status}

**Status** steht standardmäßig an erster Stelle; eine gespeicherte Tab-Reihenfolge hat Vorrang. Der Tab bleibt verfügbar. Unter **Rechtes Panel anpassen** klappt sein Pfeil die Liste der Abschnitts-Checkboxen ein oder aus, ohne die Abschnitte selbst auszublenden.

Ziehen Sie am inneren Rand eines angedockten Panels, um seine Größe zu ändern.

1. Verwenden Sie **Linke Seitenleiste** und **Rechte Seitenleiste** an den äußeren Kopfecken oder deren Menüpunkte unter **Ansicht** zum Ein-/Ausblenden.
2. Öffnen Sie **Rechtes Panel anpassen** im rechten Panel. Wählen Sie integrierte Tabs und Statusabschnitte per Kontrollkästchen; mindestens ein Statusabschnitt bleibt sichtbar. Ziehen Sie mit dem Zeiger über diese Kontrollkästchen, um mehrere auf einmal umzuschalten.
3. Ziehen Sie rechte Panel-Tabs zum Umordnen. **Zurücksetzen** stellt integrierte Layoutauswahlen wieder her.

Ordnen Sie jeden Statusabschnitt per Ziehen an seinem Griff oder mit den Tasten Auf/Ab um. Sichtbarkeit und Reihenfolge bleiben beim Neuladen erhalten.

Status enthält Tokeninformationen, Berechtigungen, Anbieternutzung, Hintergrund-Shells, MCP und Plugins. Solange die Unterhaltung ein [Ziel](conversations.md#goal) hat, zeigt eine Zielzeile über diesen Abschnitten es an; diese Zeile ist kein Abschnitt und lässt sich weder ausblenden noch verschieben. Ausblenden deaktiviert keinen Dienst und widerruft keine Rechte. Schmale Layouts schließen Panels, die nicht mehr passen, statt die Unterhaltung einzuengen; ein dort geöffnetes Panel schwebt über ihr, und ein schwebendes Panel zu öffnen schließt das andere.

Das integrierte Layout gilt für das Fenster. Das [Kästchen Missionen](missions.md#activation) ändert auch die globale Plugin-Aktivierung und wird beim Ziehen über Kästchen übersprungen. Erweiterungskästchen aktivieren Code in allen Projekten dieser Konfiguration. **Zurücksetzen** ändert keine Erweiterungszustimmung. Siehe [Panel-Erweiterungen](extensions.md).

## Verlaufsdetails und Eingabegröße {#transcript-composer}

1. Öffnen Sie **Chat**, um Standarddetails des Verlaufs zu wählen. Vorgaben sind **Nichts**, **Minimal**, **Ausgewogen** und **Alles**; Einzeländerungen erzeugen **Benutzerdefiniert**.
2. Legen Sie den **Standardzustand** jeder Zeile fest (**Ausgeblendet**, **Eingeklappt** oder **Erweitert**), oder verwenden Sie das Popup **Nachrichteninhalt** der Unterhaltung mit denselben Einstellungen. Bei **Werkzeuggruppen** zeigt **Deaktiviert** jeden Aufruf auf einer eigenen Karte; **Eingeklappt** und **Erweitert** legen den Anfangszustand der Gruppen fest.
3. Aktivieren Sie unter **Allgemein** nach Bedarf **Nachrichten-Zeitleiste anzeigen**, **Pfeile für erste/neueste Nachricht unter der Zeitleiste anzeigen**, **Diffs von Tool-Aufrufen geteilt anzeigen** und **Gesendete Prompts in die Warteschlange stellen** (Prompts, die während der Arbeit einer Sitzung gesendet werden, einreihen statt sie einzuschieben).
4. Ändern Sie die Größe des Eingabefelds über dessen Größensteuerung; lange Entwürfe scrollen im Feld.

Die Timeline hat eine Markierung für jede Antwort, jeden Denkprozess, jedes Werkzeug, jede Komprimierung und jeden Systemkontext, die das Gespräch zeigt, in derselben Reihenfolge. Ihre Markierungen folgen **Nachrichteninhalt**: Werden dort ein Werkzeugtyp, Denkprozesse oder Systemnachrichten ausgeblendet, verschwinden auch ihre Markierungen, außer bei einem Werkzeug mit offener Berechtigung, und **Nichts** blendet alle Werkzeugmarkierungen aus. Sichtbarkeits- und Aufklappeinstellungen ändern nur die Darstellung. Sie entfernen keine gespeicherten Werkzeuge/Denkprozesse und komprimieren keinen Modellkontext. Destruktive Vorgänge siehe [Verlauf und Bereinigung](history.md).

Beim manuellen Ändern der Eingabehöhe zählt die Höhe der Unterhaltung ohne Bildschirmtastatur: mindestens 8 % mit einer Untergrenze von 44 Pixeln, höchstens 60 %. Ein schmales Layout oder langer Text erhöhen diese Grenzen nicht. Bei geöffneter Tastatur kann das Feld vorübergehend kleiner werden, damit Bedienelemente und Nachrichten erreichbar bleiben. Das gespeicherte Höhenverhältnis bleibt dabei unverändert. Eine aufgeklappte Berechtigung/Frage minimiert das Eingabefeld vorübergehend, ohne gespeicherte Höhe oder Entwurf zu ändern. Klappen/erledigen Sie die Anfrage, um Größenänderung fortzusetzen.

## Benachrichtigungen und Abzeichen {#notifications}

Bei einem Projekt-Tab auf einem anderen CodeNomad-Server enthalten Benachrichtigungen den Servernamen. **Unterhaltung anzeigen** öffnet genau dieses Projekt und diese Unterhaltung; beim Trennen des Servers werden seine Hinweise entfernt.

Die Komprimierung technischer Missionssitzungen bleibt stumm.

1. Öffnen Sie **Benachrichtigungen**. Markieren Sie für jede Art von Benachrichtigung, wo sie erscheint: **Auf dem Bildschirm** (eine vorübergehende Blase), **Verlauf** (im Benachrichtigungsverlauf der Glocke in der Tab-Leiste aufbewahrt) und **System** (eine Betriebssystembenachrichtigung). Ziehen Sie über eine Zeile oder Spalte von Kästchen, um mehrere auf einmal einzustellen.
2. Das Markieren eines **System**-Kästchens fragt bei Bedarf nach der Berechtigung. Unter **Systembenachrichtigungen** fragt **Berechtigung anfordern** erneut, solange die Berechtigung fehlt.
3. Aktivieren Sie **Benachrichtigen, wenn die App im Fokus ist**, um Systembenachrichtigungen auch zu erhalten, während dieses Fenster im Fokus ist. Sonst erscheinen sie, sobald es nicht im Fokus ist, auch wenn es geöffnet auf dem Bildschirm bleibt.

Standardmäßig gehen **Eine Sitzung wartet auf Ihre Antwort** und **Eine Sitzung ist beendet** nur an System, damit sich vorübergehende Sitzungszustände nicht im Verlauf stapeln; sie betreffen Hauptsitzungen, keine Subagenten, und eine Sitzung, die Sie selbst stoppen, wird nicht gemeldet. Fehler erscheinen unabhängig von der Tabelle immer auf dem Bildschirm und im Verlauf, und kurze Fortschrittsmeldungen bleiben nur auf dem Bildschirm.

Browser-/OS-Berechtigung gehört zum Gerät und zur Anwendungs-Origin; eine gespeicherte Einstellung kann Ablehnung nicht übersteuern. Aktivieren Sie bei Blockade Benachrichtigungen in Browser-/OS-Einstellungen und kehren Sie hierher zurück. Nicht unterstützte Umgebungen, einschließlich der Android-App, lassen die Spalte **System** und **Benachrichtigen, wenn die App im Fokus ist** deaktiviert (In-App-Benachrichtigungen und Verlauf funktionieren weiterhin).

Die ungelesene Glocken-/Verlaufszahl, die nur an den Verlauf geleitete Benachrichtigungen zählt, steuert Browser-Favicon-Punkt und natives App-Abzeichen. Das Anzeigen einer Unterhaltung markiert ihre Benachrichtigungen als gelesen. Unter **App-Symbol** zählt das Symbol mit **Status der Unterhaltungen anzeigen** stattdessen Unterhaltungen, die auf eine Antwort warten oder fertig und noch nicht angesehen sind; unter Windows zeigt die Taskleistenschaltfläche zusätzlich einen gelben Balken, solange eine wartet, und einen laufenden Balken, solange eine arbeitet.

Wenn das System Benachrichtigungsaktionen unterstützt, zeigt ein Klick auf die Benachrichtigung die Unterhaltung an, sofern sie noch geöffnet ist. Ob das Fenster in den Vordergrund kommt, hängt von der Desktop-Umgebung ab.

In einem unterstützten HTTPS-Browser oder einer installierten Web-App (fügen Sie CodeNomad unter iOS zuerst zum Home-Bildschirm hinzu) können Sie unter **Push-Benachrichtigungen** Web-Push-Meldungen im Hintergrund für **Direktnachrichten**, **Eingabe erforderlich** und **Sitzung abgeschlossen** aktivieren. Push-Meldungen zeigen nur generische Beschriftungen ohne Nachrichtentext oder Sitzungs-IDs; beim Öffnen wird nach der Authentifizierung der betreffende Direktnachrichten-Thread oder die betreffende Unterhaltung angezeigt, und beim Entkoppeln oder Widerrufen des Geräts wird das Abonnement automatisch beendet.

## Erweiterte Optionen {#advanced}

Klicken oder tippen Sie auf das **i** neben einem deaktivierten Schalter, um den Grund anzuzeigen. Der Konfigurationseditor nennt bei JSON-/JSONC-Syntaxfehlern die Zeile; Speichern bleibt möglich.

Für Konfigurationsdateien muss eine Verbindung zu einem laufenden OpenCode-Dienst bestehen. Bei einem Konflikt oder einem möglicherweise unvollständigen Schreibvorgang behält CodeNomad Ihren Entwurf. Kopieren Sie die gewünschten Änderungen, bevor Sie die Datei neu laden. Ältere Server können speichern, ohne auf Änderungen am Datenträger zu prüfen. Geht die Antwort eines älteren Servers verloren, kann ein neuerer Client den Speichervorgang nicht bestätigen, da der Server weder den aufgelösten Pfad noch den Inhalts-Hash liefert.

1. Öffnen Sie **Erweitert**.
2. Aktivieren oder deaktivieren Sie nur die benötigten Optionen; jede Änderung wird über die CodeNomad-Einstellungen gespeichert. Um die Ausführungsumgebung der Sitzung zu ändern, klappen Sie die eingeklappte Gruppe **Umgebungsvariablen** am Ende auf.

| Option | Wirkung und Vorsicht |
| --- | --- |
| Automatische Bereinigung leerer Sitzungen | Beim Erstellen einer Sitzung werden leere Sitzungen im aktuellen Projekt bereinigt. Tabs anderer Server behalten ihren Navigationsverlauf. Lassen Sie die Option aus, um leere Sitzungen zu behalten. |
| Statusanzeigen von Unteragenten beibehalten | Behält ungesehene Inaktivitätsmarkierungen bis zur Ansicht, statt sie nach fünf Sekunden auszublenden. |
| Vorhandenes Fenster beim zweiten Start fokussieren | Nur nativer Desktop; ändert Zweitstartverhalten, nicht Tab-Erstellung. |
| Anbieterguthaben | Zeigt zusätzliche Guthaben unter Nutzung; kauft keine Guthaben und wechselt keine Konten. |
| Reine Leerraumänderungen ausblenden | Lässt nicht gestagte reine Leerraum-/Zeilenende-Dateien in Änderungen und Sammelaktionen weg; gestagte bleiben sichtbar. Siehe [Dateien](files.md). |
| .gitignore-Dateien beachten | Standardmäßig aus. Aktiviert blendet von Git ignorierte Dateien und Ordner im Dateipanel (Arbeitsbereich) und in der `@`-Dateisuche aus; `.ignore`-Regeln (einschließlich `!`-Negationen) gelten immer für die `@`-Suche. Siehe [Dateien](files.md). |
| Lange Assistentenantworten anhalten | Stoppt automatisches Folgen, wenn eine gestreamte Antwort über die Ansicht hinauswächst. |
| Umgebungsvariablen | Serverseitig vor jedem Prompt/Sitzungsbefehl angewandt; Lesen aktualisiert keine bereits laufende Ausführung. Siehe [OpenCode-Einrichtung](opencode.md). |

Tastaturkonfiguration siehe [Tastenkürzel](shortcuts.md). Unter **Sprache** finden Sie [Diktat, Wiedergabe und Gespräch](voice.md). Startwiederherstellung und Desktop-Datenprofile behandelt [Desktop-Fenster und Daten](desktop.md).
