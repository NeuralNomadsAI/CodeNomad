# Diktat, Wiedergabe und Sprachgespräch

Sprachfunktionen stehen auf dem Desktop, in unterstützten Browsern und in den mobilen Apps zur Verfügung.

## Sprache einrichten {#configure}

Registrieren Sie unter **Einstellungen → Anbieter → Sprache** einen Sprachanbieter und wählen Sie ihn dann unter **Einstellungen → Sprache** aus. Auf dem Desktop öffnet sich das native Einstellungsfenster auch für gespeicherte entfernte Projekte. Im Browser liegen die Einstellungen in der Hauptansicht; die Mikrofonaufnahme benötigt einen sicheren Kontext.

1. Klappen Sie unter **Anbieter** die Gruppe **Sprache** auf. Wählen Sie in der Liste **OpenAI** (transkribiert, liest vor, führt Gespräche), **Gemini** (führt Gespräche) oder **Kompatibler Dienst** (ein anderer Dienst mit OpenAI-kompatibler Sprach-API) und dann **Verbinden**. OpenAI und Gemini fragen nach dem **API-Schlüssel**, ein kompatibler Dienst nach Name, Basis-URL, Schlüssel und Modellen. Wählen Sie **Weiter**. Die Gruppe benötigt kein geöffnetes Projekt.
2. Wählen Sie unter **Sprache** in der Liste **Diktat** einen Anbieter, der transkribiert, oder [Hex, Windows-Diktat oder System](#desktop-dictation), sofern angeboten.
3. Wählen Sie in der Liste **Wiedergabe** einen Anbieter oder **System** für die Stimmen des Geräts unter Windows und Android; diese Wahl bleibt auf diesem Gerät. Geben Sie bei Bedarf eine **Standardstimme** ein (leer gilt die des Anbieters) und wählen Sie **Speichern**. Darunter stehen **Wiedergabemodus** und **Ausgabeformat**, außer wenn **System** liest.

Auswahllisten speichern sofort. Jede Liste bietet an, was funktioniert, sowie die aktuelle Wahl. Das **+** daneben (**Sprachanbieter hinzufügen**) öffnet die Gruppe. Ein Problem steht unter seiner Zeile.

Anbieter, Schlüssel und Auswahl gehören zur Konfiguration des verbundenen CodeNomad-Servers, nicht zum ausgewählten Projekt oder zur OpenCode-Anbieterverbindung. Andere Clients desselben Servers verwenden sie ebenfalls. Ein verbundener Dienst zeigt, was er kann (**Diktat · Wiedergabe · Gespräch**), oder **Modell erforderlich**; über den Stift ändern Sie seine Modelle und den Schlüssel. Ein Schlüssel wird nie zurückgesendet: Ein leeres Feld behält den gespeicherten Wert. Ein Schlüssel wird nur mit der **Basis-URL** verwendet, mit der er gespeichert wurde; wird die URL ohne erneute Schlüsseleingabe geändert, wird er gelöscht. Der Papierkorb (**Entfernen**) löscht einen gespeicherten Schlüssel oder einen kompatiblen Dienst; ein Schlüssel, der **Konfiguriert über Umgebungsvariablen** ist, zeigt stattdessen ein Schloss.

Das Backend kann außerdem `OPENAI_API_KEY` verwenden, nur mit `OPENAI_BASE_URL` (ohne diese die Adresse von OpenAI). Das Löschen eines gespeicherten Schlüssels entfernt diese Umgebungszugangsdaten nicht; ändern Sie dazu die Backend-Umgebung und starten Sie das Backend neu. Von einer früheren Version gespeicherte Schlüssel und Modelle erscheinen dort als Anbieter. Die erste Änderung speichert sie in dieser Form; ein älteres CodeNomad mit derselben Konfiguration findet sie dann nicht mehr.

| Einstellung | Bedeutung / Standard |
| --- | --- |
| Basis-URL | API-Wurzel eines kompatiblen Dienstes, etwa `https://api.openai.com/v1`. Die Eingabe verwendet `audio/transcriptions`, die Ausgabe `realtime` (WebSocket, WAV) für `gpt-realtime-*`-Modelle und `audio/speech` für andere TTS-Modelle. |
| Transkriptionsmodell | Standard `gpt-transcribe` bei OpenAI. Bei einem kompatiblen Dienst, der nicht transkribiert, leer lassen. |
| Sprachmodell (TTS) | Standard `gpt-realtime-2.1-mini` bei OpenAI. Bei einem kompatiblen Dienst, der nicht vorliest, leer lassen. |
| Gesprächsmodell | Erforderlich für Gemini Live (**Gemini**) und OpenAI Realtime (**OpenAI**). Vorausgefüllt, solange der Anbieter keinen gespeicherten Schlüssel hat. |
| Standardstimme | Stimmenkennung des Anbieters; Standard `alloy`. Jeder Anbieter behält seine eigene. |
| Streaming | Standard. Beginnt Wiedergabe beim Eintreffen von Audio, sofern Anbieter/Browser das gewählte Format unterstützen. |
| Gepuffert | Wartet vor Wiedergabe auf die vollständige Audioantwort. |
| Ausgabeformat | `mp3`, `wav`, `opus` oder `aac`; Standard `mp3`. Kompatibilität variiert nach Browser/Anbieter. |

Dies sind Anfragen an den konfigurierten Dienst, keine Garantie, dass jeder kompatible Endpunkt jedes Modell, jede Stimme oder jedes Format implementiert.

## Ein- und Ausgabe testen {#test}

1. Wählen Sie **API-Eingabe testen**, erlauben Sie Mikrofonzugriff, sprechen Sie und wählen Sie **Aufnahme stoppen**. Prüfen Sie die zurückgegebene Transkription.
2. Wählen Sie **Wiedergabe testen**, um das Beispiel zu hören; **Beispiel stoppen** beendet es. Speichern Sie eine geänderte Stimme vorher.

**API-Eingabe testen** erscheint, solange ein Sprachanbieter Ihr Diktat übernimmt, und sendet ihm das Audio. Dabei wird kein Unterhaltungsprompt gesendet. Der Anbieter kann die Tests berechnen.

## Prompt diktieren {#dictate}

1. Lassen Sie **Prompt-Spracheingabe** unter **Sprache** aktiviert (standardmäßig eingeschaltet).
2. Aktivieren Sie **Diktiermodus** unter **Weitere Aktionen** (das Aktivieren eines Sprachmodus wechselt direkt dorthin und zeigt seine Schaltfläche neben **Weitere Aktionen**).
3. Verwenden Sie für lokale und gespeicherte Remote-Projekte dasselbe Mikrofon im Eingabefeld neben **Weitere Aktionen**. Tippen Sie darauf, um freihändig zu diktieren, und tippen Sie erneut, um zu beenden, oder halten Sie es gedrückt, sprechen Sie und lassen Sie los; mit Fokus tun Leertaste und Eingabetaste dasselbe. `Mod+Shift+D` ([Diktieren](shortcuts.md#renderer-defaults)) funktioniert ebenso von überall in der Unterhaltung und schaltet den **Diktiermodus** ein. Erlauben Sie bei Aufforderung den Mikrofonzugriff. `Escape` bricht ab, ebenso das Wechseln der Unterhaltung, das Verlassen des Fensters oder das Schließen des Eingabefelds. Mit **Windows-Diktat** klicken Sie auf die Schaltfläche oder drücken das Kürzel einmal, statt sie gedrückt zu halten. Mit **Hex (lokal)** oder der Spracherkennung eines Telefons zeigt eine Zeile über dem Eingabefeld beim Sprechen die neuesten Wörter; der Text kommt nach dem Beenden in den Entwurf. Mit einem Sprachanbieter erscheint vor dem Beenden nichts. Auf einem langsamen Computer aktualisiert sich die Zeile mit Hex nicht mehr; die ganze Aufnahme wird trotzdem transkribiert.
4. Prüfen Sie den Text. Er ersetzt die ursprüngliche Auswahl nur, wenn Entwurf und Auswahl unverändert sind. Andernfalls wählen Sie vor dem nächsten Diktat **Transkription einfügen** im normalen Modus oder **Transkription verwerfen**. Um sofort zu senden, drücken Sie Ihre Sendetaste oder wählen Sie **Senden**, während CodeNomad zuhört: Der Text kommt in den Entwurf und die Nachricht wird gesendet. Kann er nicht eingefügt werden, wird nichts gesendet. Sonst wird beim Diktieren nichts gesendet.

Lokale Hex-Aufnahmen enden bei 120 Sekunden. API-Aufnahmen enden automatisch am Größenlimit der Anfrage (etwa 49 Sekunden bei der Desktop-WAV-Aufnahme oder bis zu 120 Sekunden im Rahmen des Browser-Größenlimits) und werden automatisch transkribiert.

### Engine auf diesem Gerät auswählen {#desktop-dictation}

Wählen Sie in der Desktop- oder Android-App unter **Einstellungen → Sprache → Diktat** die Liste. Sie bietet die registrierten Anbieter, die transkribieren, **Hex (lokal)** nach der Aktivierung, das Diktat des Geräts (**Windows-Diktat** unter Windows, **System** unter Android) und die aktuelle Wahl. Dieses und **Hex (lokal)** gelten für alle Projekte auf diesem Gerät; der gewählte Anbieter wird zusätzlich auf dem Server für dessen andere Clients gespeichert. Solange Sie nichts gewählt haben, nutzt das Diktat den Transkriptionsdienst des Servers oder, wenn es keinen gibt, das Diktat des Geräts.

**Windows-Diktat** unter Windows und **System** auf Telefonen ab Android 12 mit Spracherkennung auf dem Gerät sind die Spracheingabe des Geräts.

- **Windows:** Klicken Sie auf das Mikrofon im Eingabefeld. CodeNomad setzt den Cursor in das Eingabefeld und öffnet die Windows-Spracheingabe (Windows + H), die ihre eigene Leiste zeigt, den Text dort eingibt und Stopp und Sprache selbst verwaltet. Sie verwendet die [Online-Spracherkennung](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f): Ihre Stimme wird an Microsoft gesendet.
- **Android:** Tippen Sie zum Starten auf das Mikrofon und erneut zum Beenden, oder halten Sie es gedrückt und lassen Sie los, um den Text zu erhalten. Es ist kein API-Schlüssel nötig und der Ton bleibt auf dem Telefon. Erkannt wird in der Sprache der App, sonst in der des Systems. Fehlt diese Sprache auf dem Telefon, schlägt das Diktat fehl und ab Android 13 wird das Telefon zum Herunterladen aufgefordert; versuchen Sie es nach der Installation erneut.

- Ist die gespeicherte Engine nicht verfügbar, wählen Sie hier **Hex (lokal)**, sofern angeboten, oder einen Sprachanbieter. Auf Intel-Macs und Macs mit macOS vor Version 15 verwenden Sie einen Sprachanbieter. Eine von einer früheren Desktop-App gespeicherte Auswahl **System** gilt als nicht verfügbar.
- Unter Sprache sehen Sie vorab, was Hex noch benötigt und wie groß der Download je Komponente und insgesamt ist. Ein Klick auf **Hex aktivieren** prüft kompatible Dateien, verwendet sie wieder, lädt Fehlendes und wählt das fertige Hex aus. Verfolgen Sie den Fortschritt dort; nutzen Sie **Hex-Aktivierung abbrechen** oder, wenn angeboten, **Hex-Aktivierung fortsetzen**. Bei Fehler oder Abbruch bleibt die bisherige Engine ausgewählt. Das Öffnen der Einstellungen, die Auswahl von bereits einsatzbereitem **Hex (lokal)** und das Diktieren lösen keinen Download aus.
- Hex wird für kompatible Geräte angeboten: Windows x64/arm64, Apple Silicon ab macOS 15 und Linux x64/arm64 mit glibc ab 2.36 und den von Hex benötigten Bibliotheken. Intel-Macs und Linux mit älterer glibc oder musl sind inkompatibel. Engine und Modelle sind nicht Teil des CodeNomad-Installers; ein Terminal oder API-Schlüssel ist nicht nötig.

Ubuntu 24.04 erfüllt die glibc-Anforderung, Ubuntu 22.04 hingegen nicht. Hex erkennt die gesprochene Sprache aus den [von Parakeet unterstützten Sprachen](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), darunter Englisch und Französisch. Diese Liste ist unabhängig von der App-Sprache.

Hex lädt sein Modell beim Start der Aufnahme im Hintergrund und hält es nach dem letzten Diktat drei Minuten bereit.

Verwenden Sie im Desktop-Projekt-Tab das Mikrofon im Eingabefeld für lokale oder entfernte Projekte. **Hex (lokal)** transkribiert offline auf diesem Gerät, auch für WSL-Projekte. Ein Sprachanbieter erhält die Aufnahme über den Server des gewählten Projekts. Prüfen Sie den Text im Eingabefeld.

## Nachrichten vorlesen {#playback}

1. Verwenden Sie **Nachricht vorlesen** an einer Nachricht oder dieselbe Aktion an einem Werkzeugaufruf, wenn TTS verfügbar ist. Ohne Sprachsynthese auf dem Server lesen Windows und Android mit der Stimme des Geräts.
2. Verwenden Sie **Wiedergabe stoppen** an derselben Steuerung, um sie zu beenden; eine andere Wiedergabe zu starten stoppt die laufende.
3. Ändern Sie Stimme, Modus oder Format unter **Sprache** oder das Modell unter **Anbieter → Sprache**.

Wiedergabe verwendet CodeNomads Textprojektion, keinen vorgelesenen Screenshot: Binär-/Bildbytes und Berechtigungsbelege sind kein Sprachinhalt. Sie führt keinen Prompt aus und ändert nicht das ausgewählte OpenCode-Modell.

## Sprachgespräch {#conversation}

In einer Sitzung eines gespeicherten Servers laufen Gemini Live und OpenAI Realtime auf diesem Server mit dessen Anbietereinstellungen und Schlüsseln, mit der auf diesem Gerät gewählten Engine; jeder gespeicherte Server fragt nach einer eigenen Einwilligung.

Wählen Sie in der Liste **Gespräch** eine Engine. **Gemini Live** und **OpenAI Realtime** erscheinen, sobald ihr Anbieter einen Schlüssel und ein **Gesprächsmodell** hat:

- **Diktat und Wiedergabe** benötigt nur eine Stimme: die [Wiedergabe](#playback) des Servers in einem unterstützten Format oder, ohne sie, die Stimme des Geräts unter Windows und Android. Aktivieren Sie **Gesprächsmodus** unter **Weitere Aktionen** und starten oder beenden Sie ihn mit der Lautsprecher-Schaltfläche neben **Weitere Aktionen**. CodeNomad liest die fertige `spoken`-Zusammenfassung der Antwort in der aktiven Hauptsitzung vor. Der Modus gilt für den Projekt-Tab bis zur Deaktivierung oder zum Neuladen.
- **Gemini Live** nutzt den Anbieter **Gemini**, **OpenAI Realtime** den Anbieter **OpenAI**, jeweils mit dessen Schlüssel und **Gesprächsmodell**. Legen Sie bei Bedarf die **Stimme** fest und wählen Sie **Speichern**. Öffnen Sie die Zielsitzung, aktivieren Sie **Gesprächsmodus** unter **Weitere Aktionen**, aktivieren Sie die Lautsprecher-Schaltfläche neben **Weitere Aktionen** und wählen Sie bei der Einwilligung **Zustimmen und starten**. Erlauben Sie den Mikrofonzugriff.

Wird der Anbieter bei geöffnetem Einwilligungsdialog nicht mehr verfügbar, öffnen Sie über **Spracheinstellungen** die Karte für Gespräche.

Das Sprachmodell kann den Status der beim Start festgelegten Sitzung, die letzte sichtbare Antwort und aktuelle Fehler lesen. Es hat keinen Dateizugriff. Wenn Sie es bitten, eine Anfrage an den Agenten zu senden, sendet es sie direkt als Nutzernachricht, ohne Bildschirmbestätigung. Der [Berechtigungsmodus der Unterhaltung](permissions.md#conversation-mode) und Rückfragen gelten wie gewohnt.

Der Server erlaubt gleichzeitig ein Live-Gespräch pro angemeldetem Nutzer oder bei Fernsteuerung pro gekoppeltem Gerät. **Stoppen** beendet die Audioübertragung und lässt die Abschrift offen. Sie bleibt bis zum Schließen des Fensters im Arbeitsspeicher; gesendete Anfragen bleiben in der Sitzung. Ein neues Gespräch beendet das vorherige. Das Gespräch endet auch nach zwei Minuten ohne Sprache, beim Wechsel der Zielsitzung oder beim Schließen des Fensters. Nach einer Netzunterbrechung, etwa beim Wechsel von WLAN zu 4G, verbindet es sich selbst wieder und läuft weiter. Ein automatischer Anbieterwechsel erfolgt nicht.

Bei OpenAI Realtime stoppt **Antwort unterbrechen** die Wiedergabe und fordert den Abbruch der aktuellen Antwort an. Bei Gemini Live stoppt **Wiedergabe stoppen** nur den Ton auf diesem Gerät. Gemini kann weiter antworten und Anfragen an den Agenten senden.

### In einem Direkt-Thread sprechen {#direct-talk}

Öffnen Sie in **Direkt** einen Thread, tippen Sie auf das Mikrofon im Antwortfeld und sprechen Sie. Nach einer kurzen Pause werden Ihre Worte genau so, wie Sie sie gesagt haben, an den Agenten gesendet, und jede neue Nachricht des Threads wird vorgelesen; wenn Sie sprechen, pausiert das Vorlesen. Nach einem bloßen Geräusch geht es weiter; Ihre Worte überspringen den Rest der gerade gelesenen Nachricht, und die folgenden warten, bis Ihre gesendet sind. Tippen Sie erneut auf das Mikrofon, um zu beenden. Auch das Verlassen des Threads oder das Starten einer anderen Sprachfunktion, etwa eines Anrufs, beendet es; noch nicht gesendete Worte bleiben im Antwortfeld des Threads. `Escape` verwirft zuerst die noch nicht gesendeten Worte und stoppt dann das Vorlesen. Zur Windows-Spracheingabe siehe unten.

Es ist keine Konversations-Engine beteiligt. Ihre [Diktier-Engine](#desktop-dictation) nimmt Ihre Worte auf, wie im Eingabefeld; bei der Diktier-Engine **System** braucht ein Telefon Android 13 oder neuer. Nachrichten werden mit der [Wiedergabestimme](#playback) des Servers vorgelesen oder, wenn der Server keine hat, unter Windows und Android mit der Stimme des Geräts. Kann nichts Ihre Worte aufnehmen, öffnen sich die Spracheinstellungen.

Mit **Windows-Diktat** setzt das Mikrofon den Cursor ins Antwortfeld und öffnet die Windows-Spracheingabe, die Ihre Worte dort einträgt: Senden Sie sie mit der Eingabetaste und schließen Sie die Spracheingabe über ihre eigene Leiste. Neue Nachrichten werden weiterhin vorgelesen. Der Ton eines Lautsprechers kann im Feld landen, verwenden Sie daher besser Kopfhörer; solange das Feld nicht gesendeten Text enthält, wird nichts Neues vorgelesen.

### Anruf aus Direkt {#direct-call}

Wählen Sie in **Direkt** **Sprachanruf starten**, um Ihre Threads per Sprache zu bearbeiten: Der Assistent sagt Ihnen, was wartet, kündigt neue Nachrichten an, ohne Sie zu unterbrechen, und sendet die diktierten Antworten ohne Bestätigung auf dem Bildschirm. Der Anruf nutzt die gewählte Konversations-Engine oder, wenn **Diktat und Wiedergabe** ausgewählt ist, den Anbieter mit API-Schlüssel. Er läuft weiter, wenn Sie den Tab wechseln oder **Direkt** schließen, bis Sie **Auflegen** wählen oder eine der obigen Grenzen erreicht ist. Er kann auch das Frageformular eines Agenten ausfüllen: Er stellt die Fragen einzeln und sendet Ihre Auswahl, sobald Sie sie bestätigt haben. In der Android-App bleibt der Bildschirm während eines Anrufs an; das Sperren des Telefons oder der Wechsel zu einer anderen App unterbricht ihn.

Er erreicht auch Ihre anderen Unterhaltungen: Fragen Sie nach Status, letzter Antwort oder kürzlich aufgetretenen Fehlern oder diktieren Sie eine Anfrage, die ohne Bestätigung auf dem Bildschirm gesendet wird. „Er“ oder „sie“ meint die auf dem Bildschirm geöffnete Unterhaltung, und der Anruf folgt, wenn Sie eine andere öffnen; ist keine geöffnet, nennen Sie die Unterhaltung. Jede Unterhaltung behält ihren Berechtigungsmodus, und der Anruf kann keine Berechtigungen erteilen. Google oder OpenAI erhält statt der Sitzungsdaten die Titel und Nachrichten Ihrer Direkt-Threads sowie Titel, Ordner, Status, letzte Antworten und kürzlich aufgetretene Fehler Ihrer Unterhaltungen; die App bittet vorher um Ihre Zustimmung. Bietet der Server dies nicht an, umfasst der Anruf nur die Direkt-Threads.

## Datenfluss und Datenschutz {#privacy}

Mit **Hex (local)** bleibt Audio auf dem Gerät, ohne Wechsel zur API. Mit **Windows-Diktat** sendet die Windows-Spracheingabe Ihre Stimme an den Online-Dienst von Microsoft und CodeNomad zeichnet nichts auf; mit **System** unter Android bleibt der Ton auf dem Telefon. Mit einem Sprachanbieter geht es über das CodeNomad-Backend zum konfigurierten STT-Endpunkt. Zur Synthese ausgewählter Text geht durch dieses Backend zum TTS-Endpunkt; zurückgegebenes Audio spielt auf dem Client. API-Schlüssel bleiben serverseitig und werden nicht als gespeicherte Werte an das Einstellungsformular zurückgegeben.

Bei **Gemini Live** oder **OpenAI Realtime** erhält Google bzw. OpenAI Mikrofon-Audio, Projektname, Branch, Worktree, Sitzungstitel und Sitzungsstatus. Der Anbieter kann auch den Text der letzten sichtbaren Agentenantwort und aktuelle Fehler erhalten. Die Nutzung kann über Ihr Konto beim ausgewählten Anbieter abgerechnet werden.

Wählen Sie einen Anbieter, dem Sie diktierte, vorgelesene oder geteilte Inhalte anvertrauen. OpenCode-Zugangsdaten autorisieren Sprachdienste nicht automatisch. Lesen Sie vor der Serverfreigabe an andere Nutzer [Sicherheit](security.md).
