# Tarayıcı önizlemeleri ve SideCar'lar

Web uygulamanızı konuşmanın yanında görün, ajanlara test ettirin ve kendi web araçlarınızı sekme olarak açın.

## Web önizlemesi açın {#session-browser}

1. Konuşmanın başlığında **Web önizlemesini aç** seçeneğini seçin.
2. **Önizleme URL'si** alanına bir `http` veya `https` adresi girin, sonra **Git** seçeneğini seçin.
3. Bir bağlantı veya düğme aynı önizlemede başka bir sayfa açarsa önceki sayfaya dönmek için **Geri** seçeneğini kullanın. **Önizlemeyi kapat** sizi konuşmaya döndürür. Önizlemeyi tekrar açtığınızda aynı adres yeniden yüklenir.

Masaüstü uygulamasında **Kayan pencere** ve **Konuşmaya yerleştir** aynı sayfayı yeniden yüklemeden taşır. Pencereyi kapattığınızda önizleme de kapanır. Sayfayı yeniden yüklemeden veya önizlemeyi ya da sekmesini kapatmadan önce göndermediğiniz bilgileri kaydedin.

CodeNomad Web en son kullandığınız dört önizlemeyi arka planda açık tutar. Daha eski sayfalar, geri döndüğünüzde yeniden yüklenebilir. **Geri** ve **İleri** düğmeleri de geçerli sayfayı yeniden yükleyebilir.

### Bağlantıların nerede açılacağını seçin {#links}

Yüklü uygulamalarda, konuşmadaki bir web veya dosya bağlantısına tıklayınca ya da dokununca bağlantı CodeNomad'da açılır. Ctrl+tıklama (Mac'te Cmd+tıklama) veya orta tuş bağlantıyı dışarıda açar. İki işlemi değiştirmek için **Ayarlar → Genel → Bağlantıları varsayılan olarak CodeNomad dışında aç** seçeneğini etkinleştirin. Sağ tıklayarak veya basılı tutarak açılacağı yeri seçebilir ya da bağlantıyı kopyalayabilirsiniz. iPhone ve iPad'de bir dosya dışarıda paylaşım menüsüyle açılır.

CodeNomad Web'de web bağlantılarına tıklamayı ve sağ tıklamayı tarayıcı yönetir. Bu ayar burada geçerli değildir.

`localhost` önizlemede projenin bilgisayarını, tarayıcıda kullandığınız cihazı gösterir. Projenin bilgisayarına erişmek için adresi **Önizleme URL'si** alanına yapıştırın.

### Neyi değiştireceğinizi gösterin {#preview-comments}

Masaüstünde ve tarayıcıda **Yorum modu**'nu açın, bir öğe seçin, notunuzu yazın ve **Yorum ekle** seçeneğini seçin. Not taslağınıza eklenir.

### Ekran boyutunu değiştirin {#templates}

Masaüstünde ve tarayıcıda **Viewport boyutu** şunları sunar:

- **Duyarlı viewport**: tüm kullanılabilir alan
- **Masaüstü viewport'u (1440 x 900)**
- **Tablet viewport'u (768 x 1024)** ve **Tablet yatay (1024 x 768)**
- **Mobil viewport (390 x 844)** ve **Mobil yatay (844 x 390)**

Masaüstü uygulamasında mobil boyutlarda sayfa bir telefonda açıldığını da sanır; bunlara geçmek veya bunlardan çıkmak sayfayı yeniden yükler. Tarayıcıda yalnızca boyut değişir. Telefon klavyeleri ve sistem çubukları benzetilmez.

### Ayrıntılar ve sınırlar {#preview-details}

