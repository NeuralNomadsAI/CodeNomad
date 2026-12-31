# Mobil uygulamalar ve tarayıcıdan erişim

Konuşmalarınızı takip edin, ajanları yanıtlayın ve telefonunuzdan istek gönderin. Projeleriniz ve ajanlar bilgisayarınızda veya sunucunuzda kalır; o makine açık ve CodeNomad çalışır durumda olmalıdır.

## Android uygulaması {#android-app}

1. İmzalı `arm64` APK'yı [indirmeler](download.md) sayfasından indirip kurun. Android 8.0 veya sonrası gerekir.
2. Bilgisayarınızla [eşleştirin](#connect).

Uygulama [kendini günceller](updates.md#desktop-update). HyperOS'lu Xiaomi gibi bazı telefonlar, her güncellemeyi Android yükleyicisinde onaylamanızı ister.

## iPhone ve iPad uygulaması {#ios-app}

Uygulama App Store'da yoktur: bir yan yükleme aracıyla kurarsınız. iOS 16 veya sonrası gerekir.

1. Bir CodeNomad sürümünden `CodeNomad-ios-<version>-unsigned.ipa` dosyasını indirin.
2. Sideloadly gibi, dosyayı Apple hesabınızla imzalayan bir araçla kurun. Ücretsiz hesapta bunu 7 günde bir yineleyin.
3. Cihazda [Geliştirici Modu](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)'nu açın, sonra uygulamayı açıp [eşleştirin](#connect).

Güncellemek için uygulama seçili kanalda bu IPA'yı içeren daha yeni sürümleri denetler ve daha yeni dosyayı aynı şekilde kurmanız için sürüm sayfasını açar.

Dikte, sesli okuma, canlı ses ve [sesli aramalar](direct.md#voice-call) iki uygulamada da çalışır.

## Telefondan veya tabletten bağlanın {#connect}

1. Bilgisayarınızda **Ayarlar → Uzak Erişim → Uzaktan Kontrol** bölümünü açın ve **Uzaktan Kontrolü başlat** seçeneğini seçin.
2. Telefon uygulamasında **Sunucu adresi veya bağlantısı** yanındaki düğmeyle QR kodu tarayın ya da bağlantıyı oraya yapıştırın. Tarayıcıda ise kodu kamerayla tarayın ve bağlantıyı kullanmaya devam edeceğiniz tarayıcıda açın.

Bunun yerine kendi ağınızdan bağlanmak için [doğrudan HTTPS](remote-control.md#direct-https) kullanın. Eşleştirme kaybolursa [yeniden eşleştirin](remote-control.md#re-pair).

## CodeNomad'ı ana ekranınıza ekleyin {#install-pwa}

Tarayıcıyı uygulama gibi kullanmak için CodeNomad'ı HTTPS üzerinden açın ve ana ekrana ekleyin. Safari'de **Paylaş → Ana Ekrana Ekle** yolunu kullanın. Kısayol eşleştirme isterse oradan eşleştirin.

[Telefon uyarıları](settings.md#notifications) da böyle alınır: eşleştirilmiş bir cihazda, HTTPS üzerinden, kurulu web uygulamasından veya uyumlu bir tarayıcıdan. Uyarılar mesaj metnini asla göstermez. Android ve iOS uygulamaları yalnızca bağlıyken bildirir.

### Güvenli bağlam ve sertifikalar {#secure-context}

Mikrofon ve diğer özellikler için tarayıcının, tam ad veya IP adresiyle eşleşen güvenilir HTTPS'e ihtiyacı vardır. [CodeNomad'ın ürettiği bir sertifika](remote-access.md#generated-certificates) kullanıyorsanız sertifika yetkilisini telefona kurun. Sertifika denetimlerini kapatmayın.

## Dokunmatik düzenlerle çalışın {#touch-layout}

- **Sol panel** ve **Sağ panel**, gezinmeyi ve araçları konuşmanın üzerinde birer birer açar.
- Sığmayan eylemler menülere taşınır.
- Telefonlarda, dikey tabletlerde ve dar ekranlarda üstteki proje sekmeleri **+** ve sekme eylemlerini koruyarak açılır listeye dönüşür.
- Göndermek ekran klavyesini yeniden açmaz. Tekrar yazmak için mesaj alanına dokunun.
- Ajan çalışırken [**Diğer eylemler**](conversations.md#follow-ups) ile mesajınızı kuyruğa alabilir veya yönlendirebilirsiniz.

## Yetenek ve bağlantı sınırları {#limits}

| | Android uygulaması | iPhone ve iPad uygulaması | Mobil tarayıcı |
| --- | --- | --- | --- |
| [Web önizlemesi](browser-sidecars.md#session-browser) | Var | Var | Var, sınırlı |
| Dikte | Sağlayıcı veya **Sistem** | Sağlayıcı | Sağlayıcı veya **Sistem**, HTTPS üzerinden |
| Bildirimler | Yalnızca uygulama içinde | Uygulama içinde | Telefon uyarıları mümkün |

- Çevrimdışı hiçbir şey çalışmaz: bilgisayarı [uyanık](settings.md#keep-computer-awake), CodeNomad'ı çalışır tutun. Penceresini kapatabilirsiniz. [Sunucuyu durdurmak](desktop.md#windows-tabs) erişimi keser.
- Eklediğiniz dosyalar telefondan gelir. Proje dosyaları bilgisayardan okunur.
- **Önceki durumu geri yükle** açıkken aynı tarayıcı sekmesini yenilediğinizde projeleriniz, taslaklarınız ve konuşmalarda kaldığınız yerler geri gelir. Yeni sekme boş başlar.
- Bağlantı koptuktan sonra bir işlemi yinelemeden önce gerçekleşip gerçekleşmediğini kontrol edin.
