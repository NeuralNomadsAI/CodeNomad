# Updates

Aktualisieren Sie CodeNomad aus der App und erfahren Sie, was sich ändert, wenn Sie von einer früheren Version kommen.

## Eine Desktop- oder Android-Installation aktualisieren {#desktop-update}

1. Speichern Sie Ihre Arbeit in jedem Fenster.
2. Wählen Sie **Einstellungen → Info → Updates** oder auf dem Desktop **Hilfe → Nach Updates suchen…**.
3. Prüfen Sie die angebotene Version und wählen Sie dann **Installieren und neu starten**.

Unter Android erlauben Sie CodeNomad beim ersten Mal auf der Seite, die Android öffnet, Apps zu installieren. Wenn sich die App schließt, öffnen Sie sie erneut.

Ein Desktop-Update schließt alle Fenster und startet den CodeNomad-Server neu. OpenCode läuft weiter.

### Einen anderen Computer aktualisieren {#remote-update}

Lassen Sie CodeNomad auf diesem Computer geöffnet. Öffnen Sie auf dem gekoppelten Gerät **Einstellungen → Info**. Wenn **Server** angezeigt wird, wählen Sie den Computer aus. Prüfen Sie seinen Namen und die angebotene Version und wählen Sie **CodeNomad aktualisieren**. Beim Neustart der Anwendung auf dem Computer wird die Verbindung kurz unterbrochen.

Lassen Sie den Computer bei einer langsamen Verbindung den Download abschließen. Prüfen Sie nach einem Verbindungsabbruch die installierte Version, bevor Sie es erneut versuchen.

### Details und Grenzen {#update-details}

- CodeNomad prüft die Signatur dessen, was es installiert.
- Kann es das Update nicht selbst installieren, öffnet **Update herunterladen** die Release-Seite; unter Android heißt die Schaltfläche **APK herunterladen**.
- Auf iPhone und iPad prüft die App den gewählten Kanal auf Releases mit dem unsignierten IPA und öffnet die Release-Seite für die manuelle Installation.
- Unter Linux müssen das AppImage und sein Ordner beschreibbar sein und dürfen keine symbolischen Links sein.

### Was die Update-Suche sendet {#update-privacy}

Beim Start und danach höchstens einmal am Tag sucht CodeNomad über `updates.neuralnomadsai.org` nach einer neuen Version, einen Dienst von NeuralNomadsAI, der bei Cloudflare läuft. Gesendet werden die CodeNomad-Version, der Update-Kanal, das Betriebssystem und ob die App oder der Server fragt. Damit zählen wir nur die genutzten Versionen: Es werden keine Kennung, kein Cookie, kein Projekt und keine Unterhaltung gesendet, und der Dienst speichert Ihre IP-Adresse nicht, die Cloudflare wie bei jeder Website sieht. Andere Suchen, und diese, wenn der Dienst nicht antwortet, gehen direkt an GitHub.

## Den Release-Kanal wählen {#feed}

Stellen Sie unter **Einstellungen → Info → Updates** den **Update-Kanal** auf **Stabile Releases**, **Vorschau- und stabile Releases** oder **Alpha-Releases (Rune)** und wählen Sie dann **Aktualisieren**. Ihre Daten ändern sich nicht.

Ohne Auswahl folgen Sie dem Kanal der installierten Version. Vorschau- und Alpha-Releases sind zum Testen gedacht und können mit einer niedrigeren Versionsnummer als Ihrer angeboten werden: Lesen Sie die Versionshinweise und sichern Sie zuerst wichtige Entwürfe.

## Von CodeNomad 2.0.x aktualisieren {#from-2-0}

CodeNomad 2.1 braucht kein Plugin in OpenCode. Es entfernt das von früheren Versionen installierte Plugin und verschiebt Ihre [Missionen](missions.md#lifetime) auf den CodeNomad-Server, ein für alle Mal.

Stoppen Sie jedes noch laufende CodeNomad 2.0.x, auch Server: Bis dahin werden die Missionen nicht verschoben, und das Plugin bleibt.

Wenn Sie zu 2.0.x zurückkehren:

- Dort erscheinen die Missionen pausiert und auf dem Stand zum Zeitpunkt des Updates: Setzen Sie die fort, die Sie möchten. Was sie in 2.1 getan haben, wird nicht zurückübertragen.
- Sobald Sie in 2.1 einen Sprachanbieter bearbeiten oder einen anderen wählen, findet ein älteres CodeNomad mit derselben Konfiguration Ihre Sprachschlüssel und -modelle nicht mehr.

## Einen eigenständigen Server aktualisieren {#standalone-update}

Stoppen Sie den Server, führen Sie `codenomad-rs upgrade` aus und starten Sie ihn dann mit denselben Optionen wieder. Zu Kanälen und Grenzen siehe [Einen eigenständigen Server aktualisieren](server.md#maintenance). Kann sich der Server aus der App selbst aktualisieren, erscheint **Server aktualisieren** unter **Einstellungen → Info**.

## OpenCode getrennt warten {#opencode-separate}

Wenn Sie CodeNomad aktualisieren, wird OpenCode weder aktualisiert noch neu gestartet oder neu geladen. Siehe [Aktualisieren, neu starten oder neu laden](opencode.md#maintenance). Prüfen Sie nach einem Neustart eine Unterhaltung, bevor Sie etwas erneut senden.
