# Kimlik doğrulama ve güvenlik

CodeNomad erişimi, OpenCode aracılığıyla arka uç ana bilgisayarında iş yürütmeye olanak tanır. Sunucu parolalarını, tarayıcı oturumlarını ve eşleştirilmiş cihazları güçlü kimlik bilgileri olarak değerlendirin. CodeNomad çok kiracılı bir yürütme korumalı alanı değildir.

## Sunucunun kimlik doğrulama yöntemini seçin {#authentication}

| Yöntem | Süre ve kapsam |
| --- | --- |
| `--password` veya `CODENOMAD_SERVER_PASSWORD` | Bu arka uç sürecine ait çalışma zamanı geçersiz kılmasıdır. Her başlatmada yeniden gerekir; kalıcı kaydedilmez. Yönetilen parola dosyasını geçersiz kılar. |
| Ayarlardan belirlenen parola | Etkin YAML yapılandırmasının yanındaki `auth.json` dosyasına tuzlanmış scrypt özeti kaydeder. Çalışma zamanı geçersiz kılması olmadan sonraki başlatmalarda kullanılır. |
| `--generate-token` | Yerel, tek kullanımlık ilk kurulumu etkinleştirir; yazdırılan belirteç 60 saniye geçerlidir. Yeniden kullanılabilir API belirteci veya Uzaktan Kontrol bağlantısı değildir. |
| Cihaz eşleştirme | Diğer cihazlar için zorunlu; doğrudan HTTPS veya [Uzaktan Kontrol](remote-control.md) üzerinden. |

Varsayılan kullanıcı adı `codenomad`’dır. Kimlik doğrulama dosyası kayıtlı adı korur. Bağımsız sunucu parola, ilk kurulum belirteci, `--remote-control` veya yerel kimlik doğrulamayı açıkça atlamayı gerektirir. Parolasız `serve --remote-control` ile tünele erişmek için cihazı eşleştirin. Döngü üzerinden yönetim için `--generate-token` da ekleyin.

Komut bağımsız değişkenlerine veya kabuk geçmişine parola eklemek yerine korumalı bir ortam/hizmet sırrını tercih edin. İşlem ortamınızı veya yapılandırma dizininizi denetleyebilen herhangi biri yine de dağıtımın güvenliğini tehlikeye atabilir.

## İlk kurulumla kalıcı parola belirleyin {#bootstrap}

1. Çalışma zamanı parola geçersiz kılması olmadan yerel olarak başlatın. Önce sertifika kurmadan loopback üzerinden ilk kurulum yapmak için `codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token` komutunu kullanın.
2. Arka uç makinesinde bir tarayıcıda `<Local Connection URL>/auth/token#<token>` adresini açın. Yazdırılan **Local Connection URL** adresini kullanın ve `<token>` yerine `CODENOMAD_BOOTSTRAP_TOKEN:` sonrasında yazdırılan değeri koyun. Belirteç 60 saniye geçerlidir. Bu çıktıyı paylaşmayın.
3. **Ayarlar → Uzak Erişim → Doğrudan erişim (yerel ağ, gelişmiş) → Sunucu şifresi (yalnızca bu bilgisayarda)** öğesini açın.
4. **Şifre belirle** eylemini seçin; **Yeni şifre** ve **Şifreyi onayla** alanlarına en az sekiz karakter girip **Şifreyi kaydet** eylemini seçin.
5. Sonraki başlatmada `--generate-token` olmadan döngüsel HTTP üzerinden parolayı kullanın. Uzak HTTPS için [TLS ve eşleştirmeyi](remote-access.md) ayarlayın.

İlk kurulum yalnızca ana bilgisayarın kendi loopback dinleyicisinden kabul edilir; LAN istemcisinden veya Uzaktan Kontrol girişinden kabul edilmez. Kurulumda varsayılan loopback bağlamasını koruyun. Süresi dolmuş veya kullanılmış belirteç için yeni ilk kurulum başlatılmalıdır. Kalıcı parola zaten varsa ilk kurulum oturumu bunun yerine **Şifreyi değiştir** eylemini seçmenizi sağlar.

`auth.json` uygulama tarafından yönetilir; özeti elle düzenlemeyin veya dosyayı yayımlamayın. Parola CLI/ortamdan geldiyse Ayarlar bunu değiştirmeyi reddeder: mevcut yönetilen parolayı kullanmak için geçersiz kılma olmadan yeniden başlatın veya yerel ilk kurulumla parola belirleyin. Okunamayan/yazılamayan kimlik doğrulama dosyası için kimlik doğrulamayı kapatmak değil, işletim sistemi iznini/yolu onarmak gerekir.

## Tarayıcı oturumları ve iptali {#sessions}

