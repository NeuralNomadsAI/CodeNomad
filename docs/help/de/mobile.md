# Mobil-Apps und Browserzugriff

Arbeiten Sie in der Android- oder iPhone/iPad-App oder im mobilen Browser weiter. Projekte und Agenten bleiben auf dem verbundenen Host.

## Android-App {#android-app}

1. Laden Sie die signierte Android-`arm64`-APK aus den CodeNomad-Releases herunter und installieren Sie sie.
2. Fügen Sie zur Kopplung den Link des Hosts unter **Serveradresse oder -link** ein oder scannen Sie seinen QR-Code mit der Schaltfläche daneben. Die QR-Schaltfläche funktioniert auch beim erneuten Koppeln.
3. Öffnen Sie zum Aktualisieren **Einstellungen → Info → Updates** (oder nutzen Sie den Update-Hinweis in der App) und wählen Sie bei einer neueren signierten Version **Installieren und neu starten**. Erlauben Sie CodeNomad beim ersten Mal, Apps zu installieren, wenn Android danach fragt; ab Android 12 werden spätere Updates in der Regel ohne Bestätigung installiert. Manche Telefone, etwa Xiaomi mit HyperOS, öffnen stattdessen den Android-Installer, der jedes Update bestätigen lässt. Nach der Installation wird die App geschlossen; öffnen Sie sie erneut.

Dateianhänge in Eingaben sowie das Speichern von Downloads und Diagnoseberichten nutzen den nativen Android-Systemdateiauswahldialog (Storage Access Framework). Eingebettete Web-Vorschauen öffnen sich in einer Android WebView. Diktat, Sprachwiedergabe, Live-Sprachgespräche und [Sprachanrufe](voice.md) funktionieren in der Android-App. Systembenachrichtigungen sind nicht verfügbar; In-App-Benachrichtigungen und Verlauf bleiben verfügbar.

## iPhone- und iPad-App {#ios-app}

1. Laden Sie aus einer CodeNomad-Version die unsignierte `CodeNomad-ios-<version>-unsigned.ipa` herunter.
2. Installieren Sie sie mit einem Sideloading-Werkzeug wie Sideloadly, das sie mit Ihrem Apple-Konto signiert. Mit einem kostenlosen Konto signieren und installieren Sie sie alle 7 Tage erneut; neuere Versionen installieren Sie auf dieselbe Weise. Aktivieren Sie unter iOS 16 und neuer vor dem ersten Öffnen den [Entwicklermodus](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device).
3. Fügen Sie zur Kopplung den Kopplungslink des Hosts in **Serveradresse oder -link** ein und tippen Sie auf **Verbinden**, oder scannen Sie seinen QR-Code mit der Schaltfläche daneben. Die QR-Schaltfläche funktioniert auch beim erneuten Koppeln.

Beim Anhängen einer Datei oder Speichern eines Downloads oder Berichts öffnet sich die Systemdateiauswahl. Installieren Sie zur Aktualisierung eine neuere IPA und lesen Sie Benachrichtigungen in der App. Diktat, Sprachwiedergabe, Live-Sprachgespräche und [Sprachanrufe](voice.md) funktionieren in der App. Nutzen Sie einen unterstützten Browser für Webvorschauen.

## Mit Telefon oder Tablet verbinden {#connect}

