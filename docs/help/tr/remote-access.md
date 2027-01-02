# Doğrudan uzaktan erişim

CodeNomad'ı, aktarıcı (relay) olmadan kendi ağınız veya VPN'iniz üzerinden başka bir cihazdan açın. Port açmadan her yerden ulaşmak için bunun yerine [Uzaktan Kontrol](remote-control.md) kullanın.

Doğrudan bağlanan cihaz HTTPS kullanır ve eşleştirilmiş olmalıdır. Sunucuyu dışarı açmadan önce [Güvenlik](security.md) sayfasını okuyun.

## Doğrudan erişimi etkinleştirin {#enable-direct-access}

1. CodeNomad'ı çalıştıran bilgisayarda **Ayarlar → Uzak Erişim** bölümünü açın ve **Doğrudan erişim (yerel ağ, gelişmiş)** kısmını genişletin.
2. **Dinleme modu** altında **Diğer IP'lerden bağlantılara izin ver** seçeneğini açın ve **Onayla** seçeneğini seçin.
3. Hemen altındaki **Sunucuyu yeniden başlat** seçeneğini seçin.
4. **Erişilebilir adresler** listesinden biriyle [cihazınızı eşleştirin](remote-control.md#direct-https).

Eşleştirilmiş bir tarayıcı aynı HTTPS adresini açarak yeniden bağlanır. **QR göster** o adresi, eşleştirme kodu olmadan gösterir.

### Ayrıntılar ve sınırlar {#direct-access-details}

- Durdurmak için anahtarı kapatın ve **Sunucuyu yeniden başlat** seçeneğini seçin: o zamana kadar sunucu dinlemeye devam eder. Ters proxy kullanıyorsanız yönlendirmesini de kaldırın.
- HTTPS portunu değiştirmek için **Port** alanına girin (1024–65535, 9898 için boş bırakın), önce **Kaydet**, sonra **Sunucuyu yeniden başlat** seçeneğini seçin. Doğrudan HTTPS ile eşleştirilmiş cihazlar yeniden eşleştirilmelidir.
- Port açılışta meşgulse CodeNomad boş bir port kullanır ve **Erişilebilir adresler** listesinde gösterir.
- CodeNomad güvenlik duvarınızı, port yönlendirmeyi, DNS'i veya VPN'i ayarlamaz. Porta yalnızca istediğiniz cihazların ulaşmasına izin verin.

## Bir erişim yolu seçin {#access-paths}

| Yapmak istediğiniz | Yapmanız gereken |
| --- | --- |
| Aynı bilgisayardaki bir tarayıcıyı kullanmak | Bir şey değiştirmeyin: yerel adresi açın. |
| Ağınız veya VPN'iniz üzerinden bağlanmak | [Doğrudan erişimi etkinleştirin](#enable-direct-access). |
| CodeNomad'ı kendi alan adınızın arkasına koymak | Bir [ters proxy](#upgrading) kurun. |
| Port açmadan her yerden bağlanmak | [Uzaktan Kontrol](remote-control.md) kullanın. |
| SSH ile eriştiğiniz bir sunucuya ulaşmak | [SSH sunucusu olarak kaydedin](#saved-servers). |

### Yerel ağda ekransız sunucu {#headless-local-network}

1. [Sunucuyu ağınızda başlatın](server.md#local-network).
2. Sunucuda bir terminalde, aynı kullanıcıyla ve sunucunun kullandığı aynı `--config` veya `CLI_CONFIG` ile `codenomad-rs pair` komutunu çalıştırın. Sunucu terminalde başlatıldıysa bu komutu sizin için yazdırır.
3. Diğer cihazda bağlantıyı açın veya QR kodu tarayın.

Birkaç adres varsa `pair` birini seçer ve diğerlerini listeler. Birini `--address` ile seçin, örneğin `codenomad-rs pair --address https://192.0.2.10:9898`. Bu, [Uzaktan Kontrol](remote-control.md) çalışırken de doğrudan bağlantı verir.

### Dinleme adresleri {#binding-matrix}

- `--host`, HTTPS'in nerede dinleyeceğini belirler. Varsayılanı `127.0.0.1` (yalnızca bu bilgisayar); `localhost` aynı anlama gelir.
- Düz HTTP, masaüstü uygulamasında da yalnızca `127.0.0.1` üzerinde dinler.
- `--host`; bu bilgisayarı, özel bir IPv4 adresini veya benzersiz yerel bir IPv6 adresini kabul eder. Herkese açık bir adres belirtemezsiniz, ancak `0.0.0.0` ve `::` makinedeki herkese açık adreslerde de dinler: bu durumda özel bir adres belirtin veya güvenlik duvarı kullanın.
- `0.0.0.0` her IPv4 arayüzünde dinler. `::` her IPv6 arayüzünde ve sistem izin veriyorsa IPv4'te dinler. IPv6 bölge tanımlayıcıları kabul edilmez.

Portlar için [Adresler ve portlar](server.md#addresses) bölümüne bakın.

## Yönetici ilkesi {#administrator-policy}

Dinleme adresini sabitlemek için tüm makinede `CODENOMAD_LOCKED_HOST` ayarlayın ve CodeNomad'ı yeniden başlatın (masaüstünde **Ayarlar → Bilgi → Sorun giderme → Sunucuyu durdur** seçeneğini seçin, çıkın, sonra yeniden açın). Bu, `--host`, `CLI_HOST` ve **Diğer IP'lerden bağlantılara izin ver** ayarlarını geçersiz kılar. Bir intranet adresi veya yalnızca bu bilgisayara izin vermek için `127.0.0.1` kullanın.

Uzaktan Kontrol'ü ve eşleştirmeyi yasaklamak için [Uzaktan Kontrol ilkesi](remote-control.md#administrator-policy) bölümüne bakın.

## Kabul edilen HTTPS adresleri {#upgrading}

Kendi alan adınızı veya bir ters proxy'yi kullanmak için cihazların açacağı adresleri `CODENOMAD_ALLOWED_ORIGINS` içinde listeleyin:

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

1. Önce sunucuda [bir parola belirleyin](security.md#bootstrap).
2. Proxy'ye, cihazlarınızın o ad için güvendiği bir sertifika verin.
3. Proxy'yi sunucunun HTTP değil HTTPS adresine, `Host` ve `Origin` başlıklarını koruyarak yönlendirin. Proxy sunucunun sertifikasına güvenmelidir.
4. O adresle [doğrudan HTTPS üzerinden eşleştirin](remote-control.md#direct-https): **HTTPS adresi** alanında seçin veya `codenomad-rs pair --address https://code.example.test` komutunu çalıştırın.

Sunucuyu güncelledikten sonra açık sekmeleri ve pencereleri yeniden yükleyin. Web arayüzünü ayrı barındırıyorsanız sunucudan önce onu güncelleyip yeniden yükleyin.

### Ayrıntılar ve sınırlar {#origin-details}

- Birkaç adresi virgülle ayırın. Yol, kimlik bilgisi veya joker olmadan şemayı, ana bilgisayar adını ve varsayılan olmayan portu yazın. Geçersiz bir girdi sunucunun başlamasını engeller.
- Doğrudan erişim için yalnızca HTTPS adresleri çalışır.
- Üretilen sertifika kullanıyorsanız, gerekirse proxy'nin kullandığı adı veya IP'yi `CLI_TLS_SANS` değerine ekleyin.
- nginx gibi ALPN protokolü göndermeyen bir proxy, CodeNomad uygulamalarıyla aynı sertifikayı alır: süresi dolan ilk sertifika. Sunucuyu doğrulaması için [kendi sertifikanızı sağlayın](#custom-certificates).

## Güvenilir TLS yapılandırın {#tls}

Doğrudan bir IP adresinde CodeNomad uygulamaları, üretilen sertifikayı eşleştirme bağlantısıyla kontrol eder; bu yüzden kurulacak bir şey yoktur. Tarayıcıların ve kendi alan adlarınızın, cihazın güvendiği bir sertifikaya ihtiyacı vardır: bir tane sağlayın veya CodeNomad'ın sertifika yetkilisini kurun. Sertifika denetimlerini kapatmayın.

Uyarı sürüyorsa adı veya IP adresini, sertifikanın süresini ve cihazın güvenilen sertifikalarını kontrol edin.

### Kendi sertifikanızı sağlayın {#custom-certificates}

1. Tarayıcının açtığı tam adı veya IP adresini kapsayan bir sertifika kullanın.
2. Sunucuyu `--tls-key <path>` ve `--tls-cert <path>` (PEM dosyaları) ile, zincir gerekiyorsa `--tls-ca <path>` ile başlatın.
3. Yeniden başlatın, sonra eşleşen **HTTPS adresi** ile eşleştirin.

Bu dosyaları kendiniz yeniler ve yüklemek için yeniden başlatırsınız; CodeNomad onları asla yeniden yazmaz. `--tlsSANs` sertifikanıza ad ekleyemez. Özel anahtarı gizli tutun.

### Üretilen yerel CA'yı kullanın {#generated-certificates}

Kendi sertifikanız yoksa CodeNomad, [yapılandırmasının](server.md#storage) `tls/` klasöründe bir tane oluşturur.

1. Cihazların kullanacağı adları veya IP adreslerini ekleyin: `CLI_TLS_SANS` veya `--tlsSANs "host.example.test,192.0.2.10"`. `0.0.0.0` ile ağ IP'nizi de ekleyin.
2. CodeNomad'ı yeniden başlatın.
3. `tls/ca-cert.pem` dosyasını güvendiğiniz bir kanaldan her cihaza kopyalayın ve güvenilen sertifikalara ekleyin.

`tls/ca-key.pem` veya `tls/server-key.pem` dosyalarını asla paylaşmayın.

Sunucu sertifikası 820 gün geçerlidir ve üç gün veya daha az kaldığında bir açılışta aynı anahtarla yenilenir. Doğrudan HTTPS ile eşleştirilmiş CodeNomad uygulamaları eşleşmiş kalır; yetkiliye güvenen tarayıcıların bir şey yapması gerekmez. Yetkili on yıl geçerlidir. Süresi dolmadan önce CodeNomad aynı anahtarla yenisini verir: tarayıcıdakinin süresi dolmadan yeni `tls/ca-cert.pem` dosyasını her tarayıcıya kopyalayın.

Bir anahtar sızmış olabilirse `tls/server-key.pem` ve `tls/ca-key.pem` dosyalarını silip yeniden başlatın. Ardından [uygulamaları yeniden eşleştirin](remote-control.md#re-pair) ve her tarayıcıda eski yetkiliyi değiştirin.

## Uzak bir sunucuyu kaydedin {#saved-servers}

Diğer CodeNomad sunucularını elinizin altında tutun ve projelerini açın. **Ayarlar → Sunucular** bölümünde **Sunucu adresi veya bağlantısı** alanına bir adres veya eşleştirme bağlantısı yapıştırın. Eşleştirilmiş cihazlar bu listeyi bilgisayarla paylaşır.

Kayıtlı bir sunucunun uzak erişimini veya sohbet uygulamalarını yönetmek için **Ayarlar → Uzak Erişim** ya da **Ayarlar → Sohbet** bölümündeki **Sunucu** alanından onu seçin.

**Sunucuyu düzenle**, **URL** veya **Ad** alanını değiştirir. **Kaldır**, onayınızdan sonra bu penceredeki sekmelerini kapatır; geçici projelerde **At** dosyalarını ve konuşmalarını siler, **Sakla** ise bırakır.

SSH ile erişilen bir sunucu için:

1. CodeNomad'ı orada başlatın ve bu bilgisayarda OpenSSH, anahtarla kimlik doğrulama ve sunucunun `known_hosts` içindeki anahtarının olduğunu kontrol edin.
2. **SSH sunucusu ekle** seçeneğini seçin. **URL** alanına sunucunun yerel adresini (`http://127.0.0.1:<port>`), **SSH sunucusu (isteğe bağlı)** alanına ana bilgisayarı veya takma adı girin. **Kaydet** seçeneğini seçin.
3. **Gözat** altında açın ve CodeNomad kullanıcı adı ve parolasıyla oturum açın.

### Ayrıntılar ve sınırlar {#saved-servers-details}

- **Bu, bu sunucuya ait bir eşleştirme bağlantısı değil.**, bağlantının başka bir adrese ait olduğu anlamına gelir: seçtiğiniz sunucunun bağlantısının tamamını kopyalayın.
- **TLS doğrulamasını atla**, doğru sunucuya ulaştığınızı doğrulayan denetimi kaldırır: kullanmaktan kaçının. Eşleştirme sertifikayı her zaman kontrol eder.

## Uzak bir projeyi sekmede açın {#remote-project-tabs}

1. Boş bir sekmede **Gözat** bölümünü açıp kayıtlı bir sunucu seçin ya da **Sunucu adresi veya bağlantısı** alanına yeni bir eşleştirme bağlantısı yapıştırın.
2. İstenirse **Son sekmeler** altında oturum açın.
3. Oradaki son bir projeyi açın. Başka bir klasör için sunucunun **Klasör seç** düğmesini seçin, klasöre gidin ve **Aç** seçeneğini seçin.

Sekme çubuğunda uzak projeyi bir sunucu simgesi işaretler.

### Ayrıntılar ve sınırlar {#remote-tabs-details}

- Uzak bir tarayıcıda **Gözat** altındaki **Ana bilgisayar**, CodeNomad'ı çalıştıran bilgisayarda doğrudan açılan sekmeleri her tarayıcıdan veya eşleştirilmiş cihazdan ayrı olarak gösterir.
- Eşleştirilmiş bir cihazda veya uzak tarayıcıda **Gözat**, kullanılan cihazı ilk sırada (boş olsa bile varsayılan olarak seçili), ardından ana bilgisayarı ve en son etkinliğe göre sıralanan diğer cihazları listeler. **Son sekmeler** seçili cihazın son ve açık sekmelerini gösterir; birini buradan açmak onu o cihazda da açık bırakır.
- Bilgisayarlarda yerel klasörler sisteminizin klasör seçicisini kullanır.
- Yeniden başlatmadan sonra sekmeleri geri almak için [Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs) bölümüne bakın.

### Kayıtlı bir sunucuya bağlanın {#connect-server}

Eşleştirmenin süresi dolduysa aynı adres için yeni bir bağlantı oluşturun ve **Son sekmeler** altındaki sunucu formuna yapıştırın.
