# Güncellemeler

## Yayın akışını seçin {#feed}

1. **Ayarlar → Bilgi → Güncellemeler** öğesini açın.
2. **Güncelleme akışı** öğesini **Kararlı sürümler**, **Önizleme ve kararlı sürümler** veya **Alfa sürümler (Rune)** olarak ayarlayın.
3. Güncellemeleri denetlemek için **Yenile** öğesini seçin ve bir kurulumu kabul etmeden önce sunulan sürümü inceleyin.

Akış yalnızca sunulan sürümleri değiştirir. Masaüstü veri profilleri, taslaklar, pencereler, OpenCode oturumları ve hizmet yapılandırması değişmeden kalır. Açık bir seçim olmadan `-alpha` derlemeleri varsayılan olarak alfa akışını, `-dev` derlemeleri önizleme akışını, diğer derlemeler ise kararlı akışı kullanır.

Kararlı akış `latest-rune.json` içeren en son nihai sürümü seçer. Önizleme derlemeleri aynı temel sürüm numarasını paylaşabildiğinden önizleme ve alfa akışları yayımlanma sırasını izler; sürüm düşürmeler reddedilir. Önizleme paketleri test içindir; yeniden başlatmadan önce sürüm notlarını inceleyin ve önemli taslakları koruyun.

## Masaüstü veya Android kurulumunu güncelleme {#desktop-update}

1. Masaüstünde **Yardım → Güncellemeleri denetle…** öğesini, güncelleme bildirimini veya **Ayarlar → Bilgi → Güncellemeler** bölümünü kullanın. Android'de **Ayarlar → Bilgi → Güncellemeler** öğesini açın veya uygulama içi güncelleme bildirimini izleyin.
2. Uygun bir masaüstü kurulumunda doğrulanmış teklifi inceleyin ve açıkça **Yükle ve yeniden başlat** öğesini seçin.
3. Android'de **Yükle ve yeniden başlat** öğesini seçin. İlk seferde, Android'in açtığı ayarlar sayfasında CodeNomad'in uygulama yüklemesine izin verin. Android 12 ve sonrasında güncellemeler bundan sonra genellikle onay olmadan yüklenir; uygulama kapanır ve onu yeniden açarsınız.
4. Kurulumdan/yeniden başlatmadan önce her pencerede önemli çalışmaları kaydedin, yeniden başlattıktan sonra **Ayarlar → Bilgi** bölümünü doğrulayın.

| Kurulum | Uygulama içi güncelleme davranışı |
| --- | --- |
| Windows x64 (`CodeNomad-Rune-windows-x64-<version>-setup.exe`) | Sürüm yükleyicisini indirir, SHA-256 ve Ed25519 minisign imzasını doğrular, ardından uygulamayı değiştirmek ve yeniden başlatmak için hazırlanan kurulumu sessizce (`--silent --launch`) çalıştırır. |
| macOS Apple Silicon / Intel (`.app` paketi) | İmzalı `.app.tar.gz` paketini indirip doğrular, yazılabilir `.app` paketini atomik olarak değiştirir ve yeniden başlatır. |
| Linux x64 / arm64 AppImage | Yazılabilir bir `$APPIMAGE` dosyası ve gömülü güncelleyici anahtarı gerektirir; imzalı `.AppImage` dosyasını indirip doğrular, atomik olarak değiştirir ve yeniden başlatır. |
| Android `arm64` APK | `latest-rune.json` dosyasını ve Ed25519 minisign imzasını (`latest-rune.json.sig`) doğrular, ardından **Yükle ve yeniden başlat** seçeneğini sunar: uygulama APK'yı indirir, imzasını ve SHA-256 değerini denetler ve kendi üzerine yükler. |
| Kurulmamış ikili dosya, salt okunur konum, imzasız/anahtarsız derleme veya tarayıcı | Uygulama içi kurulum yerine **Güncellemeyi indir** (sürüm sayfasını açar) öğesini gösterir. |