Masaüstü uygulaması, sunucu parolası belirlenmiş olsa bile kendi yerel sunucusundaki oturumunu sormadan açar ve yeniler. Taslaklar açık kalır. Yeniden denemeden önce işlemin sonucunu kontrol edin. Bu sunucu beklenmedik şekilde durursa pencere onu yeniden başlatır ve konuşmaya kaldığı yerden devam eder.

Yerel oturum açma, sunucu belleğinde opak bir oturum ve `HttpOnly`, `SameSite=Lax` ve `Path=/` içeren bir `codenomad_session` çerezi (veya yapılandırılmış ad) oluşturur. Ayrı eşleştirilmiş cihaz çerezi ayrıca `Secure` içerir. Yerel çerez, tarayıcı yeniden başlatılsa da yedi gün geçerlidir; sunucuyu yeniden başlatmak bellekteki oturumları geçersiz kılar. İstendiğinde başarısız değişiklikleri yeniden göndermek yerine aynı yerde yeniden oturum açın.

Bilinçli olarak oturumu kapatmak mevcut yerel oturumu iptal eder. Ana makinede parola başarıyla değiştirilirse geçerli oturum dahil kullanıcının tüm yerel oturumları iptal edilir: tarayıcılarda yeniden oturum açmanız gerekir, masaüstü penceresi ise oturumunu kendiliğinden yeniden açar. Oturumların süresi, kimliği doğrulanmış istek olmadan 24 saat sonra veya oluşturulduklarından yedi gün sonra dolar. Bu sınırları ayarlamak için sunucuyu başlatmadan önce `CODENOMAD_SESSION_IDLE_SECONDS` ve `CODENOMAD_SESSION_ABSOLUTE_SECONDS` değerlerini pozitif tam sayı saniye olarak belirtin. Eşleştirilmiş cihazların erişimi ayrı olarak iptal edilir.

