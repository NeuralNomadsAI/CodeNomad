# Mobil ve PWA

Yerel Android uygulamasını ya da mobil tarayıcı / yüklü PWA'yı kullanarak bir telefon veya tabletten CodeNomad arka uç ana bilgisayarınızdaki çalışmayı sürdürün. Her iki istemci de ana bilgisayarınıza bağlanır; projeler, kimlik bilgileri ve ajan yürütmesi ana bilgisayarda kalır.

## Android uygulaması {#android-app}

1. CodeNomad sürümlerinden imzalı Android `arm64` APK dosyasını indirip yükleyin.
2. **Sunucu adresi veya bağlantısı** yanındaki yerleşik QR tarayıcıyla bağlanın (hem ilk eşleştirme hem yeniden eşleştirme için çalışır) veya bir eşleştirme bağlantısı ya da güvenilir HTTPS sunucu URL'si yapıştırın.
3. Güncellemek için **Ayarlar → Bilgi → Güncellemeler** bölümünü açın (veya uygulama içi güncelleme bildirimini kullanın) ve daha yeni bir imzalı sürüm olduğunda **Yükle ve yeniden başlat** öğesini seçin. İlk seferde, Android sorduğunda CodeNomad'in uygulama yüklemesine izin verin; Android 12 ve sonrasında sonraki güncellemeler genellikle onay olmadan yüklenir. HyperOS'lu Xiaomi gibi bazı telefonlarda bunun yerine Android yükleyicisi açılır ve her güncellemeyi onaylamanızı ister. Güncelleme yüklendiğinde uygulama kapanır; yeniden açın.

İstemlere dosya eklemek ve indirmeleri veya tanılama raporlarını kaydetmek için Android'in yerel sistem dosya seçicisi (Storage Access Framework) kullanılır. Yerleşik web önizlemeleri ve SideCar'lar gömülü Android WebView içinde açılır. Android uygulamasında ses özellikleri (dikte, oynatma ve canlı sesli sohbet) ve sistem bildirimleri kullanılamıyor; uygulama içi bildirimler ve bildirim geçmişi kullanılabilir durumda kalır.

## iPhone ve iPad uygulaması {#ios-app}

1. Bir CodeNomad Rune sürümünden imzasız `CodeNomad-Rune-ios-<version>-unsigned.ipa` dosyasını indirin.
2. Uygulamayı, Apple hesabınızla imzalayan Sideloadly gibi bir yan yükleme aracıyla yükleyin. Ücretsiz bir hesapla her 7 günde bir yeniden imzalayıp yükleyin; daha yeni sürümleri de aynı şekilde yükleyin. iOS 16 ve sonrasında, ilk kez açmadan önce [Geliştirici Modu](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)'nu açın.
3. **Sunucu adresi veya bağlantısı** alanına bir eşleştirme bağlantısı veya güvenilir HTTPS sunucu URL'si girerek bağlanın.

Cihazdan dosya eklemek veya bir indirmeyi ya da raporu kaydetmek sistemin dosya seçicisini açar. iPhone uygulaması gömülü önizlemeleri göstermez, QR kodu taramaz ve kendini güncellemez; ses özellikleri ve sistem bildirimleri kullanılamaz.

## Bir telefon veya tabletten bağlanın {#connect}

Kayıtlı sunucular boş sekmedeki **Gözat** ve **Ayarlar → Sunucular** üzerinden kullanılabilir. [Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs).

1. Ana bilgisayarda **Ayarlar → Uzak Erişim → Uzaktan Kontrol** öğesini açın, ardından **Uzaktan Kontrolü başlat** öğesini seçin.
2. Android uygulamasında eşleştirme QR kodunu taramak için **Sunucu adresi veya bağlantısı** yanındaki QR tarayıcı düğmesine dokunun. Mobil tarayıcıda QR kodunu cihazınızla tarayıp bağlantıyı kullanmaya devam etmek istediğiniz tarayıcıda açın.
3. Alternatif olarak, [doğrudan erişim](remote-access.md) yapılandırın, ana bilgisayarın ulaşılabilir güvenilir HTTPS URL'sini girin veya açın ve sunucu parolasıyla oturum açın.

