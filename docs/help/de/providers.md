# Anbieter und Konten

Anbieterauthentifizierung gehört zum verbundenen OpenCode-Dienst, nicht zum Browsergerät oder einem einzelnen CodeNomad-Projekt. Modellanzeige, Abonnementkontingente und Websuche haben unterschiedliche Geltungsbereiche.

## Modell- oder Suchanbieter verbinden {#connect}

1. Öffnen Sie einen Arbeitsbereich und dann **Einstellungen → Anbieter**. **Modelle** ist anfangs aufgeklappt; klappen Sie für Suchanbieter **Websuche** auf. **Bilder** enthält die Bildeinstellungen. **Sprache** die [Sprachanbieter](#voice).
2. Wählen Sie in dieser Gruppe zuerst **Anbieter auswählen**, dann **Verbinden**. Verwenden Sie bei einem bereits unten aufgeführten Modellanbieter **Konto hinzufügen** (+) in seiner Zeile, auch für die erste Verbindung.
3. Durchlaufen Sie bei einem Modellanbieter die angebotene native **Authentifizierungsmethode**: API-Schlüssel, OAuth oder Befehl. Verwenden Sie bei OAuth **Autorisierungsseite öffnen** und übermitteln Sie einen Autorisierungscode nur auf Aufforderung. Suchanbieter verbinden sich mit einem API-Schlüssel.
4. Prüfen Sie nach Abschluss die Zeile des konfigurierten Anbieters.

Reine Suchintegrationen erscheinen unter **Websuche**, nicht **Modelle**. Das Speichern der Authentifizierung wählt kein Modell und ändert keinen Standardsuchanbieter. API-Schlüssel und OAuth-Zugangsdaten speichert der aktive OpenCode-Server. Der Browser erhält Verbindungsmetadaten, keine gespeicherten Geheimnisse. Eine Verbindung aus Umgebungsvariablen ist hier schreibgeschützt: Ändern Sie deren zuständige Umgebung, statt sie hier trennen zu wollen.

Veröffentlichen Sie weder Autorisierungslink noch Code in Diagnosen.

## Konten auswählen und verwalten {#accounts}

1. Wählen Sie in der Anbieterzeile unter **Aktives Konto** gespeicherte Zugangsdaten.
2. Verwenden Sie **Konto hinzufügen**, um eine weitere Verbindung zu authentifizieren.
3. Wählen Sie zum Verwalten eines anderen gespeicherten Kontos dieses zuerst aus und verwenden Sie **Konto umbenennen** oder **Konto entfernen**. Umbenennen verwendet **Kontobezeichnung** und **Speichern**; **Konto entfernen** wirkt sofort, ohne Bestätigung.

Auswahl, Umbenennung und Entfernen betreffen diese Integration im gesamten OpenCode-Dienst einschließlich anderer Projekte und Clients. Das Entfernen von Zugangsdaten kann diesen Clients die Authentifizierung nehmen; es löscht keinen Unterhaltungsverlauf und widerruft nicht das externe Anbieterkonto. Umgebungsverbindungen lassen sich hier weder als beschreibbare gespeicherte Zugangsdaten auswählen noch entfernen.

### Grenzen automatischer Auswahl {#automatic-selection}

Bei mehreren gespeicherten Zugangsdaten einer unterstützten Integration aktiviert **Konto automatisch auswählen** die kontingentbasierte Auswahl vor Annahme des nächsten Prompts/benutzerdefinierten Befehls über CodeNomad. Die Einstellung gilt pro Integration in der CodeNomad-Konfiguration; eine daraus resultierende Kontoauswahl gilt dienstweit.

| Geeignete Integration | Geeigneter Kontotyp |
| --- | --- |
| OpenAI / Codex | Codex-Abonnementkonten mit Browser-/Geräte-OAuth, weder nutzungsabhängige OpenAI-Schlüssel noch die ChatGPT-Anmeldemethode, für die OpenAI keine Nutzungsdaten bereitstellt. |
| OpenCode Go | Go-Schlüssel oder OpenCode-Console-Anmeldung/-Schlüssel **nur für den Go-Anbieter**; kostenpflichtige Console-Modelle bleiben manuell. |
| Anthropic | OpenCodes Claude-Pro/Max-OAuth-Anmeldung, **nicht** die Claude-Code-Anmeldung. |
| Google | OpenCodes `gemini-cli`- oder `antigravity`-OAuth-Anmeldung (Antigravity erfordert ein hinterlegtes Projekt); Kontingente werden pro Modell oder Modellfamilie geprüft. |
| GitHub Copilot | OAuth mit lesbarem Premium-Anfragekontingent; Zugangsdaten für Enterprise-Endpunkte sind keine lesbaren Kandidaten. |
| Coding-Pläne | Schlüsselbasierte `zai-coding-plan`, `zhipuai-coding-plan`, `kimi-for-coding`, `minimax-coding-plan`, `minimax-cn-coding-plan`. |

Vor einem Prompt oder benutzerdefinierten Befehl und nach einer Ablehnung wegen des Kontingents wechselt CodeNomad nur von einem ausgeschöpften Konto weg. Am Ende jedes Schritts eines Zugs wechselt es auch dann, wenn ein Fenster des aktuellen Kontos zu 95 % genutzt ist, zu einem Konto unter 95 %. Gibt es keines, wird das aktuelle Konto aufgebraucht und dann das nächste mit Restkontingent verwendet. Ein Konto, das Sie selbst bei 95 % oder mehr wählen, bleibt aktiv, bis es ausgeschöpft ist. Codex, Copilot und Coding-Pläne benötigen einen nachweislich verfügbaren Kandidaten. Go, Console, Claude und Google können Kandidaten mit unbekanntem Kontingent verwenden, sofern sie nicht durch einen kürzlichen nativen Kontingentfehler als ausgeschöpft markiert sind. Solange drei oder mehr Unterhaltungen bei diesem Anbieter arbeiten, liegt die Schwelle bei 90 % statt 95 %.

Wenn kein geeignetes Konto mehr Kontingent hat, liest CodeNomad die Rücksetzzeit des ausgeschöpften Fensters aus der Nutzungsanzeige des Anbieters (sowohl für integrierte als auch für Plugin-Anbieter) oder aus der Fehlerantwort: Liegt die Rücksetzung innerhalb von 26 Stunden, plant es OpenCodes nativen Wiederholungsversuch für diesen Zeitpunkt (der laufende Zug bleibt erhalten, bis Sie ihn abbrechen); andernfalls beendet es wiederholte Versuche. Prüfen Sie nach einem Fehler den Sitzungszustand, bevor Sie einen Prompt, einen Befehl oder eine andere Aktion wiederholen.

Ist **Konto automatisch auswählen** aktiv, wechselt CodeNomad das Konto auch während der Pause, die OpenCode vor einem neuen Versuch einlegt. Die Pause behält ihre Dauer: Um das neue Konto sofort zu nutzen, brechen Sie den Zug ab und senden Sie erneut. Scheitert ein Zug an einer Kontingentablehnung, wechselt CodeNomad das Konto und startet die Unterhaltung einmal neu, ohne sichtbare Nachricht. Sind alle Konten ausgeschöpft und wird eines innerhalb von 26 Stunden zurückgesetzt, startet es die Unterhaltung stattdessen zu diesem Zeitpunkt neu. Bis dahin zeigt ein Hinweis in der Unterhaltung diese Uhrzeit an; **Abbrechen** verwirft den Neustart. Nie neu gestartet werden Subagenten- und Mission-Unterhaltungen, von Ihnen abgebrochene Züge und Unterhaltungen, in denen seitdem etwas geschehen ist.

Bei ausgeschöpftem Kontingent zeigt der Sitzungskopf **Kontingent erschöpft** und einen Countdown. Über dem Eingabefeld stehen die Ortszeit des nächsten automatischen Versuchs und, falls bekannt, der Anbieter. Der Hinweis verschwindet nach der Wartezeit und wird nicht im Verlauf gespeichert.

## Modellsichtbarkeit, Favoriten und Denken {#models}

1. Wählen Sie **Modelle verwalten** neben einem Modellanbieter.
2. Suchen Sie nach Name oder ID und ändern Sie die Sichtbarkeit jedes Modells mit seinem Kontrollkästchen. **Alle anzeigen** und **Alle ausblenden** gelten für die gesamte Auswahlliste des Anbieters.
3. Suchen Sie in der **Modell**-Auswahl einer Unterhaltung nach Modellnamen, Anbieternamen oder `provider_id/model_id` und verwenden Sie **Zu Favoriten hinzufügen** oder **Aus Favoriten entfernen**; **Alle Modelle anzeigen** verlässt den Nur-Favoriten-Filter. Wenn das Suchfeld leer und der Nur-Favoriten-Filter aus ist, erscheinen verfügbare Modelle einmal unter **Favoriten**, dann unter **Zuletzt verwendet** (zuletzt gewählt zuerst) und danach in ihren Anbietergruppen; ausgeblendete oder fehlende Modelle werden ausgelassen und ein nicht verfügbares aktuelles Modell bleibt in seiner Anbietergruppe. Solange eine Suchanfrage eingegeben ist, bleibt der Nur-Favoriten-Schalter deaktiviert (leeren Sie die Suche zum Umschalten) und das aktuelle Modell bleibt sichtbar.
4. Verwenden Sie **Denken** im Eingabefeld für die Varianten des ausgewählten Modells.

Sichtbarkeit und Favoriten ordnen CodeNomads Auswahlfelder; sie deinstallieren keine Modelle, entfernen keine Zugangsdaten und hindern andere OpenCode-Clients nicht an deren Nutzung. Denken wählt eine Modellvariante für spätere Eingaben, nicht die Sichtbarkeit bereits vorhandener Denkprozesse im Verlauf. Stellen Sie ausgeblendete Modelle über **Modelle verwalten → Alle anzeigen** wieder her.

## Nutzung, Tokenzahlen und abgelaufene Anmeldungen {#usage}

Verwenden Sie **Nutzung** im rechten Panel für die Anbieter-Planfenster, Rücksetzzeiten und unterstützten Guthaben der aktiven Unterhaltung. Diese Anbieterwerte unterscheiden sich von **Tokens** und Kostenschätzungen pro Nachricht: Ein Abonnementkontingent ist keine aus dem sichtbaren Verlauf berechnete Rechnung. Ein fehlender, veralteter oder unbekannter Wert bedeutet weder Nullnutzung noch nachgewiesene Restkapazität. **Anbieterguthaben** unter **Einstellungen → Erweitert** steuert ergänzende Guthabenanzeigen.

Googles [Antigravity-FAQ](https://antigravity.google/docs/faq/) erklärt, dass die Nutzung von Drittanbietersoftware mit einer Antigravity-Anmeldung gegen die Nutzungsbedingungen verstößt und zur Sperrung oder Kündigung des Kontos führen kann.

Für kostenpflichtige Modelle der Integration `opencode` zeigt **OpenCode Console** die **Anfragen** für **24 Stunden**, **7 Tage** und **30 Tage**, wie Console sie meldet. **Anfragen nach Modell · 30 Tage** führt jedes Modell mit seinem Anbieter auf. Die Zähler gelten für das verbundene Console-Konto und werden in der Sprache der App formatiert. **Budgets der Dienstkonten** zeigt **Budgets nicht verfügbar.** Mit aktiviertem **Anbieterguthaben** erscheint das Console-Guthaben als **Guthaben**. OpenCode Go verwendet einen eigenen Kontingentleser.

Stellen Sie eine ungültige oder abgelaufene OAuth-Console-Verbindung über ihren Eigentümer wieder her, auch wenn ein API-Schlüssel gespeichert ist.

Prüfen Sie bei einem Console-Verbindungsfehler (401 oder 403) die Anmeldung, ihre Organisations-ID und die Berechtigung **Usage › Read** unter **Einstellungen → Anbieter** und aktualisieren Sie dann **Nutzung**. OAuth erfordert `https://opencode.ai/console`.

Für kostenlose OpenCode-Modelle (`big-pickle` und Modell-IDs mit der Endung `-free`) zeigt **Nutzung** einen Balken: die kostenlosen Anfragen des verbundenen Console-Kontos in den letzten 24 Stunden laut Console, gegenüber einem Richtwert von **800**; tatsächliche Limits können variieren. Der Zähler umfasst andere Clients des Kontos und hat keinen Rücksetzzeitpunkt. Mit aktiviertem **Anbieterguthaben** erscheint das Console-Guthaben als **Guthaben**. Verbinden Sie OpenCode Console über **Einstellungen → Anbieter**, um Anfragen für kostenlose Modelle zu verfolgen.

Kostenlose Nutzung und kostenpflichtige Console-Zähler dienen ausschließlich der Anzeige; die automatische Kontowahl verwendet eigene Leser und Regeln.

Für eine ChatGPT-Anmeldemethode stellt OpenAI keine Nutzungsdaten bereit: Nutzung weist darauf hin, statt Kontingentfenster anzuzeigen. Wählen Sie [ChatGPT-Nutzung anzeigen](https://chatgpt.com/settings/usage), um die App-Nutzung einzusehen und den Zugriff auf Ihren Tarif und Ihr Guthaben in ChatGPT zu verwalten.

Claude über `anthropic`/`claude` verwendet OpenCodes Anthropic-OAuth. **Claude Agent** (`claude-agent`) und `claude-code` lesen die Claude-Code-Anmeldung dieses Computers (`CLAUDE_CODE_OAUTH_TOKEN`, sonst `CLAUDE_CONFIG_DIR` oder `~/.claude`), die vom Konto abweichen kann, das Claude Agent verwendet.

Bei OpenRouter zeigt **Schlüssellimit** den verbleibenden USD-Betrag im Verhältnis zum Ausgabenlimit des Schlüssels; Schlüssel ohne Limit haben diese Zeile nicht. Die Nutzung verwendet die konfigurierte `baseURL` des Anbieters einschließlich Pfadpräfix oder ohne Einstellung `https://openrouter.ai/api/v1`. Verwenden Sie einen öffentlichen HTTPS-Hostnamen ohne Zugangsdaten, expliziten Port, Abfrage oder Fragment; IP-Adressen und localhost werden abgelehnt. Eine ungültige URL oder ein Gateway ohne `/key` macht die Nutzung nicht verfügbar; der Schlüssel bleibt am konfigurierten Ziel, Weiterleitungen werden abgelehnt.

Die **Nutzung** von GitHub Copilot zeigt den Verbrauch als **verbraucht / Limit verbraucht** oder verbrauchte Credits eines unbegrenzten Pools, wenn GitHub diese liefert; andernfalls erscheint **Unbegrenzt**. Enterprise-Verbindungen verwenden `https://api.<host>/copilot_internal/user` mit dem Hostnamen oder der HTTPS-Stamm-URL der gespeicherten Verbindung. Verwenden Sie einen qualifizierten Hostnamen ohne Zugangsdaten, expliziten Port (auch `:443`), Pfad über `/` hinaus, Abfrage oder Fragment; IP-Adressen und localhost werden vor dem Senden des Tokens abgelehnt. Weiterleitungen werden abgelehnt. Enterprise-Verbindungen bleiben von der automatischen Kontoauswahl ausgeschlossen.

Kimi unterstützt `kimi-code-plan-cn`, `kimi-code-plan-global`, `kimi-for-coding` und `kimi`. Verfügbare Fünf-Stunden-, Wochen-, **Monatlich**- und **Monatliches Coding**-Limits zeigen den verbrauchten Prozentsatz.

Monatslimits folgen dem Rücksetzdatum des Anbieters; ein `kimi-for-coding`-Konto mit einem ausgeschöpften Monatslimit ist für die automatische Auswahl nicht verfügbar, selbst wenn ein kürzeres Zeitfenster noch Kapazität hat.

OpenCode-Go-API-Schlüssel zeigen verfügbare verbrauchte Prozentsätze und Rücksetzzeiten. Die OpenCode-Console-Anmeldung liest bei ausreichenden Abrechnungsrechten auch das Wallet-Guthaben in USD. Aktivieren Sie **Anbieterguthaben**, um dieses separate Guthaben anzuzeigen (standardmäßig aus); Go-Kontingente und Extra Usage bleiben getrennt. Ein Guthaben allein lässt das Kontingent für die automatische Auswahl unbekannt.

Bei **Nutzungsdaten sind vorübergehend nicht verfügbar.** oder **OpenCode Console ist nicht erreichbar.** prüfen Sie die Netzwerkverbindung und aktualisieren **Nutzung**.

Erstellen Sie für einen abgelaufenen OpenCode-Go-Schlüssel einen Ersatz in [OpenCode Console](https://opencode.ai/console/login) unter **Account → Personal API keys** und ersetzen Sie den gespeicherten Schlüssel über die Anbieter-Verbindung.

### Optionale Umgebungsvariablen für Nutzung {#usage-environment}

Geben Sie über die folgenden Variablen ein aktuelles Cursor-Zugriffstoken an. Enterprise-Abfragen erfordern Leserechte für die Dashboard-Daten des Teams; die [Admin-API](https://cursor.com/docs/account/teams/admin-api) verwendet einen separaten Administrationsschlüssel. Aktualisieren Sie abgelaufene Tokens und starten Sie das Backend mit der aktualisierten Umgebung neu.

Setzen Sie diese Variablen vor dem Start in der Umgebung des **CodeNomad-Servers**. Starten Sie den Server neu, um Änderungen zu übernehmen.

| Nutzungsintegration | Umgebungsvariable |
| --- | --- |
| Cursor | `CURSOR_ACCESS_TOKEN`, ersatzweise `CURSOR_TOKEN` |
| Ollama Cloud | `OLLAMA_CLOUD_COOKIE` |
| Ergänzende OpenCode-Go-Nutzung | `OPENCODE_GO_WORKSPACE_ID` und `OPENCODE_GO_AUTH_COOKIE` zusammen |
| ZenMux | `ZENMUX_PLATFORM_API_KEY` — Plattformschlüssel, getrennt vom Inferenzschlüssel |
| exe.dev | `EXE_DEV_USAGE_TOKEN` |
| Command Code | `COMMAND_CODE_API_KEY` als Ersatz, wenn native Zugangsdaten fehlen |

Halten Sie Tokens/Cookies aus Shell-Verlauf, Screenshots und Berichten heraus.

## Websuche-Standard und Projektüberschreibung {#web-search}

1. Klappen Sie unter **Einstellungen → Anbieter** die Gruppe **Websuche** auf und verbinden Sie die Suchintegration mit ihrem API-Schlüssel, falls sie einen benötigt.
2. Wählen Sie **Standardsuche** für die globale Konfiguration.
3. Verwenden Sie **Für das aktuelle Projekt** als Überschreibung für die aktive Location. Zeigen Sie auf dieses Auswahlfeld oder fokussieren Sie es, um **Suche in diesem Projekt** mit dem wirksamen Ergebnis zu sehen.

Änderungen speichern automatisch. **Standard / geerbt** verwendet geerbte Konfiguration oder die gespeicherte native Auswahl; eine Projektüberschreibung hat Vorrang vor Global. **Deaktiviert** schaltet die Suche im gewählten Geltungsbereich aus; **Automatischer Anbieter** fordert native automatische Anbieterauswahl an. **Trennen** entfernt einen gespeicherten Suchschlüssel; eine von einer Umgebungsvariable bereitgestellte Verbindung ist als schreibgeschützt gekennzeichnet und hat kein **Trennen**.

Suchzugangsdaten bleiben dienstglobal, auch bei projektbezogener Anbieterwahl. Das Speichern eines Schlüssels wählt ihn nicht als Suchstandard. Native Konfigurationsdetails finden Sie in der [OpenCode-Dokumentation](https://opencode.ai/v2/docs/) und [OpenCode-Einrichtung](opencode.md).

## Sprachanbieter {#voice}

Klappen Sie unter **Einstellungen → Anbieter** die Gruppe **Sprache** auf. Sie listet **OpenAI**, **Gemini** und die hinzugefügten Dienste mit OpenAI-kompatibler Sprach-API, jeweils mit Schlüsselstatus, Fähigkeiten und Aktionen. Hinzufügen und Bearbeiten öffnen einen Dialog; das Löschen eines Schlüssels oder Entfernen eines Dienstes fragt vorher nach. Es sind Einstellungen des CodeNomad-Servers, auch ohne geöffnetes Projekt verfügbar; unter [Sprache](voice.md#configure) wird zwischen ihnen gewählt.

## Bildgenerierung und -speicherung {#images}

1. Klappen Sie unter **Einstellungen → Anbieter** den Bereich **Bilder** auf.
2. **Bildgenerierung** steht auf **An, automatisches Modell**, solange Sie nichts ändern: Wählen Sie stattdessen eines der Bildmodelle Ihrer verbundenen Anbieter oder **Aus**, um sie in der globalen Konfiguration abzuschalten.
3. Aktivieren Sie **Bilder nur einmal speichern**, damit jedes angehängte oder erzeugte Bild nur einmal gespeichert wird statt in jeder Nachricht, die es verwendet.

Änderungen werden automatisch in der globalen OpenCode-Konfiguration gespeichert und gelten für alle Projekte. Beides sind experimentelle OpenCode-Funktionen: **Bilder** zeigt nur die Einstellungen, die die verbundene OpenCode-Version unterstützt. Agenten erhalten das Bildwerkzeug nur, solange ein verbundener Anbieter ein Bildmodell anbietet. **Bilder nur einmal speichern** gilt für neue Nachrichten. Entscheidet die eigene OpenCode-Konfigurationsdatei des Projekts über **Bilder nur einmal speichern**, zeigt das Kästchen den dort geltenden Wert, und das Speichern schreibt ihn auch in diese Datei. Würde das Speichern andere OpenCode-Einstellungen verdecken, bleibt **Bilder** schreibgeschützt; ändern Sie die Optionen in der Konfigurationsdatei, die im Tooltip der Warnung genannt wird.

Um Bilder in einer eigenen Unterhaltung zu erstellen, zu vergleichen und zu verfeinern, siehe [Bilder mit der Design-Erweiterung erstellen](extensions.md#design).
