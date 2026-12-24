# Mobil uygulamalar ve tarayıcı erişimi

Android veya iPhone/iPad uygulamasıyla ya da mobil tarayıcıyla devam edin. Projeler ve ajanlar bağlı ana makinede kalır.

## Android uygulaması {#android-app}

1. CodeNomad sürümlerinden imzalı Android `arm64` APK dosyasını indirip yükleyin.
2. Eşleştirmek için ana makinenin bağlantısını **Sunucu adresi veya bağlantısı** alanına yapıştırın veya yanındaki düğmeyle QR kodunu tarayın. QR düğmesi yeniden eşleştirirken de çalışır.
3. Güncellemek için **Ayarlar → Bilgi → Güncellemeler** bölümünü açın (veya uygulama içi güncelleme bildirimini kullanın) ve daha yeni bir imzalı sürüm olduğunda **Yükle ve yeniden başlat** öğesini seçin. İlk seferde, Android sorduğunda CodeNomad'in uygulama yüklemesine izin verin; Android 12 ve sonrasında sonraki güncellemeler genellikle onay olmadan yüklenir. HyperOS'lu Xiaomi gibi bazı telefonlarda bunun yerine Android yükleyicisi açılır ve her güncellemeyi onaylamanızı ister. Güncelleme yüklendiğinde uygulama kapanır; yeniden açın.

İstemlere dosya eklemek ve indirmeleri veya tanılama raporlarını kaydetmek için Android'in yerel sistem dosya seçicisi (Storage Access Framework) kullanılır. Yerleşik web önizlemeleri Android WebView içinde açılır. Android uygulamasında dikte, sesli okuma, canlı sesli sohbet ve [sesli aramalar](voice.md) çalışır. Sistem bildirimleri kullanılamıyor; uygulama içi bildirimler ve bildirim geçmişi kullanılabilir durumda kalır.

## iPhone ve iPad uygulaması {#ios-app}

1. Bir CodeNomad sürümünden imzasız `CodeNomad-ios-<version>-unsigned.ipa` dosyasını indirin.
2. Uygulamayı, Apple hesabınızla imzalayan Sideloadly gibi bir yan yükleme aracıyla yükleyin. Ücretsiz bir hesapla her 7 günde bir yeniden imzalayıp yükleyin; daha yeni sürümleri de aynı şekilde yükleyin. iOS 16 ve sonrasında, ilk kez açmadan önce [Geliştirici Modu](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)'nu açın.
3. Eşleştirmek için ana makinenin eşleştirme bağlantısını **Sunucu adresi veya bağlantısı** alanına yapıştırıp **Bağlan** düğmesine dokunun veya yanındaki düğmeyle QR kodunu tarayın. QR düğmesi yeniden eşleştirirken de çalışır.

Dosya eklerken veya bir indirme ya da rapor kaydederken sistem dosya seçicisi açılır. Güncellemek için yeni IPA’yı yükleyin ve bildirimleri uygulamada okuyun. Dikte, sesli okuma, canlı sesli sohbet ve [sesli aramalar](voice.md) uygulamada çalışır. Web önizlemeleri için desteklenen bir tarayıcı kullanın.

## Bir telefon veya tabletten bağlanın {#connect}

Kayıtlı sunucular boş sekmedeki **Gözat** ve **Ayarlar → Sunucular** üzerinden kullanılabilir. [Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs).

