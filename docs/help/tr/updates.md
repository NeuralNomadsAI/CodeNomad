# Güncellemeler

## Yayın akışını seçin {#feed}

1. **Ayarlar → Bilgi → Güncellemeler** öğesini açın.
2. **Güncelleme akışı** öğesini **Kararlı sürümler**, **Önizleme ve kararlı sürümler** veya **Alfa sürümler (Rune)** olarak ayarlayın.
3. Güncellemeleri denetlemek için **Yenile** öğesini seçin ve bir kurulumu kabul etmeden önce sunulan sürümü inceleyin.

Akış yalnızca sunulan sürümleri değiştirir. Masaüstü veri profilleri, taslaklar, pencereler, OpenCode oturumları ve hizmet yapılandırması değişmeden kalır. Açık bir seçim olmadan `-alpha` derlemeleri varsayılan olarak alfa akışını, `-dev` derlemeleri önizleme akışını, diğer derlemeler ise kararlı akışı kullanır.

Kararlı akış `latest-rune.json` içeren son nihai sürümü seçer ve daha düşük anlamsal sürümü reddeder. Önizleme ve alfa akışları varsa yayın zamanını kullanır; daha sonra yayımlanmış bir sürümün numarası daha düşük olsa bile önerilebilir. Yeniden başlatmadan önce sürüm notlarını okuyun ve önemli taslakları koruyun.

## Masaüstü veya Android kurulumunu güncelleme {#desktop-update}

1. Masaüstünde **Yardım → Güncellemeleri denetle…** öğesini, güncelleme bildirimini veya **Ayarlar → Bilgi → Güncellemeler** bölümünü kullanın. Android'de **Ayarlar → Bilgi → Güncellemeler** öğesini açın veya uygulama içi güncelleme bildirimini izleyin.
2. Uygun bir masaüstü kurulumunda doğrulanmış teklifi inceleyin ve açıkça **Yükle ve yeniden başlat** öğesini seçin.
3. Android'de **Yükle ve yeniden başlat** öğesini seçin. İlk seferde, Android'in açtığı ayarlar sayfasında CodeNomad'in uygulama yüklemesine izin verin. Android 12 ve sonrasında güncellemeler bundan sonra genellikle onay olmadan yüklenir; uygulama kapanır ve onu yeniden açarsınız.
4. Kurulumdan/yeniden başlatmadan önce her pencerede önemli çalışmaları kaydedin, yeniden başlattıktan sonra **Ayarlar → Bilgi** bölümünü doğrulayın.

| Kurulum | Uygulama içi güncelleme davranışı |
| --- | --- |
| Windows x64 (`CodeNomad-windows-x64-<version>-setup.exe`) | Yükleyici imzasını ve verilmişse SHA-256 özetini doğrular, ardından uygulamayı değiştirmek ve yeniden başlatmak için hazırlanan yükleyiciyi çalıştırır. |
| macOS Apple Silicon / Intel (`.app` paketi) | İmzalı `.app.tar.gz` paketini indirip doğrular, yazılabilir `.app` paketini atomik olarak değiştirir ve yeniden başlatır. |
| Linux x64 / arm64 AppImage | Yerleşik bir güncelleme anahtarı ve yazılabilir bir üst dizindeki normal dosyayı gösteren `$APPIMAGE` gerekir. Dosya da üst dizini de sembolik bağlantı olamaz. Güncelleyici imzalı `.AppImage` dosyasını indirip doğrular, dosyayı atomik olarak değiştirir ve uygulamayı yeniden başlatır. |
| Android `arm64` APK | `latest-rune.json` dosyasını ve Ed25519 minisign imzasını (`latest-rune.json.sig`) doğrular, ardından **Yükle ve yeniden başlat** seçeneğini sunar: uygulama APK'yı indirir, imzasını ve SHA-256 değerini denetler ve kendi üzerine yükler. |
| Elle indirme | Android’de sunulursa **APK’yı indir** seçeneğini kullanın. Masaüstü ve tarayıcıda **Güncellemeyi indir** sürüm sayfasını açar. |

**Ayarlar → Bilgi → Güncellemeler** altında, doğrulanmış sürüm varsa uygun masaüstü kurulumları ve Android **Yükle ve yeniden başlat** seçeneğini gösterir. **Yardım → Güncellemeleri denetle…** masaüstünde denetimi başlatır ve güncelleme hazır olduğunda bildirir.

