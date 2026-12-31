# OpenCode kurulumu

CodeNomad, ajanlarınızı CodeNomad sunucusunu çalıştıran bilgisayarda kurulu olan OpenCode ile yürütür. Tüm uygulamaları tek bir OpenCode hizmetini paylaşır.

## CLI'yi seçin veya kurun {#select-cli}

1. **Ayarlar → OpenCode** bölümünü açın. **Sunucu** listesi gösteriliyorsa **Bu bilgisayar** seçeneğini seçin.
2. **OpenCode sürümü** satırına bakın. OpenCode yoksa **OpenCode'u kur ve başlat** seçeneğini seçin.
3. **Durumu ve güncellemeleri denetle** seçeneğini, ardından sunuluyorsa **Bağlan ve devam et** seçeneğini seçin.

Başka bir kurulumu kullanmak için **OpenCode İkili Dosyası** altındaki **Başka bir ikili dosya seç…** seçeneğini açın, o bilgisayardaki yolunu girin ve **Ekle** seçeneğini seçin. Bu; masaüstü uygulamasında, o bilgisayardaki bir tarayıcıda ve [eşleştirilmiş bir tarayıcıda](remote-control.md) çalışır.

**Kullanıcı için kur ve PATH'i yapılandır** terminal ayarlarınızı değiştirir; sonrasında yeni bir terminal açın.

### Önce eski bir OpenCode bulunuyorsa {#older-opencode}

| Sunulan eylem | Ne yapar |
| --- | --- |
| **OpenCode {version} sürümünü OpenCode 2 ile değiştir** | npm ile kurulmuş 1.x için. Onayınızdan sonra onu kaldırır ve aynı yere OpenCode 2 kurar. OpenCode verileriniz korunur ve OpenCode 2, 1.x konuşmalarını içe aktarır. |
| **CodeNomad için OpenCode 2 kur** | Başka bir yolla kurulmuş eski bir kopya için. O kopyaya dokunulmaz; terminaliniz yine onu başlatabilir. |

İkisi de mümkün değilse CodeNomad hangi komutun veya klasörün düzeltileceğini söyler; sonra **Durumu ve güncellemeleri denetle** seçeneğini seçin. Sizin seçtiğiniz özel bir yürütülebilir dosya asla değiştirilmez.

## Güncelleyin, yeniden başlatın veya yeniden yükleyin {#maintenance}

1. **Ayarlar → OpenCode** bölümünde **Durumu ve güncellemeleri denetle** seçeneğini seçin.
2. Sunulduğunda **OpenCode {version} sürümüne güncelle** seçeneğini seçin ve bekleyin. Çalışan hizmet yeniden başlatılmaz.
3. Yeni sürümü kullanmak için **Paylaşılan hizmeti yeniden başlat** seçeneğini seçin.

| Eylem | Etkisi |
| --- | --- |
| **Paylaşılan hizmeti yeniden başlat** veya **Sorun giderme** altındaki **OpenCode hizmetini yeniden başlat** | Bu OpenCode'a bağlı tüm uygulamaları etkiler ve çalışmalarını keser. Konuşma geçmişi kalır. |
| **Sorun giderme** altındaki **OpenCode yapılandırmasını yeniden yükle** | Süreci korur. Bağlı her uygulamada bekleyen izin istekleri ve soruları iptal eder, etkileşimli terminalleri kapatır ve çalışmayı kesebilir. Arka plan komutları çalışmaya devam eder. |

Kaydettiğiniz bir ayar veya kurduğunuz bir eklenti görünmüyorsa yeniden yükleyin. **OpenCode hizmetini yeniden başlat** ve **OpenCode yapılandırmasını yeniden yükle** tıklar tıklamaz başlar.

Kayıtlı bir sunucunun OpenCode'unu buradan yönetmek için **Sunucu** alanında onu seçin.

## Gerekli, önerilen ve doğrulanmamış sürümler {#versions}

