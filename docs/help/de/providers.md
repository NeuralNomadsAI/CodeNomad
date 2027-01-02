# Anbieter und Konten

Verbinden Sie die Dienste, die Ihre Modelle ausführen, und behalten Sie im Blick, was bei ihnen noch übrig ist. Anmeldungen speichert der OpenCode-Server; sie gelten also für alle Ihre Projekte und für andere Apps, die ihn nutzen.

## Einen Modell- oder Suchanbieter verbinden {#connect}

1. Öffnen Sie einen Ordner und dann **Einstellungen → Anbieter**.
2. Wählen Sie unter **Modelle** einen Anbieter in **Anbieter auswählen** und dann **Verbinden**.
3. Wählen Sie auf Nachfrage eine **Authentifizierungsmethode**: API-Schlüssel, OAuth oder Befehl. Verwenden Sie bei OAuth **Autorisierungsseite öffnen** und fügen Sie nur auf Aufforderung einen Code ein.
4. Öffnen Sie in einer Unterhaltung die Auswahl **Modell** und wählen Sie ein Modell.

Geben Sie den Autorisierungslink und den Code nicht weiter. Eine Verbindung aus einer Umgebungsvariable ist hier schreibgeschützt: Ändern Sie stattdessen die Variable.

Suchanbieter verbinden Sie auf dieselbe Weise unter **Websuche**, mit einem API-Schlüssel.

## Wählen, welche Modelle Sie sehen {#models}

- Suchen Sie in der Auswahl **Modell** nach Namen und verwenden Sie **Zu Favoriten hinzufügen**. Favoriten und zuletzt verwendete Modelle stehen zuoberst.
- Um die Liste zu kürzen, wählen Sie neben einem Anbieter **Modelle verwalten** und entfernen Sie die Häkchen. **Alle anzeigen** holt sie zurück. Modelle werden nur in CodeNomad ausgeblendet.
- Manche Modelle bieten Stufen für **Denken**, die Sie neben dem Modell wählen. Die Wahl gilt für Ihre nächsten Nachrichten.

## Konten wählen und verwalten {#accounts}

Sie können für einen Anbieter mehrere Anmeldungen speichern.

- **Konto hinzufügen** (+) fügt eines hinzu.
- **Aktives Konto** wählt das verwendete.
- **Konto umbenennen** und **Konto entfernen** wirken auf das aktive.

**Konto entfernen** wirkt sofort, ohne Rückfrage. Eine Änderung hier gilt für alle Projekte und Apps, die diesen OpenCode-Server verwenden. Das Entfernen einer Anmeldung löscht weder Ihre Unterhaltungen noch Ihr Konto beim Anbieter.

### Grenzen der automatischen Auswahl {#automatic-selection}

**Konto automatisch auswählen** erscheint, sobald ein Anbieter zwei gespeicherte Konten hat und die Funktion unterstützt. CodeNomad wechselt dann zu einem anderen Konto, wenn Kontingente zur Neige gehen.

| Anbieter | Konten, zwischen denen gewechselt werden kann |
| --- | --- |
| OpenAI | Codex-Abonnementanmeldungen (keine API-Schlüssel und nicht die ChatGPT-Anmeldung ohne Nutzungsangaben) |
| OpenCode Go | Go-Schlüssel oder OpenCode-Console-Anmeldungen und Schlüssel nur für Go |
| Anthropic | Die Claude-Pro/Max-Anmeldung von OpenCode (nicht die von Claude Code) |
| Google | Anmeldungen für `gemini-cli` oder `antigravity`; das Kontingent wird je Modellfamilie geprüft |
| GitHub Copilot | Anmeldungen mit lesbaren Premium-Anfragen (nicht Enterprise) |
| Coding-Tarife | Schlüssel für Z.AI, Zhipu AI, Kimi for Coding und MiniMax |

