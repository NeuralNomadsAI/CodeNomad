# Direkt

Unter Direkt schreiben Ihnen Agenten kurze Nachrichten und Fragen, sodass Sie nicht ganze Unterhaltungen lesen müssen. Antworten Sie getippt oder gesprochen, in CodeNomad oder über Telegram, Discord oder Slack.

## Ihre Threads lesen {#threads}

Öffnen Sie **Direkt** in der oberen Leiste, auf schmalen Bildschirmen über deren Menü. Auf Smartphones füllt Direkt den gesamten Bildschirm, sodass Sie zwischen Threads wechseln können, ohne zur Entwicklungsansicht zurückzukehren. Jeder Thread gehört zu einer Unterhaltung. Das Suchfeld filtert nach Agent, Titel, Projektordner oder letzter Nachricht, und **Antwort nötig** zeigt die Anzahl der Threads, in denen eine Frage oder Entscheidung auf Sie wartet. In einem Thread zeigt ein Abzeichen neben **Zurück** ungelesene Nachrichten in anderen Threads, und die Schaltfläche in der Kopfzeile öffnet die zugehörige Unterhaltung.

## Einen Thread beginnen {#start-thread}

Bitten Sie den Agenten in seiner Unterhaltung, zum Beispiel: „Schick mir deine Ergebnisse auf Direkt.“ Der Thread erscheint dann unter **Direkt**. Dort erscheint auch eine Frage, die der Agent Ihnen mit einem Formular stellt.

## Antworten {#reply}

Öffnen Sie den Thread, schreiben Sie Ihre Antwort und drücken Sie Enter. Sie erreicht den Agenten auch, während er arbeitet: kompatible laufende Werkzeuge wechseln ohne Abbruch in den Hintergrund, damit der Agent zuerst im Direkt-Thread antwortet, bevor er weitermacht. Sie können auch eine der angebotenen Antworten wählen oder sein Fragenformular ausfüllen.

Um Bilder oder Dateien zu senden, fügen Sie sie ein, ziehen Sie sie hinein oder nutzen Sie die Büroklammer: bis zu 10 Dateien und insgesamt 20 MiB.

