# Mobil und PWA

Setzen Sie Ihre Arbeit auf dem CodeNomad-Backend-Host von einem Telefon oder Tablet aus fort – entweder mit der nativen Android-App oder über einen mobilen Browser bzw. eine installierte PWA. Beide Clients verbinden sich mit Ihrem Host; Projekte, Zugangsdaten und Agentenausführung bleiben auf dem Host.

## Android-App {#android-app}

1. Laden Sie die signierte Android-`arm64`-APK aus den CodeNomad-Releases herunter und installieren Sie sie.
2. Verbinden Sie sich über den integrierten QR-Scanner neben **Serveradresse oder -link** (für Erstkopplung und erneute Kopplung) oder fügen Sie einen Kopplungslink bzw. eine vertrauenswürdige HTTPS-Serveradresse ein.
3. Öffnen Sie zum Aktualisieren **Einstellungen → Info → Updates** (oder nutzen Sie den Update-Hinweis in der App) und wählen Sie bei einer neueren signierten Version **Installieren und neu starten**. Erlauben Sie CodeNomad beim ersten Mal, Apps zu installieren, wenn Android danach fragt; ab Android 12 werden spätere Updates in der Regel ohne Bestätigung installiert. Manche Telefone, etwa Xiaomi mit HyperOS, öffnen stattdessen den Android-Installer, der jedes Update bestätigen lässt. Nach der Installation wird die App geschlossen; öffnen Sie sie erneut.

Dateianhänge in Eingaben sowie das Speichern von Downloads und Diagnoseberichten nutzen den nativen Android-Systemdateiauswahldialog (Storage Access Framework). Eingebettete Web-Vorschauen und SideCars werden in einer Android WebView geöffnet. Sprachfunktionen (Diktat, Wiedergabe und Live-Sprachgespräch) sowie Systembenachrichtigungen sind in der Android-App nicht verfügbar; In-App-Benachrichtigungen und Verlauf bleiben verfügbar.

## iPhone- und iPad-App {#ios-app}

1. Laden Sie aus einer CodeNomad-Rune-Version die unsignierte `CodeNomad-Rune-ios-<version>-unsigned.ipa` herunter.
2. Installieren Sie sie mit einem Sideloading-Werkzeug wie Sideloadly, das sie mit Ihrem Apple-Konto signiert. Mit einem kostenlosen Konto signieren und installieren Sie sie alle 7 Tage erneut; neuere Versionen installieren Sie auf dieselbe Weise. Aktivieren Sie unter iOS 16 und neuer vor dem ersten Öffnen den [Entwicklermodus](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device).
3. Verbinden Sie sich, indem Sie einen Kopplungslink oder eine vertrauenswürdige HTTPS-Serveradresse in **Serveradresse oder -link** eingeben.

Zum Anhängen einer Gerätedatei oder Speichern eines Downloads oder Berichts öffnet sich die Dateiauswahl des Systems. Die iPhone-App zeigt keine eingebetteten Vorschauen, scannt keine QR-Codes und aktualisiert sich nicht selbst; Sprachfunktionen und Systembenachrichtigungen sind nicht verfügbar.

## Mit Telefon oder Tablet verbinden {#connect}

