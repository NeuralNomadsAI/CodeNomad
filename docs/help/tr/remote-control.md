# Uzaktan Kontrol

Uzaktan Kontrol, eşleştirilmiş bir tarayıcının veya masaüstü istemcisinin, gelen bir ağ bağlantı noktasını açmadan çalışan CodeNomad arka ucunuzu kullanmasına olanak tanır. Sunucu parolası, geridöngüsüz `--host` veya VPN gerektirmez. Bu, [doğrudan bağlantılardan](remote-access.md) ayrı bir erişim yoludur.

## Başsız sunucu {#headless-server}

```sh
codenomad-rs serve --remote-control
```

`codenomad-rs` `PATH` içindeyse örnekteki gibi kullanın. Arşivi kendiniz açtıysanız, arşiv klasöründe macOS veya Linux’ta `./codenomad-rs`, PowerShell’de `.\codenomad-rs.exe` kullanın.

Standart çıktı terminalse açılışta tek kullanımlık eşleştirme bağlantısı ve QR kodu gösterilir. Değilse sunucu terminalde çalıştırılacak komutu gösterir. Her cihaz için ana makinenin terminalinde sunucu kullanıcısı olarak `codenomad-rs pair` çalıştırın. `serve` ile aynı yapılandırmayı, varsa `--config <path>` veya `CLI_CONFIG` dahil kullanın.

