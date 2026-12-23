# Missionen

Eine Mission verbindet ein Ziel, eine Koordinator-Unterhaltung, Aufgaben und Ergebnisse. Öffnen Sie **Missionen** im rechten Panel.

Der Tab **Missionen** erscheint, wenn der aktuelle Arbeitsbereich ihn unterstützt. Falls die Liste nicht geladen wird, wählen Sie **Erneut versuchen**.

## Missionen ein- oder ausblenden {#activation}

Aktivieren Sie unter **Rechtes Panel anpassen** das Kästchen **Missionen**, um den Tab einzublenden. Deaktivieren Sie es und bestätigen Sie, um ihn auszublenden. Das schaltet Missionen auch auf dem verbundenen CodeNomad-Server aus: Agenten verlieren die Missionswerkzeuge, und keine Runde und kein geplanter Lauf startet, bis Sie das Kästchen wieder aktivieren. Inzwischen ausgefallene Läufe werden dann einmal nachgeholt. Nichts wird gelöscht oder pausiert. Schlägt die Änderung fehl, bleibt die gewählte Sichtbarkeit erhalten. **Zurücksetzen** ändert nur das Layout.

## Eine Mission erstellen {#create}

Gekoppelte Clients verwenden dasselbe Formular und dieselben Bedienelemente.

Wählen Sie **Mission erstellen**, um das Formular zu öffnen. Es ersetzt den Baum, bis Sie **Erstellen** oder **Abbrechen** wählen. Eine bestätigte Erstellung wählt die Mission aus; wird sie abgelehnt, bleibt das Formular bearbeitbar.

Bitten Sie einen Agenten in jeder Projektunterhaltung, auch einen Unteragenten oder geplanten Lauf, eine separate einmalige oder geplante Mission vorzubereiten. Seine Unterhaltung bleibt unverändert; standardmäßig wird eine neue Koordinator-Unterhaltung erstellt. Halten Sie das zuständige CodeNomad-Backend verfügbar. **Automatisch starten** erlaubt den ersten Start dieser neuen Mission; die Wiederherstellung liest das ursprüngliche Ergebnis. Agenten können außerdem die geplanten Missionen dieses Projekts auflisten, speichern, pausieren, fortsetzen und löschen, auch die im Editor erstellten. Unbestätigte Aktionen behalten ihre ursprüngliche Anfrage zur schreibgeschützten Statusabfrage.

### Konfiguration {#saved-briefs}

Agenten können aus jeder zugehörigen Unterhaltung alle Missionen des Projekts lesen, auch Ihre. Schreibgeschützte Ansichten zeigen Aufgaben, Ergebnisse, Bereinigung, geplante Durchläufe und Quellenauswahl; das Lesen startet oder wiederholt keine Arbeit.

Agenten können die Zeitplanung prüfen, ihre Einstellungen unter Beibehaltung eines ausdrücklichen OFF vorbereiten und bestätigte Teiländerungen mit der ursprünglichen Anfrage fortsetzen.

Bei einmaligen Missions können Agenten starten, fortsetzen, sanft pausieren, sofort unterbrechen, stoppen, bearbeiten, löschen, die Koordination nach einem Fehler fortsetzen oder einen fehlenden Bericht anfordern. Das gilt auch für Ihre Missions, mit denselben Zulassungs- und Revisionsprüfungen wie im Panel. Beim Löschen gilt Ihre Einstellung für verwaltete Sitzungen, sofern Sie nichts anderes angeben. Unbestätigte Aktionen und Bereinigungen behalten ihre ursprüngliche Identität; vor dem ausdrücklichen Fortsetzen einer bestätigten Teilaktion lesen Agenten den gespeicherten Status.

**Konfiguration** lädt gespeichertes Ziel, Notizen, Playbook und Profile. Der Name wird zum bearbeitbaren Titel. Prüfen Sie die Felder.