Berechtigungen werden nicht in einem Thread freigegeben: [Geben Sie sie in der Unterhaltung frei](permissions.md#permission-decisions).

### Details und Grenzen {#reply-details}

- Zeigt eine Nachricht **Fehlgeschlagen**, wählen Sie **Erneut versuchen**. Fehlt diese Schaltfläche, hängen Sie die Dateien erneut an und senden Sie die Nachricht noch einmal.
- CodeNomad behält bis zu 128 Threads und 200 Nachrichten pro Thread. Die ältesten werden entfernt.
- Um auf dem Smartphone benachrichtigt zu werden, aktivieren Sie **Direktnachrichten** unter [Push-Benachrichtigungen](settings.md#notifications).

## Mit einem Agenten sprechen {#talk}

Öffnen Sie einen Thread, tippen Sie auf **Mit dem Agenten sprechen** und sprechen Sie. Nach einer kurzen Pause werden Ihre Worte so gesendet, wie Sie sie gesagt haben. Neue Nachrichten des Agenten werden vorgelesen; wenn Sie sprechen, pausiert das Vorlesen. Tippen Sie erneut, um zu beenden. Auch das Verlassen des Threads beendet es.

Zwischen Ihnen und dem Agenten sitzt kein Sprachassistent. Verwendet werden Ihre [Diktier-Engine](voice.md#desktop-dictation) und Ihre [Vorlesestimme](voice.md#playback).

### Details und Grenzen {#talk-details}

- In einem Thread erfordert das Diktat **System** auf dem Smartphone Android 13 oder neuer und funktioniert nicht im Browser.
- Mit **Windows-Diktat** tippt Windows Ihre Worte in das Antwortfeld: Drücken Sie Enter, um sie zu senden. Verwenden Sie Kopfhörer, sonst wird vielleicht auch Ihr Lautsprecher mitgeschrieben. Solange das Feld ungesendeten Text enthält, wird nichts Neues vorgelesen.
- **Esc** verwirft noch nicht gesendete Worte und beendet dann das Vorlesen.

## Anrufen, um Ihre Threads durchzugehen {#voice-call}

Wählen Sie **Sprachanruf starten**. Der Sprachassistent sagt Ihnen, was wartet, kündigt neue Nachrichten an und sendet Ihre gesprochenen Antworten. Er kann mit Ihnen ein Fragenformular ausfüllen und sendet Ihre Auswahl, sobald Sie sie bestätigen.

Der Anruf erreicht auch Ihre anderen Unterhaltungen: Fragen Sie nach ihrem Status, ihrer letzten Antwort oder aktuellen Fehlern, oder geben Sie ihnen einen Auftrag. Sagen Sie nur „die“ oder „sie“, versteht der Assistent darunter die Unterhaltung, die auf dem Bildschirm geöffnet ist.

Der Assistent sendet Nachrichten, ohne Sie um Bestätigung zu bitten. Berechtigungen kann er nicht freigeben.

Für den Anruf ist **Gemini Live** oder **OpenAI Realtime** nötig, [eingerichtet unter Sprachfunktionen](voice.md#conversation). Er läuft weiter, wenn Sie den Tab wechseln oder **Direkt** schließen, bis Sie **Auflegen** wählen.

### Details und Grenzen {#voice-call-details}

- Der Anruf meldet neue Direktnachrichten sowie Abschluss, Fehlschlag oder ausstehende Berechtigungen verfolgter Unterhaltungen. Er endet nach zwei Minuten ohne Sprache (pausiert, solange ein verfolgter Agent arbeitet, bis zu 15 Minuten ohne Sprache). Auch der Start eines anderen Sprachgesprächs beendet ihn.
- Die App behält eine kurze Zusammenfassung des vorherigen Anrufs bis zu 45 Minuten lang im Arbeitsspeicher desselben Servers (nie auf der Festplatte, gelöscht beim Serverwechsel oder beim Schließen).
- Solange CodeNomad auf dem Bildschirm ist, bleibt dieser während eines Anrufs an (ein Browser kann das ablehnen). In der App für iPhone und iPad läuft der Anruf bei gesperrtem Bildschirm weiter. In der Android-App pausiert der Anruf beim Sperren des Smartphones oder beim App-Wechsel.
- Google oder OpenAI erhält Ihr Audio, Ihre Direkt-Threads und deren Nachrichten sowie die Titel, Ordner, Status, letzten Antworten und aktuellen Fehler Ihrer Unterhaltungen. Die App holt zuerst Ihre Zustimmung ein, und Ihr Konto kann belastet werden.

## Aus Telegram, Discord oder Slack antworten {#chat-apps}

Verknüpfen Sie einen Thread mit einer Chat-App, um seine Nachrichten dort zu erhalten und von überall zu antworten. Ihr Computer muss eingeschaltet bleiben und CodeNomad muss laufen; das Fenster darf geschlossen sein. Eine öffentliche Adresse oder ein offener Port ist nicht nötig.

Auf diesem Computer oder einem [gekoppelten Gerät](remote-control.md#start-and-pair):

1. Öffnen Sie **Einstellungen → Chat** und klappen Sie [Telegram](#telegram), [Discord](#discord) oder [Slack](#slack) auf.
2. Erstellen Sie den Bot, fügen Sie sein Token ein und wählen Sie **Prüfen und speichern**.
3. Wählen Sie **Kopplungscode erstellen** und senden Sie den Code an den Bot.
4. Wählen Sie unter **Verknüpfte Direkt-Threads** einen **Direkt-Thread** und dann **Thread verknüpfen**. **Test senden** prüft die Verbindung.

Um neue Threads automatisch an Ihren Standard-Chat oder -Kanal zu senden, aktivieren Sie unter **Erweitert** die Option **Neue Direkt-Threads automatisch spiegeln** und wählen Sie dort diesen Chat.

### Telegram {#telegram}

Wählen Sie **BotFather öffnen** und erstellen Sie mit `/newbot` einen Bot. Verwenden Sie einen Bot nur für dieses CodeNomad. Zum Koppeln scannen Sie den QR-Code, wählen Sie **In Telegram öffnen** oder senden Sie `/pair <CODE>` von Ihrem eigenen Konto. **Eigenes Telegram-Thema erstellen** gibt jedem Thread ein eigenes Thema.

### Discord {#discord}

Wählen Sie **Discord Developer Portal öffnen** und erstellen Sie einen Bot. Senden Sie `!pair <CODE>` in einer Direktnachricht oder einem privaten Kanal mit ihm.

### Slack {#slack}

Wählen Sie **Slack Apps öffnen** und erstellen Sie eine App mit aktiviertem Socket Mode. Fügen Sie sowohl **Bot-Token (xoxb-)** als auch **App-Token (xapp-)** ein. Senden Sie `pair <CODE>` in einer Direktnachricht an die App. **Eigenen Slack-Thread erstellen** gibt jedem CodeNomad-Thread einen eigenen Slack-Thread.

### Dort antworten {#chat-answers}

Antworten Sie auf die Nachricht des Agenten oder tippen Sie auf ihre Schaltflächen. Erkennt der Bot nicht, welchen Thread Sie meinen, antworten Sie auf eine seiner Nachrichten (in Slack innerhalb des Threads des Agenten). Die Bots verstehen nur Text.

Ein Fragenformular wird Frage für Frage gestellt. Um eine eigene Antwort zu tippen, antworten Sie auf die Nachricht mit der Frage, oder wählen Sie **Andere Antwort…** und senden Sie dann Ihre Antwort. Manche Formulare, etwa solche mit bedingten Feldern, müssen in CodeNomad beantwortet werden. Berechtigungen und Entscheidungen in Missionen, die auf Sie warten, beantworten Sie nur in CodeNomad.

### Details und Grenzen {#chat-limits}

- Ein Kopplungscode gilt einmal, zehn Minuten lang und für zehn Versuche. Akzeptiert wird nur das Konto, das ihn verwendet hat.
- Tokens sind durch die Windows-Verschlüsselung oder den macOS-Schlüsselbund geschützt. Unter Linux liegen sie in einer Datei, die nur Ihr Benutzer lesen kann.
- Um den Zugriff sofort zu kappen, öffnen Sie **Erweitert** und wählen Sie **Entkoppeln**, **Bot entfernen** oder bei Slack **App entfernen**.