Gespeicherte Server sind über **Durchsuchen** im leeren Tab und **Einstellungen → Server** verfügbar. [Remote-Tabs wiederherstellen](projects.md#restore-remote-tabs).

1. Öffnen Sie auf dem Host **Einstellungen** → **Remote-Zugriff** → **Fernsteuerung**. Wählen Sie **Fernsteuerung starten** oder [aktivieren Sie den Direktzugriff](remote-access.md#enable-direct-access), wählen Sie unter **Direkte HTTPS-Kopplung** eine erreichbare **HTTPS-Adresse** und dann **HTTPS-Kopplungslink erstellen**.
2. Verwenden Sie in der Android- oder iOS-App den Scanner neben **Serveradresse oder -link**, oder fügen Sie dort den Link ein. Für den Browser scannen Sie den QR-Code mit der Kamera oder öffnen den Link im Browser, den Sie weiter nutzen möchten.

Direkter Zugriff erfordert Routing und HTTPS für die gewählte Adresse. Bei einem generierten Zertifikat für eine LAN- oder Tailscale-Adresse prüft CodeNomad es anhand des Kopplungslinks oder QR-Codes. Richten Sie im Browser zuerst das Zertifikatsvertrauen ein. Wenn Sie Websitedaten löschen oder das Browserprofil wechseln, [koppeln Sie erneut](remote-control.md#re-pair).

Für ein weiteres Gerät kannst du [von einem gekoppelten Gerät aus Zugriff anfragen](remote-control.md#add-device-from-paired-one).

## CodeNomad zum Startbildschirm hinzufügen {#install-pwa}

1. Öffnen Sie die CodeNomad-URL über vertrauenswürdiges HTTPS im mobilen Browser.
2. Fügen Sie eine Verknüpfung zum Startbildschirm hinzu, wenn der Browser diese Aktion anbietet. Wählen Sie in Safari auf iPhone oder iPad **Teilen → Zum Home-Bildschirm**.
3. Öffnen Sie die Verknüpfung und koppeln Sie das Gerät, wenn sie einen eigenen Speicher nutzt.

Die Verknüpfung öffnet die Website im Browser und nutzt weiterhin das verbundene Backend. [Widerrufen Sie das Gerät auf dem Host](remote-control.md#paired-devices), um ihm den Zugriff zu entziehen.

### Sicherer Kontext und Zertifikate {#secure-context}

Verwenden Sie für den Fernzugriff vertrauenswürdiges HTTPS für die exakte Adresse. Das Mikrofon braucht einen sicheren Kontext. Importieren Sie bei einer [erzeugten lokalen CA](remote-access.md#generated-certificates) deren Zertifikat in den Truststore.

Lassen Sie Authentifizierung und TLS-Prüfung aktiviert.

## Touch-Layouts nutzen {#touch-layout}

Öffnen Sie Navigation und Werkzeuge über **Linke Seitenleiste** und **Rechte Seitenleiste**. In schmalen Layouts überlagern Panels die Unterhaltung, statt eine Desktop-breite Fläche zu erzwingen; ein schwebendes Panel zu öffnen schließt das andere. Die Auswahl einer Sitzung im schwebenden Sitzungspanel schließt es, um Ihre Auswahl zu zeigen, auch bei der bereits angezeigten Sitzung; **Zurück** und **Vorwärts** lassen es geöffnet. Aktionen in der Projekttab-Leiste und im Unterhaltungskopf wandern bei Platzmangel in ihre Überlaufmenüs.

Das Eingabefeld behält Agent, Modell und Denken in der Fußzeile. Seine Größe richtet sich nach der Höhe der Unterhaltung ohne Bildschirmtastatur. Bei geöffneter Tastatur kann das Feld vorübergehend kleiner werden, damit Bedienelemente und Nachrichten erreichbar bleiben. Das gespeicherte Höhenverhältnis bleibt dabei unverändert. Lange Entwürfe bleiben scrollbar. Auf reinen Touch-Geräten öffnet Senden die Bildschirmtastatur nicht erneut, damit Sie die Antwort lesen können; tippen Sie zum Fortfahren auf das Eingabefeld. Während eine Sitzung läuft, bietet das Menü **Weitere Aktionen** des Eingabefelds **Nachricht einreihen** oder **Jetzt einschieben** an, je nachdem, was Ihr normales Senden nicht tut, ohne ein Tastenkürzel einer Hardwaretastatur zu benötigen. Eine Unterbrechung verkleinert das Eingabefeld vorübergehend, ohne gespeicherte Höhe oder Entwurf zu ändern. Beantworten Sie Berechtigungen/Fragen im Dock darüber und halten Sie dessen Aktionsfußzeile erreichbar. Siehe [Unterhaltungen](conversations.md) und [Berechtigungen](permissions.md).

## Fähigkeits- und Verbindungsgrenzen {#limits}

| Funktion | Android-App | Mobiler Browser |
| --- | --- | --- |
| Projekte, Unterhaltungen, Dateien und Berechtigungen | Arbeiten auf dem verbundenen Backend-Host. Dateianhänge und das Speichern von Downloads oder Diagnosen nutzen die native Android-Dateiauswahl (Storage Access Framework); Projektreferenzen werden auf dem Host aufgelöst. | Arbeiten auf dem verbundenen Backend-Host unter dessen Zugriffskontrollen. Geräteanhänge werden vom Telefon hochgeladen; Projektreferenzen auf dem Host aufgelöst. |
| Kopplung und Updates | Integrierter QR-Scanner neben **Serveradresse oder -link**; signierte APK-Updates über **Einstellungen → Info → Updates → Installieren und neu starten**. | Kopplung über Systemkamera/Link; UI-Updates kommen direkt vom verbundenen Host. |
| Browser-Vorschau | Eingebettete Android-WebView-Vorschau (ohne Desktop-Browserautomatisierung oder Viewport-Vorlagen). | Iframe-Fallback des Browsers (nur Abmessungen; keine nativen Gastbrowserfähigkeiten). |
| SideCar-Inhalte und WebSockets | Nur über Loopback auf dem Host. | Über Loopback auf dem Host oder über direktes HTTPS mit [Freigabe auf dem Host](browser-sidecars.md#register-sidecar). |
| Sprache und Systembenachrichtigungen | Sprachfunktionen sind verfügbar; das Diktat nutzt einen Sprachanbieter oder, ab Android 12 mit Spracherkennung auf dem Gerät, **System**. Systembenachrichtigungen sind nicht verfügbar; In-App-Benachrichtigungen und Verlauf funktionieren weiterhin. | Mikrofon, Zwischenablage und Benachrichtigungen hängen von der Unterstützung durch Browser und Betriebssystem, einem sicheren Kontext und den Benutzerrechten ab. |
| Native Desktop-Fenster und Offline-Arbeit | Kein lokales Backend, keine Desktop-Fenster und kein Offline-Arbeitsbereich; Projekte, Zugangsdaten und Agentenausführung bleiben auf dem Host. | Eine Verknüpfung auf dem Startbildschirm öffnet dieselbe Website im Browser. Arbeitsbereiche und Agentenausführung benötigen eine Verbindung zum Host. |

Halten Sie den Server erreichbar und prüfen Sie vor einem erneuten Versuch, ob die Aktion abgeschlossen wurde. Das Schließen des Desktop-Fensters oder Browsers lässt den CodeNomad-Server im Hintergrund weiterlaufen; **Datei → Vollständig beenden** oder **Einstellungen → Info → Server stoppen** stoppt den Desktop-Server und unterbricht die Fernsteuerung bis zum nächsten Start.

Beim Neuladen stellt jeder Browser-Tab seine Projekte, Gespräche, Entwürfe und Scrollpositionen wieder her. Ein neuer Browser-Tab öffnet einen leeren Projekt-Tab. Abschalten lässt sich dies unter **Einstellungen → Allgemein → Vorherigen Zustand wiederherstellen**.