- Gerekli: OpenCode 2.6.7 veya sonrası. Eski sürümlerin kaydettiği konuşmalar okunabilir kalır.
- Önerilen: gerekli sürümden farklı olduğunda **Sürüm ayrıntıları** altında gösterilir.
- Daha yeni veya özel sürümler: CodeNomad'ın ihtiyaç duyduklarını sundukları sürece kabul edilir.

İkisi farklı olduğunda **Kurulu sürüm** yanında **Çalışan hizmet** görünür.

## Başlangıçta başlatma {#login-start}

**Ayarlar → OpenCode → Başlangıçta başlat**, CodeNomad kapalı olsa bile bilgisayarınızda oturum açtığınızda CodeNomad sunucusunu ve OpenCode'u başlatır. Varsayılan olarak kapalıdır ve bir sonraki oturum açışınızda etkili olur. [Bağımsız sunucuda](server.md) yalnızca OpenCode başlar.

| Sistem | Onu başlatan | Çökme sonrası |
| --- | --- | --- |
| Windows | Yönetici hakkı gerektirmeyen gizli bir zamanlanmış görev | Yeniden başlatılır; bağımsız sunucunun OpenCode'u hariç |
| macOS | Bir LaunchAgent | Yeniden başlatılır |
| Linux | Oturum açtığınızda başlayan bir systemd kullanıcı hizmeti | Yeniden başlatılır |

Kapatmak bu girdiyi kaldırır; o anda çalışanlar çalışmaya devam eder. WSL içinde olduğu gibi desteklenmeyen yerlerde **Bu sistemde kullanılamaz.** görünür.

## Oturum ortamı {#session-environment}

Ajanların çalıştırdığı komutlar için değişkenler ayarlayın.

1. **Ayarlar → Gelişmiş → Ortam Değişkenleri** bölümünü açın.
2. Bir değişken ekleyin veya bir değeri değiştirip **Kaydet** seçeneğini seçin.
3. Sonraki mesajınızı gönderin. Konuşma bundan sonra yeni değerleri kullanır.

Bir değişkeni kaldırmak bilgisayarın kendi değerini geri verir. Çalışan süreçler başladıkları değerleri korur. Bu değişkenler sağlayıcıları, MCP veya LSP sunucularını, ayrı terminalleri veya arka plan komutlarını yapılandırmaz. CodeNomad durmuş bir OpenCode hizmetini başlattığında da uygulanır, zaten çalışan bir hizmete uygulanmaz.

## Yerel yapılandırma dosyalarını düzenleyin {#configuration-files}

1. **Ayarlar → Yapılandırma Dosyaları** bölümünü açın ve bir **Dosya** seçin: genel `opencode.json` veya `opencode.jsonc`. Varsayılan olarak CodeNomad mevcut dosyayı (ikisi de varsa veya henüz ikisi de yoksa `opencode.jsonc`) seçer ve son seçtiğiniz dosyayı hatırlar.
2. Gösterilen yolu kontrol edin, düzenleyin, sonra **Kaydet** seçeneğini seçin.

Büyük değişikliklerden önce bir kopya alın. Sözdizimi hatası satırıyla gösterilir ama kaydetmeyi engellemez; başka yerde yapılan değişiklikler birleştirilmez. Kaydetme bir çakışma veya kısmi yazma bildirirse taslağınız kalır: **Yeniden yükle** seçmeden önce düzenlemelerinizi kopyalayın; bu, OpenCode'u yeniden yüklemeden dosyayı yeniden okur.

## Windows ve WSL {#execution-host}

Windows'ta CodeNomad bir Windows OpenCode'u gerektirir: WSL'de kurulu olanı çalıştıramaz. WSL'de çalışmak için [CodeNomad sunucusunu](server.md) onun içinde çalıştırın.

Tek istisna: `server.opencodeBinary` zaten yolunu içeriyorsa, bağımsız bir Windows sunucusu **Başlangıçta başlat** ile bir WSL yürütülebilir dosyasını başlatabilir.

Ayrıca bkz. [Sağlayıcılar](providers.md), [Entegrasyonlar](integrations.md) ve [OpenCode belgeleri](https://opencode.ai/v2/docs/).