- CodeNomad verlässt ein ausgeschöpftes Konto vor Ihrer nächsten Nachricht oder nach einer Ablehnung wegen des Kontingents.
- Während ein Agent arbeitet, verlässt es ein Konto auch bei 95% eines Kontingentfensters oder bei 90%, wenn drei oder mehr Unterhaltungen diesen Anbieter nutzen. Ein Konto, das Sie selbst oberhalb dieser Werte wählen, bleibt, bis es ausgeschöpft ist.
- Ein Konto, dessen Restkontingent unbekannt ist, kann bei OpenCode Go, Console, Anthropic und Google ausprobiert werden.

### Wenn ein Kontingent erschöpft ist {#quota-restart}

Die Unterhaltung zeigt **Kontingent erschöpft**. Ist die Zurücksetzung innerhalb von 26 Stunden angekündigt, startet CodeNomad die Unterhaltung zu diesem Zeitpunkt neu; **Abbrechen** im Hinweis verhindert das. Bei Anbietern aus der Tabelle oben muss dafür **Konto automatisch auswählen** aktiviert sein, was zwei gespeicherte Konten voraussetzt; bei anderen ist nichts nötig.

Ist **Konto automatisch auswählen** aktiviert und ein anderes Konto frei, wechselt CodeNomad und startet sofort neu. Kann der Neustart nicht gesendet werden, versucht CodeNomad es erneut und zeigt den Hinweis an.

Unteragenten, Unterhaltungen von Missionen, Runden, die Sie gestoppt haben, und Unterhaltungen, die inzwischen weitergegangen sind, werden nicht neu gestartet. Prüfen Sie nach einem Fehlschlag die Unterhaltung, bevor Sie etwas erneut senden.

## Nutzung, Token-Zahlen und abgelaufene Anmeldungen {#usage}

**Nutzung** im rechten Panel zeigt die Kontingentfenster, Zurücksetzungszeiten und Guthaben, die der Anbieter der geöffneten Unterhaltung meldet. Eine fehlende Angabe bedeutet weder Nullverbrauch noch verbleibendes Kontingent, und die unter Nachrichten gezeigten Token-Kosten sind nicht Ihre Rechnung.

**Einstellungen → Erweitert → Anbieterguthaben** (standardmäßig aus) zeigt zusätzlich Guthaben.

