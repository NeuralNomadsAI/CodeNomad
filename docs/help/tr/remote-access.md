# Doğrudan uzaktan erişim

LAN veya VPN üzerinden doğrudan erişim, CodeNomad’ın HTTPS dinleyicisini ve o adrese özel eşleştirme bağlantısını kullanır. [Uzaktan Denetim](remote-control.md) gelen bağlantı noktası gerektirmeyen bir tünel kullanır.

## Bir erişim yolu seçin {#access-paths}

| Yol | Neyi yönetiyorsun |
| --- | --- |
| Ana makinede tarayıcı | Gösterilen döngüsel HTTP adresini ve yerel kimlik doğrulamayı kullanın. |
| LAN veya VPN | HTTPS’yi erişilebilir bir arayüze bağlayın, güvenlik duvarını kısıtlayın, sertifikaya güvenin ve her cihazı eşleştirin. |
| SSH yönlendirme | Gösterilen döngüsel HTTP bağlantı noktasını SSH ile yönlendirin ve yerel kimlik doğrulamayı kullanın. |
| Uzaktan Kontrol | Cihazı ana bilgisayardan eşleştirin; Daha dar yüzeyi ve kullanım ömrü için [Uzaktan Kontrol](remote-control.md)'ye bakın. |

Bağlama, güvenlik duvarı kuralları, bağlantı noktası yönlendirme, DNS veya VPN oluşturmaz. Kimliği doğrulanmamış bir HTTP dinleyicisini İnternette yayınlamayın. Çalışma alanı kökü bir güvenlik korumalı alanı değildir; sunucuyu açığa çıkarmadan önce [Güvenlik](security.md) bölümünü okuyun.

## Doğrudan erişimi etkinleştir {#enable-direct-access}

