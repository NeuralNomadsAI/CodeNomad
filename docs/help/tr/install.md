# CodeNomad kurulumu

Yerel masaüstü uygulamasını (yerleşik `codenomad-rs` arka ucuyla birlikte `codenomad-rune`), yerel Android uzak uygulamasını kurun veya [bağımsız sunucuyu](server.md) (`codenomad-rs`) çalıştırın. Her durumda paylaşılan yerel hizmete ve geçmişe OpenCode sahiptir.

## Masaüstü indirmeleri {#desktop-downloads}

1. [İndirme sayfasını](download.md) veya [GitHub sürümlerini](https://github.com/NeuralNomadsAI/CodeNomad/releases) açın.
2. İşletim sisteminize ve işlemcinize uygun paketi seçin.
3. Yükleyiciyi çalıştırın, arşivi çıkarın veya AppImage'ı çalıştırılabilir yapın, ardından CodeNomad'i başlatın.

| Platform | Paket | Mimariler | Platform notları |
| --- | --- | --- | --- |
| Windows | Yükleyici (`CodeNomad-Rune-windows-x64-<version>-setup.exe`) | x64 | Windows 10 veya sonrası; gömülü önizlemeler WebView2 kullanır. |
| macOS | Arşiv (`CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz`) | Apple Silicon (`arm64`), Intel (`x64`) | `CodeNomad Rune.app` uygulamasını çıkarır; gömülü önizlemeler WKWebView kullanır (macOS 14+ sürümünde profil başına depolar). |
| Linux | AppImage (`CodeNomad-Rune-linux-<arch>-<version>.AppImage`) | x64, arm64 | Ubuntu 22.04 (`x64`, glibc 2.35+) ve Ubuntu 24.04 (`arm64`, glibc 2.39+) üzerinde derlenmiştir; gömülü önizlemeler için Vulkan/OpenGL sürücüleri ve WebKitGTK 4.1 gerekir. |
| Android | İmzalı APK (`CodeNomad-Rune-android-arm64-<version>.apk`) | arm64 | Android 8.0 (API 26) veya sonrası; çalışan bir CodeNomad ana bilgisayarına bağlanan uzak istemci (bkz. [Mobil ve PWA](mobile.md)). |
| iPhone, iPad | İmzasız uygulama (`CodeNomad-Rune-ios-<version>-unsigned.ipa`), yalnızca ön sürümlerde | arm64 | iOS 16 veya sonrası; Apple hesabınızla imzalayan bir yan yükleme aracıyla yüklenir; uzak istemci (bkz. [Mobil ve PWA](mobile.md#ios-app)). |

Masaüstü sürümleri yerel masaüstü uygulamasını, yerel `codenomad-rs` arka ucunu ve WebAssembly tarayıcı paketini birlikte içerir; bu nedenle çalıştırmak için Node.js veya npm kurulumu gerekmez. Git pakete dahil değildir. Ajanlar için yerel tarayıcı otomasyonu Windows, macOS ve Linux masaüstünde desteklenir; macOS ve Linux, motora özgü yoğunluk ve girdi sınırları olan WebKit önizlemelerini kullanır; bkz. [tarayıcı önizlemeleri](browser-sidecars.md#signins-automation).

Başlatma sırasında engellenen doğrulanmış bir indirme için bkz. [platform sorunlarını giderme](troubleshooting.md#desktop-launch). Asla güvenilmeyen bir arşivi yalnızca bir uyarıyı atlamak için çalıştırmayın.

## Linux üzerine kurulum {#linux-install}

İndirilen AppImage dosyasının bulunduğu klasörde gerçek mimariyi (`x64` veya `arm64`) ve sürümü yazın:

```sh
chmod +x CodeNomad-Rune-linux-x64-<version>.AppImage
./CodeNomad-Rune-linux-x64-<version>.AppImage
```

FUSE kullanılamıyorsa AppImage'ın çıkarma ve çalıştırma modunu kullanın:

```sh
./CodeNomad-Rune-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Linux grafik sürücüsü veya FUSE başlatma sorunları için bkz. [Linux grafikleri ve FUSE](troubleshooting.md#linux-graphics).

## Gereksinimler {#requirements}

| Gereksinim | Nerede bulunması gerektiği | Mevcut gereksinim |
| --- | --- | --- |
| OpenCode CLI | Geçerli olduğu yerde seçilen WSL dağıtımı da dahil olmak üzere seçilen yürütme ana bilgisayarı | Minimum **2.4.2**; **2.4.3** önerilen/uygun hedeftir. Daha yeni veya özel sürümler, test edilmemiş sürüm yasağı yerine sözleşme doğrulamasından geçer. |
| Git | CodeNomad arka uç hesabının `PATH` değişkeni | Depo kimliği, Git işlemleri ve çalışma ağaçları için gereklidir. CodeNomad ile birlikte gelmez. |
| Çalışma alanı klasörü | Arka uçtan erişilebilen disk | Uzak bir tarayıcı veya telefon tarafından çıkarılan yerel cihaz klasörü değil, açıkça açılmış bir fiziksel klasör. |
| Derleme araç zinciri *(yalnızca kaynak derlemeleri)* | Derleme ana bilgisayarı | Paketleme ve yardım betikleri için Rust `1.99.1`, Git ve `.node-version` dosyasında sabitlenen Node.js; bkz. [Kaynaktan derleyin](support.md#build-from-source). Masaüstü sürümleri ve bağımsız `codenomad-rs` ikili dosyaları Node.js veya npm gerektirmez. |

Windows'ta, komut satırı/üçüncü taraf erişimi etkinleştirilmiş olarak [Windows için Git](https://gitforwindows.org/) yükleyin. Kullanıcı tarafından yazılabilen, kullanıcı başına kurulum yeterlidir. macOS/Linux'ta [Git'in platform talimatlarını](https://git-scm.com/downloads) kullanın.

`PATH` değişkenini değiştirdikten sonra, masaüstü uygulamasından tamamen çıkıp yeniden başlatın veya amaçlanan hesap altında bağımsız arka ucu yeniden başlatın. Bir tarayıcının yeniden yüklenmesi arka uç ortamını güncellemez. Yalnızca WSL içinde bulunan Git, Windows arka ucunun Git gereksinimini karşılamaz.

Git olmadan, yine de fiziksel bir klasörü açabilir ve aracıdan kurulum yardımı istemek de dahil olmak üzere yalnızca dizin konuşmalarını kullanabilirsiniz. Depo/çalışma ağacı işlemleri kullanılamaz; oturum erişimi tam olarak bu klasörle sınırlı kalır. Aracının yürütme ana bilgisayarı arka uç ana bilgisayarından farklı olabilir; bu nedenle Git'i yalnızca aracının kabuğu için değil, arka uç için de yükleyin.

## İlk başlatmada OpenCode'u seçin {#first-launch}

1. Kurulumda, mevcut uyumlu bir yürütülebilir dosyayı seçin veya sunulan OpenCode kurulum işlemini kullanın.
2. Bir projeyi açmadan önce çalışma zamanı durumunu doğrulayın.
3. Yürütülebilir dosyayı, kurulumu ve paylaşılan hizmeti ayrı ayrı yönetmek için **Preferences → OpenCode** öğesini tekrar ziyaret edin.

CodeNomad, `PATH` üzerinde uyumlu yürütülebilir dosyaları tercih eder ve açıkça seçilmiş bir yürütülebilir dosyayı destekler. `PATH` daha eski bir OpenCode başlatıyorsa kurulum, npm ile kurulmuş bir OpenCode 1.x'i onaydan sonra değiştirmeyi ya da başka bir yolla yapılmış bir kurulumun yanına, ona hiç dokunmadan CodeNomad için OpenCode 2 kurmayı önerir; bkz. [OpenCode kurulumu](opencode.md#select-cli). CLI'nin kurulması/güncellenmesi, halihazırda çalışan bir paylaşılan hizmeti sessizce yeniden başlatmaz. Yeniden başlatma/yeniden yükleme sonuçları, WSL ve oturum ortamı için bkz. [OpenCode kurulumu](opencode.md).

## Bunun yerine bir tarayıcı kullanın {#browser-install}

Sunucu ana bilgisayarına Git ve OpenCode kurun, `codenomad-rs` sunucu ikili dosyasını ve `public/` WebAssembly arayüz paketini hazırlayın, ardından [sunucu başlatma prosedürlerini](server.md) izleyin. Yazdırılan adres, yapılandırılmış kimlik doğrulama ve güvenilir bir sertifika ile bağlanın. Bir tarayıcı/PWA veya Android uygulaması canlı bir arka uca ihtiyaç duyar; projelerinizin çevrimdışı bir kopyası değildir.

Bağlantı noktaları, bağlamalar ve TLS için [doğrudan erişim](remote-access.md) sayfasını kullanın. Bir cihazı gelen bağlantı noktalarını açmadan eşleştirmek için [Uzaktan Kontrol](remote-control.md) sayfasını kullanın. Geliştirme ve paketleme komutları için bkz. [kaynak derlemeleri](support.md#build-from-source).