Uzaktan Kontrol, cihaz eşleştirmeyi gerektirir; doğrudan bağlantılar yönlendirme, ulaşılabilir bir dinleyici ve kimlik doğrulama gerektirir. İş istasyonunuza ulaşmak için telefonda `localhost`'yi kullanmayın. Site verilerini kaybetmek veya tarayıcı profillerini değiştirmek, yeniden oturum açmayı veya eşleştirmeyi gerektirebilir; bkz. [Uzaktan Kontrol](remote-control.md). Tünel engelliyse bunun yerine güvenilir bir HTTPS adresinde eşleştirin; bkz. [Doğrudan HTTPS ile eşleştirin](remote-control.md#direct-https).

Yeni bir cihaz eklemek için [eşleştirilmiş bir cihazdan erişim isteyin](remote-control.md#add-device-from-paired-one).

## PWA kurun {#install-pwa}

1. Kurulumu destekleyen bir tarayıcıda güvenilir HTTPS üzerinden çalışan CodeNomad URL'sini açın.
2. Chrome/Edge ve benzeri tarayıcılarda, adres çubuğu yükleme işlemini veya sunulduğunda tarayıcının **Install CodeNomad** işlemini kullanın. iPhone/iPad Safari'de **Share → Add to Home Screen** öğesini kullanın; tam ifade işletim sistemine/tarayıcıya bağlıdır.
3. Yeni başlatıcıyı açın ve tarayıcı depolama alanı ayrıysa orada oturum açmayı veya eşleştirmeyi tamamlayın.

Kurulum cihaz/tarayıcı ve origin bazındadır. Telefona Node, Git veya OpenCode kurmaz, arka uç başlatmaz veya native masaüstü entegrasyonu sağlamaz. Başlatıcıyı kaldırmak ana bilgisayardaki konuşmaları silmez; erişimi kaldırırken eşleştirilmiş cihazı ayrıca iptal edin.

### Güvenli içerik ve sertifikalar {#secure-context}

Uzaktan PWA kurulumu ve mikrofon erişimi tarayıcının tanıdığı güvenli bağlam gerektirir. Kullanılan ana bilgisayar adı/IP ile tam eşleşen güvenilir HTTPS sertifikası kullanın. Oluşturulan yerel sertifikaya istemci cihazı/tarayıcı açıkça güvenmelidir; uyarı sayfasını aşmak güvenilir kurulum değildir. Tarayıcının localhost istisnası başka bilgisayarın HTTP LAN adresine değil, o cihaza uygulanır.

Kurulumu düzeltmek için kimlik doğrulamayı veya TLS doğrulamayı kapatmayın.

## Dokunmatik yerleşimlerle çalışın {#touch-layout}

Gezinmeyi ve araçları açmak için **Sol panel** ve **Sağ panel** kontrollerini kullanın. Dar düzenlerde paneller, masaüstü genişliğinde bir tuvali zorlamak yerine konuşmayı üst üste bindirir; bir yüzer panelin açılması diğerini kapatır. Yüzer oturum panelinde bir oturum seçmek, zaten gösterilen oturum olsa bile seçiminizi göstermek için paneli kapatır; **Geri** ve **İleri** paneli açık tutar. Konuşma başlığı eylemleri, alan sınırlı olduğunda taşma menüsüne taşınır.

İleti düzenleyicisi Ajan, Model ve Düşünme kontrollerini alt satırında tutar. Alanın yüksekliği, ekran klavyesi kapalıyken konuşma alanının yüksekliğine göre belirlenir. Klavye açıldığında kontroller ve mesajlar için yer bırakmak üzere alan geçici olarak küçülebilir; kayıtlı yükseklik oranı değişmez. Uzun taslaklar yine kaydırılabilir. Yalnızca dokunmatik cihazlarda gönderme ekran klavyesini yeniden açmaz; böylece yanıtı okuyabilirsiniz, devam etmek için ileti düzenleyicisine dokunun. Bir oturum çalışırken ileti düzenleyicisinin **Diğer eylemler** menüsü, normal gönderiminizin yapmadığı davranışı (**Mesajı kuyruğa ekle** veya **Şimdi yönlendir**) donanım klavyesi kısayolu gerektirmeden sunar. İstek açmak kayıtlı yükseklik veya taslağı değiştirmeden ileti düzenleyicisini geçici küçültür. İzin/soruları üstündeki istek panelinde, yanıt eylemlerinin bulunduğu sabit alt bölüm erişilebilir kalacak şekilde yanıtlayın. Bkz. [Konuşmalar](conversations.md) ve [İzinler](permissions.md).

## Yetenek ve bağlantı sınırları {#limits}

| Yetenek | Android uygulaması | Mobil tarayıcı / PWA |
| --- | --- | --- |
| Projeler, konuşmalar, dosyalar ve izinler | Bağlı arka uç ana bilgisayarda çalışır. Dosya ekleme ve indirme/tanılama kaydetme Android'in yerel sistem dosya seçicisini (Storage Access Framework) kullanır; proje referansları ana bilgisayarda çözümlenir. | Erişim kontrollerine bağlı olarak bağlı arka uç ana bilgisayarda çalışır. Cihaz ekleri telefondan yüklenir; proje referansları ana bilgisayarda çözümlenir. |
| Eşleştirme ve güncellemeler | **Sunucu adresi veya bağlantısı** yanında yerleşik QR tarayıcı; **Ayarlar → Bilgi → Güncellemeler → Yükle ve yeniden başlat** üzerinden imzalı APK güncellemeleri. | Sistem kamerası/bağlantı ile eşleştirme; arayüz güncellemeleri bağlı ana bilgisayardan sunulur. |
| Tarayıcı önizlemesi | Gömülü Android WebView önizlemesi (masaüstü tarayıcı otomasyonu veya viewport ön ayarları yoktur). | Tarayıcı iframe geri dönüşü (yalnızca boyutlar; yerel konuk tarayıcı yetenekleri yoktur). |
| SideCar içeriği ve WebSockets | Bağlantı yoluna bağlıdır; Uzaktan Kontrol SideCar içerik proxy'sini engeller ve ana makine izin verdiği sürece web önizlemelerini WebSocket bağlantılarıyla birlikte sunar. [Tüm kısıtlamalara](remote-control.md) bakın. | Bağlantı yoluna bağlıdır; Uzaktan Kontrol SideCar içerik proxy'sini engeller ve ana makine izin verdiği sürece web önizlemelerini WebSocket bağlantılarıyla birlikte sunar. [Tüm kısıtlamalara](remote-control.md) bakın. |
| Ses ve sistem bildirimleri | Ses özellikleri ve sistem bildirimleri kullanılamıyor; uygulama içi bildirimler ve geçmiş çalışmaya devam eder. | Mikrofon, pano, bildirimler ve yükleme istemi tarayıcı/işletim sistemi desteğine, güvenli bağlama ve kullanıcı izinlerine bağlıdır. |
| Yerel masaüstü pencereleri ve çevrimdışı çalışma | Yerel arka uç, masaüstü pencereleri veya çevrimdışı çalışma alanı yoktur; projeler, kimlik bilgileri ve ajan yürütmesi ana bilgisayarda kalır. | PWA kurulduğunda sağlanmaz. Statik arayüz varlıkları önbelleğe alınabilir ancak belgeler ve API yanıtları çevrimdışı bir çalışma alanı değildir. |

Arka ucu erişilebilir tutun. Yeniden denemeden önce işlemin tamamlanıp tamamlanmadığını kontrol edin. PWA kapatmak bağımsız arka ucu durdurmaz; ana bilgisayardaki masaüstü uygulamasından ve arka uçtan çıkmak Uzaktan Kontrolü sonraki başlatmaya kadar kullanılamaz yapar.

Yüklü PWA dahil her tarayıcı sekmesi, açık projelerini, seçili konuşmalarını, gönderilmemiş taslaklarını ve kaydırma konumlarını o sekme için saklar: sayfa yeniden yüklendiğinde veya mobil işletim sistemi onu uygulama değişikliği ya da ekran kilidinden sonra yeniden yüklediğinde geri gelirler. Yeni bir sekme veya işletim sisteminin tamamen kapattığı bir PWA boş sekmeyle açılır. Bunu sekme için **Ayarlar → Genel → Önceki durumu geri yükle** ile kapatın.