Doğrudan HTTPS için [eşleştirilmiş bir tarayıcı](remote-control.md#direct-https), tarayıcıdan yazma işlemleri için de eşleşen HTTPS `Origin` değeri gerekir. Parola değişiklikleri, Uzaktan Kontrol yönetimi ve masaüstü pencere vekilleri için ana makinenin geri döngü adresini kullanın. SideCar sayfaları ve WebSocket bağlantıları da varsayılan olarak geri döngüyü kullanır. Ana makinede **Ayarlar → SideCars** bölümündeki **SideCars'ı HTTPS üzerinden aç**, doğrudan HTTPS ile eşleştirilmiş tarayıcılara ikisi için de erişim verir; yalnızca bu kullanıcılar SideCar hizmetlerinizi kullanabiliyorsa açın. Tünel SideCar sayfalarını ve WebSocket bağlantılarını engeller. Eşleştirme ve kaynak denetimlerini korumak için [ters vekilleri HTTPS dinleyicisine bağlayın](remote-access.md#upgrading). Geri döngü HTTP dinleyicisine ulaşan bir vekil ana makine yetkilerine sahiptir ve kendi erişim denetimlerine ihtiyaç duyar. Sunucu yönetimi ve güvenli kimlik bilgisi girişi için [Uzak sunucu kaydetme](remote-access.md#saved-servers) bölümüne bakın.

Yetkisiz erişimden şüpheleniyorsanız:

1. Ağ erişimini kısıtlayın ve ana bilgisayarda yeni bir parola belirleyin veya çalışma zamanı sırrınızı değiştirin ve yeniden başlatın.
2. Mevcut yerel oturumlarını geçersiz kılmak için arka ucu yeniden başlatın. Masaüstünde **Dosya → Tamamen çık** ile yeniden başlatın: pencereleri kapatmak sunucuyu çalışır durumda bırakır.
3. **Uzaktan Kontrol → Eşleştirilmiş cihazlar** altında tanımadığınız cihazları ayrı ayrı **İptal et** eylemiyle iptal edin. Erişim yolunun tamamını hemen kesmeniz gerekiyorsa Uzaktan Kontrolü durdurun.
4. Etkilenen dosyaları, sağlayıcı hesaplarını ve OpenCode etkinliğini inceleyin. Erişim kesilmeden önce kabul edilmiş işlemlerin yaptığı değişiklikleri kontrol edin.

30 günlük etkinlik dışı kalma süresi ve beş dakikalık eşleştirme bağlantıları için [Uzaktan Denetim](remote-control.md) bölümüne bakın. Parola değiştiğinde veya tünel durduğunda eşleştirilmiş cihaz listesi korunur.

## Aktarımı ve dinleyicinin maruz kalmasını koruyun {#transport}

Doğrudan uzak erişim için güvenilir HTTPS kullanın. Şifrelenmemiş HTTP geri döngüyle sınırlıdır; LAN veya VPN istemcileri HTTPS üzerinden eşleştirilir.

`--dangerously-skip-auth` / `CODENOMAD_SKIP_AUTH` parola doğrulamasını yalnızca geri döngü HTTP bağlantılarında atlar. Ters proxy üzerinden de olsa bu dinleyiciye ulaşabilen herkes onu parolasız kullanabilir. Tüm erişim yolları korunmadıkça parola doğrulamasını açık tutun. Doğrudan HTTPS ve OpenTunnel hâlâ eşleştirilmiş bir cihaz gerektirir.

[Güvenilir TLS yapılandırmasına](remote-access.md#tls) bakın. Sertifika hatalarını doğrulamayı kapatarak çözmeyin.

**`CODENOMAD_SKIP_AUTH=false`, `--dangerously-skip-auth` verilmedikçe kimlik doğrulamayı açık tutar.** `1`, `true`, `yes` veya `on`, büyük/küçük harf ayrımı yapmadan ve baştaki/sondaki boşlukları yok sayarak kimlik doğrulama atlamasını etkinleştirir; `0`, `false`, `no`, `off`, boş veya yalnızca boşluk içeren değerler ve tanımlanmamış değişken bu atlamayı kapalı bırakır. Diğer tüm değerler, CLI bayrağı verilse bile sunucunun başlamasını engeller. Bayrak, geçerli bir kapalı değerine göre önceliklidir; bkz. [CLI başvurusu](server.md#cli-reference).

## Ana makine sınırını anlama {#host-boundary}

`--workspace-root` açılabilecek çalışma alanlarını sınırlar; `--unrestricted-root` gezinme sınırlarını gevşetir. İkisi de işletim sistemi hapishanesi, kapsayıcı, dosya sistemi korumalı alanı veya yetkili OpenCode aracının yapabileceklerine sınır değildir. Ajanlar, kabuk komutları, eklentiler ve MCP araçları yürütme ana bilgisayarının izinleriyle ve kendi kimlik bilgileriyle çalışır.

[SideCars](browser-sidecars.md) güvenilir eklemelerdir. CodeNomad oturum açma ve eşleştirilmiş cihaz çerezlerini SideCar hizmetinden saklar, ancak SideCar sayfası CodeNomad ile aynı kaynakta (origin) yüklenir ve betikleri oturum açmış oturumunuzla işlem yapabilir. Yalnızca CodeNomad'in kendisi kadar güvendiğiniz hizmetleri kaydedin.

Gerçek yalıtım gerekiyorsa işletim sistemi hesapları, kapsayıcılar/VM'ler ve OpenCode izin yapılandırmasını kullanın. Yalnızca tek sekme göreceğini düşündüğünüz için cihaza erişim vermeyin. Sunucu yapılandırması ve paylaşılan OpenCode hizmeti başka konuşmaları/projeleri etkileyebilir; ayrı sınırlar için [OpenCode kurulumu](opencode.md), [İzinler](permissions.md) ve [Uzantılar](extensions.md) sayfalarına bakın.

## Kimlik bilgilerini ve teşhis bilgilerini gizli tutun {#privacy}

Sağlayıcı bağlantıları ve genel konuşma deposu OpenCode'a aittir. CodeNomad desteklenen kullanım entegrasyonları için bağlantı meta verilerini ve seçili kimlik bilgilerini sunucuda okur; tarayıcı API'leri sağlayıcının gizli değerlerini döndürmez. Bkz. [Sağlayıcılar](providers.md).

| Veri | Nasıl ele alınmalı |
| --- | --- |
| Parolalar, ilk kurulum belirteçleri, eşleştirme bağlantıları, çerezler | Sorun bildirimlerine, ekran görüntülerine, kabuk dökümlerine veya paylaşılan günlüklere asla yapıştırmayın. |
| `auth.json`, `runtime.json`, TLS özel anahtarlar, tünel kimliği, yapılandırma sırları | İşletim sistemi izinleri ve şifreli yedeklemelerle koruyun; Destek için dizinlerin tamamını yüklemeyin. |
| Konuşma metni, ekler, çalışma alanı yolları ve uzak adresler | Paylaşmadan önce inceleyip hassas bilgileri gizleyin; kişileri, projeleri veya altyapıyı tanımlayabilirler. |
| Sağlayıcı anahtarları ve ses hizmeti kimlik bilgileri | Yalnızca amaçlanan ayarlara/kimlik bilgisi sahibine girin; hangi sağlayıcının verileri aldığını kontrol edin. Bkz. [Ses](voice.md). |
| Hata ayıklama/izleme günlükleri ve ağ yakalamaları | Yalnızca gerekeni toplayın, yerel olarak inceleyin ve bildirmeden önce hassas bilgileri gizleyin. Diğer araçların çıktısının sır içermediğini varsaymayın. |

**Ayarlar → Bilgi → Hata bildir**, dinleyicileri, adresleri, yolları, kimlik bilgilerini veya konuşma içeriğini önceden doldurmadan sınırlı tanılamalar hazırlar. Göndermeden önce kendiniz eklediğiniz her şeyi inceleyin. Bkz. [Hata raporları ve kaynaktan derleme](support.md#report-a-bug).
