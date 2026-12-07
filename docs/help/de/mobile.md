# Mobil-Apps und Browserzugriff

Arbeiten Sie in der Android- oder iPhone/iPad-App oder im mobilen Browser weiter. Projekte und Agenten bleiben auf dem verbundenen Host.

## Android-App {#android-app}

1. Laden Sie die signierte Android-`arm64`-APK aus den CodeNomad-Releases herunter und installieren Sie sie.
2. Fügen Sie zur Kopplung einen Link vom Host in **Serveradresse oder -link** ein, oder scannen Sie den Kopplungs-QR-Code über die Schaltfläche daneben.
3. Öffnen Sie zum Aktualisieren **Einstellungen → Info → Updates** (oder nutzen Sie den Update-Hinweis in der App) und wählen Sie bei einer neueren signierten Version **Installieren und neu starten**. Erlauben Sie CodeNomad beim ersten Mal, Apps zu installieren, wenn Android danach fragt; ab Android 12 werden spätere Updates in der Regel ohne Bestätigung installiert. Manche Telefone, etwa Xiaomi mit HyperOS, öffnen stattdessen den Android-Installer, der jedes Update bestätigen lässt. Nach der Installation wird die App geschlossen; öffnen Sie sie erneut.

Dateianhänge in Eingaben sowie das Speichern von Downloads und Diagnoseberichten nutzen den nativen Android-Systemdateiauswahldialog (Storage Access Framework). Eingebettete Web-Vorschauen und SideCars werden in einer Android WebView geöffnet. Sprachfunktionen (Diktat, Wiedergabe und Live-Sprachgespräch) sowie Systembenachrichtigungen sind in der Android-App nicht verfügbar; In-App-Benachrichtigungen und Verlauf bleiben verfügbar.

## iPhone- und iPad-App {#ios-app}

1. Laden Sie aus einer CodeNomad-Rune-Version die unsignierte `CodeNomad-Rune-ios-<version>-unsigned.ipa` herunter.
2. Installieren Sie sie mit einem Sideloading-Werkzeug wie Sideloadly, das sie mit Ihrem Apple-Konto signiert. Mit einem kostenlosen Konto signieren und installieren Sie sie alle 7 Tage erneut; neuere Versionen installieren Sie auf dieselbe Weise. Aktivieren Sie unter iOS 16 und neuer vor dem ersten Öffnen den [Entwicklermodus](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device).
3. Fügen Sie zur Kopplung einen Link vom Host in **Serveradresse oder -link** ein.

Beim Anhängen einer Datei oder Speichern eines Downloads oder Berichts öffnet sich die Systemdateiauswahl. Fügen Sie Kopplungslinks in **Serveradresse oder -link** ein, installieren Sie zur Aktualisierung eine neuere IPA und lesen Sie Benachrichtigungen in der App. Nutzen Sie einen unterstützten Browser für Webvorschauen und Sprachfunktionen.

## Mit Telefon oder Tablet verbinden {#connect}