Agenten können Konfigurationen lesen, speichern, ersetzen oder umbenennen, entfernen und reparieren sowie die Anweisungen einer bestehenden Mission speichern. Sie können globale oder Playbook-spezifische Profilstandards ändern, Vererbung wiederherstellen, ungültige Einstellungen zurücksetzen und die Einstellung zum Löschen von Aufgabenunterhaltungen ändern. Bibliothek und Einstellungen gelten für alle Projekte des CodeNomad-Profils. Die Unteragententiefe des Projekts unterstützt 1–10 oder **Erben**, einschließlich der Reparatur eines leeren Konfigurationsblocks. Jede Änderung prüft den zuletzt gelesenen Wert und bewahrt zwischenzeitliche menschliche Änderungen.

**Konfiguration speichern** unten neben **Abbrechen** und **Erstellen** benennt und speichert eine wiederverwendbare Konfiguration. Sie enthält **Automatisch starten**; die Zeitplanung wird getrennt gewählt. Öffnen Sie über das Zahnrad der Missionsansicht die **Einstellungen** und wählen Sie **Missionen** für die Konfigurationsbibliothek. Beim Entfernen einer Konfiguration bleiben bestehende Missionen und Unterhaltungen erhalten.

Um eine gespeicherte Konfiguration zu ersetzen, verwenden Sie ihren Namen und wählen **Ersetzen**. Tragen mehrere Konfigurationen diesen Namen, laden Sie zuerst die gewünschte. Mit einem neuen Namen speichern Sie eine Kopie, solange in der Bibliothek Platz ist.

### Ziel, Titel und Notizen {#mission-instructions}

- **Ziel**: Das gewünschte Ergebnis und seine Prüfung.
- **Titel**: Name im Baum. Bei einer leeren Mission stammt er aus dem ersten Satz des Ziels (bis 60 Zeichen) und ist bearbeitbar.
- **Notizen**: Optionaler Kontext, Einschränkungen oder zusätzliche Anweisungen für die Agenten.

### Optionen und Playbook {#playbooks}

**Playbook** wählt die Arbeitsweise; [Playbooks](playbooks.md) beschreibt Rollen und Schritte. Auswahl: Flexible Mission, Fehlersuche, Erkundung, Produktumsetzung, Zwei Modelle vergleichen.

Native Berechtigungen gelten weiterhin. Commits, Pushes, Pull Requests und Änderungen an Tickets benötigen einen ausdrücklichen Auftrag für diese Handlung im Ziel oder in den Notizen.

### Tiefe der Unteragenten {#profiles}

**Tiefe der Unteragenten** gilt für alle OpenCode-Unterhaltungen des Projekts. **Erben** oder 1–10 wird sofort gespeichert. Das **ⓘ** zeigt beobachtete effektive Tiefe, Berechtigungen und Konfigurationspfade. Wenn die wirksame geerbte Tiefe bekannt ist, zeigt die Auswahl **Erben ({depth})**.

Die Informationen zur Unteragententiefe nennen die wirksame Quelle unter **OpenCode-Konfigurationsdatei:**.

Eine Projekttiefe erlaubt außerdem Unteragenten, innerhalb dieser Tiefe selbst zu delegieren, und überschreibt dabei unterstützte General-Beschränkungen anderer Konfigurationsdateien. **Erben** entfernt die hinzugefügte Regel. Speichern lädt OpenCode nicht neu und ändert keine laufenden Unterhaltungen.

### Agenten und Modelle {#agents-models}

Klappen Sie **Agenten und Modelle** auf, um je Rolle eine Zeile mit **Agent** / **Modell** / **Denken** zu bearbeiten. Eingeklappt zeigt die Zusammenfassung weiterhin die gewählten Optionen. Beim Erstellen gelten zunächst die Vorgaben aus **Einstellungen → Missionen**; Änderungen im Formular gelten für diese Mission.

Legen Sie Vorgaben für **Alle Missionen** oder ein bestimmtes Playbook fest. Jede Änderung wird sofort gespeichert. Die Modelllisten folgen den Sichtbarkeits- und Favoriteneinstellungen der Auswahlliste in der Unterhaltung; ein gespeichertes Modell außerhalb der Liste bleibt ausgewählt.