Gespeicherte Server sind über **Durchsuchen** im leeren Tab und **Einstellungen → Server** verfügbar. [Remote-Tabs wiederherstellen](projects.md#restore-remote-tabs).

1. Öffnen Sie auf dem Host **Einstellungen → Remote-Zugriff → Fernsteuerung** und wählen Sie **Fernsteuerung starten**.
2. Tippen Sie in der Android-App auf die QR-Scanner-Schaltfläche neben **Serveradresse oder -link**, um den Kopplungs-QR-Code zu scannen. Im mobilen Browser scannen Sie den QR-Code mit Ihrem Gerät und öffnen den Link im Browser, den Sie weiterverwenden möchten.
3. Alternativ konfigurieren Sie [Direktzugriff](remote-access.md), geben die erreichbare vertrauenswürdige HTTPS-URL des Hosts ein oder öffnen sie und melden sich mit dessen Serverpasswort an.

Fernsteuerung erfordert Gerätekopplung; Direktverbindungen benötigen Routing, erreichbaren Listener und Authentifizierung. Verwenden Sie auf dem Telefon nicht `localhost`, um Ihren Arbeitsplatzrechner zu erreichen. Verlust von Websitedaten oder Profilwechsel kann erneute Anmeldung/Kopplung erfordern; siehe [Fernsteuerung](remote-control.md). Ist der Tunnel blockiert, koppeln Sie stattdessen über eine vertrauenswürdige HTTPS-Adresse; siehe [Über direktes HTTPS koppeln](remote-control.md#direct-https).

Für ein weiteres Gerät kannst du [von einem gekoppelten Gerät aus Zugriff anfragen](remote-control.md#add-device-from-paired-one).

## PWA installieren {#install-pwa}

1. Öffnen Sie die funktionierende CodeNomad-URL über vertrauenswürdiges HTTPS in einem Browser mit Installationsunterstützung.
2. Verwenden Sie in Chrome/Edge und ähnlichen Browsern die Installationsaktion in der Adressleiste oder die angebotene Browseraktion **Install CodeNomad**. Verwenden Sie auf iPhone/iPad in Safari **Share → Add to Home Screen**; der genaue Wortlaut hängt von OS/Browser ab.
3. Öffnen Sie den neuen Starter und schließen Sie dort Anmeldung/Kopplung ab, falls dessen Browserspeicher separat ist.

Installation gilt pro Gerät/Browser und Origin. Sie installiert weder Node, Git noch OpenCode auf dem Telefon, startet kein Backend und gewährt keine nativen Desktop-Integrationen. Das Entfernen des Starters löscht keine Host-Unterhaltungen; widerrufen Sie beim Entzug des Zugriffs ein gekoppeltes Gerät separat.

### Sicherer Kontext und Zertifikate {#secure-context}

Entfernte PWA-Installation und Mikrofonzugriff benötigen einen vom Browser anerkannten sicheren Kontext. Verwenden Sie ein vertrauenswürdiges HTTPS-Zertifikat für exakt den Hostnamen/die IP. Ein erzeugtes lokales Zertifikat muss vom Client-Gerät/Browser ausdrücklich als vertrauenswürdig eingestuft werden; Warnseite oder Umgehung sind keine zuverlässige Installationseinrichtung. Browserausnahmen für localhost gelten für dieses Gerät, nicht für eine HTTP-LAN-Adresse eines anderen Hosts.

Deaktivieren Sie zur Installationsreparatur weder Authentifizierung noch TLS-Prüfung.

## Touch-Layouts nutzen {#touch-layout}

Öffnen Sie Navigation und Werkzeuge über **Linke Seitenleiste** und **Rechte Seitenleiste**. In schmalen Layouts überlagern Panels die Unterhaltung, statt eine Desktop-breite Fläche zu erzwingen; ein schwebendes Panel zu öffnen schließt das andere. Die Auswahl einer Sitzung im schwebenden Sitzungspanel schließt es, um Ihre Auswahl zu zeigen, auch bei der bereits angezeigten Sitzung; **Zurück** und **Vorwärts** lassen es geöffnet. Aktionen im Unterhaltungskopf wandern bei Platzmangel ins Überlaufmenü.

Das Eingabefeld behält Agent, Modell und Denken in der Fußzeile. Seine Größe richtet sich nach der Höhe der Unterhaltung ohne Bildschirmtastatur. Bei geöffneter Tastatur kann das Feld vorübergehend kleiner werden, damit Bedienelemente und Nachrichten erreichbar bleiben. Das gespeicherte Höhenverhältnis bleibt dabei unverändert. Lange Entwürfe bleiben scrollbar. Auf reinen Touch-Geräten öffnet Senden die Bildschirmtastatur nicht erneut, damit Sie die Antwort lesen können; tippen Sie zum Fortfahren auf das Eingabefeld. Während eine Sitzung läuft, bietet das Menü **Weitere Aktionen** des Eingabefelds **Nachricht einreihen** oder **Jetzt einschieben** an, je nachdem, was Ihr normales Senden nicht tut, ohne ein Tastenkürzel einer Hardwaretastatur zu benötigen. Eine Unterbrechung verkleinert das Eingabefeld vorübergehend, ohne gespeicherte Höhe oder Entwurf zu ändern. Beantworten Sie Berechtigungen/Fragen im Dock darüber und halten Sie dessen Aktionsfußzeile erreichbar. Siehe [Unterhaltungen](conversations.md) und [Berechtigungen](permissions.md).

## Fähigkeits- und Verbindungsgrenzen {#limits}

| Funktion | Android-App | Mobiler Browser / PWA |
| --- | --- | --- |
| Projekte, Unterhaltungen, Dateien und Berechtigungen | Arbeiten auf dem verbundenen Backend-Host. Dateianhänge und das Speichern von Downloads oder Diagnosen nutzen die native Android-Dateiauswahl (Storage Access Framework); Projektreferenzen werden auf dem Host aufgelöst. | Arbeiten auf dem verbundenen Backend-Host unter dessen Zugriffskontrollen. Geräteanhänge werden vom Telefon hochgeladen; Projektreferenzen auf dem Host aufgelöst. |
| Kopplung und Updates | Integrierter QR-Scanner neben **Serveradresse oder -link**; signierte APK-Updates über **Einstellungen → Info → Updates → Installieren und neu starten**. | Kopplung über Systemkamera/Link; UI-Updates kommen direkt vom verbundenen Host. |
| Browser-Vorschau | Eingebettete Android-WebView-Vorschau (ohne Desktop-Browserautomatisierung oder Viewport-Vorlagen). | Iframe-Fallback des Browsers (nur Abmessungen; keine nativen Gastbrowserfähigkeiten). |
| SideCar-Inhalte und WebSockets | Hängen vom Verbindungsweg ab; Fernsteuerung blockiert den SideCar-Inhaltsproxy und liefert Web-Vorschauen samt WebSockets aus, solange der Host sie erlaubt. Siehe deren [genaue Einschränkungen](remote-control.md). | Hängen vom Verbindungsweg ab; Fernsteuerung blockiert den SideCar-Inhaltsproxy und liefert Web-Vorschauen samt WebSockets aus, solange der Host sie erlaubt. Siehe deren [genaue Einschränkungen](remote-control.md). |
| Sprache und Systembenachrichtigungen | Sprachfunktionen und Systembenachrichtigungen sind nicht verfügbar; In-App-Benachrichtigungen und Verlauf funktionieren weiterhin. | Mikrofon, Zwischenablage, Benachrichtigungen und Installationsaufforderung hängen von Browser-/OS-Unterstützung, sicherem Kontext und Benutzerrechten ab. |
| Native Desktop-Fenster und Offline-Arbeit | Kein lokales Backend, keine Desktop-Fenster und kein Offline-Arbeitsbereich; Projekte, Zugangsdaten und Agentenausführung bleiben auf dem Host. | Werden nicht durch PWA-Installation bereitgestellt. Statische Oberflächendateien können im Cache liegen, Dokumente und API-Antworten sind aber kein Offline-Arbeitsbereich. |

Halten Sie das Backend erreichbar. Prüfen Sie vor Wiederholung, ob eine Aktion abgeschlossen wurde. PWA-Schließen stoppt kein eigenständiges Backend; das Beenden der Host-Desktop-App samt Backend macht Fernsteuerung bis zum nächsten Start unverfügbar.

Jeder Browser-Tab, auch die installierte PWA, behält für diesen Tab geöffnete Projekte, ausgewählte Unterhaltungen, nicht gesendete Entwürfe und Scrollpositionen: Sie kehren zurück, wenn die Seite neu lädt oder das mobile Betriebssystem sie nach einem App-Wechsel oder einer Bildschirmsperre neu lädt. Ein neuer Tab oder eine vom Betriebssystem vollständig geschlossene PWA öffnet einen leeren Tab. Schalten Sie dies für den Tab unter **Einstellungen → Allgemein → Vorherigen Zustand wiederherstellen** aus.
