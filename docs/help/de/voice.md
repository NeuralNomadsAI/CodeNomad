# Diktat, Wiedergabe und Sprachgespräch

Sprechen Sie, statt zu tippen, lassen Sie sich Antworten vorlesen oder unterhalten Sie sich mit einem Sprachassistenten. Ohne API-Schlüssel können die Desktop- und Mobil-Apps mit der Stimme des Geräts vorlesen, unter Windows und Android auch mit dessen Spracherkennung diktieren. Auch manche Browser bieten eine Spracherkennung zum Diktieren. Um mit einem Agenten in einem Thread oder per Anruf zu sprechen, siehe [Direkt](direct.md#talk).

## Sprachfunktionen einrichten {#configure}

Ein Sprachanbieter ist ein Dienst, der Ihre Worte aufschreibt, Text vorliest oder Gespräche führt.

1. Öffnen Sie **Einstellungen → Anbieter**, klappen Sie **Sprachfunktionen** auf, wählen Sie **OpenAI**, **Gemini** oder **Kompatibler Dienst** und dann **Verbinden**.
2. Geben Sie den **API-Schlüssel** ein. Ein kompatibler Dienst fragt außerdem nach Name, Basis-URL und Modellen. Wählen Sie **Weiter**.
3. Wählen Sie unter **Einstellungen → Sprachfunktionen**, was unter **Diktat**, **Wiedergabe** und **Gespräch** verwendet werden soll.

**OpenAI** kann alle drei. **Gemini** führt nur Gespräche. Ein kompatibler Dienst ist jeder andere Dienst mit einer OpenAI-kompatiblen Sprach-API.

### Details und Grenzen {#provider-details}

- Anbieter und Schlüssel werden auf dem CodeNomad-Server gespeichert, sodass alle damit verbundenen Apps sie teilen. Es muss kein Projekt geöffnet sein.
- Ein gespeicherter Schlüssel wird nie wieder angezeigt; lassen Sie das Feld leer, um ihn zu behalten. Ein Schlüssel funktioniert nur mit der **Basis-URL**, mit der er gespeichert wurde: Ändern Sie die URL, geben Sie den Schlüssel erneut ein.
- Der Server kann auch die Variable `OPENAI_API_KEY` verwenden. Er sendet diesen Schlüssel nur an die Adresse in `OPENAI_BASE_URL` oder, wenn die Variable nicht gesetzt ist, an OpenAI.
- Vorgaben für OpenAI: `gpt-transcribe` zum Transkribieren, `gpt-realtime-2.1-mini` zum Vorlesen, Stimme `alloy`. Für **Gespräch** ist ein **Gesprächsmodell** nötig; beim Verbinden wird eines vorgeschlagen.
- Lassen Sie bei einem kompatiblen Dienst ein Modell leer, wenn er diese Aufgabe nicht kann. Sprachmodelle vom Typ `gpt-realtime-*` verwenden `realtime`; andere Sprachmodelle verwenden `audio/speech`.
- Ein kompatibler Dienst unterstützt nicht unbedingt jedes Modell, jede Stimme oder jedes Format.

## Eingabe und Ausgabe testen {#test}

- **API-Eingabe testen**: Sprechen Sie, wählen Sie dann **Aufnahme stoppen** und prüfen Sie den Text. Nichts wird an einen Agenten gesendet.
- **Wiedergabe testen**: Hören Sie eine Probe. Speichern Sie eine geänderte Stimme vorher.

Der Anbieter kann für diese Tests Kosten berechnen.

## Einen Prompt diktieren {#dictate}

1. Öffnen Sie in einer Unterhaltung **Weitere Aktionen** und aktivieren Sie **Diktiermodus**. Daneben erscheint ein Mikrofon.
2. Tippen Sie darauf, um zu starten, und erneut, um zu stoppen, oder halten Sie es beim Sprechen gedrückt. `Ctrl+Shift+D` (`Cmd+Shift+D` unter macOS) tut dasselbe.
3. Prüfen Sie den Text und senden Sie ihn. Das Diktat sendet ihn nicht für Sie, außer Sie drücken Ihre Sendetaste, während es noch zuhört.

Mit **Esc** brechen Sie ab. Auch ein Wechsel der Unterhaltung oder das Verlassen des Fensters bricht die Aufnahme ab, während der **Diktiermodus** über Unterhaltungen, Tabs und Neustarts hinweg aktiviert bleibt, bis Sie ihn ausschalten. Im Browser braucht das Mikrofon [HTTPS](mobile.md#secure-context).

### Details und Grenzen {#dictate-details}

- **Prompt-Spracheingabe** unter **Einstellungen → Sprachfunktionen** (standardmäßig ein) legt fest, ob das Diktat angeboten wird.
- Bearbeiten Sie den Entwurf, während die Worte aufgeschrieben werden, wählen Sie **Transkription einfügen** oder **Transkription verwerfen**.
- Mit Hex oder der Spracherkennung eines Smartphones oder Browsers erscheinen die neuesten Worte über dem Eingabefeld, während Sie sprechen.
- Eine Aufnahme stoppt nach 120 Sekunden oder nach etwa 49 Sekunden, wenn in den Desktop- oder Mobil-Apps ein Sprachanbieter verwendet wird.

### Eine Engine auf diesem Gerät wählen {#desktop-dictation}

Wählen Sie unter **Einstellungen → Sprachfunktionen → Diktat** der Desktop- oder Android-App oder in einem Browser mit Spracherkennung, wer Ihre Worte aufschreibt. Solange Sie nicht wählen, wird der Anbieter des Servers verwendet oder, falls es keinen gibt, das Diktat des Geräts oder Browsers.

| Engine | Wohin Ihre Stimme geht |
| --- | --- |
| Ein Sprachanbieter | Über den CodeNomad-Server an diesen Dienst. |
| **Hex (lokal)**, auf Computern | Bleibt auf diesem Computer. |
| **Windows-Diktat** | An die [Online-Spracherkennung von Microsoft](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f). |
| **System**, unter Android 12 oder neuer mit Erkennung auf dem Gerät | Bleibt auf dem Smartphone. |
| **System**, in einem Browser mit Spracherkennung | An den Sprachdienst des Browsers oder Systems. |

In den Desktop- und Mobil-Apps kann OpenAI Ihre Worte schon beim Sprechen anzeigen: Tragen Sie unter **Einstellungen → Anbieter** als **Transkriptionsmodell** `gpt-live-transcribe` ein. Die Minute kostet mehr als mit `gpt-transcribe`, und Ihre Stimme wird beim Sprechen gesendet, auch wenn Sie danach abbrechen.

**System** braucht einen Browser mit Spracherkennung (`SpeechRecognition`), etwa Chrome, Edge oder Safari. Firefox hat keine und verwendet den Anbieter des Servers.

Hex funktioniert offline. Wählen Sie **Hex aktivieren**, nachdem Sie die angezeigte Downloadgröße geprüft haben. Sie können die Aktivierung abbrechen und fortsetzen.

#### Details und Grenzen {#engine-details}

- Hex braucht Windows (x64 oder arm64), macOS 15 oder neuer auf Apple Silicon oder Linux (x64 oder arm64) mit glibc 2.36 oder neuer, etwa Ubuntu 24.04. Es erkennt [die Sprache, die Sie sprechen](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), unabhängig von der Sprache der App, und bleibt drei Minuten geladen.
- **Windows-Diktat**: Klicken Sie einmal auf das Mikrofon. Windows zeigt seine eigene Leiste und regelt Stoppen und Sprache.
- **System** hört in der Sprache der App, des Smartphones oder des Browsers zu. Fehlt einem Smartphone die Sprache, wird Android 13 oder neuer aufgefordert, sie herunterzuladen; versuchen Sie es nach der Installation erneut.
- Ist Ihre gespeicherte Engine nicht verfügbar, wählen Sie eine andere.

## Nachrichten vorlesen lassen {#playback}

Wählen Sie bei einer Antwort eines Agenten **Nachricht vorlesen**; mit **Wiedergabe stoppen** beenden Sie das Vorlesen.

Der Anbieter des Servers liest vor, wenn er das kann. Sonst verwenden die Desktop- und Mobil-Apps die Stimme des Geräts. Um immer die Gerätestimme zu verwenden, wählen Sie **System** unter **Einstellungen → Sprachfunktionen → Wiedergabe**. Unter Linux kommt diese Stimme von [espeak-ng](https://github.com/espeak-ng/espeak-ng): Installieren Sie es zuerst, zum Beispiel mit `sudo apt install espeak-ng`. Um Systemstimme und Systemdiktat statt der Oberflächensprache den System- oder Browsereinstellungen folgen zu lassen, aktivieren Sie **Einstellungen → Erweitert → Regionale Systemeinstellungen verwenden**.

Bei einem Anbieter können Sie außerdem die **Stimme**, den **Wiedergabemodus** (**Streaming**, die Voreinstellung, beginnt, sobald Audio eintrifft; **Gepuffert** wartet auf alles) und das **Ausgabeformat** (MP3, die Voreinstellung, WAV, Opus oder AAC) festlegen.

## Sprachgespräch {#conversation}

Sprechen Sie über die Unterhaltung, in der Sie sich befinden. Wählen Sie eines unter **Einstellungen → Sprachfunktionen → Gespräch**:

- **Diktat und Wiedergabe**: Sie diktieren, und eine kurze gesprochene Zusammenfassung jeder Antwort wird Ihnen vorgelesen. Dafür braucht es nur eine Vorlesestimme.
- **Gemini Live** oder **OpenAI Realtime**: Ein Live-Assistent hört zu und antwortet. Er braucht den Schlüssel dieses Anbieters und ein **Gesprächsmodell**.

Dann in der Unterhaltung:

1. Öffnen Sie **Weitere Aktionen** und aktivieren Sie **Gesprächsmodus**. Er bleibt über Unterhaltungen, Tabs und Neustarts hinweg aktiviert, bis Sie ihn ausschalten.
2. Verwenden Sie zum Starten die Schaltfläche, die neben **Weitere Aktionen** erscheint.
3. Wählen Sie für einen Live-Assistenten **Zustimmen und starten** und erlauben Sie das Mikrofon.

Der Live-Assistent kennt Status, letzte Antwort und aktuelle Fehler der Unterhaltung, kann aber Ihre Dateien nicht lesen. Er sendet Ihre Aufträge an den Agenten, ohne Sie um Bestätigung zu bitten. Der [Berechtigungsmodus](permissions.md#conversation-mode) gilt weiterhin.

### Details und Grenzen {#conversation-details}

- Ein Live-Gespräch meldet, wenn der Agent fertig ist, fehlschlägt oder auf eine Berechtigung oder Antwort wartet. Es endet nach zwei Minuten ohne Sprache (pausiert, solange der Agent arbeitet, bis zu 15 Minuten ohne Sprache), beim Wechsel der Unterhaltung oder des Tabs und beim Schließen des Fensters. Nach einer Netzunterbrechung oder einem vorübergehenden Anbieterfehler verbindet es sich von selbst neu.
- Die App behält eine kurze Zusammenfassung des vorherigen Anrufs bis zu 45 Minuten lang im Arbeitsspeicher derselben Unterhaltung (nie auf der Festplatte, gelöscht beim Wechsel der Unterhaltung oder beim Schließen).
- Pro Benutzer oder gekoppeltem Gerät läuft nur ein Live-Gespräch gleichzeitig. Wird eines gestartet, endet das andere.
- **Antwort unterbrechen** (OpenAI) bricht die Antwort ab. **Wiedergabe stoppen** (Gemini) schaltet sie nur hier stumm: Gemini kann weitermachen und weiter Aufträge senden.
- Auf einem gespeicherten Remote-Server werden dessen Anbieter verwendet, und jeder Server fragt nach Ihrer Zustimmung.

### In einem Direkt-Thread sprechen {#direct-talk}

Siehe [Mit einem Agenten sprechen](direct.md#talk).

### Von Direkt aus anrufen {#direct-call}

Siehe [Anrufen, um Ihre Threads durchzugehen](direct.md#voice-call).

## Datenfluss und Datenschutz {#privacy}

- Diktat: Für jede Engine siehe, [wohin Ihre Stimme geht](#desktop-dictation).
- Wiedergabe: Der Text geht über den CodeNomad-Server an den Anbieter, außer das Gerät liest ihn vor.
- Live-Gespräch: Google oder OpenAI erhält Ihr Audio, Projektname, Branch, Worktree, Titel und Status der Unterhaltung und gegebenenfalls die letzte Antwort und aktuelle Fehler. Zu Anrufen siehe [Direkt](direct.md#voice-call-details).

API-Schlüssel bleiben auf dem Server. Anbieter können Ihr Konto belasten. Lesen Sie [Sicherheit](security.md), bevor Sie anderen Zugang zu Ihrem Server geben.