Gespeicherte Server sind über **Durchsuchen** im leeren Tab und **Einstellungen → Server** verfügbar. [Remote-Tabs wiederherstellen](projects.md#restore-remote-tabs).

1. Öffnen Sie auf dem Host **Einstellungen → Remote-Zugriff → Fernsteuerung** und wählen Sie **Fernsteuerung starten**.
2. Tippen Sie in der Android-App auf die QR-Scanner-Schaltfläche neben **Serveradresse oder -link**, um den Kopplungs-QR-Code zu scannen. Im mobilen Browser scannen Sie den QR-Code mit Ihrem Gerät und öffnen den Link im Browser, den Sie weiterverwenden möchten.
3. Richten Sie im eigenen Netz den [Direktzugriff](remote-access.md) ein und verwenden Sie einen [direkten HTTPS-Kopplungslink](remote-control.md#direct-https). Koppeln Sie mit einer erzeugten lokalen CA in einem Browser, der ihr vertraut. Nutzen Sie für die native App ein Zertifikat für die angezeigte Adresse mit integrierter Vertrauenswurzel oder koppeln Sie über den Tunnel.

Direktes HTTPS braucht eine erreichbare Adresse und ein vertrauenswürdiges Zertifikat. Nach der Kopplung öffnen Sie den gespeicherten Server oder dieselbe HTTPS-Adresse erneut. Dabei wird die gespeicherte Kennung verwendet. Ist sie weg oder abgelaufen, [koppeln Sie erneut](remote-control.md#re-pair).

## CodeNomad zum Startbildschirm hinzufügen {#install-pwa}

1. Öffnen Sie die CodeNomad-URL über vertrauenswürdiges HTTPS im mobilen Browser.
2. Verwenden Sie, sofern angeboten, die Browserfunktion zum Hinzufügen zum Startbildschirm oder Installieren der Website. In Safari auf iPhone oder iPad öffnen Sie das Teilen-Menü und wählen **Zum Home-Bildschirm**.
3. Öffnen Sie die Verknüpfung und koppeln Sie das Gerät, wenn sie einen eigenen Speicher nutzt.

Die Verknüpfung öffnet die Website auf diesem Gerät und nutzt den verbundenen Server. Um den Zugriff zu entziehen, [widerrufen Sie das Gerät auf dem Host](remote-control.md#paired-devices).

### Sicherer Kontext und Zertifikate {#secure-context}

Verwenden Sie für den Fernzugriff vertrauenswürdiges HTTPS für die exakte Adresse. Das Mikrofon braucht einen sicheren Kontext. Importieren Sie bei einer [erzeugten lokalen CA](remote-access.md#generated-certificates) deren Zertifikat in den Truststore.

Deaktivieren Sie zur Installationsreparatur weder Authentifizierung noch TLS-Prüfung.

## Touch-Layouts nutzen {#touch-layout}

Öffnen Sie Navigation und Werkzeuge über **Linke Seitenleiste** und **Rechte Seitenleiste**. In schmalen Layouts überlagern Panels die Unterhaltung, statt eine Desktop-breite Fläche zu erzwingen; ein schwebendes Panel zu öffnen schließt das andere. Die Auswahl einer Sitzung im schwebenden Sitzungspanel schließt es, um Ihre Auswahl zu zeigen, auch bei der bereits angezeigten Sitzung; **Zurück** und **Vorwärts** lassen es geöffnet. Aktionen im Unterhaltungskopf wandern bei Platzmangel ins Überlaufmenü.

Das Eingabefeld behält Agent, Modell und Denken in der Fußzeile. Seine Größe richtet sich nach der Höhe der Unterhaltung ohne Bildschirmtastatur. Bei geöffneter Tastatur kann das Feld vorübergehend kleiner werden, damit Bedienelemente und Nachrichten erreichbar bleiben. Das gespeicherte Höhenverhältnis bleibt dabei unverändert. Lange Entwürfe bleiben scrollbar. Auf reinen Touch-Geräten öffnet Senden die Bildschirmtastatur nicht erneut, damit Sie die Antwort lesen können; tippen Sie zum Fortfahren auf das Eingabefeld. Während eine Sitzung läuft, bietet das Menü **Weitere Aktionen** des Eingabefelds **Nachricht einreihen** oder **Jetzt einschieben** an, je nachdem, was Ihr normales Senden nicht tut, ohne ein Tastenkürzel einer Hardwaretastatur zu benötigen. Eine Unterbrechung verkleinert das Eingabefeld vorübergehend, ohne gespeicherte Höhe oder Entwurf zu ändern. Beantworten Sie Berechtigungen/Fragen im Dock darüber und halten Sie dessen Aktionsfußzeile erreichbar. Siehe [Unterhaltungen](conversations.md) und [Berechtigungen](permissions.md).

## Fähigkeits- und Verbindungsgrenzen {#limits}

| Funktion | Android-App | Mobiler Browser |
| --- | --- | --- |
| Projekte, Unterhaltungen, Dateien und Berechtigungen | Arbeiten auf dem verbundenen Backend-Host. Dateianhänge und das Speichern von Downloads oder Diagnosen nutzen die native Android-Dateiauswahl (Storage Access Framework); Projektreferenzen werden auf dem Host aufgelöst. | Arbeiten auf dem verbundenen Backend-Host unter dessen Zugriffskontrollen. Geräteanhänge werden vom Telefon hochgeladen; Projektreferenzen auf dem Host aufgelöst. |
| Kopplung und Updates | Integrierter QR-Scanner neben **Serveradresse oder -link**; signierte APK-Updates über **Einstellungen → Info → Updates → Installieren und neu starten**. | Kopplung über Systemkamera/Link; UI-Updates kommen direkt vom verbundenen Host. |
| Browser-Vorschau | Eingebettete Android-WebView-Vorschau (ohne Desktop-Browserautomatisierung oder Viewport-Vorlagen). | Iframe-Fallback des Browsers (nur Abmessungen; keine nativen Gastbrowserfähigkeiten). |
| SideCar-Inhalte und WebSockets | Hängen vom Verbindungsweg ab; Fernsteuerung blockiert den SideCar-Inhaltsproxy und liefert Web-Vorschauen samt WebSockets aus, solange der Host sie erlaubt. Siehe deren [genaue Einschränkungen](remote-control.md). | Hängen vom Verbindungsweg ab; Fernsteuerung blockiert den SideCar-Inhaltsproxy und liefert Web-Vorschauen samt WebSockets aus, solange der Host sie erlaubt. Siehe deren [genaue Einschränkungen](remote-control.md). |
| Sprache und Systembenachrichtigungen | Sprachfunktionen und Systembenachrichtigungen sind nicht verfügbar; In-App-Benachrichtigungen und Verlauf funktionieren weiterhin. | Mikrofon, Zwischenablage und Benachrichtigungen hängen von Browser, System, sicherem Kontext und Berechtigungen ab. |
| Arbeitsbereich | Nutzt den verbundenen Host. | Nutzt den verbundenen Host, auch über eine Startbildschirm-Verknüpfung. |

Halten Sie den Server erreichbar und prüfen Sie vor einem erneuten Versuch, ob die Aktion abgeschlossen wurde. Ein eigenständiger Server läuft nach Schließen des Browsers weiter. Beenden der Desktop-App samt Server unterbricht die Fernsteuerung bis zum nächsten Start.

Beim Neuladen stellt jeder Browser-Tab seine Projekte, Gespräche, Entwürfe und Scrollpositionen wieder her. Ein neuer Browser-Tab öffnet einen leeren Projekt-Tab. Abschalten lässt sich dies unter **Einstellungen → Allgemein → Vorherigen Zustand wiederherstellen**.