**Zwei Modelle vergleichen** benötigt unterschiedliche Modelle für A und B. Eine andere Denken-Stufe reicht nicht. Der Gutachter verwendet ohne eigene Auswahl das Koordinatormodell; A oder B als Gutachter kann verzerren.

[Die Zeitplanung einer Mission](missions.md#native-scheduling) erfordert einen explizit gewählten Agenten und ein Modell für den Koordinator und jede Playbook-Rolle.

### Automatisch starten {#automatic-start}

**Automatisch starten** steht außerhalb der Zeitplanung und ist standardmäßig aus. Ausgeschaltet erstellt es eine pausierte Mission für späteres ▶ Starten. Eingeschaltet fordert es den Start nach bestätigter Erstellung mit den üblichen Prüfungen und automatischer Vorbereitung der Zeitplanung an.

Ist der automatische Start einer einmaligen Mission unbestätigt, wählen Sie vor einem erneuten Versuch **Status prüfen** bei der erstellten Mission.

### Autonomie des Koordinators {#coordinator-goal}

Missionen laufen ohne Rundenlimit, solange Aufgaben vorankommen. Der Koordinator wartet auf Berichte der Untermissionen und pausiert nach fünf Runden ohne Fortschritt. Über die Missionssteuerung fortsetzen. Eine Mission, der nur geplante Untermissionen bleiben, bleibt ohne neue Runden aktiv.

## Zeitplanung {#daily-schedules}

Eine Mission mit wiederkehrendem Zeitplan oder Ereignis bleibt eine einzige Zeile der Liste: Jeder Start ersetzt den vorherigen in derselben Koordinator-Unterhaltung und wartet, solange der vorherige noch aktiv ist. Ihr Detail zeigt **Starten, wenn**, **Gewünschter Zustand**, die nächste Aktivierung oder Prüfung, **Gestartete Durchläufe** und **Frühere Läufe** (Datum und Ausgang von bis zu 20 früheren Starts, mit dem Grund unter fehlgeschlagenen Läufen, sofern aufgezeichnet). Ist **Automatisch starten** aus, wird sie pausiert erstellt. **Ausgewählte Mission bearbeiten** öffnet einen Editor direkt im Panel; beim nächsten Start gelten die gespeicherten Änderungen. **Ausgewählte Mission löschen…** entfernt zuerst ihre Zeitplanung. Über die [Symbolleiste](#controls-recovery) können Sie die Mission pausieren, fortsetzen oder stoppen.

### Kriterien {#native-scheduling}

Wählen Sie im Erstellungsformular unter **Starten, wenn** die Schaltfläche **Zeitplan**. Das erste Kriterium ist **Zeitplan** und startet mit **Jeden Tag** um `09:00` (`0 9 * * *` unter **Cron-Ausdruck**).

Wählen Sie eine Wiederholungsvorlage (**Jeden Tag**, **Alle N Stunden**, **Alle N Minuten**, **Ausgewählte Wochentage** oder **Tag jedes Monats**), um **Cron-Ausdruck** auszufüllen, oder bearbeiten Sie **Cron-Ausdruck** direkt (**Erweitert (cron)**). **Tag jedes Monats** überspringt Monate, die den gewählten Tag nicht haben. **Gespeicherte Zeitzone (IANA)** wird bei einem Zeitplan immer angezeigt und verwendet zunächst die erkannte lokale Zeitzone oder `UTC`, falls keine erkannt wird. **Einmal, an einem Datum** startet die Mission ein einziges Mal, am eingegebenen **Datum** zur eingegebenen Uhrzeit in der Zeitzone des Zeitplans; diese Vorlage lässt sich nicht mit einer Ereignisbedingung kombinieren.

**Kriterium hinzufügen** fügt eine weitere Zeitplan-Zeile hinzu. Über die Typauswahl einer Zeile wechseln Sie zwischen **Zeitplan** und Ereigniskriterien; ein Typwechsel setzt die Felder der Zeile zurück. Mit ↑ und ↓ sortieren Sie die Zeilen, mit dem Papierkorb entfernen Sie eine Zeile. Behalten Sie mindestens ein Kriterium.

Die Zeitplanung läuft, solange der CodeNomad-Server läuft und OpenCode verfügbar ist.

### Ereignisse und Kombinationen {#scheduling-conditions}

Drücken Sie bei **Repository-Aktivität** die Anbieter-Schaltfläche, um GitHub, GitLab und Gitea durchzugehen, und die Ereignis-Schaltfläche für geöffnete oder zusammengeführte Pull-/Merge-Requests und neue Issues. Geben Sie unter **Git** den Hostnamen und unter **Repository** `owner/repository` ein. **Autor (optional)** akzeptiert Namen wie `dependabot[bot]`.

Forge-Prüfungen verwenden `gh`, `glab` oder `tea` auf dem Computer, auf dem der CodeNomad-Server läuft, auch wenn alle Fenster geschlossen sind. Öffentliche Repositorys sind anonym zugänglich; selbst gehostete Dienste erfordern eine CLI-Anmeldung bei diesem Host. Separate GitHub-Kriterien decken neue Pull-Requests, Issues, Benachrichtigungen und Dependabot-Warnungen ab. Benachrichtigungen und Warnungen nutzen angemeldetes `gh` mit [Benachrichtigungszugriff](https://docs.github.com/en/rest/activity/notifications) bzw. [Lesezugriff auf Warnungen](https://docs.github.com/en/rest/dependabot/alerts). Der Lesestatus bleibt erhalten; behobene oder verworfene Warnungen werden erfasst. Lassen Sie **GitHub-Repository (optional)** für Benachrichtigungen des gesamten Kontos leer.

Geben Sie bei **Neue Commits auf einem lokalen Branch** unter **Repository** den lokalen Repository-Ordner und unter **Branch** den Branch-Namen ein. Bei **Neue Commits auf einem Remote-Branch** wechseln Sie zum gewünschten Anbieter und füllen **Git**, **Repository** (`owner/repository`) und **Branch** aus. Geben Sie bei **Änderung expliziter Dateien** unter **Relative Dateipfade (einer pro Zeile)** genau einen relativen Pfad zum Projekt ein. Das einzeilige Feld entfernt eingefügte Zeilenumbrüche. Fügen Sie für jede Datei ein eigenes Kriterium hinzu.

- **oder**: Verbindet benachbarte Zeitpläne oder Ereignisse.
- **wenn**: Macht Ereignisse nach einem Zeitplan zu Bedingungen. Zum geplanten Zeitpunkt muss sich eines seit dem gespeicherten Prüfpunkt dieses Zeitplans geändert haben.

Im Formular erstellte reine Ereignis-Zeitpläne prüfen führende Ereignisse alle 15 Minuten (gespeicherte Zeitpläne können einen anderen Takt verwenden). Die erste geplante Prüfung legt die Referenz fest, sodass Änderungen vor dieser Prüfung ohne Start in die Referenz einfließen; der Prüfpunkt rückt vor, sobald ein Start ausgelöst wird, sodass ein fehlgeschlagener Start für dasselbe Ereignis nicht erneut ausgelöst wird. Durchläufe überlappen nicht.

### Zähler und Verlauf {#scheduling-limits}

Unter **Koordinator-Sitzung** ist **Neue Sitzung** die Vorgabe. Eine programmierte Mission nutzt bei jedem Start dasselbe Gespräch. Unter **Vorhandene Sitzung** wählen Sie ein geeignetes Hauptgespräch aus dem geöffneten Checkout aus; die Mission verwendet die Location dieses Gesprächs. Jeder Start verwendet das Koordinatorprofil und behält Verlauf und Berechtigungen bei. Die Missionssteuerung wirkt auch auf bereits laufende Arbeit in diesem Gespräch. Mehrere Missionen können dasselbe Gespräch nutzen: Sie arbeiten dort nacheinander. Wird ein Start fällig, während der vorherige noch arbeitet oder pausiert ist, wartet er auf dessen Ende.

Sie können einen Agenten bitten, den Zeitplan mit seiner aktuellen Stamm-Unterhaltung vorzubereiten. Die Durchläufe warten, bis die Unterhaltung inaktiv ist.

Ein gespeicherter Zeitplan, den der Editor nicht darstellen kann, bleibt unter **Gespeicherte Zeitplanung**, bis Sie ihn ausdrücklich ersetzen. Eine gespeicherte Mission mit Enddatum, Startlimit oder Token-Budget kommt pausiert zurück, und ihre Notizen nennen die Grenzen, die nicht mehr gelten.

Wählen Sie für eine sofortige Mission unter **Verfolgte Gespräche** die Schaltfläche **Gespräch hinzufügen** und dann eine Unterhaltung. Ändern Sie vor **Starten** bei Bedarf die Auswahl oder entfernen Sie sie mit ×.

Die Prüfung eines Remote-Branches liest das eingegebene Repository direkt, ohne lokalen Fetch. Mehrere Commits zwischen zwei Prüfungen lösen einen einzigen Durchlauf aus.

## Baum und Ergebnisse {#tracking}

Der Pfeil klappt die Aufgaben einer Mission ein oder aus. Ein Klick auf eine Zeile wählt die Mission oder Aufgabe aus; ihre Aktionen bleiben in der Kopfzeile. Eine Mission ohne Aufgaben hat keinen Pfeil. **Missionen filtern** filtert die Missionen schon beim Laden, die neuesten zuerst.

Das Auge schaltet **Zusammenfassung** im zentralen Lesebereich um und folgt bei aktivierter Ansicht Ihrer Auswahl. Wählen Sie die Mission und **Unterhaltung öffnen**, um zum Koordinator zu wechseln. Wählen Sie eine Aufgabe und, sofern verfügbar, **Unterhaltung der Aufgabe öffnen**, um zu ihrer Unterhaltung zu wechseln. Auch der Unterhaltungsmodus folgt Ihrer Auswahl. Jeder Modus deaktiviert den anderen. Klicken Sie erneut auf die aktive Schaltfläche, um die automatische Anzeige zu beenden. **Weitere Aktionen** (⋯) enthält die verfügbaren Befehle zum Unterbrechen, Speichern der Konfiguration und Bearbeiten.

Oben im Lesebereich zeigt **Knotenansicht** die Mission als Graph: ein Knoten pro Aufgabe, mit einem Pfeil von jeder Aufgabe zu den Aufgaben, die von ihr abhängen. Aufgaben ohne Verbindung zu anderen stehen am Ende. Knoten erscheinen und ändern ihren Status, während die Mission läuft. Klicken Sie auf einen Knoten, um die Aufgabe zu lesen, oder auf den Knoten einer Untermission, um deren eigenen Graphen zu sehen. Von einer Aufgabe bringt Sie **Knotenansicht** zum Graphen zurück. Die Ansicht ändert nichts an der Mission.

Auswahl, aufgeklappte Abschnitte und Leseansicht gehören zu jedem Projekt-Tab und werden mit ihm wiederhergestellt. Mehrere Tabs desselben Projekts können unterschiedliche Berichte lesen oder in einem einen Bericht und im anderen die Unterhaltung, eine Datei oder eine Webvorschau bereithalten. Das Öffnen oder Schließen einer Leseansicht ändert nur diesen Tab; Missionsarbeit und Lesebestätigungen abgeschlossener Ergebnisse bleiben innerhalb des Fensters gemeinsam.

Missionen und die Aufgaben der ausgewählten Mission werden automatisch geladen. Schlägt die Aktualisierung fehl, bleibt die letzte Liste sichtbar. Wählen Sie **Erneut versuchen**.

### Farben und Zustände {#status-colours}

Die Flagge zeigt den Missionszustand, der Chevron den Handlungsbedarf ihrer Aufgaben. Wiederkehrende Einträge haben ein Wiederholungssymbol.

| Farbe und Form | Bedeutung |
| --- | --- |
| Rot | Eine Frage oder Berechtigung braucht Ihre Antwort. Wählen Sie die Mission oder Aufgabe, um den Anfragenbereich zu öffnen. |
| Gelb | Laufende native Arbeit wurde beobachtet. |
| Orangefarbenes Pausensymbol | Pausiert bis zur Fortsetzung. |
| Orangefarbenes Warndreieck | Unterbrochen; eine Aktion setzt die Arbeit fort. |
| Grün | Eine Mission, Aufgabe oder ein erfolgreicher geplanter Lauf wartet in diesem Fenster auf Prüfung. |
| Sanduhr in Akzentfarbe | **Wartet auf geplanten Durchlauf**: Der nächste Startzeitpunkt ist bestätigt. Die Farbe folgt der Palette. |
| Akzentsymbol allein | Vorbereitete Mission oder noch nicht gestartete Aufgabe. |
| Neutral | Abschluss wurde geprüft oder Zeitplan gestoppt. Lesen Sie den Statustext. |

Auswahl oder Klick/Streichen über grüne Aufgabensymbole bestätigt Ergebnisse; das Chevron-Menü bietet **Als gelesen markieren**. Bei **Erfolgreicher Durchlauf zum Ansehen** wählen Sie die wiederkehrende Zeile im aktiven Fenster ausdrücklich aus oder nutzen **Als gelesen markieren**. Bei aktiver Zeitplanung kehrt das Symbol zum Warten zurück, sonst zu neutral. Neue Ergebnisse in einer bereits ausgewählten Zeile bleiben ungelesen.

Zurückgezogene Aufgaben bleiben im Verlauf.

### Fragen und Entscheidungen {#questions}

Der Koordinator soll Fragen selbst klären und seine Entscheidungen festhalten. Er darf Sie einmal vor der ersten Aufgabe einer einmaligen Mission fragen, danach nur, wenn Ihr Ziel oder Ihre **Notizen** es verlangen. Antworten Sie im Unterbrechungsdock. Wählen Sie eine Entscheidungsaufgabe, um den Ausgang und die **Zusammenfassung** sowie gegebenenfalls **Empfohlene nächste Schritte** und **Nachweise** zu lesen. Eine abgeschlossene Aufgabe ohne aktuellen Bericht zeigt **Erledigt** und, falls vorhanden, **Hinweis des Koordinators**. Siehe [Playbooks](playbooks.md).

### Fortschritt und Zusammenfassung {#briefings}

Öffnen Sie **Zusammenfassung** im zentralen Lesebereich, um erfasste Ergebnisse, gemeldete Hindernisse und die Abschlusszusammenfassung des Koordinators zu lesen, oder wählen Sie **Unterhaltung öffnen**, um dem Koordinator direkt zu schreiben.

## Kontext und Ergebnisse {#context-flow}

Neue Missionen und Durchläufe haben eigene Pläne. Übertragen Sie nützliche Ergebnisse ins Ziel oder in Notizen.

### Frühere Unterhaltungen suchen {#context-search}

Bei laufendem CodeNomad können Agenten gespeicherte Projektunterhaltungen suchen. Bitten Sie darum, wenn frühere Schlussfolgerungen wichtig sind; vollständiger Kontext wird nicht automatisch geerbt.

## Schließen und Neustarts {#lifetime}

Ein Projekt oder alle Fenster zu schließen stoppt Missionen nicht: Der CodeNomad-Server führt ihre Runden und Zeitpläne weiter. Stoppt der Server selbst, beendet ein bereits arbeitender Agent seine Runde, und die Missionen laufen weiter, sobald der Server zurück ist; inzwischen ausgefallene geplante Läufe werden einmal nachgeholt. Was Sie pausiert oder gestoppt haben, bleibt so.

Wenn Sie zu einer CodeNomad-Version zurückkehren, in der Missionen noch nicht im Server liefen, kommen sie im Stand der Aktualisierung zurück, normalerweise pausiert: Prüfen Sie sie und setzen Sie diejenigen fort, die weiterlaufen sollen.

Eine laufende einmalige Mission weist ihre Aufgaben weiter zu und stellt deren Berichte zu, auch wenn kein CodeNomad-Fenster das Projekt geöffnet hat. In CodeNomad geänderte Umgebungsvariablen und Berechtigungseinstellungen gelten für diese Unterhaltungen wieder, sobald das Projekt geöffnet ist.

## Pause, Stopp und unbestätigte Aktionen {#controls-recovery}

⏸ **Pausieren** lässt aktive Unterhaltungen ihre laufenden Schritte abschließen. Neue Schritte und geplante Starts warten, bis Sie ▶ **Fortsetzen** wählen. **Jetzt unterbrechen** fordert eine sofortige Unterbrechung an. Werkzeugwirkungen können nach einer Unterbrechung fortbestehen; prüfen Sie Teilergebnisse.

■ **Mission endgültig stoppen** beendet nach Bestätigung den laufenden Durchlauf und setzt den Status der Mission auf **Gestoppt**. Bei einem geplanten Durchlauf werden auch die aktiven Zeitpläne entfernt und alle weiteren Starts abgesagt.

Zwischen Durchläufen entfernt ■ **Zeitplanung endgültig stoppen** nach Bestätigung den Zeitplan. Die Mission bleibt in der Liste.

Behalten Sie unbestätigte Originalanfragen: Solange die Ansicht eines nativen Zeitplans oder der Editor geöffnet ist, liest CodeNomad sie automatisch erneut bis zur Klärung und wiederholt nur eine exakt aufgezeichnete Teilvorbereitung selbstständig. Nutzen Sie **Status prüfen** für Steuerungen einmaliger Missionen und **Missionskarte aktualisieren** für eine gewöhnliche einmalige Erstellung, wenn angeboten; erstellen Sie keine Ersatzaktion.

Nach Unterbrechung oder Fehler kann eine einmalige Mission **Unterbrochene Mission wiederherstellen** anbieten. Bei geeigneten Aufgaben lässt sich ein fehlender Bericht anfordern.

## Bearbeiten, löschen und Unterhaltungen bereinigen {#cleanup}

Die Aufgabenunterhaltungs-Bereinigung ist eine Option einmaliger Missionen. Das Löschen nativer Zeitpläne erhält ihre Unterhaltungen.

Wählen Sie **Weitere Aktionen → Ausgewählte Mission bearbeiten**. Das Erstellungsformular zeigt Titel, Ziel, Notizen, übergeordnete Mission, Playbook, Agenten, Modelle und Denkstufen. Sie können Zeitpläne hinzufügen, ändern oder entfernen und zwischen Durchläufen den automatischen Start steuern. Die Unterhaltung des Koordinators bleibt erhalten. Speichern aktualisiert dieselbe Mission.

Arbeit vor dem Löschen stoppen. Eine einmalige Mission wird nach einer Rückfrage entfernt; **Nicht mehr fragen** überspringt sie, bis Sie **Vor dem Löschen einer Mission nachfragen** unter **Einstellungen → Allgemein** wieder aktivieren. Zeitplan-Löschen schließt zuerst zukünftige Starts.

Um auch berechtigte Aufgabenunterhaltungen zu entfernen, aktivieren Sie **Beim Löschen einer Mission werden auch die Unterhaltungen ihrer Aufgaben gelöscht** in **Einstellungen → Missionen**. Unterhaltungen von Koordinatoren, wiederverwendete oder geteilte Unterhaltungen und Unterhaltungen mit ungeklärter Zuordnung bleiben erhalten. **Gespräche bereinigen** zeigt die ausstehende Bereinigung und Befehle für erneute Versuche an. Beim Entfernen einer gespeicherten Konfiguration bleibt die Mission erhalten.
