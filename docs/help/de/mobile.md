# Mobile Apps und Browserzugriff

Verfolgen Sie Ihre Unterhaltungen, antworten Sie Agenten und senden Sie Anfragen vom Smartphone aus. Ihre Projekte und die Agenten bleiben auf Ihrem Computer oder Server, der eingeschaltet sein muss und auf dem CodeNomad läuft.

## Android-App {#android-app}

1. Laden Sie die signierte `arm64`-APK aus den [Downloads](download.md) herunter und installieren Sie sie. Sie braucht Android 8.0 oder neuer.
2. [Koppeln Sie sie](#connect) mit Ihrem Computer.

Die App [aktualisiert sich selbst](updates.md#desktop-update). Manche Smartphones, etwa von Xiaomi mit HyperOS, fragen bei jedem Update im Installationsprogramm von Android nach einer Bestätigung.

## App für iPhone und iPad {#ios-app}

Die App ist nicht im App Store: Sie installieren sie mit einem Sideloading-Werkzeug. Sie braucht iOS 16 oder neuer.

1. Laden Sie aus einem CodeNomad-Release `CodeNomad-ios-<version>-unsigned.ipa` herunter.
2. Installieren Sie die Datei mit einem Werkzeug wie Sideloadly, das sie mit Ihrem Apple Account signiert. Mit einem kostenlosen Konto wiederholen Sie das alle 7 Tage.
3. Aktivieren Sie auf dem Gerät den [Entwicklermodus](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device), öffnen Sie dann die App und [koppeln Sie sie](#connect).

Zum Aktualisieren prüft die App den gewählten Kanal auf neuere Releases mit diesem IPA und öffnet die Release-Seite, damit Sie die neuere Datei auf dieselbe Weise installieren können.

Diktat, Wiedergabe, Live-Gespräche und [Sprachanrufe](direct.md#voice-call) funktionieren in beiden Apps.

## Von Smartphone oder Tablet verbinden {#connect}

1. Öffnen Sie auf Ihrem Computer **Einstellungen → Remote-Zugriff → Fernsteuerung** und wählen Sie **Fernsteuerung starten**.
2. Scannen Sie in der Smartphone-App den QR-Code über die Schaltfläche neben **Serveradresse oder -link** oder fügen Sie dort den Link ein. Im Browser scannen Sie den Code mit der Kamera und öffnen den Link in dem Browser, den Sie weiter verwenden werden.

Um sich stattdessen über Ihr eigenes Netzwerk zu verbinden, verwenden Sie [direktes HTTPS](remote-control.md#direct-https). Geht die Kopplung verloren, [koppeln Sie erneut](remote-control.md#re-pair).

## CodeNomad zum Home-Bildschirm hinzufügen {#install-pwa}

Um den Browser wie eine App zu nutzen, öffnen Sie CodeNomad über HTTPS und fügen Sie es zum Home-Bildschirm hinzu. In Safari verwenden Sie **Teilen → Zu Home-Bildschirm hinzufügen**. Fragt die Verknüpfung nach einer Kopplung, koppeln Sie von dort aus.

So erhalten Sie auch [Meldungen auf dem Smartphone](settings.md#notifications): von der installierten Web-App oder einem kompatiblen Browser, über HTTPS, auf einem gekoppelten Gerät. Die Meldungen zeigen nie den Text von Nachrichten. Die Android- und die iOS-App melden sich nur, solange sie verbunden sind.

### Sicherer Kontext und Zertifikate {#secure-context}

Für das Mikrofon und andere Funktionen braucht ein Browser vertrauenswürdiges HTTPS, passend zum exakten Namen oder zur IP-Adresse. Bei einem [von CodeNomad erzeugten Zertifikat](remote-access.md#generated-certificates) installieren Sie dessen Zertifizierungsstelle auf dem Smartphone. Schalten Sie die Zertifikatsprüfung nicht ab.

## Mit Touch-Layouts arbeiten {#touch-layout}

- **Linke Seitenleiste** und **Rechte Seitenleiste** öffnen Navigation und Werkzeuge über der Unterhaltung, jeweils nur eine.
- Aktionen, die nicht passen, wandern in Menüs.
- Auf Smartphones, Tablets im Hochformat und schmalen Bildschirmen wechseln die Projekt-Tabs oben in eine Auswahlliste; **+** und die Tab-Aktionen bleiben erhalten.
- Beim Senden wird die Bildschirmtastatur nicht erneut geöffnet. Tippen Sie auf das Eingabefeld, um wieder zu schreiben.
- Während ein Agent arbeitet, können Sie über [**Weitere Aktionen**](conversations.md#follow-ups) Ihre Nachricht einreihen oder einschieben.

## Grenzen bei Funktionen und Verbindung {#limits}

| | Android-App | App für iPhone und iPad | Mobiler Browser |
| --- | --- | --- | --- |
| [Webvorschau](browser-sidecars.md#session-browser) | Ja | Ja | Ja, mit Einschränkungen |
| Diktat | Anbieter oder **System** | Anbieter | Anbieter oder **System**, über HTTPS |
| Benachrichtigungen | Nur in der App | In der App | Meldungen auf dem Smartphone möglich |

- Offline funktioniert nichts: Halten Sie den Computer [wach](settings.md#keep-computer-awake) und CodeNomad am Laufen. Sie können sein Fenster schließen. [Das Stoppen des Servers](desktop.md#windows-tabs) kappt den Zugriff.
- Angehängte Dateien kommen vom Smartphone. Projektdateien werden auf dem Computer gelesen.
- Ist **Vorherigen Zustand wiederherstellen** aktiviert, lädt derselbe Browser-Tab beim Neuladen Ihre Projekte, Entwürfe und Lesepositionen. Ein neuer Tab beginnt leer.
- Prüfen Sie nach einem Verbindungsabbruch, ob eine Aktion ausgeführt wurde, bevor Sie sie wiederholen.