1. Ana makinenin ayarlarında **Uzak Erişim** bölümünü açın ve **Doğrudan erişim (yerel ağ, gelişmiş)** bölümünü genişletin.
2. **Dinleme modu** altında **Diğer IP'lerden bağlantılara izin ver** seçeneğini açın, **Onayla** düğmesini seçip profilin tüm pencerelerini kapatın.
3. CodeNomad’ı yeniden başlatmadan önce `CLI_TLS_SANS` değerini tarayıcıların kullanacağı gerçek LAN IP’leriyle, virgülle ayrılmış olarak ayarlayın. Örneğin PowerShell’de `$env:CLI_TLS_SANS = "192.168.1.10"` veya POSIX kabuğunda `export CLI_TLS_SANS="192.168.1.10"` kullanın. Masaüstü yürütülebilir dosyasını aynı terminalde çalıştırın, **Erişilebilir adresler** listesini kontrol edip tarayıcıda [sertifika güvenini](#tls) kurun.
4. Ana makinede **Uzaktan Kontrol → Doğrudan HTTPS eşleştirme** altında **HTTPS eşleştirme bağlantısı oluştur** seçeneğini seçin ve bağlantıyı o cihazda açın. Bkz. [Doğrudan HTTPS ile eşleştirin](remote-control.md#direct-https).

Bu anahtar masaüstü sunucusu içindir. Bağımsız sunucuyu başlatırken `--host` ayarlayın. Döngüye dönmek için anahtarı kapatıp yeniden başlatın veya `--host 127.0.0.1` kullanın. Tüneli ve eşleştirilmiş cihazları [Uzaktan Denetim](remote-control.md) üzerinden yönetin.

### Dinleyici bağlama matrisi {#binding-matrix}

`--host` varsayılan olarak `127.0.0.1`'ye ayarlanır; `localhost` bu adrese normalleşir. Etkin dinleyiciler için aşağıdaki kurallar geçerlidir:

| Başlatma/mod | HTTP şuraya bağlanır: | HTTPS bağlanır |
| --- | --- | --- |
| Bağımsız, yalnızca HTTPS (varsayılan) | Yalnızca özel geri döngü dinleyicisi | `--host` |
| Bağımsız, yalnızca HTTP | `127.0.0.1` (varsayılan ve izin verilen tek dinleme adresi) | — |
| Bağımsız, her iki dinleyici | `127.0.0.1`, `--host`'den bağımsız olarak | `--host` |
| Yerel masaüstü arka ucu | HTTP dinleyicisi, ana bilgisayar dahili dinleyicisi de dahil olmak üzere `127.0.0.1`'de kalır | HTTPS etkinleştirildiğinde `--host` |

HTTPS dinleyicisi geri döngü, özel IPv4, benzersiz yerel IPv6 ve joker adresleri kabul eder. `--host` için IP adresi veya `localhost` kullanın. `0.0.0.0` tüm IPv4 arayüzlerini dinler; `::` IPv6’yı ve işletim sistemi çift yığını destekliyorsa IPv4’ü de dinler. Gösterilen erişilebilir adresi kullanın.

Bağımsız HTTPS için önce [başlangıç yordamıyla](security.md#bootstrap) yerel yönetimi ayarlayın. Örnekteki `192.168.1.10` adresini sunucunun gerçek LAN IP’siyle değiştirin:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs "192.168.1.10"
```

Geri döngü HTTP için yapılandırılmış parolayı kullanın. İlk kurulumda `--generate-token` ekleyip [başlangıç yordamını](security.md#bootstrap) izleyin.

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

9898 veya 9899 portunu varsaymayın: belirtilmeyen portlar doluyken başka port kullanılabilir. Açıkça verilen sıfır olmayan `--https-port` veya HTTP etkinken `--http-port` portu sabitler ve bağlanamazsa başarısız olur; `0` işletim sisteminden port atamasını ister. Yazdırılan **Local Connection URL** ve **Remote Connection URL** ile yenilenen **Erişilebilir adresler** o çalıştırma için yetkili bilgidir. Tam [sunucu CLI başvurusuna](server.md) bakın.

## Yönetici ilkesi {#administrator-policy}

Yönetici `CODENOMAD_LOCKED_HOST` değişkenini cihaz genelinde ayarlayıp CodeNomad’ı yeniden başlatarak dinleme adresini sabitleyebilir. `--host`, `CLI_HOST` ve **Diğer IP'lerden bağlantılara izin ver** seçeneğinden önceliklidir. Doğrudan HTTPS için intranet adresi, yerel erişim için `127.0.0.1` kullanın. `CODENOMAD_REMOTE_CONTROL=disabled` tüneli kapatır; doğrudan HTTPS dahil yeni eşleştirmeleri ve mevcut cihaz kimlik bilgilerini engeller. Bkz. [yönetici ilkesi](remote-control.md#administrator-policy).

## Kabul edilen HTTPS adresleri {#upgrading}

Doğrudan eşleştirme, bağlantıda gösterilen HTTPS IP adresini ve bağlantı noktasını aynen kullanır. Sunucu kabul edilen kaynakları bağlı IP’den, joker bağlamada arayüz IP’lerinden türetir. Sertifikanın SAN alanı TLS doğrulamasında ana makineleri tanımlar; tarayıcı yazmaları eşleşen kaynaktan gelmelidir.

Parolalar, ilk kurulum belirteci, uzaktan denetim yönetimi ve doğrudan [SideCar](browser-sidecars.md#register-sidecar) içeriği için döngüsel HTTP kullanın. Bkz. [Mevcut ve mevcut olmayan yüzeyler](remote-control.md#remote-surface).

## Güvenilir TLS'yi yapılandırın {#tls}

### Kendi sertifikanızı sağlayın {#custom-certificates}

1. SAN alanı duyurulan IP’yi içeren bir sertifika kullanın. Özel LAN IP’si için [oluşturulan yerel CA](#generated-certificates) veya tarayıcının güvendiği başka bir CA kullanın; genel CA’lar özel IP’lere sertifika veremez.
2. Hem `--tls-key <path>` hem de `--tls-cert <path>`'yi PEM dosyaları olarak sağlayın. Dağıtımınızın bir CA zincirine/paketine ihtiyacı varsa `--tls-ca <path>`'yi ekleyin.
3. CodeNomad’ı yeniden başlatıp bu IP’yi içeren doğrudan eşleştirme bağlantısını sertifikaya güvenen tarayıcıda açın.

Özel sertifika dosyaları başlangıçta okunur ve CodeNomad bunları asla yeniden yazmaz. Yenileme ve yenilenen dosyaları yüklemek için yeniden başlatma sizin sorumluluğunuzdadır. `--tlsSANs` oluşturulan sertifikaları yapılandırır; sağlanan sertifikaya ad ekleyemez. Özel anahtarları koruyun ve yalnızca ana bilgisayar kimliğini doğruladığınız sertifikalara güvenin.

### Oluşturulan yerel CA'yı kullanın {#generated-certificates}

HTTPS etkinken ve anahtar/sertifika çifti sağlanmadığında, CodeNomad, yapılandırma tabanı altında yerel bir CA ve sunucu sertifikası oluşturur:

| Dosya | Amaç |
| --- | --- |
| `tls/ca-cert.pem` | Yönettiğiniz istemcilere güvenli bir şekilde dağıtmak için genel CA sertifikası. |
| `tls/ca-key.pem` | CA özel anahtarı; asla dağıtmayın. |
| `tls/server-cert.pem` | Sunucu sertifikası. |
| `tls/server-key.pem` | Sunucu özel anahtarı; asla dağıtmayın. |

1. Joker dinleyici arayüz IP’lerini duyurur. Oluşturulan sertifika için IP’leri açıkça verin: başlatmadan önce masaüstü uygulaması için `CLI_TLS_SANS` ayarlayın veya `codenomad-rs serve` komutuna `--tlsSANs "192.168.1.10,192.168.1.11"` verin. Tarayıcıların kullanacağı gerçek LAN adreslerini girin.
2. Sertifikayı oluşturmak/yeniden kontrol etmek için arka ucu yeniden başlatın.
3. Ana makineyi ve CA’yı güvenilir bir kanaldan doğrulayın. Kullanacağınız her tarayıcının güven deposuna **yalnızca CA sertifikasını** alın.

Özel LAN’da tarayıcıyı eşleştirmek için oluşturulan CA’ya güvenip duyurulan IP’yi kullanın. Yerel uygulamalar yerleşik WebPKI köklerini kullanır ve cihaz CA’larını yok sayar. Yerel uygulamaları [Uzaktan Denetim tüneli](remote-control.md#start-and-pair) üzerinden eşleştirin.

Oluşturulan sunucu sertifikası 30 gün geçerlidir. Sona ermesine üç gün kalmışsa, SAN veya anahtar eksikse ya da denetim başarısızsa açılışta yenilenir. CA 365 gün geçerlidir; süresi dolarsa, denetim başarısızsa veya anahtarı yoksa açılışta değiştirilir ve sunucu sertifikası yeniden çıkarılır. Tarayıcıların yeni CA’ya güvenmesi gerekir. Süre dolmadan yeniden başlatmayı planlayın.

Sertifika uyarısında ana makine adını, SAN’ları, güven deposunu ve süreyi denetleyin. Uzak tarayıcı erişimi ve [mikrofon](mobile.md#secure-context) için güvenilir HTTPS kullanın.

## Uzak sunucuyu kaydedin {#saved-servers}

Yerel ayarlarda veya ana makinenin izin verdiği eşleştirilmiş tarayıcıda **Sunucular** bölümünü kullanın.

**Ayarlar → Sunucular** bölümünde **Sunucu adresi veya bağlantısı** alanına adres ya da eşleştirme bağlantısı yapıştırın veya yazıp Enter tuşuna basın. Bu işlem proje açmadan sunucuyu kaydeder. **Sunucuyu düzenle**, **URL** veya isteğe bağlı **Ad** alanını değiştirir; aynı URL ve TLS ilkesiyle ad değiştirme çevrimdışı çalışır. Onaydan sonra **Kaldır**, bu pencerede o sunucunun sekmelerini kapatır ve son kullanılan kısayollarını kaldırır. Geçici projeler için **Sakla** veya **At** seçeneğini kullanın; **At**, dosyalarını ve sohbetlerini siler. Diğer projeler ve sohbetler sunucuda kalır.

CodeNomad ana bilgisayarında OpenSSH gerekir; hedefte de CodeNomad zaten çalışıyor olmalıdır. **Ayarlar → Sunucular** bölümünde **SSH sunucusu ekle** öğesini seçin. CodeNomad **URL** adresini SSH sunucusundan göründüğü biçimde girin, **SSH sunucusu (isteğe bağlı)** ya da takma adını girip **Kaydet** düğmesine basın. Profil çevrimdışı kaydedilebilir. OpenSSH için anahtar doğrulaması ve `known_hosts` içinde doğrulanmış sunucu anahtarı gerekir. Sunucuda CodeNomad oturumu açın; HTTPS sertifikaları doğrulanır.

Sunucu düzenleyicisinde **TLS doğrulamasını atla** onay kutusu vardır. **Sunucu adresi veya bağlantısı** alanı bu seçeneği yalnızca o adres için bir sertifika hatasından sonra sunar; adres değişince seçim silinir. Eşleştirme her zaman TLS doğrular.

## Uzak projeyi sekmede açma {#remote-project-tabs}

Boş sekmede **Gözat** bölümünü ve ardından bir sunucuyu seçin. Sunucuyu kaydetmek için **Sunucu adresi veya bağlantısı** alanına adres veya eşleştirme bağlantısı yapıştırın. İstenirse oturum açın. Klasöre girmek için tıklayın; açmak için yol alanında Enter’a basın ya da **Aç** (ok) düğmesini seçin. **Gözat'a dön** sunucu listesine döndürür.

Yerel ve uzak projeler aynı pencerede açılır. Gezinirken **Son sekmeler** seçili sunucunun kısayollarını gösterir. Karma listede burada açtığınız projelerin sunucu simgesi ve adı görünür. [Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs).

**Ayarlar → Sunucular** bölümünde **Aç**, sunucuyu **Gözat** içinde seçer ve varsa açık bir boş sekmeyi kullanır.

### Kayıtlı sunucuya yeniden bağlanın {#connect-server}

Eşleştirmenin süresi dolarsa aynı adresin yeni bağlantısını sunucu veya proje satırının bağlantı formuna yapıştırın.
