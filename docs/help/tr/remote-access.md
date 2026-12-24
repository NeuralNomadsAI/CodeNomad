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
2. **Dinleme modu** altında **Diğer IP'lerden bağlantılara izin ver** öğesini açın, **Onayla**'yı seçin, ardından **Dosya → Tamamen çık** seçeneğini seçip CodeNomad'i yeniden açın.
3. **Erişilebilir adresler** bölümündeki bir LAN veya Tailscale adresini kullanın ya da [DNS takma adı yapılandırın](#upgrading). Doğrudan adreste oluşturulmuş bir sertifikayı CodeNomad, eşleştirme bağlantısı veya QR koduyla doğrular. Tarayıcılar ve yapılandırılmış takma adlar [güvenilen TLS](#tls) kullanır.
4. **Uzaktan Kontrol** → **Doğrudan HTTPS eşleştirme** altında **HTTPS adresi** alanında bu adresi ve ardından **HTTPS eşleştirme bağlantısı oluştur** düğmesini seçin. **Başka bir cihaz bağla** altında eşleştirme QR kodunu tarayın veya tek kullanımlık bağlantıyı diğer cihazda açın. Tünel kapalı kalabilir.
5. Aynı eşleştirilmiş tarayıcıdan yeniden bağlanmak için HTTPS adresini açın. **Erişilebilir adresler** altında **QR göster** taranabilir adresi gösterir; eşleştirme kodu içermez.

Sunucu `localhost` dışını dinlediğinde bölüm kendiliğinden açılır. Ağ arabirimlerinde dinlemeyi durdurmak için ayarı kapatın, **Dosya → Tamamen çık** seçeneğini seçip CodeNomad'i yeniden açın veya sunucuyu geri döngüde dinleyecek şekilde başlatın. O zamana kadar sunucu dinlemeyi sürdürür. Ters proxy de kullanıyorsanız, proxy üzerinden erişimi durdurmak için yönlendirme kuralını kaldırın.

Başka bir HTTPS bağlantı noktası kullanmak için **Dinleme modu** altındaki **Bağlantı noktası** alanına girin (1024 ile 65535 arası; 9898 için boş bırakın), **Kaydet** seçeneğini, ardından **Dosya → Tamamen çık** seçeneğini seçin ve CodeNomad'ı yeniden açın. Bağlantı noktası başlangıçta kullanımdaysa CodeNomad boş bir bağlantı noktası kullanır ve bunu **Erişilebilir adresler** bölümünde gösterir. Bağlantı noktası değiştikten sonra doğrudan HTTPS ile eşleştirilmiş cihazların yeniden eşleştirilmesi gerekir.

### Yerel ağda başsız sunucu {#headless-local-network}

1. Sunucuyu erişilebilir bir arayüzde başlatın. `--remote-control` olmadan bağımsız `serve` başlatmak için hâlâ bir parola (`CODENOMAD_SERVER_PASSWORD`, `--password` veya kayıtlı `auth.json`), `--generate-token` veya `--dangerously-skip-auth` gerekir (bkz. [Kimlik doğrulama](security.md#authentication)). Oluşturulan sertifikayla istemcilerin kullanacağı IP adresini veya ana makine adını `--tlsSANs` ile geçirin:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

2. Uygun bir doğrudan HTTPS adresiyle terminalde başlatıldığında açılışta çalıştırılacak `codenomad-rs pair` komutu yazdırılır (başlangıçta hiçbir eşleştirme kimlik bilgisi yazdırılmaz). Sunucunun çalıştığı ana makinenin terminalinde, sunucu kullanıcısı olarak ve aynı yapılandırmayla (`--config <path>` veya `CLI_CONFIG` ayarlıysa) `codenomad-rs pair` çalıştırın.
3. Sunucunun birden fazla doğrudan HTTPS adresi varsa `pair` önerilen adresi kullanır ve diğerlerini listeler. Belirli bir adres seçmek veya bir [Uzaktan Kontrol](remote-control.md) tüneli çalışırken doğrudan bağlantı oluşturmak için `--address <address>` (örneğin `codenomad-rs pair --address 192.0.2.10` veya `codenomad-rs pair --address https://192.0.2.10:9898`) verin.
4. Tek kullanımlık bağlantıyı hedef cihazda açın veya QR kodunu tarayın. CodeNomad uygulamaları oluşturulan sertifikayı bağlantı üzerinden doğrular. Tarayıcılar sertifikaya güvenilinceye kadar sertifika uyarısı gösterir; bkz. [Güvenilir TLS yapılandırın](#tls).

### Dinleyici bağlama matrisi {#binding-matrix}

`--host` varsayılan olarak `127.0.0.1`'ye ayarlanır; `localhost` bu adrese normalleşir. Etkin dinleyiciler için aşağıdaki kurallar geçerlidir:

| Başlatma/mod | HTTP şuraya bağlanır: | HTTPS bağlanır |
| --- | --- | --- |
| Bağımsız, yalnızca HTTPS (varsayılan) | Yalnızca özel geri döngü dinleyicisi | `--host` |
| Bağımsız, yalnızca HTTP | Yalnızca `127.0.0.1` | Etkin değil |
| Bağımsız, her iki dinleyici | `127.0.0.1`, `--host`'den bağımsız olarak | `--host` |
| Yerel masaüstü arka ucu | HTTP dinleyicisi, ana bilgisayar dahili dinleyicisi de dahil olmak üzere `127.0.0.1`'de kalır | HTTPS etkinleştirildiğinde `--host` |

Açıkça belirtilen HTTPS dinleme adresi geri döngü, özel IPv4 veya benzersiz yerel IPv6 adresi olmalıdır. Sunucu açıkça belirtilen genel adresleri reddeder. `0.0.0.0` tüm IPv4 arayüzlerinde dinler; `::` tüm IPv6 arayüzlerinde dinler ve IPv4’ü yalnızca çift yığın ayarı başarılı olduğunda kabul eder. Tarayıcıda erişilebilir bir adres kullanın. `--host` IPv6 bölge tanımlayıcılarını desteklemez.

`--remote-control` olmadan bağımsız bir HTTPS başlatması yapılandırılmış bir parola veya önyükleme belirteci gerektirir (bkz. [Kimlik doğrulama](security.md#authentication)); ardından cihazları terminalden `codenomad-rs pair` ile veya yerel arayüzden eşleştirebilirsiniz. Oluşturulan bir sertifika için `192.0.2.10` yerine istemcinin kullanacağı duyurulan adresi yazın:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs 192.0.2.10
```

Yalnızca geri döngü üzerinden HTTP için:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

9898 veya 9899 portunu varsaymayın: belirtilmeyen portlar doluyken başka port kullanılabilir. Açıkça verilen sıfır olmayan `--https-port` veya HTTP etkinken `--http-port` portu sabitler ve bağlanamazsa başarısız olur; `0` işletim sisteminden port atamasını ister. Yazdırılan **Local Connection URL** ve **Remote Connection URL** ile yenilenen **Erişilebilir adresler** o çalıştırma için yetkili bilgidir. Tam [sunucu CLI başvurusuna](server.md) bakın.

## Yönetici ilkesi {#administrator-policy}

Yönetici `CODENOMAD_LOCKED_HOST` değişkenini cihaz genelinde ayarlayıp CodeNomad’ı yeniden başlatarak dinleme adresini sabitleyebilir. `--host`, `CLI_HOST` ve **Diğer IP'lerden bağlantılara izin ver** seçeneğinden önceliklidir. Doğrudan HTTPS için intranet adresi, yerel erişim için `127.0.0.1` kullanın. `CODENOMAD_REMOTE_CONTROL=disabled` tüneli kapatır; doğrudan HTTPS dahil yeni eşleştirmeleri ve mevcut cihaz kimlik bilgilerini engeller. Bkz. [yönetici ilkesi](remote-control.md#administrator-policy). Masaüstünde **Dosya → Tamamen çık** ile yeniden başlatın: pencereleri kapatmak sunucuyu çalışır durumda bırakır.

## Kabul edilen HTTPS adresleri {#upgrading}

DNS takma adı veya ters vekil için `CODENOMAD_ALLOWED_ORIGINS` değişkenine virgülle ayrılmış tam kaynaklar yazın; örneğin `https://code.example.test,https://vpn.example.test:8443`. Şemayı, ana makineyi ve varsa varsayılan dışı bağlantı noktasını belirtin; yol, kimlik bilgisi ve joker karakter kullanmayın. Sunucu kenarlardaki boşlukları temizler, boş girdileri atlar ve geçersiz bir girdi varsa başlamaz. Yalnızca HTTPS girdileri doğrudan dinleyicinin kabul ettiği kaynakları genişletir; geri döngü ve belirtilmemiş adresler dışındakiler eşleştirme adresi de olabilir. Yeniden başlattıktan sonra cihazın kullanacağı kaynağı **HTTPS adresi** alanında seçin veya [doğrudan HTTPS ile eşleştirmek](remote-control.md#direct-https) için `codenomad-rs pair --address <origin>` çalıştırın.

Aynı ana bilgisayarda çalışan bir proxy için bu örneği uygulamadan önce sunucuda parola ayarlandığından emin olun. Yeni bir profil kullanıyorsanız önce [ana bilgisayardaki ilk kurulum](security.md#bootstrap) adımlarını tamamlayın.

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

Proxy’de `code.example.test` için istemcilerin güvendiği bir sertifika kullanın. Proxy’yi sunucunun yazdırdığı HTTPS adresine bağlanacak ve özgün `Host` başlığı ile varsa `Origin` başlığını değiştirmeden iletecek şekilde ayarlayın. Proxy, sunucunun sertifikasına güvenmeli ve sunucunun adını veya IP adresini doğrulamalıdır. Oluşturulan sertifikaya sunucunun adını veya IP adresini eklemek gerekirse `CLI_TLS_SANS` kullanın.

Arayüz ayrı barındırılıyorsa, sunucuyu güncellemeden önce arayüzü dağıtın ve açık sekme ve pencereleri yeniden yükleyin. Arayüzü sunucu sunuyorsa, bunları güncellemeden sonra yeniden yükleyin.

Uzaktan Kontrol yönetimi (`/api/remote-control/`), eklenti köprüsü (`/api/opencode-plugin/`), uzak pencere vekilleri (`/api/remote-proxy/`), parola değişiklikleri ve belirteçle ilk kurulum için ana makinenin geri döngü adresini kullanın. SideCar sayfaları (`/sidecars/`) ve WebSocket bağlantıları da varsayılan olarak geri döngüyü kullanır. Bunlara yapılandırılmış takma adlar dahil [doğrudan HTTPS ile eşleştirilmiş tarayıcılarda](remote-control.md#direct-https) izin vermek için ana makinede **Ayarlar → SideCars** bölümünde **SideCars'ı HTTPS üzerinden aç** seçeneğini açın. Tünel her ikisini de engeller.

`/api/sidecars` kayıt API'leri yerel istemciler ve eşleştirilmiş cihazlar tarafından kullanılabilir. Web önizlemeleri (`/previews/`) için geçerli bir yetenek belirteci ve ana bilgisayarda **Web önizlemeleri** ayarının açık olması gerekir. Sunucu yönetimi için bkz. [Uzak sunucuyu kaydedin](#saved-servers).

## Güvenilir TLS'yi yapılandırın {#tls}

### Kendi sertifikanızı sağlayın {#custom-certificates}

1. Alternatif konu adları (SAN), tarayıcının açtığı adresi kapsayan bir sertifika kullanın: duyurulan IP veya [yapılandırılmış bir HTTPS takma adının](#upgrading) ana makine adı. Özel yerel ağ IP’si için [oluşturulan yerel CA’yı](#generated-certificates) ya da tarayıcının güvendiği başka bir CA’yı kullanın.
2. `--tls-key <path>` ve `--tls-cert <path>` seçeneklerinin ikisini de PEM dosyası olarak verin. Sertifika zinciri gerekirse `--tls-ca <path>` ekleyin. Ters vekil tarayıcının TLS bağlantısını sonlandırıyorsa tarayıcının gördüğü sertifikayı vekile yükleyin ve vekilin HTTPS bağlantısı için sunucu sertifikasını ayrıca yapılandırın.
3. CodeNomad’ı yeniden başlatın, eşleştirme için ilgili **HTTPS adresi** değerini seçin ve bağlantıyı bu adresin sertifikasına güvenen bir tarayıcıda açın. Masaüstünde **Dosya → Tamamen çık** ile yeniden başlatın: pencereleri kapatmak sunucuyu çalışır durumda bırakır.

Özel sertifika dosyaları başlangıçta okunur ve CodeNomad bunları asla yeniden yazmaz. Yenileme ve yenilenen dosyaları yüklemek için yeniden başlatma sizin sorumluluğunuzdadır. `--tlsSANs` oluşturulan sertifikaları yapılandırır; sağlanan sertifikaya ad ekleyemez. Özel anahtarları koruyun ve yalnızca ana bilgisayar kimliğini doğruladığınız sertifikalara güvenin.

### Oluşturulan yerel CA'yı kullanın {#generated-certificates}

HTTPS etkinken ve anahtar/sertifika çifti sağlanmadığında, CodeNomad, yapılandırma tabanı altında yerel bir CA ve sunucu sertifikası oluşturur:

| Dosya | Amaç |
| --- | --- |
| `tls/ca-cert.pem` | Yönettiğiniz istemcilere güvenli bir şekilde dağıtmak için genel CA sertifikası. |
| `tls/ca-key.pem` | CA özel anahtarı; asla dağıtmayın. |
| `tls/server-cert.pem` | Sunucu sertifikası. |
| `tls/server-key.pem` | Sunucu özel anahtarı; asla dağıtmayın. |

1. CodeNomad’ı başlatmadan önce sunucuya TLS üzerinden erişmek için kullanılan DNS adlarını veya IP adreslerini virgülle ayırarak `CLI_TLS_SANS` değişkenine ekleyin ya da bağımsız sunucuya `--tlsSANs "host.example.test,192.0.2.10"` verin. Joker dinleyiciyle istemciler duyurulan yerel ağ IP’sini kullanacaksa bu IP’yi açıkça ekleyin.
2. Sertifikayı oluşturmak/yeniden kontrol etmek için arka ucu yeniden başlatın.
3. Ana makineyi/CA'yı güvenilir bir kanal aracılığıyla doğrulayın ve ardından **yalnızca CA sertifikasını** amaçlanan her istemci/tarayıcı güven deposuna aktarın. Alternatif olarak genel olarak güvenilen bir sertifika kullanın.

Tarayıcıyı eşleştirmek için duyurulan IP’yi veya yapılandırılan HTTPS takma adını kullanın; tarayıcının aldığı sertifikaya güvendiğinden emin olun. Doğrudan LAN veya Tailscale adresinde oluşturulan sertifika için [CodeNomad’ı bağlantı ya da QR koduyla eşleştirin](remote-control.md#direct-https); CodeNomad sertifikayı bağlantıdaki parmak iziyle doğrular. Yapılandırılmış takma adlar ve sağlanan sertifikalar standart TLS güven denetimini kullanır.

Oluşturulan sunucu sertifikası 30 gün geçerlidir. Sona ermesine üç gün kalmışsa, SAN veya anahtar eksikse ya da denetim başarısızsa açılışta yenilenir. CA 365 gün geçerlidir; süresi dolarsa, denetim başarısızsa veya anahtarı yoksa açılışta değiştirilir ve sunucu sertifikası yeniden çıkarılır. Tarayıcıların yeni CA’ya güvenmesi gerekir. Süre dolmadan yeniden başlatmayı planlayın.

Sertifika uyarısında ana makine adını, SAN’ları, güven deposunu ve süreyi denetleyin. Uzak tarayıcı erişimi ve [mikrofon](mobile.md#secure-context) için güvenilir HTTPS kullanın.

## Uzak sunucuyu kaydedin {#saved-servers}

Eşleştirilmiş ve yerel istemciler aynı kayıtlı sunucuları kullanabilir ve yönetebilir. Ağ üzerinden doğrudan bağlanmak için hedef sunucunun HTTPS eşleştirme bağlantısını kullanın. Hedefin geri döngü HTTP dinleyicisine ulaşmak için kayıtlı bir SSH sunucusu kullanın.

CodeNomad **Bu, bu sunucuya ait bir eşleştirme bağlantısı değil.** uyarısını gösterirse seçtiğiniz sunucunun eşleştirme bağlantısının tamamını kopyalayın.

**Ayarlar → Sunucular** bölümünde **Sunucu adresi veya bağlantısı** alanına adres ya da eşleştirme bağlantısı yapıştırın veya yazıp Enter tuşuna basın. Bu işlem proje açmadan sunucuyu kaydeder. **Sunucuyu düzenle**, **URL** veya isteğe bağlı **Ad** alanını değiştirir; aynı URL ve TLS ilkesiyle ad değiştirme çevrimdışı çalışır. Onaydan sonra **Kaldır**, bu pencerede o sunucunun sekmelerini kapatır ve son kullanılan kısayollarını kaldırır. Geçici projeler için **Sakla** veya **At** seçeneğini kullanın; **At**, dosyalarını ve sohbetlerini siler. Diğer projeler ve sohbetler sunucuda kalır.

CodeNomad ana bilgisayarında OpenSSH gerekir; hedefte CodeNomad zaten çalışıyor olmalıdır. **Ayarlar** → **Sunucular** bölümünde **SSH sunucusu ekle** seçeneğini kullanın. **URL** alanına hedefte gösterilen **Local Connection URL** adresini (`http://127.0.0.1:<port>`) yazın. SSH ana bilgisayarını veya takma adını **SSH sunucusu (isteğe bağlı)** alanına girin ve **Kaydet** seçeneğini kullanın. OpenSSH, anahtar doğrulaması ve `known_hosts` içinde doğrulanmış bir ana makine anahtarı gerektirir.

Kayıtlı sunucuyu **Gözat** üzerinden açın ve istendiğinde sunucunun CodeNomad kullanıcı adı ve parolasını girin. SSH yönlendirmesi, hedefte parolayla oturum açmaya izin veren geri döngü HTTP dinleyicisine ulaşır.

Sunucu düzenleyicisinde **TLS doğrulamasını atla** onay kutusu vardır. **Sunucu adresi veya bağlantısı** alanı bu seçeneği yalnızca o adres için bir sertifika hatasından sonra sunar; adres değişince seçim silinir. Eşleştirme her zaman TLS doğrular.

## Uzak projeyi sekmede açma {#remote-project-tabs}

Sekme çubuğunda sunucu simgesi uzak projeyi, uygulama penceresi simgesi ise SideCar’ı gösterir.

Eşleştirilmiş bir telefonda veya tarayıcıda **Son sekmeler** önce oradan açılan sekmeleri gösterir. Ana bilgisayarın veya başka bir cihazın sekmelerini görmek için **Gözat** bölümünde onu seçin. Birden çok cihazı birlikte listelemek için kutularını işaretleyin. Her cihaz kendi seçimini hatırlar.

**Gözat** bölümünde seçili cihazın adı ve simgesi temanın vurgu renginde görünür. Listeleri kaydırırken sunucu adresi ve arama alanları ilgili listenin üstünde sabit kalır. **SideCars** en altta, ayırıcı çizginin altında kalır.

Boş bir sekmede **Gözat**, **Bu bilgisayar** öğesini ve kayıtlı sunucularınızı sürekli görünür tutar. Yeni bir uzak sunucuyu eşleştirmek için bağlantısını **Sunucu adresi veya bağlantısı** alanına yapıştırın. Bir kayıtlı sunucuyu seçtiğinizde **Son sekmeler** o sunucuya geçer; oturum açma veya cihaz onayı gerekiyorsa bu denetimler doğrudan **Son sekmeler** içinde görünür. Bağlandıktan sonra etkin sunucuya yeniden tıklayın, **Klasör seç** düğmesini kullanın veya `Ctrl+O` tuşuna basarak **Klasöre git** penceresini açın, klasöre gidin ve **Aç** düğmesini seçin.

Sunucuya göz atarken eşleştirilmiş telefonlar görünür kalır. Sunucunun adını ve adresini görmek için **Son sekmeler** başlığındaki sunucu simgesini seçin. Yalnızca sunucuyla eşleştirilen telefonlar sunucunun **Son sekmeler** bölümünde görünür.

Uzak klasör seçici, sunucu satırının yanında açılır. Kapatmak için dışarı tıklayın veya `Esc` tuşuna basın. Windows, macOS ve Linux’ta masaüstü uygulaması yerel klasörler için sistemin klasör seçicisini kullanır. O açılamazsa yerine uygulamanın kendi klasör seçicisi açılır.

**Son sekmeler**, klasörleri ve SideCar’ları açıldıkları cihaza göre gruplar. Bu bilgisayardan açılan uzak klasör bu bilgisayarın geçmişinde kalır. Eşleştirilmiş telefonu seçerek son sekmelerini ve son eşitlemede açık olan sekmelerini görün. Burada açılan sekmeler telefonda da açık kalır. [Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs).

Android ve iOS’ta yerel uygulama, tarayıcı veya yüklü web uygulaması kullanıldığında her eşleştirmenin kendi geçmişi vardır.

**Ayarlar → Sunucular** bölümünde **Aç**, sunucuyu **Gözat** içinde seçer ve varsa açık bir boş sekmeyi kullanır.

### Kayıtlı sunucuya yeniden bağlanın {#connect-server}

Eşleştirmenin süresi dolarsa aynı adresin yeni bağlantısını **Son sekmeler** içindeki satır içi bağlantı formuna veya proje satırına yapıştırın.
