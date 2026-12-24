# CodeNomad kurulumu

`codenomad-rs` içeren masaüstü uygulamasını kurun, çalışan bir ana makineyle [mobil istemciyi](mobile.md) kullanın veya [bağımsız sunucuyu](server.md) çalıştırın. Paylaşılan hizmet ve geçmişi OpenCode yönetir.

## Masaüstü indirmeleri {#desktop-downloads}

1. [İndirme sayfasını](download.md) veya [GitHub sürümlerini](https://github.com/NeuralNomadsAI/CodeNomad/releases) açın.
2. İşletim sisteminize ve işlemcinize uygun paketi seçin.
3. Yükleyiciyi çalıştırın, arşivi çıkarın veya AppImage'ı çalıştırılabilir yapın, ardından CodeNomad'i başlatın.

| Platform | Paket | Mimariler | Platform notları |
| --- | --- | --- | --- |
| Windows | Yükleyici (`CodeNomad-windows-x64-<version>-setup.exe`) | x64 | Windows 10 veya sonrası; gömülü önizlemeler WebView2 kullanır. |
| macOS | Arşiv (`CodeNomad-macos-<arch>-<version>.app.tar.gz`) | Apple Silicon (`arm64`), Intel (`x64`) | `CodeNomad.app` uygulamasını çıkarır; gömülü önizlemeler WKWebView kullanır (macOS 14+ sürümünde profil başına depolar). |
| Linux | AppImage (`CodeNomad-linux-<arch>-<version>.AppImage`) | x64, arm64 | Ubuntu 22.04 (`x64`, glibc 2.35+) ve Ubuntu 24.04 (`arm64`, glibc 2.39+) üzerinde derlenmiştir; gömülü önizlemeler için Vulkan/OpenGL sürücüleri ve WebKitGTK 4.1 gerekir. |
| Android | İmzalı APK (`CodeNomad-android-arm64-<version>.apk`) | arm64 | Android 8.0 (API 26) veya sonrası; çalışan bir CodeNomad ana bilgisayarına bağlanan uzak istemci (bkz. [Mobil erişim](mobile.md#android-app)). |
| iPhone, iPad | İmzasız uygulama (`CodeNomad-ios-<version>-unsigned.ipa`) | arm64 | iOS 16 veya sonrası; Apple hesabınızla imzalayan bir yan yükleme aracıyla yüklenir; uzak istemci (bkz. [Mobil erişim](mobile.md#ios-app)). |

Masaüstü sürümleri yerel masaüstü uygulamasını, yerel `codenomad-rs` arka ucunu ve WebAssembly tarayıcı paketini birlikte içerir; bu nedenle çalıştırmak için Node.js veya npm kurulumu gerekmez. Git pakete dahil değildir. Ajanlar için yerel tarayıcı otomasyonu Windows, macOS ve Linux masaüstünde desteklenir; macOS ve Linux, motora özgü yoğunluk ve girdi sınırları olan WebKit önizlemelerini kullanır. Linux’ta gömülü önizlemeler X11 penceresi gerektirir; yerel Wayland pencereleri desteklenmez. Bkz. [tarayıcı önizlemeleri](browser-sidecars.md#signins-automation).

Başlatma sırasında engellenen doğrulanmış bir indirme için bkz. [platform sorunlarını giderme](troubleshooting.md#desktop-launch). Asla güvenilmeyen bir arşivi yalnızca bir uyarıyı atlamak için çalıştırmayın.

## Linux üzerine kurulum {#linux-install}

İndirilen AppImage dosyasının bulunduğu klasörde gerçek mimariyi (`x64` veya `arm64`) ve sürümü yazın:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

FUSE kullanılamıyorsa AppImage'ın çıkarma ve çalıştırma modunu kullanın:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Linux grafik sürücüsü veya FUSE başlatma sorunları için bkz. [Linux grafikleri ve FUSE](troubleshooting.md#linux-graphics).

## Gereksinimler {#requirements}

| Gereksinim | Nerede bulunması gerektiği | Mevcut gereksinim |
| --- | --- | --- |
| OpenCode CLI | Geçerli olduğu yerde seçilen WSL dağıtımı da dahil olmak üzere seçilen yürütme ana bilgisayarı | Minimum **2.6.7**. Daha yeni veya özel sürümler, CodeNomad'ın ihtiyaç duyduklarını sağlıyorsa kabul edilir. Geçmişi okumak ve temizlemek için CodeNomad'ın OpenCode ile aynı sistemde olması gerekir. |
| Git | CodeNomad arka uç hesabının `PATH` değişkeni | Depo kimliği, Git işlemleri ve çalışma ağaçları için gereklidir. CodeNomad ile birlikte gelmez. |
| Çalışma alanı klasörü | Arka uçtan erişilebilen disk | Uzak bir tarayıcı veya telefon tarafından çıkarılan yerel cihaz klasörü değil, açıkça açılmış bir fiziksel klasör. |
| Derleme araç zinciri *(yalnızca kaynak derlemeleri)* | Derleme ana bilgisayarı | Paketleme ve yardım betikleri için Rust `1.99.1`, Git ve `.opencode-bun` dosyasında sabitlenen OpenCode yerleşik Bun'ı; bkz. [Kaynaktan derleyin](support.md#build-from-source). Masaüstü sürümleri, bağımsız `codenomad-rs` ikili dosyaları ve kaynak derlemeleri Node.js veya npm gerektirmez. |

Windows'ta, komut satırı/üçüncü taraf erişimi etkinleştirilmiş olarak [Windows için Git](https://gitforwindows.org/) yükleyin. Kullanıcı tarafından yazılabilen, kullanıcı başına kurulum yeterlidir. macOS/Linux'ta [Git'in platform talimatlarını](https://git-scm.com/downloads) kullanın.

`PATH` değişkenini değiştirdikten sonra, masaüstü uygulamasından tamamen çıkıp yeniden başlatın veya amaçlanan hesap altında bağımsız arka ucu yeniden başlatın. Bir tarayıcının yeniden yüklenmesi arka uç ortamını güncellemez. Yalnızca WSL içinde bulunan Git, Windows arka ucunun Git gereksinimini karşılamaz.

Git olmadan, yine de fiziksel bir klasörü açabilir ve aracıdan kurulum yardımı istemek de dahil olmak üzere yalnızca dizin konuşmalarını kullanabilirsiniz. Depo/çalışma ağacı işlemleri kullanılamaz; oturum erişimi tam olarak bu klasörle sınırlı kalır. Aracının yürütme ana bilgisayarı arka uç ana bilgisayarından farklı olabilir; bu nedenle Git'i yalnızca aracının kabuğu için değil, arka uç için de yükleyin.

## İlk başlatmada OpenCode'u seçin {#first-launch}

1. Kurulumda, mevcut uyumlu bir yürütülebilir dosyayı seçin veya sunulan OpenCode kurulum işlemini kullanın.
2. Bir projeyi açmadan önce çalışma zamanı durumunu doğrulayın.
3. Yürütülebilir dosyayı, kurulumu ve ortak hizmeti ayrı ayrı yönetmek için **Ayarlar → OpenCode** bölümüne dönün.

CodeNomad, `PATH` üzerinde uyumlu yürütülebilir dosyaları tercih eder ve açıkça seçilmiş bir yürütülebilir dosyayı destekler. `PATH` daha eski bir OpenCode başlatıyorsa kurulum, npm ile kurulmuş bir OpenCode 1.x'i onaydan sonra değiştirmeyi ya da başka bir yolla yapılmış bir kurulumun yanına, ona hiç dokunmadan CodeNomad için OpenCode 2 kurmayı önerir; bkz. [OpenCode kurulumu](opencode.md#select-cli). CLI'nin kurulması/güncellenmesi, halihazırda çalışan bir paylaşılan hizmeti sessizce yeniden başlatmaz. Yeniden başlatma/yeniden yükleme sonuçları, WSL ve oturum ortamı için bkz. [OpenCode kurulumu](opencode.md).

## Bunun yerine bir tarayıcı kullanın {#browser-install}

Git ve OpenCode’u ana makineye kurun ve `codenomad-rs` yürütülebilir dosyasıyla `public/` WebAssembly arayüz paketine ilişkin [sunucu başlatma adımlarını](server.md) izleyin. Ana makinede gösterilen döngüsel HTTP adresini, başka cihazda tünel veya doğrudan HTTPS eşleştirme bağlantısını kullanın. Kullanım sırasında sunucuyu açık tutun.

Bağlantı noktaları, bağlamalar ve TLS için [doğrudan erişim](remote-access.md) sayfasını kullanın. Bir cihazı gelen bağlantı noktalarını açmadan eşleştirmek için [Uzaktan Kontrol](remote-control.md) sayfasını kullanın. Geliştirme ve paketleme komutları için bkz. [kaynak derlemeleri](support.md#build-from-source).

## CodeNomad 1.x sürümünden yükseltme {#upgrade-v1}

CodeNomad 2, kullanıcı verilerini silmeden mevcut sekmelerinizi ve ayarlarınızı içe aktarır. 2.1 sürümünden itibaren Görevleriniz otomatik olarak CodeNomad sunucusuna taşınır. Windows’ta yükleyici mevcut 1.x kurulumunu ve kısayollarını temiz biçimde değiştirir; taşınabilir bir 1.x arşivi varsa CodeNomad 2 çalıştıktan sonra elle silin.