1. Ana bilgisayarda **Ayarlar** → **Uzak Erişim** → **Uzaktan Kontrol** bölümünü açın. **Uzaktan Kontrolü başlat** seçeneğini kullanın veya [doğrudan erişimi etkinleştirin](remote-access.md#enable-direct-access), **Doğrudan HTTPS eşleştirme** altında erişilebilir bir **HTTPS adresi** seçin ve **HTTPS eşleştirme bağlantısı oluştur** düğmesine basın.
2. Android veya iOS uygulamasında **Sunucu adresi veya bağlantısı** yanındaki tarayıcıyı kullanın veya bağlantıyı bu alana yapıştırın. Tarayıcı için QR kodunu kamerayla tarayın veya bağlantıyı kullanmaya devam edeceğiniz tarayıcıda açın.

Doğrudan erişim için seçilen adrese yönlendirme ve HTTPS gerekir. LAN veya Tailscale adresinde oluşturulan sertifikayı CodeNomad, eşleştirme bağlantısı veya QR koduyla doğrular. Tarayıcıda önce sertifikaya güveni yapılandırın. Site verilerini temizlerseniz veya tarayıcı profilini değiştirirseniz [yeniden eşleştirin](remote-control.md#re-pair).

Yeni bir cihaz eklemek için [eşleştirilmiş bir cihazdan erişim isteyin](remote-control.md#add-device-from-paired-one).

## CodeNomad’ı ana ekrana ekleyin {#install-pwa}

1. Mobil tarayıcıda çalışan CodeNomad adresini güvenilir HTTPS üzerinden açın.
2. Tarayıcınız bu seçeneği sunuyorsa ana ekrana bir kısayol ekleyin. iPhone veya iPad’de Safari’de **Paylaş → Ana Ekrana Ekle** seçeneğini kullanın.
3. Kısayolu açın ve ayrı depolama kullanıyorsa orada eşleştirin.

Kısayol siteyi tarayıcıda açar ve bağlı sunucuyu kullanmaya devam eder. Cihazın erişimini kaldırmak için [ana makinede iptal edin](remote-control.md#paired-devices).

### Güvenli içerik ve sertifikalar {#secure-context}

Uzak erişimde tam adresle eşleşen güvenilir HTTPS kullanın. Mikrofon güvenli bağlam gerektirir. [Oluşturulan yerel CA](remote-access.md#generated-certificates) ile CA sertifikasını istemcinin güven deposuna ekleyin.

Kimlik doğrulamayı ve TLS doğrulamasını etkin tutun.

## Dokunmatik yerleşimlerle çalışın {#touch-layout}

Gezinmeyi ve araçları açmak için **Sol panel** ve **Sağ panel** kontrollerini kullanın. Dar düzenlerde paneller, masaüstü genişliğinde bir tuvali zorlamak yerine konuşmayı üst üste bindirir; bir yüzer panelin açılması diğerini kapatır. Yüzer oturum panelinde bir oturum seçmek, zaten gösterilen oturum olsa bile seçiminizi göstermek için paneli kapatır; **Geri** ve **İleri** paneli açık tutar. Proje sekme çubuğu ve konuşma başlığı eylemleri, alan sınırlı olduğunda taşma menülerine taşınır.

İleti düzenleyicisi Ajan, Model ve Düşünme kontrollerini alt satırında tutar. Alanın yüksekliği, ekran klavyesi kapalıyken konuşma alanının yüksekliğine göre belirlenir. Klavye açıldığında kontroller ve mesajlar için yer bırakmak üzere alan geçici olarak küçülebilir; kayıtlı yükseklik oranı değişmez. Uzun taslaklar yine kaydırılabilir. Yalnızca dokunmatik cihazlarda gönderme ekran klavyesini yeniden açmaz; böylece yanıtı okuyabilirsiniz, devam etmek için ileti düzenleyicisine dokunun. Bir oturum çalışırken ileti düzenleyicisinin **Diğer eylemler** menüsü, normal gönderiminizin yapmadığı davranışı (**Mesajı kuyruğa ekle** veya **Şimdi yönlendir**) donanım klavyesi kısayolu gerektirmeden sunar. İstek açmak kayıtlı yükseklik veya taslağı değiştirmeden ileti düzenleyicisini geçici küçültür. İzin/soruları üstündeki istek panelinde, yanıt eylemlerinin bulunduğu sabit alt bölüm erişilebilir kalacak şekilde yanıtlayın. Bkz. [Konuşmalar](conversations.md) ve [İzinler](permissions.md).

## Yetenek ve bağlantı sınırları {#limits}

| Yetenek | Android uygulaması | Mobil tarayıcı |
| --- | --- | --- |
| Projeler, konuşmalar, dosyalar ve izinler | Bağlı arka uç ana bilgisayarda çalışır. Dosya ekleme ve indirme/tanılama kaydetme Android'in yerel sistem dosya seçicisini (Storage Access Framework) kullanır; proje referansları ana bilgisayarda çözümlenir. | Erişim kontrollerine bağlı olarak bağlı arka uç ana bilgisayarda çalışır. Cihaz ekleri telefondan yüklenir; proje referansları ana bilgisayarda çözümlenir. |
| Eşleştirme ve güncellemeler | **Sunucu adresi veya bağlantısı** yanında yerleşik QR tarayıcı; **Ayarlar → Bilgi → Güncellemeler → Yükle ve yeniden başlat** üzerinden imzalı APK güncellemeleri. | Sistem kamerası/bağlantı ile eşleştirme; arayüz güncellemeleri bağlı ana bilgisayardan sunulur. |
| Tarayıcı önizlemesi | Gömülü Android WebView önizlemesi (masaüstü tarayıcı otomasyonu veya viewport ön ayarları yoktur). | Tarayıcı iframe geri dönüşü (yalnızca boyutlar; yerel konuk tarayıcı yetenekleri yoktur). |
| SideCar içeriği ve WebSockets | Yalnızca ana bilgisayarın geri döngüsünde. | Ana bilgisayarın geri döngüsünde veya [ana bilgisayarda izin verildiyse](browser-sidecars.md#register-sidecar) doğrudan HTTPS üzerinden. |
| Ses ve sistem bildirimleri | Ses özellikleri çalışır; dikte bir ses sağlayıcısını veya cihaz üzerinde konuşma tanıma bulunan Android 12 ya da üzerinde **Sistem** seçeneğini kullanır. Sistem bildirimleri kullanılamıyor; uygulama içi bildirimler ve geçmiş çalışmaya devam eder. | Mikrofon, pano ve bildirimler tarayıcı ve işletim sistemi desteğine, güvenli bağlama ve kullanıcı izinlerine bağlıdır. |
| Yerel masaüstü pencereleri ve çevrimdışı çalışma | Yerel arka uç, masaüstü pencereleri veya çevrimdışı çalışma alanı yoktur; projeler, kimlik bilgileri ve ajan yürütmesi ana bilgisayarda kalır. | Ana ekran kısayolu aynı siteyi tarayıcıda açar. Çalışma alanları ve ajanların çalışması için ana makineyle bağlantı gerekir. |

Sunucuyu erişilebilir tutun ve bir işlemi yinelemeden önce sonucunu kontrol edin. Masaüstü penceresini veya tarayıcıyı kapatmak CodeNomad sunucusunu arka planda çalışır durumda bırakır; masaüstü sunucusunu durduran ve bir sonraki açılışa kadar Uzaktan Denetimi çevrimdışı yapan seçenekler **Dosya → Tamamen çık** ve **Ayarlar → Bilgi → Sunucuyu durdur** seçenekleridir.

Her tarayıcı sekmesi yeniden yüklenince projeleri, konuşmaları, taslakları ve kaydırma konumlarını geri yükler. Yeni tarayıcı sekmesi boş bir proje sekmesi açar. Geri yüklemeyi kapatmak için **Ayarlar → Genel → Önceki durumu geri yükle** yolunu kullanın.
