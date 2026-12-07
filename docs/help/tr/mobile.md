# Mobil uygulamalar ve tarayıcı erişimi

Android veya iPhone/iPad uygulamasıyla ya da mobil tarayıcıyla devam edin. Projeler ve ajanlar bağlı ana makinede kalır.

## Android uygulaması {#android-app}

1. CodeNomad sürümlerinden imzalı Android `arm64` APK dosyasını indirip yükleyin.
2. Eşleştirmek için ana makinenin bağlantısını **Sunucu adresi veya bağlantısı** alanına yapıştırın veya yanındaki düğmeyle eşleştirme QR kodunu tarayın.
3. Güncellemek için **Ayarlar → Bilgi → Güncellemeler** bölümünü açın (veya uygulama içi güncelleme bildirimini kullanın) ve daha yeni bir imzalı sürüm olduğunda **Yükle ve yeniden başlat** öğesini seçin. İlk seferde, Android sorduğunda CodeNomad'in uygulama yüklemesine izin verin; Android 12 ve sonrasında sonraki güncellemeler genellikle onay olmadan yüklenir. HyperOS'lu Xiaomi gibi bazı telefonlarda bunun yerine Android yükleyicisi açılır ve her güncellemeyi onaylamanızı ister. Güncelleme yüklendiğinde uygulama kapanır; yeniden açın.

İstemlere dosya eklemek ve indirmeleri veya tanılama raporlarını kaydetmek için Android'in yerel sistem dosya seçicisi (Storage Access Framework) kullanılır. Yerleşik web önizlemeleri ve SideCar'lar gömülü Android WebView içinde açılır. Android uygulamasında ses özellikleri (dikte, oynatma ve canlı sesli sohbet) ve sistem bildirimleri kullanılamıyor; uygulama içi bildirimler ve bildirim geçmişi kullanılabilir durumda kalır.

## iPhone ve iPad uygulaması {#ios-app}

1. Bir CodeNomad Rune sürümünden imzasız `CodeNomad-Rune-ios-<version>-unsigned.ipa` dosyasını indirin.
2. Uygulamayı, Apple hesabınızla imzalayan Sideloadly gibi bir yan yükleme aracıyla yükleyin. Ücretsiz bir hesapla her 7 günde bir yeniden imzalayıp yükleyin; daha yeni sürümleri de aynı şekilde yükleyin. iOS 16 ve sonrasında, ilk kez açmadan önce [Geliştirici Modu](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)'nu açın.
3. Eşleştirmek için ana makinenin bağlantısını **Sunucu adresi veya bağlantısı** alanına yapıştırın.

Dosya eklerken veya bir indirme ya da rapor kaydederken sistem dosya seçicisi açılır. Eşleştirme bağlantılarını **Sunucu adresi veya bağlantısı** alanına yapıştırın, güncellemek için yeni IPA’yı yükleyin ve bildirimleri uygulamada okuyun. Web önizlemeleri veya ses özellikleri için desteklenen bir tarayıcı kullanın.

## Bir telefon veya tabletten bağlanın {#connect}

Kayıtlı sunucular boş sekmedeki **Gözat** ve **Ayarlar → Sunucular** üzerinden kullanılabilir. [Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs).

