# CodeNomad

Geliştiriciler için yerel Rust OpenCode istemcisi: birçok ajan, proje, uzun konuşma ve Git çalışma ağacını yönetmek için `codenomad-rs` destekli masaüstü, tarayıcı ve mobil çalışma alanı.

[CodeNomad'i indirin](download.md)

{{tour-video}}

## Uzun işleri Görevlere devredin {#missions}

Sonucu açıklayın. Koordinatör görevleri planlar, OpenCode konuşmalarına devreder ve sonuçları bildirir. Bir kez, zamanlamayla veya olayla başlatın. Formda oluşturduğunuz görev varsayılan olarak duraklatılmış olur; oluşturulduktan sonra çalışması için **Otomatik başlat** seçeneğini açın. Bir ajanın oluşturduğu görev, zamanlaması yoksa hemen başlar. Bkz. [Görevler](missions.md). Bkz. [İş akışı rehberleri](playbooks.md).

## Telefonunuzdan çalışmaya devam edin {#phone-access}

Uzaktan Kontrol, bir telefonu, tableti veya başka bir bilgisayarı tek kullanımlık bir bağlantı ya da QR kodu aracılığıyla, gelen bir ağ bağlantı noktası açmadan çalışan CodeNomad arka ucunuzla eşleştirir. Telefondan konuşmaları takip edebilir, soruları ve izinleri yanıtlayabilirsiniz; projeler, kimlik bilgileri ve ajan yürütmesi ana bilgisayarda kalır. Bkz. [Uzaktan Kontrol](remote-control.md) ve [Mobil erişim](mobile.md).

## Uzun geçmişlerde yolunuzu bulun {#large-histories}

Bir konuşmanın saklanan tüm geçmişinde arayın veya gerektiğinde araç çıktısı ve düşünceler de dahil olmak üzere açık projedeki ve çalışma ağaçlarındaki sonuçları sıralayın. Mesaj zaman çizelgesi, aradaki her mesajı yüklemeden uzun oturumlar arasında atlamanızı sağlar. Bkz. [Geçmiş, arama ve temizleme](history.md).

## Önce bunu okuyun {#read-this-first}

CodeNomad çalışma alanınızı tek, paylaşılan OpenCode arka plan hizmetine bağlar. Oturumlar ve mesajlar OpenCode'a; sekmeler, ileti taslakları ve yerleşim CodeNomad istemcisine aittir. Sekmeyi kapatmak projeyi CodeNomad'de kapatır; oturumlar OpenCode'da devam eder ve projeyi yeniden açtığınızda bulunur. CodeNomad'i kapatmak OpenCode'u durdurmaz.

1. [Ana bilgisayar gereksinimleri](install.md#requirements) ve [OpenCode kurulumu](opencode.md)'yi kontrol edin.
2. [Bir proje açın](projects.md), ardından görüşmenin Aracı, Model ve Düşünme kontrollerini seçin.
3. Kimlik bilgilerini değiştirmeden, bir hizmeti yeniden başlatmadan veya geçmişi silmeden önce etkilenen kapsamı kontrol edin. Diğer istemciler aynı yerel hizmeti kullanabilir.

Kamu yardım sitesi CodeNomad, arka ucu veya oturum açma bilgileri olmadan çalışır. Masaüstündeki **Yardım → CodeNomad Yardımı** ve komut paletindeki **Yardımı aç**, onu geçerli kullanıcı arayüzü dilinde ayrı ayrı açar. Dil değişiklikleri saklanan konuşmaları çevirmez.

Masaüstü uygulaması kayıtlı uzak projelerden de yerel **Ayarlar** penceresini açar. Tarayıcı ve mobil uygulama ayarları ana görünümde gösterir. **Ayarlar → Provider'lar** gibi yollar iki görünümde de aynı bölümü gösterir.

Hazırlanmış bir ana bilgisayarda bağımsız bir tarayıcı çalışma alanı için, [sunucu kılavuzu](server.md) `codenomad-rs` çalıştırmayı ve kimlik doğrulama/TLS gereksinimlerini açıklar:

```sh
codenomad-rs serve --generate-token
```

## İstemcinizi seçin {#choose-your-client}

| Yetenek | Yerel masaüstü | Doğrudan tarayıcı (WASM) | Android uygulaması ve Uzaktan Kontrol |
| --- | --- | --- | --- |
| Projeler, konuşmalar, dosyalar ve geçmiş | Arka ucun klasörleri ve yerel oturumlar | Bağlı sunucunun klasörleri ve oturumları | Ana bilgisayarın yetkili çalışma alanı yüzeyleri (Android, ekler ve kaydedilen dosyalar için sistem dosya seçicisini kullanır) |
| Ayarlar ve pencereler | Yerel ayar penceresi ve birden fazla masaüstü penceresi | Gömülü ayarlar | Mobil ve web’de gömülü ayarlar; masaüstü uygulamasında yerel pencere |
| Oturum tarayıcı önizlemesi | Windows, macOS ve Linux'ta yerel WebView (WebView2, WKWebView, WebKitGTK) | Mevcut olduğunda iframe | Android uygulamasında Android WebView; ana bilgisayar web önizlemelerine izin verdiği sürece tarayıcıda iframe |
| Yerel masaüstü/tarayıcı otomasyonu | Sunucuya bağlı diğer bilgisayarlardakiler dahil açık pencereler ve önizlemeler | Yerel masaüstü otomasyonunun yerini almaz | Eşleştirilmiş bir bilgisayardaki masaüstü uygulaması pencereleri; telefonlar ve tarayıcılar otomatikleştirilemez |
| Kimlik doğrulama | Yerel önyükleme veya parola oturumu | Ana bilgisayarın geri döngüsünde parola; başka cihazdan [doğrudan HTTPS eşleştirmesi](remote-control.md#direct-https) | Uzaktan Kontrol veya doğrudan HTTPS ile [bağlantı ya da QR koduyla eşleştirme](mobile.md#connect) |
| Kurulum ve güncellemeler | İmzalı uygulama içi güncellemeleri olan yerel uygulama | `codenomad-rs` tarafından sunulan web uygulaması | Uygulama içi güncellemeli Android `arm64` APK, elle yüklenen iPhone/iPad uygulaması veya mobil tarayıcı |

Sınırlar için [web önizlemeleri ve SideCar’lar](browser-sidecars.md), [Uzaktan Denetim](remote-control.md) ve [mobil erişim](mobile.md) konularına bakın. Proje yolları bağlı ana makinede çözümlenir.

## Durumun kime ait olduğunu bilin {#state-and-scope}

| Terim | CodeNomad'deki anlamı |
| --- | --- |
| Proje sekmesi / çalışma alanı / örnek | Açıkça açılmış bir klasöre CodeNomad bağlantısı; birden fazla sekme paylaşılan hizmeti kullanabilir. |
| Konuşma / oturum | Yerel OpenCode geçmişi ve dizini ile ilişkili yürütme. |
| Aile | Konuşma ve tüm alt oturumları; taşıma, etkinlik ve Görev kontrolleri açısından önemlidir. |
| Çalışma ağacı | Göz atma veya oturum yerleştirme için seçilen, sahipliği doğrulanmış depo çalışma kopyası. Göz atmak konuşmayı taşımaz. |
| Location | OpenCode'un dizin kapsamlı yerel çalışma zamanı bağlamı; proje sekmesini kapatmak bu bağlamı kaldırmaz veya oturumlarını durdurmaz. |
| CodeNomad arka uç | Çalışma alanı, Git, kimlik doğrulama ve istemci bağlantısı sağlayan sunucu. Hesabı ve ortamı, arka uç dosya sistemi erişimini belirler. |
| Yapılandırma | sunucunun yapılandırma dizini altındaki CodeNomad ayarları; Global/Project OpenCode ayarlarının kendi yerel kapsamları vardır. |
| Pencere | Kendi sekmeleri, gezinmesi, taslakları ve geri yüklenen görünümü. Yerel geçmiş her pencere için kopyalanmaz, paylaşılır. |
| Masaüstü veri profili | Ayarlar'da seçilen yerel/istemci depolama; OpenCode oturumlarını veya paylaşılan her yapılandırmayı otomatik olarak yalıtmaz. |

Çalışma alanı kökü, CodeNomad'in açabileceği klasörleri sınırlar; ajan için korumalı alan değildir. Ana bilgisayarı dışarı açmadan veya geniş araç erişimi vermeden önce [güvenlik](security.md) sayfasını inceleyin.

## Göreve göre keşfedin {#explore-by-task}

| Görev | Rehber |
| --- | --- |
| Çalışma alanını kurun veya sunun | [Kurulum](install.md), [Sunucu başvurusu](server.md), [Ağ ve TLS](remote-access.md) |
| Çalışma kopyaları ve konuşmalar arasında çalışın | [Projeler](projects.md), [Konuşmalar](conversations.md), [Dosyalar](files.md) |
| Geçmişi bulun veya güvenle temizleyin | [Geçmiş](history.md) |
| Konuşma izinlerini ayarlayın veya istekleri yanıtlayın | [İzin modları](permissions.md#conversation-mode), [Sorular ve izinler](permissions.md) |
| Sınırlı veya zamanlanmış işleri koordine edin | [Görevler](missions.md) |
| Yürütme ve entegrasyonları yapılandırma | [OpenCode](opencode.md), [Sağlayıcılar](providers.md), [Entegrasyonlar](integrations.md) |
| Başka bir cihaz bağlayın | [Uzaktan Kontrol](remote-control.md), [Güvenlik](security.md), [Mobil](mobile.md) |
| Çalışma alanını uyarlayın | [Ayarlar](settings.md), [Kısayollar](shortcuts.md), [Ses](voice.md), [Uzantılar](extensions.md) |
| Yerel uygulamayı yönetin | [Masaüstü](desktop.md), [Tarayıcı önizlemeleri ve SideCars](browser-sidecars.md), [Güncellemeler](updates.md) |
| Teşhis edin veya katkıda bulunun | [Sorun giderme](troubleshooting.md), [Hata raporları ve kaynaktan derleme](support.md), [CodeNomad'i destekleyin](sponsor.md) |

## Çalışmayı değiştirmeden izleyin {#monitor-work}

Durum paneli etkin oturumun sağlayıcı kullanımını ve OpenCode arka plan Shell süreçlerini gösterir. Konuşma durumu ve alt konuşma etkinliği; çalışan, sıkıştırılan ve girdi bekleyen oturumları belirtir. Arka plan Shell sürecini izlemek, ileti düzenleyicisinden Shell isteği göndermekten veya ayrı barındırılan terminal SideCar kullanmaktan farklıdır.

1. Seçilen görüşmenin Location'si (veya hiçbir konuşma seçilmediğinde açık çalışma alanı) için **Durum → Arka Plan Shell'leri** öğesini açın.
2. Açıkça arka plana alınmış çalışan komutlar, küçük bir durum göstergesiyle birer satırda görünür; uzun komutlar kısaltılır. Çıktı penceresini açmak için komuta tıklayın veya komuta odaklanıp Enter ya da Boşluk tuşuna basın.
3. Tam komutu ve durumunu, ayrıca mevcut klasör, kabuk, PID, çıkış kodu ve başlangıç/bitiş tarihlerini görmek için komutun üzerine gelin, klavyeyle odaklanın veya dokunmatik ekranda uzun basın. Ayrıntıları kapatmak için Escape tuşuna basın veya dışarıya dokunun.
4. Çöp kutusu düğmesi komut alanının dışında, sağdadır. Çalışan bir kabuk için **Durdur ve kaldır** seçeneğini seçip onaylayın; tamamlanmış bir kayıt hâlâ görünüyorsa **Kaldır** seçeneğini seçip onaylayın. Çöp kutusu düğmesi çıktıyı açmadan kabuk üzerinde işlem yapar.

Çalışan bir Shell'nin kaldırılması bu işlemi durdurur; çıkış penceresini kapatmak bunu yapmaz.

Sonuç belirsizse değişiklik işlemini yeniden denemeden önce yetkili durumu yenileyin; yalnızca bir bildirim veya olay kaçırıldı diye tekrar göndermeyin.