Uygulama içi kurulum, paket imzasını ve varsa SHA-256 özetini doğrular. Kararlı sürümler ve Android ayrıca `latest-rune.json` dosyasının ayrı imzasının doğrulanmasını ve paketin SHA-256 özetini gerektirir. Güncelleme anahtarı olmayan masaüstü derlemesi, manifesti doğrulamadan sürüm sayfasını açan **Güncellemeyi indir** seçeneğini sunabilir.

Masaüstü kurulumu pencere durumunu kaydeder, profil pencerelerini kapatır ve uygulamayı değiştirip yeniden başlatmadan önce yerel `codenomad-rs` sunucusunu durdurur. CodeNomad’ın sunucuya bağlı özellikleri uygulamanın dönüşünü beklerken ortak OpenCode hizmeti çalışmayı sürdürür.

## CodeNomad 2.0.x sürümünden güncelleme {#from-2-0}

CodeNomad 2.1, OpenCode'da eklenti gerektirmez. Önceki sürümlerin kurduğu eklentiyi kaldırır ve Görevlerinizi CodeNomad sunucusuna taşır; bu bir kez yapılır.

Sunucular dahil, hâlâ çalışan tüm CodeNomad 2.0.x uygulamalarını durdurun: o zamana kadar Görevler taşınmaz ve eklenti kalır. 2.0.x sürümüne dönerseniz Görevler güncelleme anındaki hâliyle ve duraklatılmış olarak görünür: istediklerinizi sürdürün. 2.1'de yaptıkları geri aktarılmaz. Bkz. [Görevler](missions.md#lifetime).

## Bağımsız bir sunucuyu güncelleme {#standalone-update}

1. `codenomad-rs`'yi nasıl çalıştırdığınızı (sürüm ikili dosyası veya kaynak derlemesi) belirleyin ve bu arka uca bağlı tüm çalışmaları kaydedin.
2. Çalışan `codenomad-rs` işlemini normal işlem veya hizmet denetimiyle durdurun.
3. `codenomad-rs` ikili dosyasını ve yanındaki `public/` dizinini aynı sunucu arşivinden değiştirin. Kaynak derleme için [Kaynaktan derleme](support.md#build-from-source) bölümüne bakın.
4. `codenomad-rs`'yi aynı `--config` yolu, kimlik doğrulama ve TLS bayraklarıyla yeniden başlatın; bkz. [Bağımsız sunucu](server.md).

Desteklenen bağımsız kurulumlarda `codenomad-rs --upgrade` yürütülebilir dosyayı ve web arayüzünü değiştirir. Önce akış bağımsız değişkenini, sonra `CODENOMAD_UPDATE_FEED` değerini, son olarak kurulu sürüme göre varsayılanı kullanır. Ayarlardaki **Güncelleme akışı** uygulamanın sunduğu sürümleri belirler. Bkz. [Bağımsız sunucu](server.md).

## OpenCode bakımını ayrı tutun {#opencode-separate}

CodeNomad güncellemesi, OpenCode CLI güncellemesi, ortak hizmeti yeniden başlatma ve yerel yapılandırmayı yeniden yükleme ayrı işlemlerdir. Yapılandırmayı yeniden yüklemek, yüklenmiş konumları ve istekleri etkiler.

Masaüstü derlemeleri `CodeNomad`, yerel `codenomad-rs` arka ucu ve WebAssembly arayüz paketini birlikte içerir; yerleşik bir Node.js veya npm çalışma zamanı gönderilmez ve gerekmez. Sistem araçları, platform WebView bileşeni (WebView2, WKWebView veya WebKitGTK) ve OpenCode hizmeti bağımsız yönetilir.

Çalışma zamanı seçimi, kurulum/güncelleme ve açık hizmet kontrolleri için **Ayarlar → OpenCode** öğesini kullanın. Özellikle diğer pencereler/kullanıcılar veya Görevler arka plan programını paylaştığında, yeniden başlatmadan veya yeniden yüklemeden önce [OpenCode kurulumu](opencode.md) sayfasını kontrol edin. Bir güncelleme/yeniden bağlanma bitti diye belirsiz bir istemi veya değişiklik işlemini asla tekrarlamayın.
