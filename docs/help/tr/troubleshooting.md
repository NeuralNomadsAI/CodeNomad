# Sorun giderme

## Masaüstü başlatma sorunları {#desktop-launch}

### macOS karantinası {#macos-quarantine}

macOS, örneğin Apple noter onayı olmadığında, karantinadaki bir sürümün ilk çalıştırmasını engelleyebilir. Çalıştırmaya izin vermeden önce arşivi resmî sürümle doğrulayın.

1. İndirmenin kaynağını ve yüklü uygulama yolunu kontrol edin.
2. Uygulama `/Applications/CodeNomad Rune.app` konumuna yüklendiyse karantina özelliğini kaldırın:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad Rune.app"
```

3. Tekrar başlatın. **Not Opened** iletisinde bunun yerine, engellenen açılıştan sonra **System Settings → Privacy & Security** içinde CodeNomad için **Open Anyway** seçeneğini seçip yönetici parolanızla onaylayabilirsiniz.

Bu, söz konusu uygulamadaki macOS karantina özelliğini değiştirir. Bozuk bir indirmeyi onarmaz veya bilinmeyen bir ikili dosyayı güvenilir hale getirmez.

### Linux grafikleri ve FUSE {#linux-graphics}

FUSE kullanılamadığı için AppImage bağlanamıyorsa çıkarma ve çalıştırma modunu kullanın (ARM64 ana bilgisayarlarda `arm64` yazın); bkz. [Linux kurulumu](install.md#linux-install):

```sh
./CodeNomad-Rune-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Linux penceresi açılmıyor veya boş kalıyorsa grafik sürücülerini kontrol edin. Debian ya da Ubuntu’da uygun Vulkan yükleyicisini ve Mesa sürücülerini (`libvulkan1`, `mesa-vulkan-drivers`) kurun. GPU başlangıcını teşhis etmek için Rune’u CPU önceliğiyle başlatın:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-Rune-linux-x64-<version>.AppImage
```

Uygun opak pencereler, bir kare GPU’ya özgü özellik gerektirene kadar CPU’da çizilir. Saydam pencereler GPU kullanabilir. Yerel `codenomad-rs` başlamıyorsa AppImage’ı terminalden çalıştırın, hataları okuyun ve mimari ile glibc sürümünü kontrol edin.

## Git ve çalışma alanı kullanılabilirliği {#git-and-workspaces}

1. Git'i yalnızca aracının kabuğunun içinde değil, arka uç hesabının `PATH`'sinde de kontrol edin.
2. Eksikse bu ana bilgisayara/hesaba Git yükleyin, ardından güncellenen ortamı devralması için CodeNomad arka ucunu yeniden başlatın.
3. Çalışma alanını yeniden açın/yenileyin ve depo durumunu kontrol edin.

Yalnızca dizin konuşmaları Git olmadan kullanılabilir durumda kalır; Worktree ve Git kontrolleri bunu yapmaz. Windows'ta, yalnızca WSL içine yüklenen Git, Windows arka ucu için yeterli değildir. Deposu olmayan bilinen bir klasör **Git'i başlat** öğesini açığa çıkarabilir; eksik bir Git yürütülebilir dosyası farklı bir durumdur ve öncelikle düzeltilmesi gerekir. Bkz. [gereksinimler](install.md#requirements) ve [Dosyalar](files.md).

Sahip olunan bir çalışma ağacı veya konuşma yerleşimi doğrulanamıyorsa, rastgele yolları denemek veya yerel depolamayı düzenlemek yerine fiziksel klasörünü açıkça açın. Bir çalışma ağacının zorla kaldırılması commit edilmemiş dosyaları yok edebilir; bağlantı onarımı olarak kullanmayın.

## OpenCode çalışma zamanı ve WSL {#opencode-runtime}

Başlatma hatası iletişim kutusunda yürütülebilir dosyayı ve sürümü kontrol etmek için **OpenCode Ayarlarını Aç** seçeneğini kullanın; özel ortam değerleri için **Gelişmiş → Ortam Değişkenleri** bölümüne geçin.

1. **Preferences → OpenCode** öğesini açın ve **OpenCode sürümü** kartını (kurulu sürüm ve çalışan hizmet durumu), ardından **OpenCode İkili Dosyası** altındaki seçili yürütülebilir dosyayı kontrol edin.
2. Gerekli çalışma zamanı yoksa desteklenen kurulum/güncelleme eylemini kullanın. Güncel alt sınır: **2.4.2**; önerilen/doğrulanan sürüm: **2.4.5**.
3. Kurulu CLI, çalışan hizmetten farklıysa, paylaşılan hizmetin yeniden başlatılıp başlatılmayacağına açıkça karar verin.

**OpenCode hizmetini yeniden başlat**, **Sorun giderme** altında mevcuttur ve onay gerektirir. Bağlı her istemcideki aktif çalışmayı kesintiye uğratır ancak oturum geçmişini korur. Yapılandırmanın yeniden yüklenmesi ayrı bir eylemdir: süreci korur ancak yüklenen Konumları yeniden oluşturur ve bekleyen soruları/izinleri iptal eder. Zararsız bir yenileme de değildir.

WSL yürütülebilir dosyasında amaçlanan dağıtımı ve Windows localhost yönlendirmesini doğrulayın. Hizmet yaşam döngüsü Linux içinde çalışır; CodeNomad yine de Windows'tan loopback uç noktasına erişmelidir. Hizmet kaydını/veritabanını asla düzenlemeyin veya Windows'tan tahmini Linux süreç kimliklerine sinyal göndermeyin.

## Oturum açma, TLS ve doğrudan bağlantı {#login-and-tls}

| Belirti | Güvenli kontrol ve kurtarma |
| --- | --- |
| **CodeNomad’a yeniden giriş yapın** | Döngüsel HTTP’de kimlik bilgilerinizi girip **Giriş yap** seçeneğini kullanın. Eşleştirilmiş bağlantıda [yeniden eşleştirin](remote-control.md#re-pair). Taslakları korumak için sayfayı açık tutun. |
| Sunucuya ulaşılamıyor | Arka ucun çalıştığını doğrulayın ve yazdırılan adresini/gerçek bağlantı noktasını kullanın. |
| Sertifika adı/güven hatası | Sertifikanın SAN alanının duyurulan adresi kapsadığını kontrol edin. Tarayıcıda ilgili CA’ya güvenin. Yerel uygulamalar cihaz CA’larını yok sayar: o adres için genel olarak güvenilen bir sertifika veya tünel kullanın. Bkz. [oluşturulan yerel CA](remote-access.md#generated-certificates). |
| Doğrudan bağlantı reddedildi | Etkili HTTP/HTTPS bağlamayı, güvenlik duvarını ve yönlendirmeyi kontrol edin. |

Çalışma zamanı parolaları her arka uç başlangıcında sağlanmalıdır; ayarlar aracılığıyla kaydedilen şifre kalır. Bkz. [güvenlik](security.md), [TLS/bağlama kuralları](remote-access.md) ve [sunucu referansı](server.md).

## Uzaktan Kontrol eşleştirme {#pairing}

1. Ana bilgisayarda **Ayarlar → Uzak Erişim** öğesini açın ve Uzaktan Kontrol'ün çalıştığını kontrol edin.
2. Yeni bir eşleştirme bağlantısı oluşturun ve süresi dolmadan bu bağlantıyı amaçlanan cihazda açın.
3. İstemci **Bu cihazı yeniden eşleştirin** gösteriyorsa, ana bilgisayardan eşleştirin ve ardından istemcide **Bağlantıyı kontrol et** öğesini seçin.

Eşleştirme bağlantıları tek kullanımlıktır ve kısa ömürlüdür; doğrudan erişim şifresi onun yerine geçmez. İptal edilen veya etkinliğin sona erdiği cihaz kimlik bilgilerinin yeniden eşleştirilmesi gerekir. Son masaüstü penceresinin kapatılması, arka ucunu ve dolayısıyla Uzaktan Kontrolü durdurur; Etkinleştirilmiş bir hizmet, bir sonraki uygulama açılışında devam eder. Kullanılamayan yalnızca ana bilgisayar yüzeyleri ve iptal için [Uzaktan Kontrol](remote-control.md) bölümüne bakın.

## Sağlayıcı, eklenti ve uzantı durumu {#providers-and-addons}

- Eklenen eklenti başarısız oldu veya **Onaylanmadı** gösteriyor — OpenCode ana makinesinden paket adını, sürümü ve kayıt defteri erişimini denetleyin. Eklenti araç ipucundaki hata referansını OpenCode günlüğünde arayın. **Onaylanmadı** devre dışı bir eklenti için de görünür.
- Yüklü uzantı eksik — Panel özelleştirmesinde etkinleştirin. Kurulum/değiştirme işlemi, siz açıkça etkinleştirip gerekli onayı onaylayana kadar onu devre dışı bırakır.
- **Tam zaman çizelgesi kullanılamıyor** — OpenCode günlüğündeki `codenomad-session-pruning` yükleme hatasını okuyun.

Bkz. [Sağlayıcılar](providers.md), [Entegrasyonlar](integrations.md) ve [Uzantılar](extensions.md).

## Geçmiş, bekleyen istekler ve temizleme {#history-and-requests}

Tam geçmiş araması, halihazırda yüklü olan konuşma dökümü satırlarıyla sınırlı değildir. Görüntüleme filtresi içeriği silmeden gizler; Arama, sıkıştırma, teknik temizleme ve silme işlemlerini ayırt etmek için [Geçmiş](history.md)'yi kullanın.

İptal edilmiş veya kısmi temizlikte başka silme başlatmadan önce ilerlemeyi/karar kayıtlarını okuyun. İptal gönderilmiş toplu işlemi geri almaz. Geçmişi OpenCode veritabanını düzenleyerek onarmayın.

## Günlükler ve güvenli tanılama {#diagnostics}

1. Ana makinede **Ayarlar → OpenCode → OpenCode loglarını görüntüle** öğesini açın. Pencere seçilen yürütme sunucusunun genel günlüğünün sonundan en çok 128 KiB gösterir. Yeniden okumak için **Yenile** seçin.
2. Daha fazla ayrıntı için **Tercihler → OpenCode** altında **OpenCode Log Seviyesi** seçeneğini açın. CodeNomad sunucu günlükleri için [CLI başvurusuna](server.md#cli-reference) bakın.
3. **Ayarlar → Bilgi → Tanılama** öğesini açın ve **Hata bildir**, **Panoya kopyala** veya **.txt indir** öğesini kullanın.

Günlüğe kaydetme ayrıntıları yolları, çıktıları ve uygulama verilerini ortaya çıkarabilir. Günlükleri/yakalamaları paylaşmadan önce kimlik bilgilerini, eşleştirme bağlantılarını, ağ adreslerini, özel yolları ve konuşma içeriğini çıkarın. Tam teşhis raporu yolları/adresleri içerir; önceden doldurulmuş hata formu bunları kasıtlı olarak hariç tutar. Bkz. [Hata bildirin](support.md#report-a-bug).