- Bir CodeNomad bildirimi önizlemeyi gizliyorsa sayfayı tekrar görmek için bildirimi kapatın.
- Başka bir sunucudaki proje için `localhost`, bağlantı noktası yönlendirilse bile o sunucuyu gösterir. Orada service worker'lar kapalıdır.
- Bilgisayarda, Android’de, iPhone ve iPad’de herkese açık siteler doğrudan cihazınızda yüklenir. Başka bir siteye geçtiğinizde adres çubuğu güncellenir.
- Android, iPhone ve iPad’de oturum açma pencereleri tek tek tam ekran açılır. Pencere açılmadan önce sekme değiştirirseniz animasyonları dursa bile pencere sayfaya yanıt verebilir. Döndüğünüzde hâlâ açıksa pencereyi görürsünüz. Çubukta sitenin adresi, proje sayfalarında ise projenin kendi adresi görünür. Sayfaya dönmek için pencereyi kapatın. Yeni sekme isteyen olağan bağlantılar önizlemede kalır.
- Masaüstü uygulamasında önizlemeler, oturum açmaları ve site depolamasını projeler ve konuşmalar arasında paylaşır. Birinde bir siteden çıkış yapmak diğerlerinde de çıkış yaptırır.
- Başka bir cihazda önizleme düğmesi, varsa, sunucunun bilgisayarındaki CodeNomad uygulamasının bu konuşma için gösterdiği sayfayı açar. Sayfa ayrı yüklenir: bir tarafta yazdığınız diğerinde görünmez ve oturumlar onunla gelmez.
- Kullanıcı adı veya parola içeren adresler reddedilir. Kamera, mikrofon, konum ve bildirimler engellenir. Masaüstü indirmeleri, dosyaların üzerine yazmadan İndirilenler klasörünüze gider.
- Tarayıcıda, başka bir sayfanın içinde gösterilmeyi reddeden bir site kendi sekmesinde açılmalıdır.
- Linux'ta masaüstü önizlemesi Wayland değil, X11 penceresi gerektirir.
- Eşleştirilmiş bir cihazdan önizlemeler, ana bilgisayarda **Ayarlar → Uzak Erişim → Uzaktan Kontrol** altındaki **Web önizlemeleri** açıkken çalışır. Varsayılan olarak açıktır. Önizlemenin iç adresini gizli tutun. Kapalıyken önizleme bunu belirtir ve **Uzak Erişim** ayarı açar.

## Ajanlar neler yapabilir {#signins-automation}

Bir ajandan uygulamanızı test etmesini isteyin, örneğin: "http://localhost:3000 adresini aç ve kayıt formunu kontrol et." Siz başka yerde çalışırken bile kendi konuşmasının önizlemesini kullanır. Bunun için projenin açık olduğu masaüstü, Android, iPhone veya iPad uygulaması ve OpenCode'un tarayıcı araçları (2.6.7 veya sonrası) gerekir.

| Ajan eylemi | Windows | macOS ve Linux | Android, iPhone ve iPad |
| --- | --- | --- | --- |
| Sayfa açma, okuma, açılır listeden seçme | Var | Var | Var |
| Metin alanlarını doldurma veya temizleme | Var | Var | Var |
| Önizlemenin geçerli kaydırma konumunda ekran görüntüsünü alma | Var | Var | Var |
| Tıklama, işaretçiyi üzerine getirme ve kaydırma | Var | Var | Var |
| Tuşlara basma | Var | Yok | Yok |
| Konsol ve ağ iletilerini okuma | Var | Yok | Yok |
| Forma dosya ekleme | Var | Yok | Yok |
| JavaScript çalıştırma | Uzak sunucunun kendi sayfaları dışında var | Yok | Yok |

- Android, iPhone ve iPad’de tıklama ve kaydırma betikle taklit edilir: yalnızca CSS `:hover` ile açılan menüler kapalı kalır ve bazı sayfalar bu tıklamaları yok sayar. Başka bir siteye ait çerçevelere erişilemez.
- Eklenen dosyalar OpenCode'u çalıştıran bilgisayardan gelir: en fazla 8 dosya ve toplam 5 MiB; onları okuma izni gerekir.
- Geçerli sayfayı ve forma yazdıklarınızı korumak için adres vermeden ajandan önizlemeyi göstermesini isteyin.
- Ajan tıklarken, sayfayı kaydırırken veya ekran görüntüsü alırken başka bir sekmede yazmaya devam edebilirsiniz. Mac’te CodeNomad’ın üzerinde kayan bir pencereyi açık bırakabilirsiniz. Zaman aşımı olursa yeniden denemeden önce sayfayı kontrol edin. İşlem gerçekleşmiş olabilir.
- Gizli önizlemedeki animasyonlar ajanın işlemleri arasında duraklayabilir. Kesintisiz izlemek için önizlemeyi ekranda tutun. Telefonda veya tablette başka bir uygulamaya geçmek de önizlemeyi duraklatabilir.
- Masaüstünde sitenin açılır pencereleri ve ajanın açtığı ek sayfalar ayrı pencerelerde gösterilir. Her konuşmada en fazla sekiz pencere açılabilir. Başka bir sunucudaki projede bu herkese açık siteler için de geçerlidir. O sunucunun kendi sayfalarında site oturum açma penceresi açabilir, ancak ajan ana sayfada kalır. SideCar’lar tek görünümde kalır.
- Masaüstünde açılır pencere, yazmanızı kesintiye uğratmadan gizli önizlemeye yanıt verebilir. Hâlâ açık olan pencereleri görmek için önizlemeye dönün.
- Windows ve Linux’ta bir site ajanın işlemini onaylamanızı isterse ilgili sekmeye dönüp önizlemede yanıt verin.
- Ajan, son mesajınızın geldiği sekmenin önizlemesini kullanır. Yoksa önünüzdekini, sonra zaten kullandığını, sonra da CodeNomad'i çalıştıran bilgisayardakini tercih eder.
- Bir sayfayı başka bir bilgisayarda veya telefonda açtırabilirsiniz; örneğin telefonunuzdan yazarken PC'nizde ya da tam tersi. Proje o cihazda CodeNomad'de açık olmalı. Sayfa orada bu konuşmanın önizlemesinde açılır, ekrandaki konuşma değişmez.