Tünel olmadan yerel ağda başsız sunucu için bkz. [Yerel ağda başsız sunucu](remote-access.md#headless-local-network). Tünel çalışırken `pair` varsayılan olarak tüneli kullanır; `pair --address <address>` ise doğrudan HTTPS bağlantısı oluşturur. Davetler (`--invite`, `--invites`, `--revoke-invite`) çalışan bir tünel gerektirir.

Adlandırılmış bir davet oluşturmak için terminalde `./codenomad-rs pair --invite --name Ada` komutunu çalıştırın.

### Birini davet edin {#invite-someone}

Bir davet tünel üzerinden tek bir cihazı eşleştirir ve varsayılan olarak yedi gün geçerlidir (`--days N`: 1–30). Bağlantıyı parola gibi, özel olarak paylaşın. Davetli QR kodunu tarayabilir veya bağlantıyı CodeNomad’a yapıştırabilir. Zaten 32 cihaz eşleştirildiyse daveti kullanmadan önce birinin erişimini iptal edin.

Hangi davetlerin ne zaman kullanıldığını görmek için `pair --invites` komutunu kullanın. Daveti iptal etmek için `pair --revoke-invite Ada` komutunu çalıştırın. Davetle eşleştirilen cihazın erişimini de iptal etmek için `--with-devices` ekleyin.

## Başlatın ve eşleştirin {#start-and-pair}

1. Ana bilgisayarda **Ayarlar → Uzak Erişim** öğesini açın.
2. **Uzaktan Kontrolü başlat** öğesini seçin. **Uzak bağlantılar için hazır** öğesini bekleyin; ilk kullanımda tünel kimliğinin ve sertifikasının sağlanması zaman alabilir. **Bağlanılıyor…** görünürken başlatmayı iptal etmek için **Uzaktan Kontrolü durdur** öğesini seçin.
3. **Başka bir cihaz bağla** altında, QR kodunu tarayın veya **Bağlantıyı kopyala** öğesini seçin, ardından amaçlanan cihazda o tek kullanımlık bağlantıyı açın.
4. Eşleştirilen tarayıcının site verilerini saklayın. Arka uç çalışırken yeniden bağlanmak için tünel adresini yeniden açın.

Bağlantı **beş dakika** süreyle geçerlidir ve **bir kez** başarılı olur. Bunu bir kimlik bilgisi olarak değerlendirin: Bunu tüketen herkes eşleştirilmiş bir cihaz haline gelebilir. Kod, sorgu dizesinde değil, URL parçasında bulunur. **Yeni eşleştirme bağlantısı oluştur**, önceki kullanılmayan bağlantıyı anında geçersiz kılar. Arka uç kapatma bekleyen eşleştirme bağlantısını iptal eder; durdurma ve tünel arızası bir tünel bağlantısını iptal eder.

Başka bir masaüstü CodeNomad uygulamasında eşleştirme bağlantısını şu alana yapıştırın: **Ayarlar → Sunucular → Sunucu adresi veya bağlantısı**.

Yeniden eşleştirmek için yeni bağlantıyı sunucunun veya projenin bağlantı formuna yapıştırın.

## Eşleştirilmiş bir cihazdan yeni cihaz ekleyin {#add-device-from-paired-one}

1. Yeni cihazda Uzaktan Kontrol adresini veya [doğrulanmış doğrudan HTTPS adresini](#direct-https) tarayıcıda açın ya da CodeNomad’da **Gözat → Sunucu adresi veya bağlantısı** alanına girin. **Erişim iste** seçeneğini kullanın. CodeNomad’ın ilk bağlantı ekranında **Sunucu adresi veya bağlantısı** alanını kullanın.
2. Bir isteği onaylamak veya reddetmek için ana bilgisayarda CodeNomad’u (masaüstü uygulaması veya yerel loopback web arayüzü) ya da aynı adrese bağlı eşleştirilmiş cihazda CodeNomad’u kullanın. **Ayarlar → Uzak Erişim → Eşleştirilmiş cihazlar** bölümünü açın. **Cihaz erişim isteği** altında yeni cihazdaki **Onay kodu**nu yazıp **Onayla**’yı seçin. Onay vermemek için **Reddet**’i seçin. Kayıtlı sunucuyu ayarları açmadan önce **Gözat** bölümünden seçin.

İsteği yalnızca ana bilgisayar veya aynı bağlantıda eşleştirilmiş bir cihaz onaylayabilir: uzaktan onaylayan cihazların istek gönderen cihazla aynı tüneli veya aynı doğrudan HTTPS adresini kullanması gerekir. İsteklerin süresi üç dakikada dolar. Bekleyen isteği geri çekmek için eşleştirme sayfasında veya CodeNomad’da **İptal**’i seçin. Uygulama içi bildirimi görmek için ana bilgisayarda veya eşleştirilmiş cihazda CodeNomad’u açık tutun.

## Doğrudan HTTPS ile eşleştirin {#direct-https}

Tünel kapalıyken cihazları yerel ağ veya Tailscale üzerinden doğrudan eşleştirebilirsiniz. Bağlantıyı CodeNomad’a yapıştırın veya Android veya iOS’ta CodeNomad ile eşleştirme QR kodunu tarayın. CodeNomad, oluşturulan sertifikayı bağlantıdan doğrular. Sertifika değişirse yeni bir bağlantıyla tekrar eşleştirin. Kayıtlı sunucuyu **Gözat** bölümünde seçip bağlantıyı **Yeni eşleştirme bağlantısı** alanına yapıştırın. Tarayıcılar sertifikaya güvenmiyorsa uyarı gösterir. [Yapılandırılmış DNS takma adları ve ters proxy’ler](remote-access.md#upgrading) [güvenilir TLS](remote-access.md#tls) kullanır.

Aynı tarayıcı profilinde birden fazla eşleştirmeyi korumak için farklı ana makine adları kullanın. Aynı ana makine adının tüm bağlantı noktaları çerezleri paylaşır; başka bir bağlantı noktasında eşleştirme yapmak tarayıcının önceki eşleştirme çerezini değiştirir.

1. Ana bilgisayarda **Ayarlar → Uzak Erişim → Uzaktan Kontrol** öğesini açın.
2. **Doğrudan HTTPS eşleştirme** altında, adresi **HTTPS adresi** alanında seçin. Varsa önerilen ağ adresi ilk sıradadır. **HTTPS eşleştirme bağlantısı oluştur** düğmesine basın.
3. **Başka bir cihaz bağla** altında eşleştirme QR kodunu tarayın veya bağlantıyı hedef cihazda açın.

Başsız bir sunucuda bunun yerine ana makinenin terminalinde `codenomad-rs pair` (veya `codenomad-rs pair --address <address>`) çalıştırabilirsiniz; bkz. [Yerel ağda başsız sunucu](remote-access.md#headless-local-network).

Bağlantı aynı beş dakika ve tek kullanım kurallarına uyar ve kullanılmayan bağlantının yerini alır; tekrarlanan yanlış kodlar sınırlandırılır.

Böyle bir cihaz yalnızca HTTPS adresi üzerinden bağlanır, asla tünel üzerinden bağlanmaz; **Eşleştirilmiş cihazlar** bu adresi adının altında gösterir. Uzaktan Kontrolü durdurmak bağlantıyı iptal etmez ve bu cihazların bağlantısını kesmez; **İptal et**, 30 gün kullanılmama, 32 cihaz sınırı veya adresin yapılandırmadan kaldırılması erişimlerini sonlandırır. Doğrudan HTTPS, eşleştirilmiş bir cihaz gerektirir. Cihazın kimlik bilgisi sona ererse, iptal edilirse veya site verileriyle birlikte silinirse yeni bir bağlantıyla tekrar eşleştirin.

SideCar içeriğinin doğrudan HTTPS istisnası için [kullanılabilir özelliklere](#remote-surface) bakın. Eşleştirme, ana bilgisayardaki bir proxy üzerinden bile loopback ayrıcalığı vermez.

## Eşleştirilmiş cihazları yönetin {#paired-devices}

1. Ana bilgisayarda **Ayarlar → Uzak Erişim → Uzaktan Kontrol** öğesine dönün.
2. **Eşleştirilmiş cihazlar** ve **Son görülme** zamanlarını inceleyin. Yerel uygulamalar cihaz veya bilgisayar adını bildirir, tarayıcılar `iPhone · Safari` gibi platform ve tarayıcı adını kullanır ve **Yeniden adlandır** ile herhangi bir cihazın adı değiştirilebilir.
3. Artık bağlanmaması gereken cihaz için **İptal et** eylemini seçin. **İptal beklemede** görünüyorsa ana makineyi yeniden başlatmadan önce tekrar **İptal et** seçeneğini kullanın.

İptal, cihazın mevcut HTTP/SSE bağlantılarını ve gelecekteki erişimini sonlandırır. Yeniden erişim için yeni bağlantıyla eşleştirin. Cihazın süresi **30 gün kullanılmadığında** dolar. **32 cihaz sınırında**, standart eşleştirme bağlantısı en uzun süredir görülmeyen cihazın yerini alır ve bağlantılarını kapatır. Davet kullanmadan veya yeni bir cihazı onaylamadan önce bir cihazın erişimini iptal edin.

Site verilerini temizlemek, tarayıcı profillerini değiştirmek veya özel taramayı kullanmak yeniden eşleştirme gerektirebilir.

Yerel sunucu parolası değiştiğinde cihaz eşleştirmeleri korunur. **Uzaktan Kontrolü durdur** tüneli kapatır ancak cihaz listesini korur. Erişimi kaldırmak için **İptal et** seçeneğini kullanın.

### Yerinizi kaybetmeden yeniden eşleştirin {#re-pair}

1. Tarayıcı **Bu cihazı yeniden eşleştirin** gösterirse sayfayı açık tutun. Uygulamada kayıtlı sunucu veya proje satırından bağlantı formunu açın.
2. Ana makinede tünel için **Yeni eşleştirme bağlantısı oluştur** seçeneğini kullanın. Doğrudan HTTPS için **Doğrudan HTTPS eşleştirme** altında ilk **HTTPS adresi** değerini seçip **HTTPS eşleştirme bağlantısı oluştur** seçeneğini kullanın.
3. Bağlantıyı aynı tarayıcı profilinde açıp bekleyen sayfaya dönün. Sayfa yeniden odaklandığında veya görünür olduğunda bağlantıyı otomatik olarak kontrol eder; elle kontrol için **Bağlantıyı kontrol et** seçeneği de kullanılabilir. Kayıtlı sunucunun bağlantı formunda bağlantıyı **Yeni eşleştirme bağlantısı** alanına yapıştırıp **Bağlan** seçeneğini kullanın. Android veya iOS uygulaması **Sunucu adresi veya bağlantısı** alanını gösteriyorsa bunun yerine yanındaki düğmeyle yeni QR kodunu tarayabilirsiniz.

Kurtarma, açık sayfayı ve taslakları korur; başarısız bir eylemi tekrarlamaz. Yeniden denemeden önce bir gönderme, yanıtlama veya silme işleminin etkili olup olmadığını kontrol edin.

## Kullanılabilirlik ve kullanım ömrü {#lifetime}

| Eylem/durum | Etki |
| --- | --- |
| Uzaktan Kontrolü başlat | Bu arka ucu bağlar ve sonraki başlatmalar için seçimi hatırlar. |
| Uzak tarayıcıyı kapatın | Ana bilgisayar arka ucunu durdurmaz veya cihazı iptal etmez. |
| Uzaktan Kontrolü durdur | Tünel erişimini keser ve başlangıçta otomatik sürdürme tercihini temizler; cihaz kayıtlarını korur. |
| Arka uç kapatma veya masaüstünde **Dosya → Tamamen çık** | Uzaktan Kontrol çevrimdışı oluyor. OpenCode'un paylaşılan hizmeti çalışmaya devam edebilir ancak bu kullanıcı arayüzüne durdurulmuş bir arka uç aracılığıyla hizmet veremez. |
| Uzaktan Denetim açık bırakıldıktan sonra başlatma | Arka planda yeniden bağlanır. Arayüzsüz sunucu için [terminal eşleştirme komutlarını](#headless-server) kullanın. |

Otomatik sürdürme için yapılandırma dizini başına bir sunucu kullanın. Masaüstü pencerelerini kapatmak Uzaktan Denetimi kullanılabilir durumda bırakır. Masaüstü uygulaması olmadan kullanmak için ayrı yönetilen [bağımsız bir sunucu](server.md) çalıştırın.

## Mevcut ve mevcut olmayan yüzeyler {#remote-surface}

Eşleştirilen cihazlar sıradan proje/konuşma API'lerini kullanabilir, istemler gönderebilir, dosyaları inceleyebilir ve aynı sahiplik kontrollerine tabi olan izinleri/Formları yanıtlayabilir. Eşleştirme, salt okunur bir paylaşım bağlantısı değil, güçlü bir erişimdir. Tünel trafiği ana bilgisayar üzerinde dahili olarak iletse bile hiçbir zaman geridöngü ayrıcalıkları vermez.

| Yüzey | Uzaktan Kontrol üzerinden |
| --- | --- |
| Normal kimlik doğrulamalı kullanıcı arayüzü, çalışma alanları, konuşmalar ve SSE | Eşleştirilmiş bir cihazda kullanılabilir. |
| Parolayla giriş, parola değişiklikleri, yerel belirteçle ilk kurulum | Yalnızca ana bilgisayarın geri döngü bağlantısı üzerinden. Cihazlar eşleştirme ile kimlik doğrular. |
| Uzaktan Kontrol durumu | Eşleştirilmiş cihazlar kendi tünellerinin veya doğrudan HTTPS adreslerinin durumunu, cihaz listesini ve bekleyen erişim isteklerini görebilir. Uzaktan Kontrolü başlatmak veya durdurmak, eşleştirme bağlantısı oluşturmak ve cihaz erişimini iptal etmek için ana bilgisayara erişim gerekir. |
| Kayıtlı sunucular ve arka uç aktarımı | Özellik ve ana bilgisayarın yetenekleri izin verdiğinde eşleştirilmiş istemciler ana bilgisayarda kayıtlı sunucuları kullanabilir ve yönetebilir. [Kayıtlı sunuculara](remote-access.md#saved-servers) bakın. |
| Eşleştirilmiş sunucu yönetimi | CodeNomad Desktop’ta **Ayarlar → Bilgi**, **Ayarlar → OpenCode**, **Ayarlar → Uzak Erişim** veya **Ayarlar → Yapılandırma Dosyaları** bölümünden eşleştirilmiş bir sunucu seçerek OpenCode günlüklerini inceleyebilir, eşleştirilmiş cihazları yönetebilir (tüneli durdurmadan eşleştirme bağlantıları, yeniden adlandırma, iptal etme ve önizlemeler), OpenCode yapılandırma dosyalarını düzenleyebilir veya bağımsız bir sunucuda **Sunucuyu güncelle** işlemini çalıştırabilirsiniz. Eşleştirilmiş bir tarayıcı, kendi sunucusu için **Ayarlar → OpenCode** bölümünü açabilir; diğer kontroller engellenmeye devam eder. |
| Sunucuyu yeniden başlatma | Sunucuda oturum açmış bir telefon, tarayıcı veya başka bir bilgisayardan **Ayarlar → Bilgi → Sunucuyu yeniden başlat** sunucuyu yeniden başlatır ve tüm cihazların bağlantısını kısa süreliğine keser. |
| Sunucuyu durdurma | Sunucuda oturum açmış bir telefon, tarayıcı veya başka bir bilgisayardan **Ayarlar → Bilgi → Sunucuyu durdur** onayladıktan sonra sunucuyu durdurur ve tüm cihazların bağlantısını keser. CodeNomad'i sunucunun bilgisayarında yeniden başlatın. |
| Masaüstü uzak pencereleri ve pencere proxy'si | Yalnızca ana bilgisayarda (`/api/remote-proxy/`). |
| SideCar sayfaları ve WebSocket bağlantıları (`/sidecars/`) | Tünel her ikisini de engeller. Ana makinede **Ayarlar → SideCars** bölümündeki [**SideCars'ı HTTPS üzerinden aç**](browser-sidecars.md#register-sidecar) açılırsa, doğrudan HTTPS ile eşleştirilmiş tarayıcı ikisini de kullanabilir. |
| SideCar kaydı (`/api/sidecars`) | Eşleştirilmiş cihazlar ve yerel istemciler kullanabilir. |
| Web önizleme içeriği | [Bir oturum tarayıcısı açın](browser-sidecars.md#session-browser) |
| Otomasyon köprüsü | `/api/opencode-plugin/` için ana makinenin geri döngü dinleyicisini kullanın. |
| WebSocket yükseltmeleri | Web önizlemelerinde ve eşleştirilmiş cihazlarda [canlı sesli konuşmalarda](voice.md#conversation) kullanılabilir. |

## Aktarma ve gizlilik {#relay-privacy}

CodeNomad [OpenTunnel](https://github.com/anomalyco/opentunnel) kullanır ve makinenin ortak varsayılan tünel kimliğinde rastgele bir rota alır.

TLS, CodeNomad arka ucunda sonlanır. Röle şifreli metni iletir ve uygulama içeriğini okuyamaz ancak ana bilgisayar adlarını, bağlantı zamanlamasını ve trafik boyutlarını gözlemleyebilir. Tünel sertifikası/özel anahtar ana bilgisayarda kalır. Ana bilgisayarın tünel depolamasını ve CodeNomad yapılandırmasını kimlik bilgileri olarak koruyun; Tahmin edilemeyen bir adres yetkilendirme değildir.

`CODENOMAD_REMOTE_CONTROL_API`, kendi barındırdığınız OpenTunnel API hizmetini seçer; tanımsızsa barındırılan hizmet kullanılır. Bu, eşleştirme gereksinimlerini veya engelli yüzeyleri değil, tünel kurulumunu değiştirir. Kimlik bilgileri ve tanılama işlemleri için [Güvenlik](security.md) sayfasına bakın.

## Yönetici ilkesi {#administrator-policy}

Tüm makinede `CODENOMAD_REMOTE_CONTROL=disabled` ayarlayıp CodeNomad’ı yeniden başlatın. Bu, tüneli kapatır ve hem tünel hem doğrudan HTTPS üzerinden eşleştirmeyi ve eşleştirilmiş cihaz erişimini devre dışı bırakır. Ayarlarda **Yönetici tarafından devre dışı** görünür. Önceden eşleştirilen cihazlar, erişimlerinin iptal edilebilmesi için listede kalır. Değer ayarlanmamışsa veya boşsa ilke uygulanmaz. Boş olmayan değerin başındaki ve sonundaki boşluklar atılır; sunucu değeri büyük/küçük harfe bakmadan `disabled` ile karşılaştırır. Yalnızca boşluk içeren değerler dahil, eşleşmeyen değerler sunucunun başlamasını engeller. Masaüstünde **Dosya → Tamamen çık** ile yeniden başlatın: pencereleri kapatmak sunucuyu çalışır durumda bırakır.

## Telegram köprüsü {#telegram-bridge}

Yerel Telegram köprüsü, CodeNomad ile eşleştirilmiş Telegram sohbetleri arasında Direct kanalı konularını çift yönlü yansıtır.

**Her CodeNomad ana bilgisayarı için ayrı bir Telegram botu** kullanın ve başka Telegram botları veya aktarıcılarıyla paylaşmayın: Telegram her bot belirteci için yalnızca tek bir etkin `getUpdates` tüketicisine izin verir ve ayrı bir bot kullanmak yönlendirme çakışmalarını önler.

1. Ana bilgisayarda veya eşleştirilmiş bir cihazda **Ayarlar → Uzaktan erişim → Telegram** bölümünü açın.
2. `/newbot` ile ayrı bir bot oluşturmak için **BotFather’ı aç** seçeneğini seçin (veya mevcut ayrı bir bot kullanın), belirteci **Bot belirteci** alanına yapıştırın ve **Doğrula ve kaydet** seçeneğini seçin. CodeNomad belirteci kaydetmeden önce Telegram ile doğrular (Windows’ta Windows DPAPI, macOS’ta oturum açma Anahtar Zinciri veya Linux’ta yalnızca sahibe açık `0600` dosya izinleriyle korunur) ve giriş alanını hemen temizler.
3. **Eşleştirme kodu oluştur** seçeneğini seçin, ardından QR kodunu tarayın, **Telegram’da aç** seçeneğini seçin veya oluşturulan `/pair <CODE>` komutunu kişisel bir Telegram hesabından botunuza gönderin. Her kod **on dakika** sonra sona erer, **on deneme** hakkı tanır ve **bir kez** başarılı olur.
4. **Bağlı Direct konuları** altında bir **Direct konusu** seçin, her ajanı kendi adlandırılmış özel konusunda yalıtmak için **Özel Telegram konusu oluştur** seçeneğini açık tutun ve **Konuyu bağla** seçeneğini seçin. Teslimatı doğrulamak için **Test gönder** ve Telegram’da doğrudan konuya gitmek için **Konuyu aç** düğmelerini kullanın; bağlanıp çalıştığında köprü **Hazır** durumunu gösterir.
5. İsteğe bağlı: köprüyü duraklatmak veya etkinleştirmek, **Yeni Doğrudan ileti dizilerini otomatik yansıt** seçeneğini açmak, **Varsayılan sohbet** seçmek, eşleştirilmiş sohbetleri yönetmek, **Belirteci değiştir** seçeneğini kullanmak veya botu kaldırmak için **Gelişmiş** bölümünü açın.

Her eşleştirilmiş sohbet yalnızca eşleştirme kodunu kullanan Telegram kullanıcısının yanıtlarını kabul eder. Özel bir konudaki yanıtlar, doğrudan mesaj yanıtları ve satır içi seçim düğmeleri ilgili oturuma geri yönlendirilir; konular arası çapraz yanıtlar ve belirsiz düz mesajlar belirli bir mesaja yanıt verene kadar güvenli biçimde reddedilir.

Bir ajanın sorusunu Telegram üzerinden düğmeleriyle veya mesaj yazarak yanıtlayın; bağlantı ya da koşullu alan içeren sorular CodeNomad’i açmanızı ister. İzinler ve Wayfinder insan onay kapıları CodeNomad içinde kalır ve Telegram’dan onaylanamaz. Erişimi hemen iptal etmek için **Gelişmiş** bölümünü açıp **Eşleştirmeyi kaldır** veya **Botu kaldır** seçeneğini seçin.

## Discord köprüsü {#discord-bridge}

Yerleşik Discord köprüsü, herkese açık bir webhook uç noktası olmadan Discord Gateway v10 üzerinden CodeNomad ile eşleştirilmiş Discord özel mesajları veya özel kanalları arasında Direct konularını çift yönlü yansıtır.

1. Ana bilgisayarda veya eşleştirilmiş bir cihazda **Ayarlar → Uzaktan erişim → Discord** bölümünü açın.
2. Ayrı bir Discord botu oluşturmak için **Discord Developer Portal’ı aç** seçeneğini kullanın, belirteci **Bot belirteci** alanına yapıştırın ve **Doğrula ve kaydet** düğmesine basın. CodeNomad belirteci kaydetmeden önce Discord ile doğrular (Windows DPAPI, macOS oturum anahtarlığı veya Linux’ta `0600` dosya izinleri) ve alanı hemen temizler.
3. **Eşleştirme kodu oluştur** seçeneğini kullanın, **Komutu kopyala** ile `!pair <CODE>` komutunu kopyalayın ve botla özel mesajda veya özel kanalda gönderin. Her kod **on dakika** sonra sona erer, **on denemeye** izin verir ve **bir kez** geçerlidir.
4. **Bağlı Direct konuları** altında bir **Direct konusu** seçip **Konuyu bağla** düğmesine basın. Teslimi doğrulamak için **Test gönder** kullanın; köprü bağlanıp çalıştığında **Hazır** durumunu gösterir.
5. İsteğe bağlı: köprüyü duraklatmak veya etkinleştirmek, **Yeni Doğrudan ileti dizilerini otomatik yansıt** seçeneğini açmak, **Varsayılan kanal** seçmek, eşleştirilmiş kanalları yönetmek, **Belirteci değiştir** veya **Botu kaldır** işlemleri için **Gelişmiş** bölümünü açın.

Bir ajanın sorusunu Discord üzerinden düğmeleriyle veya mesaj yazarak yanıtlayın; bağlantı ya da koşullu alan içeren sorular CodeNomad’i açmanızı ister. İzinler ve Wayfinder insan kapıları CodeNomad içinde kalır ve Discord’dan onaylanamaz. Erişimi hemen iptal etmek için **Gelişmiş** bölümünde **Eşleştirmeyi kaldır** veya **Botu kaldır** seçeneğini kullanın.

## Slack köprüsü {#slack-bridge}

Yerleşik Slack köprüsü, herkese açık bir webhook veya açık bağlantı noktası olmadan Socket Mode üzerinden CodeNomad ile eşleştirilmiş Slack özel mesajları arasında Direct konularını çift yönlü yansıtır.

1. Ana bilgisayarda veya eşleştirilmiş bir cihazda **Ayarlar → Uzaktan erişim → Slack** bölümünü açın.
2. Socket Mode etkin bir Slack uygulaması oluşturmak için **Slack Apps’i aç** seçeneğini kullanın, **Bot belirteci (xoxb-)** ve **Uygulama düzeyi belirteci (xapp-)** alanlarını doldurun ve **Doğrula ve kaydet** düğmesine basın. CodeNomad her iki belirteci kaydetmeden önce Slack ile doğrular (Windows DPAPI, macOS oturum anahtarlığı veya Linux’ta `0600` dosya izinleri) ve alanları hemen temizler.
3. **Eşleştirme kodu oluştur** seçeneğini kullanın, **Komutu kopyala** ile `pair <CODE>` komutunu kopyalayın ve Slack uygulamasına özel mesaj olarak gönderin. Her kod **on dakika** sonra sona erer, **on denemeye** izin verir ve **bir kez** geçerlidir.
4. **Bağlı Direct konuları** altında bir **Direct konusu** seçin, her aracıyı kendi Slack ileti dizisinde ayırmak için **Özel Slack ileti dizisi oluştur** anahtarını açık bırakın ve **Konuyu bağla** düğmesine basın. Teslimi doğrulamak için **Test gönder** kullanın; köprü bağlanıp çalıştığında **Hazır** durumunu gösterir.
5. İsteğe bağlı: köprüyü duraklatmak veya etkinleştirmek, **Yeni Doğrudan ileti dizilerini otomatik yansıt** seçeneğini açmak, **Varsayılan DM** seçmek, eşleştirilmiş Slack özel mesajlarını yönetmek, **Belirteçleri değiştir** veya **Uygulamayı kaldır** işlemleri için **Gelişmiş** bölümünü açın.

Bir ajanın sorusunu Slack üzerinden düğmeleriyle veya mesaj yazarak yanıtlayın; bağlantı ya da koşullu alan içeren sorular CodeNomad’i açmanızı ister. İzinler ve Wayfinder insan kapıları CodeNomad içinde kalır ve Slack’ten onaylanamaz. Erişimi hemen iptal etmek için **Gelişmiş** bölümünde **Eşleştirmeyi kaldır** veya **Uygulamayı kaldır** seçeneğini kullanın.
