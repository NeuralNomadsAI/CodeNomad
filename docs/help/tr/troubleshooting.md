# Sorun giderme

İletiyi veya belirtiyi bulun, sonra adımları izleyin.

## Klasör açılmıyor {#opencode-runtime}

### Açılamadı · Klasörü veya oturumu kontrol edin {#opening-failed}

1. Klasörün CodeNomad'ı çalıştıran bilgisayarda hâlâ var olduğunu kontrol edin.
2. OpenCode'un kurulu olduğunu kontrol edin: **Ayarlar → OpenCode** bölümünde sunuluyorsa **OpenCode'u kur ve başlat** seçeneğini seçin.

OpenCode kurulu değilse proje açıldığında bu belirtilir ve **OpenCode Ayarlarını Aç** sunulur. Orada **OpenCode'u kur ve başlat** seçeneğini belirleyin, ardından proje kendiliğinden açılır.

### OpenCode güncellemesi gerekli · yüklü {version}, en az {minimum} {#opencode-update-required}

**OpenCode Ayarlarını Aç** seçeneğini seçin, OpenCode'u güncelleyin, sonra **Yeniden dene** seçeneğine basın. Bkz. [OpenCode kurulumu](opencode.md).

### OpenCode hâlâ yanıt vermiyor {#opencode-service}

1. **Ayarlar → OpenCode** bölümünde **Durumu ve güncellemeleri denetle** seçeneğini seçin.
2. Hangisi sunuluyorsa **Bağlan ve devam et** veya **Paylaşılan hizmeti yeniden başlat** seçeneğini seçin.

