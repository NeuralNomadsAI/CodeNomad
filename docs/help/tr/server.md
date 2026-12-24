# Bağımsız sunucu

Projelerinizin ve araçlarınızın bulunduğu yerde `codenomad-rs` çalıştırın, ardından bir WebAssembly tarayıcı çalışma alanından, Android veya iOS uygulamasından ya da masaüstü istemcisinden bağlanın.

Tarayıcı ve mobil erişimi, yürütmeyi ana bilgisayarın dışına taşımaz.

## Ana bilgisayarı hazırlayın {#prerequisites}

1. Sunucu arşivinin tamamını çıkarın veya [sunucuyu kaynaktan derleyin](support.md#build-from-source) ve `public/` (WebAssembly arayüzü) ile `plugins/` (birlikte gelen OpenCode eklentileri) dizinlerini `codenomad-rs` dosyasının yanına koyun. `codenomad-rs` çalıştırmak için ana bilgisayarda Node.js çalışma zamanı gerekmez.
2. Git'i **arka uç sürecinin PATH** değişkenine ekleyin. Yalnızca WSL içindeki Git, Windows arka ucu için yeterli değildir.
3. OpenCode'u yükleyin veya seçin: **2.4.3** gerekli minimum sürümdür (**2.6.7** önerilir). Bkz. [OpenCode kurulumu](opencode.md).
4. Sunucunun başlatılacağı klasörü seçin veya `--workspace-root` bayrağını açıkça iletin.

Git olmadan, konuşmalar yalnızca açıkça açılan fiziksel klasörde kullanılabilir durumda kalır; Git ve çalışma ağacı işlemleri başarısız olur. Git'i yükleyin ve PATH değişikliğinden sonra arka ucu yeniden başlatın. Çalışma alanı kökü, aracının yürütülmesini değil, açmayı/göz atmayı sınırlar: bkz. [Güvenlik](security.md).

## Çalıştırın veya kurun {#run}

Başsız sunucuyu eşleştirilmiş cihazlarla kullanmak için [Uzaktan Kontrol](remote-control.md#headless-server) veya [Yerel ağda başsız sunucu](remote-access.md#headless-local-network) sayfasına bakın.

Çalışma alanı dizininizden, arşivden çıkardığınız yürütülebilir dosyayı tam yoluyla ve tek kullanımlık yerel önyükleme belirteciyle başlatın. Aşağıdaki örnek yolu değiştirin; Windows PowerShell’de `& "C:\path\to\codenomad-rs.exe"` kullanın:

```sh
"/path/to/codenomad-rs" serve --generate-token
```

Varsayılan olarak `codenomad-rs`, WebAssembly arayüz paketini ikili dosyanın yanındaki `public/` dizininden (veya macOS `.app` paketi içinde `Contents/Resources/public` dizininden) sunar. Başka bir arayüz paketi dizinine yönlendirmek için `--ui-dir <path>` iletin.

1. Ana bilgisayardaki bir tarayıcıda `<Local Connection URL>/auth/token#<token>` adresini açın. Yazdırılan **Local Connection URL** adresini kullanın ve `<token>` yerine `CODENOMAD_BOOTSTRAP_TOKEN:` sonrasında yazdırılan değeri koyun. Ardından [kalıcı bir sunucu parolası kaydedin](security.md).
2. Sonraki başlatmalarda `--generate-token` bayrağını atlayın; alternatif olarak her başlatmada `CODENOMAD_SERVER_PASSWORD` sağlayın.
3. Seçenekleri görmek için aynı dosya yoluyla `--help` kullanın.

`codenomad-rs` ön planda çalışır. Terminalin kapatılması veya Ctrl+C gönderilmesi bu arka ucu ve Uzaktan Kontrol bağlantısını durdurur. Gözetimsiz kullanılabilirlik için aynı komutu işletim sistemi işlem/hizmet yöneticiniz altında açık yapılandırma, çalışma dizini, ortam ve yeniden başlatma politikasıyla çalıştırın. Hizmet günlüklerine veya ortak birim dosyasına sır koymayın.

Tarayıcı kapatıldığında bağımsız arka uç çalışmayı sürdürür. Proje sekmesi kapatıldığında bağlantısı hemen kesilir ve CodeNomad sunucudaki çalışma alanı kaydını arka planda silmeye çalışır. **Önceki durumu geri yükle**, istemcide kaydedilen durumdan sekmeleri yeniden açar. Tarayıcı sayfasından ayrılırken CodeNomad bu durumu kaydedebilir ve eski çalışma alanı kayıtlarını silmek için arka planda istek gönderebilir. CodeNomad arka ucu kapansa bile OpenCode oturumları devam eder. CodeNomad yeniden çalışana kadar arka uca bağlı özellikler kullanılamaz; yerel zamanlamanın ayrı yaşam döngüsü için [Görevler](missions.md) sayfasına bakın.

## Adresler ve bağlantı noktaları {#addresses}

Başlangıçta **Local Connection URL** ve **Remote Connection URL** adresleri yazdırılır. Yalnızca HTTP kullanıldığında **Remote Connection URL**, geri döngü dinleyicisinin `localhost` takma adıdır. Yazdırılan şemayı ve bağlantı noktasını kullanın. Geri döngü adreslerine yalnızca ana bilgisayardan erişilebilir; LAN adresleri yönlendirme ve güvenlik duvarı erişimi gerektirir.

HTTPS için **9898** portu tercih edilir. Özel HTTP dinleyicisi varsayılan olarak işletim sisteminin atadığı bir portu kullanır; yalnızca HTTP açıkça etkinleştirilirse **9899** tercih edilir. Port belirtilmemişse ve tercih edilen port doluysa işletim sistemi başka bir port atar. Açıkça belirtilen sıfır dışındaki port değiştirilmez; `0` port atamasını işletim sistemine bırakır. Geçerli port numaraları 0 ile 65535 arasındaki tam sayılardır.

Dinleme, sertifikalar ve başka bir cihazı eşleştirme için [Doğrudan uzaktan erişim](remote-access.md) sayfasına bakın. Gelen bağlantı noktası açmadan erişmek için [Uzaktan Kontrol](remote-control.md) kullanın.

## Genel CLI referansı {#cli-reference}

Masaüstü uygulamasını (`CodeNomad`) mı başlatıyorsunuz? `--new-window`, masaüstü profilleri ve çalıştırılabilir dosya örnekleri için [Masaüstü başlatma argümanlarına](desktop.md#desktop-cli) bakın. Bu tablo bağımsız `codenomad-rs` sunucu ikili dosyasını kapsar.

Bayraklar karşılık gelen ortam değişkenlerini geçersiz kılar. Değer alan bayraklar `--flag <value>` veya `--flag=<value>` kabul eder; anahtarlar değer almaz. HTTPS/HTTP değerleri büyük/küçük harfe duyarsız olarak `1`, `true`, `yes`, `y` ve `on` değerlerini etkin sayar; açıklık için açıkça `true`/`false` kullanın.

**Katı boole ortam değişkenleri** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` ve `CODENOMAD_SKIP_AUTH`), büyük/küçük harf ayrımı yapmadan ve baştaki/sondaki boşlukları yok sayarak `1`, `true`, `yes` veya `on` ile anahtarlarını etkinleştirir. `0`, `false`, `no`, `off`, boş veya yalnızca boşluk içeren değerler ve tanımlanmamış değişkenler anahtarları kapalı bırakır. Diğer tüm değerler, ilgili CLI bayrağı verilse bile sunucunun başlamasını engeller. CLI bayrağı, geçerli bir kapalı değeri geçersiz kılarak anahtarı etkinleştirir; aksi halde aşağıdaki `false` varsayılanları uygulanır.

| Bayrak veya komut | Ortam değişkeni | Varsayılan ve etki |
| --- | --- | --- |
| `-h, --help` | — | Yardımı yazdırın ve çıkın. |
| `-v, --version` | — | Sunucu sürümünü yazdırın ve çıkın. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost`, IPv4 geri döngüsüne normalleşir. Bir IP adresi olmalıdır; IPv6 bölge tanımlayıcıları reddedilir. HTTP her zaman yalnızca `127.0.0.1` adresine bağlanır. |
| `--https <enabled>` | `CLI_HTTPS` | `true`; HTTPS dinleyicisi. HTTPS veya HTTP seçeneklerinden en az biri etkin olmalıdır. |
| `--http <enabled>` | `CLI_HTTP` | `false`, `--http-port` ile `true`; geri döngü HTTP portunu seçebilmek için `true` kullanın. Aksi halde özel dinleyiciye işletim sistemi bir port atar. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` tercih edilir; `0` otomatik. |
| `--http-port <number>` | `CLI_HTTP_PORT` | Geri döngü HTTP portunu belirler ve `--http=false` verilmedikçe HTTP’yi etkinleştirir; `9899` tercih edilir, `0` otomatik atamadır. Geçersiz bir değer, `--http=false` ile bile başlatmayı engeller. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Ayarlanmadı; PEM özel anahtarı, `--tls-cert` gerektirir. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Ayarlanmadı; PEM sertifikası, `--tls-key` gerektirir. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Ayarlanmadı; sağlanan sertifikalar için isteğe bağlı PEM CA zinciri. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Ayarlanmadı; oluşturulan sertifikalar için virgülle ayrılmış ek DNS adları/IP'leri. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | İşlem çalışma dizini; çalışma alanlarını açmak için kök olarak kullanılan yerel mutlak dizin. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; tam dosya sistemi taramasına izin ver. Ajan korumalı alan ayarı değil. |
| `--config <path>` | `CLI_CONFIG` | Çözülmüş etkin varsayılan: `~/.config/codenomad/config.yaml`. Açık yerleştirme için bir dizini veya YAML dosyasını kabul eder. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | Sunucu günlüğünün en düşük seviyesi: `trace`, `debug`, `info` (varsayılan), `warn`, `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Sunucu günlük dosyası; varsayılan olarak yapılandırma dizininde `logs/server.log`. `stdout` dosyaya günlük yazmayı kapatır. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; çalışma zamanı kimlik doğrulama kullanıcı adı. Saklanan bir kimlik doğrulama dosyası, hiçbir çalışma zamanı parolası onu geçersiz kılmadığında saklanan kullanıcı adını korur. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Ayarlanmadı; yalnızca çalışma zamanı parolası, yönetilen kimlik doğrulama dosyasına göre önceliklidir. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; harfler, rakamlar, `_` ve `-` dışındaki karakterler `_` olur. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; tek kullanımlık, 60 saniyelik bir yerel önyükleme belirteci yazdırın. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; parola gerektirmeden Uzaktan Kontrolü başlatır. Standart çıkış bir terminale bağlıysa tek kullanımlık bir eşleştirme bağlantısı ve QR kodu yazdırır. |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Sunucunun çalıştığı ana makinenin terminalinde, sunucu kullanıcısı olarak yeni bir tek kullanımlık eşleştirme bağlantısı ve QR kodu yazdırır. Varsayılan olarak çalışan Uzaktan Kontrol tünelini veya tünel yoksa önerilen doğrudan HTTPS adresini kullanır; `--address` bir doğrudan HTTPS adresi seçer ve tünel çalışırken bile doğrudan eşleştirme bağlantısı üretir. `serve` ile aynı yapılandırmayı kullanın. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Terminalde tek kullanımlık tünel davet bağlantısı ve QR kodu yazdırır. Varsayılan: 7 gün; aralık: 1–30. |
| `pair --invites` | `CLI_CONFIG` | Davetlerin adlarını, oluşturulma ve sona erme tarihlerini, kullanım durumunu ve son kullanım zamanını listeler. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Bir daveti iptal eder. Eşleştirilen cihazın erişimini de iptal etmek için `--with-devices` ekleyin. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; parola doğrulamasını yalnızca geri döngü HTTP bağlantılarında atlar. Doğrudan HTTPS ve OpenTunnel hâlâ eşleştirilmiş bir cihaz gerektirir. Bkz. [Güvenlik](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | İkili dosyanın yanındaki `public/` (veya macOS `.app` paketinde `Contents/Resources/public`); açık bir geçersiz kılma o WebAssembly arayüz paketini sunar. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Ayarlanmadı; arayüzü yerel HTTP dinleyicisi üzerinden proxy'ler. Geliştirme için `--https=false --http=true` kullanın; HTTPS dinleyicisi geliştirici arayüzünü proxy'lemez. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | CLI uyumluluğu için kabul edilir; `codenomad-rs` yerleşik veya `--ui-dir` ile belirtilen arayüzü doğrudan sunar. |

`--launch` (`CLI_LAUNCH`), `codenomad-rs` tarafından desteklenmez ve verildiğinde hata ile çıkış yapar. Taşınabilir arşivden çıkarılan sunucuyu güncellemek için `--upgrade [stable|preview|alpha]` (veya `codenomad-rs upgrade [stable|preview|alpha] [--check]`) kullanın. Güncelleme, yürütülebilir dosyayı ve aynı dizindeki `public/` ile `plugins/` dizinlerini değiştirir. Sunucu çalışırken `--check` kullanılabilir. Güncellemeyi uygulamadan önce sunucuyu durdurun, ardından yeniden başlatın. Her iki mod da derleme sırasında gömülen açık güncelleme anahtarını (`TAURI_UPDATER_PUBKEY`) gerektirir; bu anahtarı içermeyen kaynak derlemesi veya imzasız Preview derlemesi denetimden önce çıkar. Kararlı sürümlerde ayrı bildirim imzası `latest-rune.json.sig` zorunludur; ön sürümlerde mevcutsa doğrulanır. Her kanalda arşiv imzası kurulumdan önce doğrulanır.

### Ek dağıtım ortamı {#deployment-environment}

| Değişken | Varsayılan ve kapsam |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; sürüm teklifleri için sorgulanan depo. |
| `CODENOMAD_REMOTE_CONTROL_API` | Ayarlanmadı: barındırılan OpenTunnel API. Kendi barındırdığınız bir aktarım dağıtımı için bir `http`/`https` kaynağı ayarlayın. |
| `CODENOMAD_REMOTE_CONTROL` | Ayarlanmamış veya boş: yönetici ilkesi yok. `disabled` Uzaktan Kontrol’ü kapatır ([ilke](remote-control.md#administrator-policy)); büyük/küçük harf farkı ile baştaki ve sondaki boşluklar yok sayılır. Yalnızca boşluk içerenler de dahil olmak üzere diğer değerler sunucunun başlatılmasını engeller. |
| `CODENOMAD_LOCKED_HOST` | Ayarlanmamış veya boşsa adres sabitlenmez; yalnızca boşluk içeren bir değer başlatmayı engeller. Sabitlenen adres `--host`, `CLI_HOST` ve dinleme ayarına göre önceliklidir ([ilke](remote-access.md#administrator-policy)). HTTP `127.0.0.1` üzerinde kalır; `0.0.0.0` gibi geri döngü dışı bir adres sabitlenirse bağımsız sunucu yalnızca HTTP modunda başlatılamaz. |
| `CODENOMAD_ALLOWED_ORIGINS` | Virgülle ayrılmış tam HTTP(S) kaynakları; geçersiz girdiler sunucunun başlamasını engeller. Yalnızca uygun HTTPS girdileri eşleştirme adresi ekler. Bkz. [İzin verilen kaynaklar](remote-access.md#upgrading). |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Doğrudan oturumun süresi dolması için saniye cinsinden pozitif tam sayılar (varsayılanlar: `86400` boşta, `604800` mutlak). |
| `NODE_EXTRA_CA_CERTS` | SideCar giden HTTPS doğrulaması için yüklenen ve eksik bir OpenCode daemon'ı başlatılırken iletilen isteğe bağlı ek PEM CA dosyası. Çalışan bir daemon'ı değiştirmez. |

## Yapılandırma ve depolama sahipliği {#storage}

Aşağıdaki varsayılan yollar arka uç kullanıcısının ana dizinine göredir. Açık `--config` dizini yapılandırma tabanını değiştirir; YAML dosya adı o dosyayı ve yanındaki durum/depolamayı seçer. Dağıtım için bilinçli olarak tek yapılandırma kimliği kullanıp dizinin tamamını işletim sistemi izinleriyle koruyun.

| Sahip/veri | Varsayılan konum veya kural |
| --- | --- |
| Kararlı CodeNomad tercihleri | `~/.config/codenomad/config.yaml` |
| Değiştirilebilir CodeNomad durumu | `~/.config/codenomad/state.yaml` |
| CodeNomad örneği meta verileri | `~/.config/codenomad/instances/` |
| Şifre karması | Aktif YAML yapılandırmasının yanında `auth.json`; uygulama tarafından yönetilir. |
| Oluşturulan TLS sertifikaları ve özel anahtarlar | Yapılandırma tabanı altında `tls/`. |
| Uzaktan Kontrol rotası, etkin seçim ve cihaz karmaları | Yapılandırma tabanı altında `remote-control-devices.json`. |
| Geçici çalışma alanı kayıt defteri ve klasörleri | Bu tabanın altında `temporary-workspaces.json` ve `temporary-workspaces/`. |
| Kurulu HTML panel uzantıları ve izin makbuzları | Bu tabanın altında `panel-extensions.json` ve `permission-receipts/`. |
| OpenCode konuşmalar, mesajlar, hizmet kaydı ve sağlayıcı bağlantıları | CodeNomad instance dizini değil, OpenCode'un yürütme ana bilgisayarındaki kendi genel depolama alanı. |
| Masaüstü geri yükleme durumu | `<localData>/CodeNomad/rune/` (Windows'ta `%LOCALAPPDATA%\CodeNomad\rune`, macOS'ta `~/Library/Application Support/CodeNomad/rune`, Linux'ta `~/.local/share/CodeNomad/rune`); profil/pencere kapsamı için [Masaüstü](desktop.md) sayfasına bakın. |

Başlangıç ortamı yalnızca yeni başlatılan bir arka plan programını etkiler. Ayrı olarak, yapılandırılmış tam oturum ortamı, tercihler yalnızca görüntülendiğinde veya düzenlendiğinde değil, her istemden, özel komuttan veya oturum kabuğu isteğinden önce uygulanır. Bkz. [OpenCode kurulumu](opencode.md).

## Olaylar ve yeniden bağlanma {#events}

Yeniden bağlanma, yanıtı kaybolan bir gönderme, silme, yanıtlama veya başka bir değişiklik işleminin tekrarlanmasına izin vermez. İlk önce ortaya çıkan durumu kontrol edin. Kurtarma işlemi tamamlanmadığında, beklemede olduğu bilinen istekler ve taslaklar korunur; bkz. [İzinler](permissions.md) ve [Sorun Giderme](troubleshooting.md).

## Bakım ve güncellemeler {#maintenance}

CodeNomad verilerini yalıtmak için `--config` ile ayrı bir dizin kullanın. Aynı dizindeki farklı adlı YAML dosyaları `state.yaml`, `instances/`, `auth.json` ve `remote-control-devices.json` öğelerini paylaşır. OpenCode depolama alanı ortak kalır. **Ayarlar → Bilgi → Güncellemeler → Güncelleme akışı**, uygulamada sunulan güncellemeleri belirler. Bağımsız `upgrade` komutu önce kanal bağımsız değişkenini, sonra geçerli bir `CODENOMAD_UPDATE_FEED` değerini, son olarak yüklü sürümün etiketini kullanır.

Taşınabilir sunucuyu elle güncellemek için çalışan işlemi durdurun. `codenomad-rs` ikili dosyasını ve `public/` ile `plugins/` dizinlerini aynı sürümdekilerle birlikte değiştirin veya üçünü de aynı kaynak revizyonundan yeniden oluşturun. Sunucuyu istediğiniz yapılandırma ve bayraklarla yeniden başlatın. Paylaşılan OpenCode hizmeti mevcut sürümüyle çalışmaya devam eder. [İmzalı kullanıcı hizmeti kurulumu](../../../packages/server-rs/install/README.md) için sürümleri yan yana kuran hizmet güncelleme yordamını kullanın. Etkin sürümü ve geri alma hedefini olduğu gibi bırakın: bu dizinlerde yerinde güncelleme yapmayın veya dosyaları elle değiştirmeyin.

Masaüstü ve Android bakımı için [Güncellemeler](updates.md) sayfasına, kaynaktan derleme komutları için [Kaynaktan derleyin](support.md#build-from-source) bölümüne ve sağlayıcı planı kullanımı için [Sağlayıcılar](providers.md) sayfasına bakın.
