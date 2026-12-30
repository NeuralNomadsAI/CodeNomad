# Uzaktan Kontrol

CodeNomad'ı telefonunuzdan veya başka bir bilgisayardan, her yerden kullanın. Açık port, parola veya VPN gerekmez: her cihazı bir bağlantıyla eşleştirirsiniz. Bilgisayarınız açık ve CodeNomad çalışır durumda kalmalıdır; penceresi kapalı olabilir.

Aktarıcı (relay) olmadan kendi ağınızdan bağlanmak için [doğrudan HTTPS](#direct-https) kullanın.

## Başlatın ve eşleştirin {#start-and-pair}

1. Bilgisayarınızda **Ayarlar → Uzak Erişim** bölümünü açın ve **Uzaktan Kontrolü başlat** seçeneğini seçin. **Uzak bağlantılar için hazır** görünmesini bekleyin. İlk seferde biraz sürebilir.
2. **Başka bir cihaz bağla** altında QR kodu tarayın ya da **Bağlantıyı kopyala** seçeneğini seçip bağlantıyı diğer cihazda açın.

Bağlantı beş dakika içinde bir kez çalışır. Onu parola gibi koruyun: kullanan erişim kazanır. **Yeni eşleştirme bağlantısı oluştur** önceki bağlantıyı iptal eder.

CodeNomad çalıştıran başka bir bilgisayarda bağlantıyı **Ayarlar → Sunucular → Sunucu adresi veya bağlantısı** alanına yapıştırın. Eşleştirilmiş kalmak için tarayıcının site verilerini koruyun.

## Eşleştirilmiş bir cihazdan cihaz ekleyin {#add-device-from-paired-one}

Yeni bir cihazı ona bağlantı kopyalamadan onaylayın. En az bir cihaz aynı yolla (tünel veya doğrudan adres) zaten eşleştirilmiş olmalıdır.

1. Yeni cihazda CodeNomad adresini tarayıcıda açın veya **Gözat → Sunucu adresi veya bağlantısı** alanına girin, sonra **Erişim iste** seçeneğini seçin.
2. Bilgisayarınızda veya aynı adresi kullanan eşleştirilmiş bir cihazda **Ayarlar → Uzak Erişim → Eşleştirilmiş cihazlar** bölümünü açın. **Cihaz erişim isteği** altında yeni cihazda gösterilen **Onay kodu**'nu yazıp **Onayla** ya da **Reddet** seçeneğini seçin.

İstek üç dakika sonra sona erer. Aynı anda yalnızca bir istek bekleyebilir.

## Doğrudan HTTPS üzerinden eşleştirin {#direct-https}

Bunu, aktarıcı olmadan, Tailscale gibi kendi ağınızda veya VPN'inizde kullanın. Önce [doğrudan erişimi etkinleştirin](remote-access.md#enable-direct-access). Sonra:

1. **Ayarlar → Uzak Erişim → Uzaktan Kontrol** bölümünü açın.
2. **Doğrudan HTTPS eşleştirme** altında bir **HTTPS adresi** seçin ve **HTTPS eşleştirme bağlantısı oluştur** seçeneğini seçin.
3. Diğer cihazda QR kodu tarayın veya bağlantıyı açın.

Ekransız bir sunucuda bunun yerine `codenomad-rs pair` çalıştırın: bkz. [Yerel ağda ekransız sunucu](remote-access.md#headless-local-network).

### Ayrıntılar ve sınırlar {#direct-https-details}

- Bağlantı aynı tek kullanımlık, beş dakikalık kurala uyar ve kullanılmamış bağlantının yerini alır.
- CodeNomad uygulamaları, üretilen sertifikayı bağlantıyla kontrol eder. Sertifika yenilendiğinde eşleşmiş kalırlar; sunucunun anahtarı değiştirilirse yeniden eşleştirin. Tarayıcılar [güvenilir bir sertifika](remote-access.md#tls) ister veya uyarı gösterir.
- Bu cihazlar yalnızca HTTPS adreslerini kullanır. **Uzaktan Kontrolü durdur** onların bağlantısını kesmez.
- Bir tarayıcı ana bilgisayar adı başına tek eşleştirme tutar: aynı addaki başka bir portu eşleştirmek onun yerini alır.

## Eşleştirilmiş cihazları yönetin {#paired-devices}

**Ayarlar → Uzak Erişim → Uzaktan Kontrol**, **Eşleştirilmiş cihazlar** listesini **Son görülme** zamanlarıyla gösterir. Kaybolan bir telefonu veya başka bir cihazı hemen kesmek için **Yeniden adlandır** veya **İptal et** seçeneğini seçin.

- 30 gün kullanılmayan cihazın süresi dolar.
- En fazla 32 cihaz eşleştirilebilir. Yeni bir eşleştirme bağlantısı en uzun süredir kullanılmayan cihazın yerini alır. Davetler ve erişim istekleri için önce birini iptal etmeniz gerekir.
- Bir cihazda **İptal beklemede** görünüyorsa yeniden başlatmadan önce **İptal et** seçeneğini tekrar seçin.
- Sunucu parolasını değiştirmek veya Uzaktan Kontrol'ü durdurmak bir cihazı kaldırmaz: **İptal et** seçeneğini seçin.

### Yerinizi kaybetmeden yeniden eşleştirin {#re-pair}

1. Tarayıcıda **Bu cihazı yeniden eşleştirin** görünürse sayfayı açık bırakın: taslaklarınızı korur.
2. Bilgisayarınızda yeni bir bağlantı oluşturun (doğrudan HTTPS için aynı adreste).
3. Bağlantıyı aynı tarayıcıda açın, sonra sayfaya dönün. **Bağlantıyı kontrol et** hemen kontrol eder.

CodeNomad uygulamasında sunucunun bağlantı formunu açın ve bağlantıyı **Yeni eşleştirme bağlantısı** alanına yapıştırın veya tarayın. Başarısız bir işlem tekrar oynatılmaz: yinelemeden önce gerçekleşip gerçekleşmediğini kontrol edin.

## Kullanılabilirlik ve süre {#lifetime}

- Uzaktan Kontrol, siz **Uzaktan Kontrolü durdur** seçene kadar açık kalır ve CodeNomad ile yeniden başlar.
- Uzak bir tarayıcıyı kapatmak hiçbir şeyi değiştirmez. Masaüstü penceresini kapatmak erişimi korur.
- [Sunucuyu durdurmak](desktop.md#windows-tabs) bir sonraki açılışa kadar erişimi çevrimdışı bırakır.
- Masaüstü uygulaması olmadan çalıştırmak için [bağımsız sunucu](server.md) kullanın.

## Kullanılabilen ve kullanılamayan yüzeyler {#remote-surface}

Eşleştirilmiş bir cihaz, bilgisayarınızdaki uygulamayla aynı haklara sahiptir: istem gönderebilir, dosya okuyabilir, izin onaylayabilir ve ayarları değiştirebilir.

| Eşleştirilmiş bir cihazdan | |
| --- | --- |
| Projeler, konuşmalar, dosyalar, izinler, sorular | Var |
| [Web önizlemeleri](browser-sidecars.md#session-browser) | **Web önizlemeleri** açıkken |
| [Canlı ses](voice.md#conversation) | Var |
| [Kayıtlı sunucular](remote-access.md#saved-servers) | Ana bilgisayar izin verdiğinde var |
| **Ayarlar → Bilgi → Sorun giderme** içinde **Sunucuyu yeniden başlat** ve **Sunucuyu durdur** | Var. Her cihazın bağlantısını keserler. Durdurduktan sonra CodeNomad'ı bilgisayarında yeniden başlatın. |
| [SideCar](browser-sidecars.md#register-sidecar) sayfaları | Uzaktan Kontrol üzerinden yok. Doğrudan HTTPS ile eşleştirilmiş tarayıcı, **SideCars'ı HTTPS üzerinden aç** ile kullanabilir. |
| Uzaktan Kontrol, eşleştirme bağlantıları, cihaz iptali, parola değiştirme | Var. Uzaktan Kontrol’ü kendi tüneli üzerinden durdurmak veya bu cihazı iptal etmek erişimini sonlandırır. |

## Ekransız sunucu {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Terminalde bu, bir eşleştirme bağlantısı ve QR kodu yazdırır. Yeni bağlantı için sunucuda, aynı kullanıcıyla ve `serve` ile aynı `--config` veya `CLI_CONFIG` değeriyle `codenomad-rs pair` çalıştırın. `codenomad-rs` `PATH` içinde değilse kendi klasöründen `./codenomad-rs` (PowerShell'de `.\codenomad-rs.exe`) olarak çalıştırın.

Tünel çalışırken `pair` bir tünel bağlantısı verir; `pair --address <address>` doğrudan HTTPS bağlantısı verir.

### Birini davet edin {#invite-someone}

Davet, tek bir cihaz için günlerce geçerli kalan bir bağlantıdır: `codenomad-rs pair --invite --name Ada`. Yedi gün, `--days` ile 1–30 gün geçerlidir. Özel olarak paylaşın.

- `pair --invites` davetleri ve kullanımlarını listeler.
- `pair --revoke-invite Ada` birini iptal eder; eşleştirilmiş cihazı da iptal etmek için `--with-devices` ekleyin.

Bu komutlar çalışan bir tünel gerektirir.

## Aktarıcı ve gizlilik {#relay-privacy}

Uzaktan Kontrol, rastgele bir adresle [OpenTunnel](https://github.com/anomalyco/opentunnel) kullanır. Trafik bilgisayarınıza kadar şifrelenir; bu yüzden aktarıcı onu okuyamaz. Ana bilgisayar adlarını, zamanlamayı ve boyutları görebilir. Tahmin edilemez bir adres eşleştirmenin yerini tutmaz.

`CODENOMAD_REMOTE_CONTROL_API`, kendi barındırdığınız bir OpenTunnel'ı seçer. CodeNomad yapılandırmasını parola gibi koruyun: bkz. [Güvenlik](security.md).

## Yönetici ilkesi {#administrator-policy}

Bir bilgisayarda Uzaktan Kontrol'ü yasaklamak için tüm makinede `CODENOMAD_REMOTE_CONTROL=disabled` ayarlayın, sonra CodeNomad'ı yeniden başlatın (masaüstünde **Ayarlar → Bilgi → Sorun giderme → Sunucuyu durdur** seçeneğini seçin, çıkın, sonra yeniden açın). Bu, eşleştirmeyi ve doğrudan HTTPS ile eşleştirilmiş cihazları da engeller. Ayarlar **Yönetici tarafından devre dışı** gösterir ve cihazları yine iptal edebilirsiniz.

Ayarlanmamış veya boş bir değerin etkisi yoktur. `disabled` dışındaki başka bir değer (büyük/küçük harf ve baştaki-sondaki boşluklar yok sayılır) sunucunun başlamasını engeller.

## Telegram köprüsü {#telegram-bridge}

[Telegram'dan yanıtlama](direct.md#telegram) bölümüne bakın.

## Discord köprüsü {#discord-bridge}

[Discord'dan yanıtlama](direct.md#discord) bölümüne bakın.

## Slack köprüsü {#slack-bridge}

[Slack'ten yanıtlama](direct.md#slack) bölümüne bakın.
