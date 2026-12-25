# Sorun giderme

## Masaüstü başlatma sorunları {#desktop-launch}

### macOS karantinası {#macos-quarantine}

macOS, örneğin Apple noter onayı olmadığında, karantinadaki bir sürümün ilk çalıştırmasını engelleyebilir. Çalıştırmaya izin vermeden önce arşivi resmî sürümle doğrulayın.

1. İndirmenin kaynağını ve yüklü uygulama yolunu kontrol edin.
2. Uygulama `/Applications/CodeNomad.app` konumuna yüklendiyse karantina özelliğini kaldırın:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

3. Tekrar başlatın. **Not Opened** iletisinde bunun yerine, engellenen açılıştan sonra **System Settings → Privacy & Security** içinde CodeNomad için **Open Anyway** seçeneğini seçip yönetici parolanızla onaylayabilirsiniz.

Bu, söz konusu uygulamadaki macOS karantina özelliğini değiştirir. Bozuk bir indirmeyi onarmaz veya bilinmeyen bir ikili dosyayı güvenilir hale getirmez.

### Linux grafikleri ve FUSE {#linux-graphics}

FUSE kullanılamadığı için AppImage bağlanamıyorsa çıkarma ve çalıştırma modunu kullanın (ARM64 ana bilgisayarlarda `arm64` yazın); bkz. [Linux kurulumu](install.md#linux-install):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Linux penceresi açılmıyor veya boş kalıyorsa grafik sürücülerini kontrol edin. Debian ya da Ubuntu’da uygun Vulkan yükleyicisini ve Mesa sürücülerini (`libvulkan1`, `mesa-vulkan-drivers`) kurun. GPU başlangıcını teşhis etmek için CodeNomad’ı CPU önceliğiyle başlatın:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Uygun opak pencereler, bir kare GPU’ya özgü özellik gerektirene kadar CPU’da çizilir. Saydam pencereler GPU kullanabilir. Yerel `codenomad-rs` başlamıyorsa AppImage’ı terminalden çalıştırın, hataları okuyun ve mimari ile glibc sürümünü kontrol edin.

## Git ve çalışma alanı kullanılabilirliği {#git-and-workspaces}

1. Git'i yalnızca aracının kabuğunun içinde değil, arka uç hesabının `PATH`'sinde de kontrol edin.
2. Eksikse bu ana bilgisayara/hesaba Git yükleyin, ardından güncellenen ortamı devralması için CodeNomad arka ucunu yeniden başlatın.
3. Çalışma alanını yeniden açın/yenileyin ve depo durumunu kontrol edin.

Yalnızca dizin konuşmaları Git olmadan kullanılabilir durumda kalır; Worktree ve Git kontrolleri bunu yapmaz. Windows'ta, yalnızca WSL içine yüklenen Git, Windows arka ucu için yeterli değildir. Deposu olmayan bilinen bir klasör **Git'i başlat** öğesini açığa çıkarabilir; eksik bir Git yürütülebilir dosyası farklı bir durumdur ve öncelikle düzeltilmesi gerekir. Bkz. [gereksinimler](install.md#requirements) ve [Dosyalar](files.md).

Sahip olunan bir çalışma ağacı veya konuşma yerleşimi doğrulanamıyorsa, rastgele yolları denemek veya yerel depolamayı düzenlemek yerine fiziksel klasörünü açıkça açın. Bir çalışma ağacının zorla kaldırılması commit edilmemiş dosyaları yok edebilir; bağlantı onarımı olarak kullanmayın.

## OpenCode çalışma zamanı ve WSL {#opencode-runtime}

Ortam değişkenlerini değiştirmek için **Gelişmiş → Ortam Değişkenleri** bölümünü kullanın.

1. **Ayarlar → OpenCode** bölümünü açın. **OpenCode sürümü** kartında kurulu sürümü ve hizmetin durumunu, ardından **OpenCode İkili Dosyası** altında seçili yürütülebilir dosyayı kontrol edin.
2. Gerekli çalışma zamanı yoksa desteklenen kurulum/güncelleme eylemini kullanın. Güncel alt sınır: **2.6.7**.
3. Kurulu CLI, çalışan hizmetten farklıysa, paylaşılan hizmetin yeniden başlatılıp başlatılmayacağına açıkça karar verin.

OpenCode kurulu değilse proje açıldığında bu belirtilir ve **OpenCode Ayarlarını Aç** sunulur. Orada **OpenCode'u kur ve başlat** seçeneğini belirleyin, ardından proje kendiliğinden açılır.

OpenCode alt sınırdan eskiyse proje açıldığında iki sürüm de gösterilir ve **OpenCode Ayarlarını Aç** sunulur. Güncellemeden sonra aynı ileti **Paylaşılan hizmeti yeniden başlat** sunar, ardından proje kendiliğinden açılır.

**Sorun giderme** altındaki **OpenCode hizmetini yeniden başlat** hemen yeniden başlatır. Yeniden başlatma tüm bağlı istemcilerde etkin işi keser ve oturum geçmişini korur. **OpenCode yapılandırmasını yeniden yükle** de hemen çalışır; süreci çalışır tutar, yüklenmiş konumları yeniden oluşturur ve bekleyen sorularla izinleri iptal eder. Her iki işlemi de çalışmanın kesileceği bir zamana planlayın.

WSL yürütülebilir dosyasında amaçlanan dağıtımı ve Windows localhost yönlendirmesini doğrulayın. Hizmet yaşam döngüsü Linux içinde çalışır; CodeNomad yine de Windows'tan loopback uç noktasına erişmelidir. Hizmet kaydını/veritabanını asla düzenlemeyin veya Windows'tan tahmini Linux süreç kimliklerine sinyal göndermeyin.

## Oturum açma, TLS ve doğrudan bağlantı {#login-and-tls}

| Belirti | Güvenli kontrol ve kurtarma |
| --- | --- |
| **CodeNomad’a yeniden giriş yapın** | Döngüsel HTTP’de kimlik bilgilerinizi girip **Giriş yap** seçeneğini kullanın. Eşleştirilmiş bağlantıda [yeniden eşleştirin](remote-control.md#re-pair). Taslakları korumak için sayfayı açık tutun. |
| Sunucuya ulaşılamıyor | Arka ucun çalıştığını doğrulayın ve yazdırılan adresini/gerçek bağlantı noktasını kullanın. |
| Sertifika adı/güven hatası | Tarayıcıda IP’yi veya ana makine adını sertifikanın SAN alanıyla karşılaştırın ve sertifikayı veren CA’ya güvenin. CodeNomad’da sabitlenmiş, oluşturulan bir sertifika değişirse yeni bağlantıyla yeniden eşleştirin. Bkz. [Oluşturulan yerel CA](remote-access.md#generated-certificates). |
| Doğrudan bağlantı reddedildi | Etkili HTTP/HTTPS bağlamayı, güvenlik duvarını ve yönlendirmeyi kontrol edin. |

Çalışma zamanı parolaları her arka uç başlangıcında sağlanmalıdır; ayarlar aracılığıyla kaydedilen şifre kalır. Bkz. [güvenlik](security.md), [TLS/bağlama kuralları](remote-access.md) ve [sunucu referansı](server.md).

## Uzaktan Kontrol eşleştirme {#pairing}

1. Ana bilgisayarda ilk bağlantı için yeni bir bağlantı oluşturun ([Uzaktan Kontrol](remote-control.md#start-and-pair) veya [doğrudan HTTPS](remote-control.md#direct-https)). Süre dolmadan QR kodunu tarayın veya bağlantıyı hedef cihazda açın.
2. İstemci **Bu cihazı yeniden eşleştirin** gösteriyorsa, ana bilgisayardan eşleştirin ve ardından istemcide **Bağlantıyı kontrol et** öğesini seçin.

İptal edilen veya etkinliğin sona erdiği cihaz kimlik bilgilerinin yeniden eşleştirilmesi gerekir. Masaüstü pencerelerini kapatmak sunucuyu ve Uzaktan Kontrolü çalışır durumda bırakır; **Dosya → Tamamen çık** ikisini de durdurur, etkinleştirilmiş bir hizmet bir sonraki uygulama açılışında devam eder. Kullanılamayan yalnızca ana bilgisayar yüzeyleri ve iptal için [Uzaktan Kontrol](remote-control.md) bölümüne bakın.

## Sağlayıcı, eklenti ve uzantı durumu {#providers-and-addons}

- Eklenen eklenti başarısız oldu veya **Onaylanmadı** gösteriyor — OpenCode ana makinesinden paket adını, sürümü ve kayıt defteri erişimini denetleyin. Eklenti araç ipucundaki hata referansını OpenCode günlüğünde arayın. **Onaylanmadı** devre dışı bir eklenti için de görünür.
- Yüklü uzantı eksik — Panel özelleştirmesinde etkinleştirin.
- **Tam zaman çizelgesi kullanılamıyor** — **Yeniden dene** seçeneğini kullanın.

Bkz. [Sağlayıcılar](providers.md), [Entegrasyonlar](integrations.md) ve [Uzantılar](extensions.md).

## Geçmiş, bekleyen istekler ve temizleme {#history-and-requests}

Tam geçmiş araması, halihazırda yüklü olan konuşma dökümü satırlarıyla sınırlı değildir. Görüntüleme filtresi içeriği silmeden gizler; Arama, sıkıştırma, teknik temizleme ve silme işlemlerini ayırt etmek için [Geçmiş](history.md)'yi kullanın.

İptal edilmiş veya kısmi temizlikte başka silme başlatmadan önce ilerlemeyi/karar kayıtlarını okuyun. İptal gönderilmiş toplu işlemi geri almaz. Geçmişi OpenCode veritabanını düzenleyerek onarmayın.

- **Geçmiş okunamıyor: CodeNomad, OpenCode ile aynı sistemde çalışmalı.** OpenCode WSL içinde veya başka bir bilgisayarda çalışıyor: CodeNomad'ı aynı sistemde çalıştırın.
- **Geçmiş okunamıyor: bu OpenCode sürümü için CodeNomad'ı güncelleyin.** Bu OpenCode konuşmaları CodeNomad'ınızın okuyamadığı bir biçimde saklıyor: CodeNomad'ı güncelleyin.

Her iki durumda da yalnızca son mesajlar gösterilir.

## Günlükler ve güvenli tanılama {#diagnostics}

1. **Ayarlar → OpenCode → OpenCode loglarını görüntüle** öğesini açın. Pencere seçilen yürütme sunucusunun genel günlüğünün sonundan en çok 128 KiB gösterir. Yeniden okumak için **Yenile** seçin.
2. Daha fazla ayrıntı için **Ayarlar → OpenCode** altında **OpenCode Log Seviyesi** seçeneğini açın. CodeNomad sunucu günlükleri için [CLI başvurusuna](server.md#cli-reference) bakın.
3. **Ayarlar → Bilgi → Tanılama** öğesini açın ve **Hata bildir**, **Panoya kopyala** veya **.txt indir** öğesini kullanın.

Günlüğe kaydetme ayrıntıları yolları, çıktıları ve uygulama verilerini ortaya çıkarabilir. Günlükleri/yakalamaları paylaşmadan önce kimlik bilgilerini, eşleştirme bağlantılarını, ağ adreslerini, özel yolları ve konuşma içeriğini çıkarın. Tam teşhis raporu yolları/adresleri içerir; önceden doldurulmuş hata formu bunları kasıtlı olarak hariç tutar. Bkz. [Hata bildirin](support.md#report-a-bug).