[Yeniden başlatma, bağlı tüm uygulamalardaki işi keser](opencode.md#maintenance).

Windows'ta CodeNomad, WSL'de kurulu bir OpenCode'u çalıştıramaz: [CodeNomad'ı WSL içinde çalıştırın](opencode.md#execution-host) veya OpenCode'u Windows'a kurun.

## Git eksik {#git-and-workspaces}

**Git, CodeNomad için kullanılamıyor.** Klasörlerinizin bulunduğu bilgisayara [Git'i kurun](install.md#requirements), sonra **Dosya → Tamamen çık** seçeneğini seçip CodeNomad'ı yeniden açın. Yalnızca WSL'de kurulu Git, Windows için sayılmaz.

**Bu klasör bir Git deposu değil.** Worktree, değişiklik ve commit istiyorsanız [**Git'i başlat**](files.md#initialize-git) seçeneğini seçin. Konuşmalar onsuz çalışır.

Bir worktree açılamıyorsa klasörünü doğrudan açın. Bunu düzeltmek için zorla silmeyin: commit edilmemiş dosyalarını kaybedersiniz.

## Oturum açma ve bağlantı {#login-and-tls}

| Gördüğünüz | Yapmanız gereken |
| --- | --- |
| **Bağlantı başarısız · Adresi ve parolayı kontrol edin** | Sunucunun adresini, parolasını ve çalışıp çalışmadığını kontrol edin. |
| **Bu bilgisayardaki sunucu yanıt vermiyor · Dosya → Tamamen çık seçeneğini kullanın, sonra CodeNomad'ı yeniden açın** | Mesajda söyleneni yapın. Sonraki açılış yaklaşık 30 saniye sürebilir. Mesaj yine görünürse bilgisayarı yeniden başlatın. |
| **CodeNomad’a yeniden giriş yapın** | Kullanıcı adını ve parolayı girin, sonra **Giriş yap**. Taslaklarınızı korumak için sayfayı açık bırakın. |
| **Bu cihazı yeniden eşleştirin** | [Eşleştirme](#pairing) bölümüne bakın. |
| **Örnek Bağlantısı Kesildi** | **Sekmeyi Kapat** seçeneğini seçin, sunucuyu kontrol edin, sonra klasörü yeniden açın. |
| Sertifika adı veya güven hatası | Adresi sertifikayla karşılaştırın ve sertifikayı veren kuruma güvenin. CodeNomad'ın ürettiği sertifikanın anahtarı değiştirildiyse yeniden eşleştirin. Bkz. [sertifikalar](remote-access.md#generated-certificates). |
| Bağlantı reddedildi | Adresi, portu, HTTP veya HTTPS ayarını ve güvenlik duvarını kontrol edin. |

## Uzaktan Kontrol eşleştirmesi {#pairing}

1. CodeNomad'ı çalıştıran bilgisayarda [yeni bir bağlantı oluşturun](remote-control.md#start-and-pair).
2. Süresi dolmadan diğer cihazda açın veya QR kodunu tarayın. Her bağlantı bir kez çalışır.
3. **Bağlantıyı kontrol et** seçeneğini seçin.

İptal edilmiş veya çok uzun süre kullanılmamış bir cihaz [yeniden eşleştirilmelidir](remote-control.md#re-pair).

## Uygulama başlamıyor {#desktop-launch}

### macOS karantinası {#macos-quarantine}

macOS, indirilen bir derlemeyi ilk seferde engelleyebilir. İzin vermeden önce resmî sürümden geldiğini kontrol edin.

**Açılmadı** iletisinden sonra **Sistem Ayarları → Gizlilik ve Güvenlik** bölümünü açın, CodeNomad için **Yine de Aç** seçeneğini seçip onaylayın. Ya da karantina işaretini kaldırın:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

Bu, bozuk bir indirmeyi onarmaz veya bilinmeyen bir dosyayı güvenli yapmaz.

### Linux grafikleri ve FUSE {#linux-graphics}

FUSE yoksa AppImage'ı şöyle çalıştırın (ARM bilgisayarlarda `arm64` kullanın):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Pencere açılmıyor veya boş kalıyorsa ekran kartı sürücülerinizi (Debian veya Ubuntu'da `libvulkan1` ve `mesa-vulkan-drivers`) kontrol edin ya da ekran kartı olmadan çizmeyi deneyin:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Hataları okumak için AppImage'ı bir terminalden başlatın. Dosyanın işlemcinize uyduğunu kontrol edin. Bkz. [Linux'ta kurulum](install.md#linux-install).

## CodeNomad tarayıcıda çalışmayı durdurdu {#web-crash}

**CodeNomad çalışmayı durdurdu**, web arayüzünün çöktüğü anlamına gelir. **Yeniden yükle** seçeneğini kullanın: devam eden iş sunucuda sürer. Tekrar olursa iletinin altındaki hatayla birlikte bildirin. Bkz. [Günlükler ve tanılama](#diagnostics).

## Bir eklenti, uzantı veya zaman çizelgesi eksik {#providers-and-addons}

| Gördüğünüz | Yapmanız gereken |
| --- | --- |
| Eklediğiniz bir eklenti başarısız oldu veya **Onaylanmadı** gösteriyor | OpenCode'u çalıştıran bilgisayardan adını, sürümünü ve kayıt deposu erişimini kontrol edin, sonra ipucu metnindeki başvuruyu logda arayın. **Onaylanmadı**, devre dışı bir eklenti için de görünür. |
| Kurulu bir uzantı görünmüyor | [Panel özelleştirmede](extensions.md) açın. |
| **Tam zaman çizelgesi kullanılamıyor** | **Yeniden dene** seçeneğini seçin. |

Ayrıca bkz. [Sağlayıcılar](providers.md) ve [Entegrasyonlar](integrations.md).

## Geçmiş okunamıyor {#history-and-requests}

- **Geçmiş okunamıyor: CodeNomad, OpenCode ile aynı sistemde çalışmalı.** CodeNomad'ı aynı sistemde, örneğin WSL içinde çalıştırın.
- **Geçmiş okunamıyor: bu OpenCode sürümü için CodeNomad'ı güncelleyin.** [CodeNomad'ı güncelleyin](updates.md).

O zamana kadar yalnızca en son mesajlar gösterilir.

Bir temizlik iptal edildiyse veya yalnızca kısmen yapıldıysa yeni bir temizlik başlatmadan önce ilerlemesini okuyun: iptal etmek zaten gönderileni geri almaz. OpenCode'un veritabanını asla düzenlemeyin. Bkz. [Geçmiş](history.md).

## Loglar ve güvenli tanılama {#diagnostics}

- **Ayarlar → OpenCode → OpenCode loglarını görüntüle** logun sonunu gösterir. **OpenCode Log Seviyesi** daha fazla ayrıntı kaydeder.
- **Ayarlar → Bilgi → Tanılama**, **Hata bildir**, **Panoya kopyala** ve **.txt indir** seçeneklerini sunar.

Logları veya raporu paylaşmadan önce parolaları, eşleştirme bağlantılarını, ağ adreslerini, özel yolları ve konuşma metnini çıkarın. Bkz. [Hata bildirme](support.md#report-a-bug).
