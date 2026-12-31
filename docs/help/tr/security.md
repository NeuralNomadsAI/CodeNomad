# Kimlik doğrulama ve güvenlik

CodeNomad'a erişimi olan herkes, OpenCode aracılığıyla onu barındıran bilgisayarda komut çalıştırabilir. Parolaları, eşleştirme bağlantılarını ve eşleştirilmiş cihazları o bilgisayarın anahtarları gibi koruyun.

## Eşleştirilmiş bir cihaz neler yapabilir {#paired-device-access}

Eşleştirilmiş bir cihaz, bilgisayardaki uygulamayla aynı haklara sahiptir: ajanlarınızı çalıştırabilir, dosya okuyabilir, ayarları ve sunucu şifresini değiştirebilir, cihaz eşleştirip iptal edebilir. Yalnızca tüm bilgisayarı emanet edeceğiniz cihazları ve kişileri eşleştirin. Bkz. [neler kullanılabilir](remote-control.md#remote-surface).

Bir cihazın erişimini kesmek için **Ayarlar → Uzak Erişim → Uzaktan Kontrol → Eşleştirilmiş cihazlar** bölümünü açın ve **İptal et** seçeneğini seçin.

## Sunucunun nasıl kimlik doğrulayacağını seçin {#authentication}

Diğer cihazlar [eşleştirilir](remote-control.md). Bilgisayarın kendisinde masaüstü uygulaması kendiliğinden oturum açar; tarayıcı ise parola kullanır.

| Yöntem | Ne yapar |
| --- | --- |
| Ayarlar'da belirlenen parola | `auth.json` içinde özet (hash) olarak saklanır ve her açılışta kullanılır. |
| `CODENOMAD_SERVER_PASSWORD` veya `--password` | Tek bir çalıştırma için geçerlidir ve kayıtlı parolanın yerine geçer. |
| `--generate-token` | Bilgisayarın kendisinden, 60 saniye içinde bir kez oturum açmak için bir token yazdırır. |

Varsayılan kullanıcı adı `codenomad` değeridir. Komutta yazılan parola kabuk geçmişinizde kalır; bunun yerine korumalı bir hizmet ayarındaki ortam değişkenini tercih edin.

Bağımsız sunucunun başlaması için bunlardan biri veya `--remote-control` gerekir. Yalnızca `--remote-control` kullanıyorsanız ve o bilgisayardaki tarayıcıdan da oturum açmak istiyorsanız `--generate-token` ekleyin.

## Kalıcı bir parola ayarlayın {#bootstrap}

1. Sunucuda, parola değişkeni veya seçeneği olmadan başlatın:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token
```

2. Aynı bilgisayardaki bir tarayıcıda, yazdırılan adres ve `CODENOMAD_BOOTSTRAP_TOKEN:` sonrasındaki değerle `<Local Connection URL>/auth/token#<token>` adresini açın. Bu çıktıyı paylaşmayın.
3. **Ayarlar → Uzak Erişim → Doğrudan erişim (yerel ağ, gelişmiş) → Sunucu şifresi** bölümünü açın.
4. **Şifre belirle** seçeneğini, parola zaten varsa **Şifreyi değiştir** seçeneğini seçin. En az sekiz karakterli parolayı iki kez girin ve **Şifreyi kaydet** seçeneğini seçin.

Token 60 saniye içinde bir kez çalışır ve başka bir cihazdan çalışmaz. Süresi dolduysa yenisini almak için sunucuyu yeniden başlatın.

`auth.json` dosyasını düzenlemeyin veya yayımlamayın. Okunamıyor veya yazılamıyorsa kimlik doğrulamayı kapatmak yerine dosya izinlerini düzeltin. Ayarlar, açılışta verilen bir parolanın yerini alamaz: önce sunucuyu o parola olmadan yeniden başlatın.

## Tarayıcı oturumları ve iptal {#sessions}

Tarayıcı oturumu 24 saat kullanılmazsa, toplam yedi gün sonra veya sunucu yeniden başlatılınca sona erer. Çıkış yapmak onu bitirir. Parolayı değiştirmek o kullanıcının tüm tarayıcılarından çıkış yaptırır. Eşleştirilmiş cihazlar ayrıdır: onları tek tek iptal edin.

Yeniden oturum açtıktan sonra, son işleminizi yinelemeden önce gerçekleşip gerçekleşmediğini kontrol edin.

Birinin içeri girdiğini düşünüyorsanız:

1. Ağ erişimini kesin ve yeni bir parola belirleyin.
2. Tüm tarayıcılardan çıkış yaptırmak için sunucuyu yeniden başlatın (masaüstünde **Ayarlar → Bilgi → Sorun giderme → Sunucuyu yeniden başlat**).
3. **Eşleştirilmiş cihazlar** altında tanımadığınız cihazları **İptal et** ile iptal edin.
4. İptal edilen bir cihazın geride bırakmış olabileceklerini kaldırın: [sohbet uygulamalarınızdaki](direct.md#chat-apps) tanımadığınız sohbet ve botları ve kullanılmayan [davetleri](remote-control.md#invite-someone). Tüneli de kapatmak istiyorsanız **Uzaktan Kontrolü durdur** seçeneğini seçin.
5. Dosyalarınızı, sağlayıcı hesaplarınızı ve OpenCode etkinliğini kontrol edin: kesmeden önce başlatılan işler yine de çalışmış olabilir.

## Aktarımı ve dinleyici erişimini koruyun {#transport}

Diğer cihazlar yalnızca HTTPS üzerinden bağlanır. Denetimleri kapatarak sertifika uyarılarını atlatmayın: [güvenilir TLS kurun](remote-access.md#tls).

`--dangerously-skip-auth` veya `CODENOMAD_SKIP_AUTH`, yerel HTTP'de parolayı kaldırır: ters proxy üzerinden dahil, ona ulaşabilen herkes içeri girer. Kapalı bırakın.

[Ters proxy'yi HTTPS adresine yönlendirin](remote-access.md#upgrading). Yerel HTTP adresini kullanan bir proxy, bilgisayarın kendisiyle aynı haklara sahip olur ve kendi erişim denetimine ihtiyaç duyar.

## Ana bilgisayarın sınırlarını anlayın {#host-boundary}

CodeNomad bir korumalı alan (sandbox) değildir ve birkaç kullanıcıyı birbirinden ayırmanın yolu da değildir. `--workspace-root` ve `--unrestricted-root` yalnızca hangi klasörleri açabileceğinizi değiştirir. Ajanlar, komutlar, eklentiler ve MCP araçları sunucuyu çalıştıran kullanıcının haklarıyla ve kendi kimlik bilgileriyle hareket eder. Sunucu ayarları ve ortak OpenCode hizmeti diğer projelerinizi de etkiler. Gerçek yalıtım için ayrı sistem hesapları, konteynerler veya sanal makineler ve [izinler](permissions.md) kullanın.

Bir [SideCar](browser-sidecars.md) sayfası CodeNomad'ın parçası gibi çalışır ve sizin açık oturumunuzla işlem yapabilir: yalnızca CodeNomad kadar güvendiğiniz hizmetleri ekleyin. **Ayarlar → SideCars** içindeki **SideCars'ı HTTPS üzerinden aç** seçeneği, eşleştirilmiş tarayıcıların da bunları kullanmasına izin verir. Masaüstü uygulaması kendi bilgisayarındaki bazı araçları [bu erişim olmadan](browser-sidecars.md#register-sidecar) açar.

[Uzantıları](extensions.md) kurmadan önce kontrol edin.

## Kimlik bilgilerini ve tanılama verilerini gizli tutun {#privacy}

OpenCode sağlayıcı bağlantılarınızı ve konuşmalarınızı saklar. CodeNomad sağlayıcı anahtarlarını tarayıcıya göndermez. Verilerinizi kimlerin aldığını görmek için [Sağlayıcılar](providers.md) ve [Ses](voice.md#privacy) sayfalarına bakın.

- Parola, token, eşleştirme bağlantısı veya çerezleri asla sorun kayıtlarına, ekran görüntülerine veya paylaşılan loglara yapıştırmayın.
- Yapılandırma klasörünüzü yüklemeyin: `auth.json`, `runtime.json`, özel anahtarlar ve tünel kimliği gizli bilgilerdir. Yedeklerini şifreleyin.
- Logları, ağ kayıtlarını veya konuşmaları paylaşmadan önce anahtarları, yolları, adresleri ve adları kaldırın.

[Hata bildir](support.md#report-a-bug), forma adres, yol, kimlik bilgisi veya konuşma koymaz. Kendi eklediklerinizi gözden geçirin.
