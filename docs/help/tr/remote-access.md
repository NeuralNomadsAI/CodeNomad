# Doğrudan uzaktan erişim

Diğer cihazlar doğrudan veya [Uzaktan Kontrol](remote-control.md) üzerinden HTTPS ile eşleştirilir. Şifrelenmemiş HTTP ve sunucu parolasıyla oturum açma, ana makinenin geri döngü bağlantısıyla sınırlıdır.

## Bir erişim yolu seçin {#access-paths}

| Yol | Neyi yönetiyorsun |
| --- | --- |
| Aynı makine tarayıcısı | Geridöngü bağlamayı koruyun; yazdırılan yerel URL'yi kullanın. |
| LAN veya VPN | Erişilebilir bir arayüzde HTTPS dinleyin, güvenlik duvarı erişimini sınırlayın ve cihazı eşleştirin. |
| Ters proxy | Genel adres için güvenilir TLS kullanın ve sunucuya [HTTPS](#upgrading) üzerinden bağlanın. Cihazı genel adreste eşleştirin. |
| Uzaktan Kontrol | Gelen bağlantı noktası açmadan cihazı tünel üzerinden eşleştirin. |
| Kayıtlı SSH sunucusu | Bağlantıyı hedefin geri döngü dinleyicisine yönlendirip orada oturum açın. Bkz. [Uzak sunucuyu kaydetme](#saved-servers). |

Bağlama, güvenlik duvarı kuralları, bağlantı noktası yönlendirme, DNS veya VPN oluşturmaz. Kimliği doğrulanmamış bir HTTP dinleyicisini İnternette yayınlamayın. Çalışma alanı kökü bir güvenlik korumalı alanı değildir; sunucuyu açığa çıkarmadan önce [Güvenlik](security.md) bölümünü okuyun.

## Doğrudan erişimi etkinleştir {#enable-direct-access}

1. Ana bilgisayarda **Ayarlar → Uzak Erişim** öğesini açın ve **Doğrudan erişim (yerel ağ, gelişmiş)** öğesini genişletin.
2. **Dinleme modu** altında **Diğer IP'lerden bağlantılara izin ver** öğesini açın, **Onayla**'yı seçin, ardından o profilin tüm pencerelerini kapatıp CodeNomad'i yeniden açın.
3. **Erişilebilir adresler** bölümünde diğer cihazın kullanacağı HTTPS adresini bulun; bu bir yerel ağ veya Tailscale adresi olabilir. Rune, oluşturulan sertifikayı eşleştirme bağlantısı veya QR koduyla doğrular. Bu adres için [güvenilir TLS ayarlanmadıkça](#tls) tarayıcı bir sertifika uyarısı gösterir.
4. **Uzaktan Kontrol** → **Doğrudan HTTPS eşleştirme** altında **HTTPS adresi** alanında bu adresi ve ardından **HTTPS eşleştirme bağlantısı oluştur** düğmesini seçin. **Başka bir cihaz bağla** altında eşleştirme QR kodunu tarayın veya tek kullanımlık bağlantıyı diğer cihazda açın. Tünel kapalı kalabilir.
5. Aynı eşleştirilmiş tarayıcıdan yeniden bağlanmak için HTTPS adresini açın. **Erişilebilir adresler** altında **QR göster** taranabilir adresi gösterir; eşleştirme kodu içermez.

Sunucu `localhost` dışını dinlediğinde bölüm kendiliğinden açılır. Ağ arabirimlerinde dinlemeyi durdurmak için ayarı kapatıp yeniden başlatın veya sunucuyu geri döngüde dinleyecek şekilde başlatın. Ters proxy de kullanıyorsanız, proxy üzerinden erişimi durdurmak için yönlendirme kuralını kaldırın.

### Dinleyici bağlama matrisi {#binding-matrix}

`--host` varsayılan olarak `127.0.0.1`'ye ayarlanır; `localhost` bu adrese normalleşir. Etkin dinleyiciler için aşağıdaki kurallar geçerlidir:

| Başlatma/mod | HTTP şuraya bağlanır: | HTTPS bağlanır |
| --- | --- | --- |
| Bağımsız, yalnızca HTTPS (varsayılan) | Yalnızca özel geri döngü dinleyicisi | `--host` |
| Bağımsız, yalnızca HTTP | Yalnızca `127.0.0.1` | Etkin değil |
| Bağımsız, her iki dinleyici | `127.0.0.1`, `--host`'den bağımsız olarak | `--host` |
| Yerel masaüstü arka ucu | HTTP dinleyicisi, ana bilgisayar dahili dinleyicisi de dahil olmak üzere `127.0.0.1`'de kalır | HTTPS etkinleştirildiğinde `--host` |

Somut bir LAN adresinin geridöngü bağlantılarını kabul etmesi gerekmez. `0.0.0.0`, tüm IPv4 arayüzleri anlamına gelir; `::` çift yığınlı joker karakter dinleyicisidir. Bir tarayıcıda joker karakter değil, gerçek ulaşılabilir bir adres kullanın. IPv6 bölge tanımlayıcıları `--host`'de desteklenmez.

Bağımsız bir HTTPS sunucusunda, ana bilgisayarda eşleştirme bağlantısı oluşturmak için [yerel oturum açmayı](security.md#bootstrap) ayarlayın. Oluşturulan bir sertifika için `192.0.2.10` yerine istemcinin kullanacağı duyurulan adresi yazın:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs 192.0.2.10
```

Yalnızca geri döngü üzerinden HTTP için:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

9898 veya 9899 portunu varsaymayın: belirtilmeyen portlar doluyken başka port kullanılabilir. Açıkça verilen sıfır olmayan `--https-port` veya HTTP etkinken `--http-port` portu sabitler ve bağlanamazsa başarısız olur; `0` işletim sisteminden port atamasını ister. Yazdırılan **Local Connection URL** ve **Remote Connection URL** ile yenilenen **Erişilebilir adresler** o çalıştırma için yetkili bilgidir. Tam [sunucu CLI başvurusuna](server.md) bakın.

## Yönetici ilkesi {#administrator-policy}

Yönetici makine genelinde `CODENOMAD_LOCKED_HOST` ayarlayıp CodeNomad’i yeniden başlatarak dinleme adresini sabitleyebilir. Bu, `--host`, `CLI_HOST` ve **Diğer IP'lerden bağlantılara izin ver** üzerinde önceliklidir. Ağda doğrudan eşleştirme için intranet adresi, doğrudan dinlemeyi bu bilgisayarla sınırlamak için `127.0.0.1` kullanın. `CODENOMAD_REMOTE_CONTROL=disabled` tüneli ve eşleştirmeyi engeller.

## İzin verilen kaynaklar {#upgrading}

DNS takma adı veya ters proxy için `CODENOMAD_ALLOWED_ORIGINS` değişkenine virgülle ayrılmış tam HTTPS kaynaklarını yazın (şema, ana makine adı ve varsayılan dışında bir bağlantı noktası), örneğin `https://code.example.test,https://vpn.example.test:8443`. Yol, kimlik bilgisi veya joker karakter kullanmayın. Yeniden başlattıktan sonra cihazın kullanacağı kaynağı **HTTPS adresi** alanında seçip [doğrudan HTTPS ile eşleştirin](remote-control.md#direct-https).

Aynı ana bilgisayarda çalışan bir proxy için bu örneği uygulamadan önce sunucuda parola ayarlandığından emin olun. Yeni bir profil kullanıyorsanız önce [ana bilgisayardaki ilk kurulum](security.md#bootstrap) adımlarını tamamlayın.

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

Proxy’de `code.example.test` için istemcilerin güvendiği bir sertifika kullanın. Proxy’yi sunucunun yazdırdığı HTTPS adresine bağlanacak ve özgün `Host` başlığı ile varsa `Origin` başlığını değiştirmeden iletecek şekilde ayarlayın. Proxy, sunucunun sertifikasına güvenmeli ve sunucunun adını veya IP adresini doğrulamalıdır. Oluşturulan sertifikaya sunucunun adını veya IP adresini eklemek gerekirse `CLI_TLS_SANS` kullanın.

Arayüz ayrı barındırılıyorsa, sunucuyu güncellemeden önce arayüzü dağıtın ve açık sekme ve pencereleri yeniden yükleyin. Arayüzü sunucu sunuyorsa, bunları güncellemeden sonra yeniden yükleyin.

Ana bilgisayara özel işlemler için loopback bağlantısı kullanın: SideCar içeriği (`/sidecars/`) ve WebSocket'ler, Uzaktan Kontrol yönetimi (`/api/remote-control/`), eklenti köprüsü (`/api/opencode-plugin/`), uzak proxy'ler (`/api/remote-proxy/`), parola değişikliği ve belirteçle ilk kurulum. Ana bilgisayardaki **SideCars'ı HTTPS üzerinden aç** ayarı, içeriklerini ve WebSocket'lerini [doğrudan HTTPS ile eşleştirilmiş tarayıcılara](remote-control.md#direct-https) açar. Yapılandırılmış proxy kaynakları da buna dahildir.

`/api/sidecars` kayıt API'leri yerel istemciler ve eşleştirilmiş cihazlar tarafından kullanılabilir. Web önizlemeleri (`/previews/`) için geçerli bir yetenek belirteci ve ana bilgisayarda **Web önizlemeleri** ayarının açık olması gerekir. Sunucu yönetimi için bkz. [Uzak sunucuyu kaydedin](#saved-servers).

## Güvenilir TLS'yi yapılandırın {#tls}

### Kendi sertifikanızı sağlayın {#custom-certificates}

1. Subject Alternative Names (SANs) alanı istemcilerin gerçekten kullandığı ana bilgisayar adını veya IP adresini kapsayan sertifika edinin.
2. Hem `--tls-key <path>` hem de `--tls-cert <path>`'yi PEM dosyaları olarak sağlayın. Dağıtımınızın bir CA zincirine/paketine ihtiyacı varsa `--tls-ca <path>`'yi ekleyin.
3. CodeNomad'i yeniden başlatın ve istemci aygıtından sertifikayı ve yazdırılan HTTPS adresini doğrulayın.

Özel sertifika dosyaları başlangıçta okunur ve CodeNomad bunları asla yeniden yazmaz. Yenileme ve yenilenen dosyaları yüklemek için yeniden başlatma sizin sorumluluğunuzdadır. `--tlsSANs` oluşturulan sertifikaları yapılandırır; sağlanan sertifikaya ad ekleyemez. Özel anahtarları koruyun ve yalnızca ana bilgisayar kimliğini doğruladığınız sertifikalara güvenin.

### Oluşturulan yerel CA'yı kullanın {#generated-certificates}

HTTPS etkinken ve anahtar/sertifika çifti sağlanmadığında, CodeNomad, yapılandırma tabanı altında yerel bir CA ve sunucu sertifikası oluşturur:

| Dosya | Amaç |
| --- | --- |
| `tls/ca-cert.pem` | Yönettiğiniz istemcilere güvenli bir şekilde dağıtmak için genel CA sertifikası. |
| `tls/ca-key.pem` | CA özel anahtarı; asla dağıtmayın. |
| `tls/server-cert.pem` | Sunucu sertifikası. |
| `tls/server-key.pem` | Sunucu özel anahtarı; asla dağıtmayın. |

1. İstemcilerin kullandığı DNS adlarını veya IP adreslerini CodeNomad’in başlatıldığı ortamdaki `CLI_TLS_SANS` değişkenine virgülle ayırarak ekleyin veya bağımsız sunucuya `--tlsSANs "host.example.test,192.0.2.10"` geçirin. Tüm arayüzleri dinlemek, duyurulan LAN adreslerini sertifikaya eklemez.
2. Sertifikayı oluşturmak/yeniden kontrol etmek için arka ucu yeniden başlatın.
3. Ana makineyi/CA'yı güvenilir bir kanal aracılığıyla doğrulayın ve ardından **yalnızca CA sertifikasını** amaçlanan her istemci/tarayıcı güven deposuna aktarın. Alternatif olarak genel olarak güvenilen bir sertifika kullanın.

Oluşturulan sunucu sertifikası 30 gün geçerlidir. Başlangıçta, bitimine üç gün veya daha az kaldığında, gerekli SANs eksikse, sertifika kontrolleri başarısızsa veya özel anahtar dosyası yoksa yenilenir. Oluşturulan CA 365 gün geçerlidir; süresi dolunca, sertifika kontrolleri başarısızsa veya özel anahtarı yoksa değiştirilir; değiştirilmesi sunucu sertifikasını da yeniden üretir. İstemciler yeni CA'ya güvenmelidir. Süreç içinde sürekli yenileme yoktur: uzun süre çalışan kurulumlarda süre dolmadan bilinçli yeniden başlatma planlayın.

Bir istemci bir sertifika uyarısı bildirirse, durdurun ve ana bilgisayar adını, SANs'yi, güven deposunu ve son kullanma tarihini kontrol edin. Doğrulamayı devre dışı bırakmayın veya uyarılara tıklamayı dağıtım prosedürünüz haline getirmeyin. Güvenilir HTTPS, [PWA kurulumu ve mikrofon erişimi](mobile.md) gibi uzak tarayıcı özellikleri için de gereklidir.

## Uzak sunucuyu kaydedin {#saved-servers}

Eşleştirilmiş ve yerel istemciler aynı kayıtlı sunucuları kullanabilir ve yönetebilir. Ağ üzerinden doğrudan bağlanmak için hedef sunucunun HTTPS eşleştirme bağlantısını kullanın. Hedefin geri döngü HTTP dinleyicisine ulaşmak için kayıtlı bir SSH sunucusu kullanın.

Rune **Bu, bu sunucuya ait bir eşleştirme bağlantısı değil.** uyarısını gösterirse seçtiğiniz sunucunun eşleştirme bağlantısının tamamını kopyalayın.

**Ayarlar → Sunucular** bölümünde **Sunucu adresi veya bağlantısı** alanına adres ya da eşleştirme bağlantısı yapıştırın veya yazıp Enter tuşuna basın. Bu işlem proje açmadan sunucuyu kaydeder. **Sunucuyu düzenle**, **URL** veya isteğe bağlı **Ad** alanını değiştirir; aynı URL ve TLS ilkesiyle ad değiştirme çevrimdışı çalışır. Onaydan sonra **Kaldır**, bu pencerede o sunucunun sekmelerini kapatır ve son kullanılan kısayollarını kaldırır. Geçici projeler için **Sakla** veya **At** seçeneğini kullanın; **At**, dosyalarını ve sohbetlerini siler. Diğer projeler ve sohbetler sunucuda kalır.

CodeNomad ana bilgisayarında OpenSSH gerekir; hedefte CodeNomad zaten çalışıyor olmalıdır. **Ayarlar** → **Sunucular** bölümünde **SSH sunucusu ekle** seçeneğini kullanın. **URL** alanına hedefte gösterilen **Local Connection URL** adresini (`http://127.0.0.1:<port>`) yazın. SSH ana bilgisayarını veya takma adını **SSH sunucusu (isteğe bağlı)** alanına girin ve **Kaydet** seçeneğini kullanın. OpenSSH, anahtar doğrulaması ve `known_hosts` içinde doğrulanmış bir ana makine anahtarı gerektirir.

Kayıtlı sunucuyu **Gözat** üzerinden açın ve istendiğinde sunucunun CodeNomad kullanıcı adı ve parolasını girin. SSH yönlendirmesi, hedefte parolayla oturum açmaya izin veren geri döngü HTTP dinleyicisine ulaşır.

Sunucu düzenleyicisinde **TLS doğrulamasını atla** onay kutusu vardır. **Sunucu adresi veya bağlantısı** alanı bu seçeneği yalnızca o adres için bir sertifika hatasından sonra sunar; adres değişince seçim silinir. Eşleştirme her zaman TLS doğrular.

## Uzak projeyi sekmede açma {#remote-project-tabs}

Boş bir sekmede **Gözat** seçeneğini ve ardından sunucuyu seçin. Yeni bir uzak sunucuyu eşleştirmek için bağlantısını **Sunucu adresi veya bağlantısı** alanına yapıştırın. Klasörde gezinmek için klasöre tıklayın; açmak için yol alanında Enter tuşuna basın veya **Aç** düğmesine basın. Geri düğmesi sunucu listesine döner.

Yerel ve uzak projeler aynı pencerede açılır. Gezinirken **Son sekmeler** seçili sunucunun kısayollarını gösterir. Karma listede burada açtığınız projelerin sunucu simgesi ve adı görünür. [Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs).

**Ayarlar → Sunucular** bölümünde **Aç**, sunucuyu **Gözat** içinde seçer ve varsa açık bir boş sekmeyi kullanır.

### `--connect-server` {#connect-server}

`--connect-server <name-or-url>`, `multiBackend` değerinden bağımsız olarak ayrı bir uzak pencere açar. Kayıtlı bir ad, kayıtlı kimlik veya HTTP(S) URL’si kullanın. Yeni URL’ler ana bilgisayar adıyla kaydedilir. Başlatma URL’si kullanıcı adı, parola veya eşleştirme kodu içeremez. Sözdizimi ve yalnızca uzak pencereyle başlatma için [masaüstü başlatma tablosuna](desktop.md#desktop-cli) bakın.