Die [Antigravity-FAQ](https://antigravity.google/docs/faq/) von Google besagt, dass die Nutzung von Drittanbieter-Software mit einer Antigravity-Anmeldung gegen die Nutzungsbedingungen verstößt und zur Sperrung oder Kündigung des Kontos führen kann.

### Was manche Anbieter anzeigen {#usage-details}

| Anbieter | Gut zu wissen |
| --- | --- |
| OpenCode Console | Anfragen über 24 Stunden, 7 Tage und 30 Tage, dann nach Modell. |
| Kostenlose OpenCode-Modelle | Ihre kostenlosen Anfragen über 24 Stunden im Verhältnis zu einem Richtwert von 800; das tatsächliche Limit kann abweichen. |
| OpenAI | Eine der ChatGPT-Anmeldemethoden liefert keine Nutzungsangaben: Wählen Sie **ChatGPT-Nutzung anzeigen**. |
| Claude | `anthropic` liest die Anmeldung von OpenCode. `claude-agent` und `claude-code` lesen die Claude-Code-Anmeldung auf dem Computer, auf dem CodeNomad läuft; das kann ein anderes Konto sein. |
| OpenRouter | **Schlüssellimit** erscheint nur bei einem Schlüssel mit Ausgabenlimit. Eine eigene Basis-URL muss eine öffentliche HTTPS-Adresse sein. |
| GitHub Copilot | Verbrauchtes und gesamtes Kontingent oder **Unbegrenzt**. |
| Kimi | Obergrenzen für fünf Stunden, Woche und Monat. |

- Bei einem 401 oder 403 von OpenCode Console prüfen Sie die Anmeldung, ihre Organisations-ID und ihre Berechtigung **Usage > Read**.
- Für einen abgelaufenen OpenCode-Go-Schlüssel erstellen Sie in der [OpenCode Console](https://opencode.ai/console/login) unter **Account → Personal API keys** einen neuen und verbinden ihn dann erneut.
- Bei **Nutzungsdaten sind vorübergehend nicht verfügbar.** oder **OpenCode Console ist nicht erreichbar.** prüfen Sie das Netzwerk und aktualisieren.

### Optionale Umgebungsvariablen für die Nutzung {#usage-environment}

Manche Nutzungsangaben brauchen eine Variable, die für den CodeNomad-Server vor dessen Start gesetzt ist. Starten Sie den Server nach einer Änderung neu.

| Nutzung | Variable |
| --- | --- |
| Cursor | `CURSOR_ACCESS_TOKEN` oder `CURSOR_TOKEN` |
| Ollama Cloud | `OLLAMA_CLOUD_COOKIE` |
| OpenCode Go (Zusatznutzung) | `OPENCODE_GO_WORKSPACE_ID` und `OPENCODE_GO_AUTH_COOKIE` zusammen |
| ZenMux | `ZENMUX_PLATFORM_API_KEY` (nicht der für Modelle verwendete Schlüssel) |
| exe.dev | `EXE_DEV_USAGE_TOKEN` |
| Command Code | `COMMAND_CODE_API_KEY`, wenn keine gespeicherte Anmeldung vorhanden ist |

Für die Cursor-Teamnutzung braucht Ihr Konto die Berechtigung, das Team-Dashboard zu lesen. Halten Sie Tokens und Cookies aus Shell-Verlauf, Screenshots und Berichten heraus.

## Standard-Websuche und Projekt-Ausnahme {#web-search}

1. Öffnen Sie unter **Einstellungen → Anbieter** die **Websuche** und verbinden Sie einen Suchanbieter, falls er einen Schlüssel braucht.
2. Wählen Sie **Standardsuche** für alle Projekte.
3. Verwenden Sie **Für das aktuelle Projekt**, um sie für ein Projekt zu überschreiben.

Änderungen werden von selbst gespeichert. **Deaktiviert** schaltet die Suche aus, **Automatischer Anbieter** überlässt OpenCode die Wahl, und **Standard / geerbt** behält, was anderswo konfiguriert ist. Das Speichern eines Schlüssels wählt den Anbieter nicht aus, und Schlüssel werden von allen Projekten geteilt. **Trennen** entfernt einen gespeicherten Schlüssel.

## Sprachanbieter {#voice}

Unter **Sprachfunktionen** in **Einstellungen → Anbieter** fügen Sie OpenAI, Gemini oder einen mit der OpenAI-Sprach-API kompatiblen Dienst hinzu. Das sind Einstellungen des CodeNomad-Servers, für die kein Projekt geöffnet sein muss. Unter [Sprachfunktionen](voice.md#configure) wählen Sie zwischen ihnen.

## Bildgenerierung und Speicherung {#images}

Öffnen Sie **Bilder** unter **Einstellungen → Anbieter**. Beide Einstellungen gelten für alle Projekte.

- **Bildgenerierung** steht auf **An, automatisches Modell**. Wählen Sie ein Modell oder **Aus**. Agenten erhalten das Bildwerkzeug nur, solange ein verbundener Anbieter ein Bildmodell anbietet.
- **Bilder nur einmal speichern** behält von jedem neu angehängten oder erzeugten Bild eine Kopie statt einer in jeder Nachricht.

Beides sind experimentelle OpenCode-Funktionen, die nur angezeigt werden, wenn Ihre OpenCode-Version sie hat. Wenn eine andere Konfigurationsdatei Vorrang hat oder das Speichern andere Einstellungen verdecken würde, sagt Ihnen **Bilder**, welche Datei Sie ändern müssen.

Um Bilder in einer Unterhaltung zu erstellen und zu verfeinern, siehe [die Erweiterung Design](extensions.md#design).