1. Ana bilgisayarda **Ayarlar → Uzak Erişim → Uzaktan Kontrol** öğesini açın, ardından **Uzaktan Kontrolü başlat** öğesini seçin.
2. Android uygulamasında eşleştirme QR kodunu taramak için **Sunucu adresi veya bağlantısı** yanındaki QR tarayıcı düğmesine dokunun. Mobil tarayıcıda QR kodunu cihazınızla tarayıp bağlantıyı kullanmaya devam etmek istediğiniz tarayıcıda açın.
3. Kendi ağınızda [doğrudan erişimi](remote-access.md) ayarlayın ve [doğrudan HTTPS eşleştirme bağlantısını](remote-control.md#direct-https) kullanın. Oluşturulan yerel CA ile ona güvenen bir tarayıcıda eşleştirin. Yerel uygulama için duyurulan adresle eşleşen ve yerleşik güven köküne bağlanan sertifika kullanın veya tünel üzerinden eşleştirin.

Doğrudan HTTPS, erişilebilir adres ve güvenilir sertifika gerektirir. Eşleştirmeden sonra kayıtlı sunucuyu veya aynı HTTPS adresini açarak kayıtlı kimlik bilgisiyle yeniden bağlanın. Bilgi silinmişse veya süresi dolmuşsa [yeniden eşleştirin](remote-control.md#re-pair).

## CodeNomad’ı ana ekrana ekleyin {#install-pwa}

1. Mobil tarayıcıda çalışan CodeNomad adresini güvenilir HTTPS üzerinden açın.
2. Varsa tarayıcının ana ekrana ekleme veya siteyi yükleme seçeneğini kullanın. iPhone veya iPad’de Safari’nin paylaşım menüsünden **Ana Ekrana Ekle**’yi seçin.
3. Kısayolu açın ve ayrı depolama kullanıyorsa orada eşleştirin.

Kısayol siteyi bu cihazda açar ve bağlı sunucuyu kullanır. Erişimi kaldırmak için [ana makinede cihazı iptal edin](remote-control.md#paired-devices).

### Güvenli içerik ve sertifikalar {#secure-context}

Uzak erişimde tam adresle eşleşen güvenilir HTTPS kullanın. Mikrofon güvenli bağlam gerektirir. [Oluşturulan yerel CA](remote-access.md#generated-certificates) ile CA sertifikasını istemcinin güven deposuna ekleyin.

Kurulumu düzeltmek için kimlik doğrulamayı veya TLS doğrulamayı kapatmayın.

## Dokunmatik yerleşimlerle çalışın {#touch-layout}

Gezinmeyi ve araçları açmak için **Sol panel** ve **Sağ panel** kontrollerini kullanın. Dar düzenlerde paneller, masaüstü genişliğinde bir tuvali zorlamak yerine konuşmayı üst üste bindirir; bir yüzer panelin açılması diğerini kapatır. Yüzer oturum panelinde bir oturum seçmek, zaten gösterilen oturum olsa bile seçiminizi göstermek için paneli kapatır; **Geri** ve **İleri** paneli açık tutar. Konuşma başlığı eylemleri, alan sınırlı olduğunda taşma menüsüne taşınır.

İleti düzenleyicisi Ajan, Model ve Düşünme kontrollerini alt satırında tutar. Alanın yüksekliği, ekran klavyesi kapalıyken konuşma alanının yüksekliğine göre belirlenir. Klavye açıldığında kontroller ve mesajlar için yer bırakmak üzere alan geçici olarak küçülebilir; kayıtlı yükseklik oranı değişmez. Uzun taslaklar yine kaydırılabilir. Yalnızca dokunmatik cihazlarda gönderme ekran klavyesini yeniden açmaz; böylece yanıtı okuyabilirsiniz, devam etmek için ileti düzenleyicisine dokunun. Bir oturum çalışırken ileti düzenleyicisinin **Diğer eylemler** menüsü, normal gönderiminizin yapmadığı davranışı (**Mesajı kuyruğa ekle** veya **Şimdi yönlendir**) donanım klavyesi kısayolu gerektirmeden sunar. İstek açmak kayıtlı yükseklik veya taslağı değiştirmeden ileti düzenleyicisini geçici küçültür. İzin/soruları üstündeki istek panelinde, yanıt eylemlerinin bulunduğu sabit alt bölüm erişilebilir kalacak şekilde yanıtlayın. Bkz. [Konuşmalar](conversations.md) ve [İzinler](permissions.md).

## Yetenek ve bağlantı sınırları {#limits}

| Yetenek | Android uygulaması | Mobil tarayıcı |
| --- | --- | --- |
| Projeler, konuşmalar, dosyalar ve izinler | Bağlı arka uç ana bilgisayarda çalışır. Dosya ekleme ve indirme/tanılama kaydetme Android'in yerel sistem dosya seçicisini (Storage Access Framework) kullanır; proje referansları ana bilgisayarda çözümlenir. | Erişim kontrollerine bağlı olarak bağlı arka uç ana bilgisayarda çalışır. Cihaz ekleri telefondan yüklenir; proje referansları ana bilgisayarda çözümlenir. |
| Eşleştirme ve güncellemeler | **Sunucu adresi veya bağlantısı** yanında yerleşik QR tarayıcı; **Ayarlar → Bilgi → Güncellemeler → Yükle ve yeniden başlat** üzerinden imzalı APK güncellemeleri. | Sistem kamerası/bağlantı ile eşleştirme; arayüz güncellemeleri bağlı ana bilgisayardan sunulur. |
| Tarayıcı önizlemesi | Gömülü Android WebView önizlemesi (masaüstü tarayıcı otomasyonu veya viewport ön ayarları yoktur). | Tarayıcı iframe geri dönüşü (yalnızca boyutlar; yerel konuk tarayıcı yetenekleri yoktur). |
| SideCar içeriği ve WebSockets | Bağlantı yoluna bağlıdır; Uzaktan Kontrol SideCar içerik proxy'sini engeller ve ana makine izin verdiği sürece web önizlemelerini WebSocket bağlantılarıyla birlikte sunar. [Tüm kısıtlamalara](remote-control.md) bakın. | Bağlantı yoluna bağlıdır; Uzaktan Kontrol SideCar içerik proxy'sini engeller ve ana makine izin verdiği sürece web önizlemelerini WebSocket bağlantılarıyla birlikte sunar. [Tüm kısıtlamalara](remote-control.md) bakın. |
| Ses ve sistem bildirimleri | Ses özellikleri ve sistem bildirimleri kullanılamıyor; uygulama içi bildirimler ve geçmiş çalışmaya devam eder. | Mikrofon, pano ve bildirimler tarayıcıya, işletim sistemine, güvenli bağlama ve izinlere bağlıdır. |
| Çalışma alanına erişim | Bağlı ana makineyi kullanır. | Ana ekran kısayolundan açılırsa da bağlı ana makineyi kullanır. |

Sunucuyu erişilebilir tutun ve bir işlemi yinelemeden önce sonucunu kontrol edin. Tarayıcı kapanınca bağımsız sunucu çalışır. Ana makinedeki masaüstü uygulaması ve sunucusu kapandığında Uzaktan Denetim bir sonraki açılışa kadar çevrimdışı kalır.

Her tarayıcı sekmesi yeniden yüklenince projeleri, konuşmaları, taslakları ve kaydırma konumlarını geri yükler. Yeni tarayıcı sekmesi boş bir proje sekmesi açar. Geri yüklemeyi kapatmak için **Ayarlar → Genel → Önceki durumu geri yükle** yolunu kullanın.