## SideCar kaydedin {#register-sidecar}

SideCar, sizin çalıştırdığınız ve CodeNomad'ın bir sekmede açtığı bir web aracıdır; örneğin bir düzenleyici veya terminal.

1. Aracı CodeNomad'ı çalıştıran bilgisayarda, `127.0.0.1` ve bir port dinleyecek şekilde başlatın.
2. **Ayarlar → SideCars** bölümünü açın veya boş bir sekmede **Gözat** altından **SideCars** seçeneğini seçin. **Ad** ve **Port** girin.
3. **Protokol**'ü ayarlayın: **HTTPS** seçili gelir, sıradan bir araç için **HTTP** seçin. **Ön ek modu**'nu ayarlayın.
4. **SideCar ekle**, sonra **Önizlemeyi aç** seçeneğini seçin. Daha sonra [yeni sekme başlatıcısından](projects.md#new-instance-launcher) veya **Son sekmeler** listesinden açın.

Yalnızca koduna güvendiğiniz araçları ekleyin. SideCar korumalı alanda çalışmaz: sayfası, oturum açmış erişiminizle CodeNomad'ı kullanabilir. Masaüstü uygulamasında, aynı bilgisayardaki **HTTP** ve **Ön eki çıkar** kullanan bir araç, bu erişim olmadan kendi adresinde açılır.

| Ön ek modu | Aracın `/sidecars/<id>/path` için aldığı |
| --- | --- |
| **Ön eki çıkar** (varsayılan) | `/path` |
| **Ön eki koru** | `/sidecars/<id>/path`. Aracın temel yolunu buna uyacak şekilde ayarlayın. |

### Ayrıntılar ve sınırlar {#sidecar-details}

- CodeNomad aracı başlatmaz veya durdurmaz. SideCar'ı kaldırmak veya sekmesini kapatmak aracı çalışır bırakır.
- Ulaşılamıyorsa süreci ve portu kontrol edin. Sayfa stilleri veya canlı güncellemeleri olmadan yükleniyorsa temel yolu ve ön ek modunu kontrol edin, sonra **Düzenle** seçeneğini seçin.
- SideCar'ları başka cihazlardan kullanmak için **SideCars'ı HTTPS üzerinden aç** seçeneğini açın ve [doğrudan HTTPS üzerinden eşleştirilmiş bir tarayıcı](remote-control.md#direct-https) kullanın. [Uzaktan Kontrol](remote-control.md#remote-surface) bunları engeller.
- Başka bir sunucunun SideCar'larını yönetmek için **Ayarlar → SideCars** içindeki **Sunucu** seçicisini kullanın. CodeNomad'a erişimi olmayan yalıtılmış sekmelerde açılırlar.
- CodeNomad kendi oturum çerezlerini araca asla göndermez. Önizlemeler ve SideCar'lar CodeNomad'ın kendi portlarını gösteremez.

## OpenVSCode Server tarifi {#openvscode}

1. Düzenleyiciyi CodeNomad'ı çalıştıran bilgisayarda, bir Linux veya macOS kabuğunda çalıştırın:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. **Ad** `VSCode`, **Port** `8000`, **HTTP** ve **Ön eki koru** ile bir SideCar ekleyin.

Temel yol, komuttaki gibi `/sidecars/vscode` olmalıdır. Bu komut düzenleyiciye tüm ev klasörünüzü verir; yeterliyse daha küçük bir klasör bağlayın.

## ttyd terminali tarifi {#ttyd}

1. CodeNomad'ı çalıştıran bilgisayarda bir terminal başlatın:

```sh
ttyd --interface 127.0.0.1 --writable --check-origin zsh
```

2. **Ad** `Terminal`, **Port** `7681`, **HTTP** ve **Ön eki çıkar** ile bir SideCar ekleyin.

Terminal, ttyd'yi başlatan hesabın haklarına sahiptir ve o bilgisayardaki her program ona bağlanabilir. `--check-origin` seçeneğini koruyun: onsuz o bilgisayarda açık bir web sayfası da bağlanabilir. `zsh` yoksa başka bir kabuk kullanın; CodeNomad'a erişimi de koruma altında tutun.
