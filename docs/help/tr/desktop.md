# Masaüstü pencereleri ve verileri

Birkaç pencereyi kullanma, kapatma veya çıkma ve masaüstü uygulamasının kaydettiklerini yönetme.

## Pencereler, sekmeler ve ortak hizmet {#windows-tabs}

**Pencere → Yeni pencere** seçeneğini seçin veya Windows'ta Ctrl+Shift+N, Linux'ta Ctrl+Alt+N, macOS'ta Cmd+Option+N tuşlarına basın. CodeNomad'ı tekrar açtığınızda yeni pencere yerine açık pencereye dönmek için **Ayarlar → Gelişmiş → İkinci başlatmada mevcut pencereye odaklan** seçeneğini açın.

Her pencere kendi sekmelerini ve düzenini korur. Konuşmalar ortaktır: tüm pencereler ve terminalinizdeki OpenCode onları görebilir.

### Kapatma veya çıkma {#close-quit}

| Kapattığınız | Çalışmaya devam eden |
| --- | --- |
| [Proje sekmesi](projects.md#close-stop) | Konuşmaları. Başka bir pencere aynı proje bağlantısını gösteriyorsa oradaki sekme de kapanır. |
| Bir pencere veya **CodeNomad'dan çık** | Konuşmalar, Görevler ve bağlı telefonlarla birlikte CodeNomad sunucusu. |
| **Ayarlar → Bilgi → Sorun giderme → Sunucuyu durdur** | Yalnızca OpenCode. Görevler ve telefon erişimi, CodeNomad'ı yeniden açana kadar veya [**Başlangıçta başlat**](opencode.md#login-start) açıksa bir sonraki oturum açışınıza kadar bekler. |

CodeNomad'ın masaüstü araçlarına sahip ajanlar, **Ayarlar** dahil pencerelerini okuyabilir ve kullanabilir.

## Masaüstü başlatma argümanları {#desktop-cli}

| Argüman | Etkisi |
| --- | --- |
| `--new-window` | **İkinci başlatmada mevcut pencereye odaklan** açık olsa bile yeni pencere açar. |
| `--uninstall` (Windows) | Kullanıcıya özel kurulumu kaldırır. Sessizce yapmak için `--quiet` ekleyin. |

PowerShell'de:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

Bir Windows kısayolunun **Hedef** alanında `&` işaretini yazmayın. Linux'ta argümanı AppImage adından sonra ekleyin.

Başka bilgisayarlardaki projeleri açmak için [kayıtlı sunucular](remote-access.md#saved-servers) bölümüne bakın.

## Ayarlar ve açılışta geri yükleme {#preferences-startup}

**Ayarlar → Genel → Önceki durumu geri yükle** sekmelerinizi, açık konuşmalarınızı, gönderilmemiş mesajlarınızı, kaydırma konumlarını, panelleri, pencere yerleşimini ve yakınlaştırmayı geri getirir. Açık da olsa kapalı da olsa konuşmalar saklanır.

Bunu kapatmak, kayıtlı pencereleri, sekmeleri ve gönderilmemiş taslakları sormadan hemen siler; yeniden açmak onları geri getirmez. Önce her penceredeki önemli taslakları kaydedin.

**Kaydedilen başlangıç durumunu temizle**, kayıtlı pencereleri, sekmeleri, konumları ve kapatılmış [web önizlemelerinin](browser-sidecars.md#session-browser) geçmişini sormadan siler. Önce her penceredeki gönderilmemiş önemli taslakları kaydedin. CodeNomad ayarları kalır.

**Ayarlar** penceresi, onu açan pencerenin proje ayarlarını gösterir. Tarayıcıda ve mobilde ayarlar ana görünümün içinde açılır.

## Masaüstü veri profilleri {#data-profiles}

Veri profili, ayrı bir pencere, sekme, taslak ve önizleme oturum açma kümesi tutar; örneğin her zamanki kurulumunuza dokunmadan bir şey denemek için.

1. **Ayarlar → Genel** bölümünü açın ve **Veri profili** kısmını genişletin.
2. Bir profil seçin veya **Yeni profil** seçeneğini seçip ad verin.
3. Hemen geçmek için **… ile yeniden başlat** seçeneğini seçin. Aksi halde bir sonraki açılışta açılır.

| Her profile ayrı | Tüm profillerde ortak |
| --- | --- |
| Kayıtlı pencereler ve sekmeler, gönderilmemiş taslaklar | OpenCode konuşmaları ve sağlayıcı girişleri |
| Web önizlemesi ve SideCar depolaması (macOS'ta sınırlı, aşağıya bakın) | CodeNomad ayarları, proje dosyaları ve uzak sunucuların verileri |

Hesapları ayırmak veya güvenlik için profillere güvenmeyin.

### Profili uygulama dışından seçin {#profile-variables}

Bunları CodeNomad'ı başlatmadan önce ayarlayın:

- `CODENOMAD_PROFILE` profili seçer; bu durumda **Ayarlar** bölümünden profil seçemezsiniz. Geçersiz bir ad CodeNomad'ın başlamasını engeller.
- `CLI_CONFIG` başka bir CodeNomad yapılandırma dosyasını gösterir. Varsayılan `~/.config/codenomad/config.yaml` dosyasıdır.

```powershell
$env:CODENOMAD_PROFILE = "review"
```

macOS'ta web depolaması profilin dışında, macOS tarafından yönetilir. macOS 14 öncesinde tüm profiller web önizlemesi depolamasını paylaşır ve SideCar'lar hiçbir şey saklamaz.

## Kayıtlı bir profili silin {#delete-profiles}

1. **Veri profili** kısmını genişletin ve bir profildeki silme düğmesini seçin.
2. Onaylayın.

Bu işlem profilin taslaklarını, sekmelerini, düzenini ve Windows ile Linux'ta önizleme oturum açmalarını kalıcı olarak siler; ihtiyacınız olanları önce kaydedin. OpenCode konuşmaları ve proje dosyaları kalır. macOS'ta önizleme oturum açmaları ve diğer site verileri de kalır.

Açık olan profili veya kullanımda olan bir profili silemezsiniz: pencerelerini kapatıp listeyi yenileyin. Bir şey kaldırılamadıysa CodeNomad geriye neyin kaldığını söyler.

## Yakınlaştırma ve panel yerleşimi {#zoom-panels}

- **Görünüm → Yakınlaştır**, **Uzaklaştır** ve **Gerçek boyut** ile %50-%200 arasında yakınlaştırın (Ctrl +, Ctrl -, Ctrl 0; macOS'ta Cmd).
- Yan panelleri başlığın köşelerindeki **Sol panel** ve **Sağ panel** ile açıp kapatın.
- Pencere daraldığında paneller kapanır ve düğmeler menülere taşınır. Yer açıldığında sabitlenmiş panel geri gelir. Taslağınız korunur.
- Geniş bir tabloyu kaydırmak için üzerine gelin ve altındaki çubuğu sürükleyin.