**Ayarlar → Bilgi → Güncellemeler** bölümünde, doğrulanmış bir sürüm mevcut olduğunda uygun masaüstü kurulumları ve Android **Yükle ve yeniden başlat**, tarayıcı veya uygun olmayan derlemeler ise **Güncellemeyi indir** öğesini gösterir. **Yardım → Güncellemeleri denetle…** yerel güncelleme denetimini çalıştırır ve bir güncelleme hazır olduğunda sizi bilgilendirir.

Her masaüstü ve Android güncellemesi, yüklemeden veya indirmeden önce `latest-rune.json` dosyasını ve Ed25519 minisign imzalarını (listelendiğinde yük SHA-256 değeriyle birlikte) doğrular. Güncelleyici imzaları, işletim sistemi kod imzalama veya noter onayı güvencelerinden farklıdır.

Masaüstü kurulumu, uygulamayı değiştirip yeniden başlatmadan önce pencere durumunu kaydeder, profilin tüm pencerelerini kapatır ve kendisine ait yerel `codenomad-rs` arka ucunu durdurur. Bağımsız yönetilen OpenCode daemon'ı durdurulmaz. CodeNomad'i kapatmak, geri dönene kadar arka uca bağlı özellikleri yine kesintiye uğratır; süren bir OpenCode oturumundan kesintisiz arayüz hizmeti sonucu çıkarmayın.

## Bağımsız bir sunucuyu güncelleme {#standalone-update}

1. `codenomad-rs`'yi nasıl çalıştırdığınızı (sürüm ikili dosyası veya kaynak derlemesi) belirleyin ve bu arka uca bağlı tüm çalışmaları kaydedin.
2. Çalışan `codenomad-rs` işlemini normal işlem veya hizmet denetimiyle durdurun.
3. `codenomad-rs` ikili dosyasını ve yanındaki `public/` WebAssembly arayüz paketini değiştirin (veya kaynaktan yeniden derleyin; bkz. [Kaynaktan derleyin](support.md#build-from-source)).
4. `codenomad-rs`'yi aynı `--config` yolu, kimlik doğrulama ve TLS bayraklarıyla yeniden başlatın; bkz. [Bağımsız sunucu](server.md).

Desteklenen bağımsız kurulumlarda `codenomad-rs --upgrade` çalıştırılabilir dosyayı, web arayüzünü ve paketli eklentileri değiştirir. Bkz. [Bağımsız sunucu](server.md).

## OpenCode bakımını ayrı tutun {#opencode-separate}

CodeNomad'in güncellenmesi, seçilen OpenCode CLI'nin güncellenmesi anlamına gelmez. Bu CLI'nin güncellenmesi, çalışan paylaşılan arka plan programını yeniden başlatmaz. Yerel yapılandırmanın yeniden yüklenmesi, yüklenen Konumlar ve istekler üzerinde kendi etkileri olan başka bir açık işlemdir.

Masaüstü derlemeleri `codenomad-rune`, yerel `codenomad-rs` arka ucu ve WebAssembly arayüz paketini birlikte içerir; yerleşik bir Node.js veya npm çalışma zamanı gönderilmez ve gerekmez. Sistem araçları, platform WebView bileşeni (WebView2, WKWebView veya WebKitGTK) ve OpenCode hizmeti bağımsız yönetilir.

Çalışma zamanı seçimi, kurulum/güncelleme ve açık hizmet kontrolleri için **Ayarlar → OpenCode** öğesini kullanın. Özellikle diğer pencereler/kullanıcılar veya Görevler arka plan programını paylaştığında, yeniden başlatmadan veya yeniden yüklemeden önce [OpenCode kurulumu](opencode.md) sayfasını kontrol edin. Bir güncelleme/yeniden bağlanma bitti diye belirsiz bir istemi veya değişiklik işlemini asla tekrarlamayın.
