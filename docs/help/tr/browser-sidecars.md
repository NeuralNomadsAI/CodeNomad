# Tarayıcı önizlemeleri ve SideCars

Iframe önizlemeleri ve SideCars, DNS takma adları dahil CodeNomad'ın kendi dinleme adreslerine ve bağlantı noktalarına bağlantıları reddeder. Uygulamanızın sunucusu için ayrı bir bağlantı noktası kullanın.

## Bir oturum tarayıcısı açın {#session-browser}

1. Konuşmanın araç çubuğunda **Web önizlemesini aç** öğesini seçin.
2. Kimlik bilgisi içermeyen bir `http://` veya `https://` **Önizleme URL'si** girin, ardından **Önizlemeyi aç** öğesini seçin. Gezinmek, yenilemek ve Geri/İleri gitmek için araç çubuğunu kullanın.
3. Sohbete geri dönmek için önizlemenin kapat düğmesini kullanın. Devam etmek için aynı sekmede ve görüşmede tekrar açın.

Uzak önizlemelerde service worker devre dışıdır.

Bir görüşmedeki `localhost` veya `127.0.0.1` bağlantısına tıklamak, önizlemelerin kullanılabildiği her istemcide o oturumun web önizlemesinde açar. Remote Control üzerinden host web önizlemelerini kapalı tuttuğunda veya önizlemelerin başka bir nedenle kullanılamadığı bir istemcide bu bağlantılar normal tarayıcı davranışını korur. Ctrl+tıklama (macOS'ta ⌘+tıklama) veya orta tıklama bağlantıyı bunun yerine tarayıcınızda açar.

Sohbete döndüğünüzde veya yerel önizlemeyi aynı penceredeki başka bir sekmeye taşıdığınızda açık sayfa korunur.

Masaüstünde, ana pencerede sohbeti görünür tutarken oturumun önizlemesini kayan bir pencereye ayırmak için önizleme araç çubuğunda **Kayan pencere** düğmesini seçin. Yeniden yerleştirmek için **Kayan pencere** düğmesini veya konuşma üstbilgisindeki önizleme düğmesini tekrar seçin; kayan pencereyi kapatmak önizlemeyi de kapatır. Ajanlar, kayan pencere simge durumuna küçültülse bile önizlemeyi kullanabilir. **Yorum modu** ve **Viewport boyutu** seçicisi önizleme yerleştirilmiş durumdayken kullanılabilir.

Her sekme sohbet/önizleme seçimini kaydeder; oturum ortak URL'yi, görünüm şablonunu ve geçmişi kaydeder. Kaydedilen sayfalar yalnızca oturum tarayıcısını açıkça yeniden açtığınızda yüklenir. URL'ler ve imleç saklanır; canlı formlar, DOM, POST gövdeleri ve JavaScript belleği belgeyle birlikte sona erer. Geçmiş, oturum başına 32 URL ve ortak pencere bütçesiyle sınırlıdır; eski girişler kırpılabilir. URL geri yüklendiğinde sayfa yeniden yüklenebilir.

Uzak önizleme, proje sunucusunu kullanır ve uygulamanın URL’sini gösterir. Önizlemeyi veya sekmeyi kapatmak, sunucu bağlantısını kesmek ya da uygulamadan çıkmak canlı sayfayı sonlandırır. Yeniden açtığınızda adres ve geçmiş yüklenir, kaydedilmemiş çalışmalar yüklenmez. Dahili yükleme adreslerini gizli tutun.

Masaüstünde uzak önizlemeler yerel olanlar gibi davranır: bağlam menüleri, pano, bağlantı sürükleme ve indirmeler çalışır; Windows ve Linux'ta yazdırma ve sayfa iletişim kutuları da çalışır. Bir bağlantıdan kopyalanan veya sayfayla yazdırılan dahili yükleme adresi yalnızca bu bilgisayarda ve önizleme açıkken açılır. Kamera, mikrofon, konum ve bildirimler reddedilmeye devam eder. Kapatmadan önce sayfadaki çalışmayı kaydedin.

Önizleme denetimleri, ana bilgisayar ve uzak proje sunucusu önizlemelerin kullanılabildiğini doğruladığında görünür.

Uzaktan Kontrol için **Web önizlemeleri**, ana bilgisayarda **Ayarlar → Uzak Erişim → Uzaktan Kontrol** altında varsayılan olarak açıktır. Kapatıldığında önizlemeler ve WebSocket bağlantıları sonlanır; yeniden yüklemeden sonra **Web önizlemesini aç** gizlenir. Oturumu kapatmak veya eşleştirilmiş bir cihazın erişimini iptal etmek, o cihazın önizlemelerini ve WebSocket bağlantılarını sonlandırır.

## Paylaşılan oturum açma işlemleri ve otomasyon sınırları {#signins-automation}

Masaüstü otomasyonu yeniden başlatması (`codenomad.act`, `restart`), incelenen profili, yapılandırmayı ve derlemeyi yeniden açar. Özgün pencere geri yüklenirse yeniden incelenir; yüklenmezse araç pencerenin bulunmadığını bildirir ve başka bir pencereyi incelemez. Yeniden bağlanma sırasında başarıyla tamamlanan inceleme önceliklidir.

Yeniden başlatma iptal edilirse `codenomad.inspect` ile `targets: true` kullanarak açık pencereleri listeleyin, ardından istediğiniz pencereyi `target` değeriyle inceleyin.

Yerel önizlemeler aynı masaüstü motoru ve profil/yapılandırma kapsamındaki projeler/oturumlar arasında çerezleri, oturum açma bilgilerini ve site depolamasını paylaşır; bunlar güvenilir CodeNomad arayüzünden ayrıdır. Önizlemede siteden çıkış yapmak aynı depoyu kullanan diğer önizlemeleri etkiler. Belgeler, formlar, oturum depolaması, gezinme geçmişi ve otomasyon bağlantıları her oturuma aittir.

Her masaüstü penceresinde oturum başına en fazla bir yerel önizleme bulunabilir. Yinelenen sekmede **Önizleme başka bir sekmede açık** görünürse **Sekmeye git** seçeneğini kullanın veya aynı pencere içinde taşımak için **Burada aç** seçeneğini seçin. Önceki sekme aynı mesajı gösterir. Önizlemenin bulunduğu sekmeyi kapattığınızda önizlemeyi başka bir sekmede açabilirsiniz.

Aynı oturumun önizlemesi birden çok pencerede açıksa otomasyon önce erişilebilir bir sayfayı, sonra etkin bir önizlemeyi, son olarak da en son kullandığı pencereyi tercih eder.

Proje masaüstü uygulamasına bağlıyken ajanlar OpenCode'un tarayıcı araçlarıyla (2.4 veya üzeri) kendi oturumlarının önizlemesini açabilir, sayfalarda gezinebilir ve anlık görüntü alabilir. Proje veya konuşma değiştiğinde önizleme aynı sayfayı korur. Windows'ta giriş ve PNG yakalama arka planda da çalışır. WebView2, önizleme gizliyken bir işlemi reddederse tekrar denemeden önce önizlemeyi gösterip sayfayı inceleyin. Yerel bir önizlemede OpenCode WSL'de çalışsa bile `localhost` bu bilgisayarı ifade eder.

Ajan önizlemede işlem yapmadan veya ekran görüntüsü almadan önce bir anlık görüntü alır. Önizleme değişirse komut başka bir önizlemeyi kullanmak yerine durur.

Windows'ta ajan, dosya seçme penceresini açmadan `browser.files.upload` ile Rune önizlemesindeki bir forma dosya ekleyebilir. Araç, OpenCode'un çalıştığı bilgisayardan en fazla sekiz dosya (toplam 5 MiB) kabul eder ve bu dosyaları okuma izni gerektirir.

| İstemci | Önizleme uygulaması | Ajan tarayıcı otomasyonu | Mobil ön ayarlar |
| --- | --- | --- | --- |
| Windows masaüstü | Gömülü WebView2 önizlemesi; indirmeler, iletişim kutuları ve yazdırma | Açma, gezinme, anlık görüntü, yerel giriş, PNG yakalama ve dosya alanından yükleme. JavaScript (`browser.evaluate`) doğrudan önizlemelerde kullanılabilir. | Android/Chromium kimliği, dokunma ve piksel yoğunluğu emülasyonu |
| macOS ve Linux masaüstü | Gömülü WKWebView (macOS) veya WebKitGTK (Linux) önizlemesi; indirmeler; Linux'ta iletişim kutuları ve yazdırma | Açma, gezinme, anlık görüntü ve betikle seçim. Yerel fare ve klavye girişi, PNG yakalama, dosya yükleme ve JavaScript değerlendirmesi desteklenmez. | WebKit mobil kimliği ve CSS görünümü; yerel yoğunluk/giriş sınırları |
| Android uygulaması | Gömülü Android WebView önizlemesi | Yerel masaüstü önizleme hedefi yok | Kullanılabilir önizleme alanına sığar |
| Web tarayıcısı / uzak görünüm | Alternatif iframe görünümü | Yerel masaüstü önizleme hedefi yok | Yalnızca boyutlar |

Önizleme araç çubuğunda **Yorum modu**nu açın (masaüstü ve web önizlemelerinde kullanılabilir), sayfada bir öğe seçin, notunuzu yazın ve konuşma taslağına eklemek için **Yorum ekle**yi seçin. Tarayıcı görünümünde iframe yerleştirmeyi engelleyen siteleri harici bir tarayıcıda açın.

Yeni pencere açan bağlantılar ve betikler onu sistem tarayıcısında açar. Yazılan veya geri yüklenen adresler kimlik bilgisiz HTTP(S) ile sınırlıdır; siteler boş ve aynı kökenli blob belgeleri de açabilir. Dosya ve uygulama şemaları engellenir. İndirmeler indirme klasörünüze kaydedilir; hiçbir dosyanın üzerine yazılmaz ve otomatik açılmaz. Kamera, mikrofon, konum ve bildirimler reddedilir; sınıflandırılmış izinler onay ister, bilinmeyen istekler hata gösterir. Windows ve Linux'ta önizlemeler sayfanın `alert`, `confirm` ve `prompt` iletişim kutularını ve yazdırmayı destekler.

İlgili CodeNomad penceresini kapatmadan veya yeniden yüklemeden önce sayfadaki çalışmanızı kaydedin.

## Altı görünüm alanı şablonundan birini seçin {#templates}

1. Önizleme araç çubuğundaki kompakt **Viewport boyutu** tetikleyicisini açın (geçerli cihaz simgesi ve ok olarak gösterilir).
2. İşaretçiyle ya da ok tuşları ve Enter ile listeden bir ön ayar seçin (`Escape` listeyi kapatır ve odağı tetikleyiciye döndürür). Dikey ve yatay ön ayarları doğrudan kullanın; ayrı bir döndürme denetimi yoktur.
3. Masaüstü önizlemelerinde mobil öykünmeye girerken, değiştirirken veya çıkarken yeniden yükleme beklenir.

| Şablon | CSS görünüm alanı |
| --- | --- |
| Duyarlı görünüm alanı | Kullanılabilir önizleme alanı |
| Masaüstü görünüm alanı | 1440 × 900 |
| Tablet dikey | 768 × 1024 |
| Tablet yatay | 1024 × 768 |
| Mobil dikey | 390 × 844 |
| Mobil yatay | 844 × 390 |

Windows masaüstünde mobil ön ayarlar yalnızca sahip olunan önizleme için Android/Chromium kimliğini, yönelimini, dokunmayı ve piksel yoğunluğunu (DPR 2,75) ayarlar; mobil öykünmeye girerken, değiştirirken veya çıkarken sayfayı yeniden yükler. macOS ve Linux masaüstünde mobil ön ayarlar WebKit mobil kimliği uygular ve CSS görünüm alanını uygulama yakınlaştırmasından bağımsız sığdırır, mobil öykünmeye girerken veya çıkarken yeniden yükler; yerel yoğunluk ve giriş sınırları geçerlidir. Web tarayıcısının iframe geri dönüşünde ön ayarlar yalnızca boyutları değiştirir. Profiller düzen referansıdır; telefon klavyeleri, sistem çubukları ve mobil metin ayarları kapsam dışındadır. Yeniden yükleme gönderilmemiş sayfa durumunu atabileceği için ön ayarları değiştirmeden önce sayfa çalışmasını kaydedin.

## SideCar kaydedin {#register-sidecar}

1. Web aracını CodeNomad arka ucunun ana bilgisayarında ayrı olarak başlatıp `127.0.0.1:<port>` adresinde dinlemesini sağlayın.
2. **Ayarlar → SideCars** öğesini açın. **Ad** ve **Port** öğesini girin; türetilen **Temel yol** öğesini (`/sidecars/<id>`) kontrol edin.
3. **Protokol** öğesini yukarı akış hizmetiyle eşleşecek şekilde ayarlayın ve **Ön ek modu** öğesini seçin.
4. **SideCar ekle** öğesini seçin, ardından **Gözat** üzerinden açın. [proje sekmeleri](projects.md#open-project).

Çalışan SideCar, sekmesi kapatıldıktan sonra da son sekmeler listesinde kalır.

| Seçim | Kesin etki |
| --- | --- |
| HTTPS (varsayılan biçim) | CodeNomad, `https://127.0.0.1:<port>` olarak yukarı akışa bağlanır. |
| HTTP | CodeNomad, `http://127.0.0.1:<port>` olarak yukarı akışa bağlanır. Bu, genel CodeNomad bağlantısının TLS ayarını değiştirmez. |
| Ön eki çıkar (varsayılan) | `/sidecars/<id>/path`, `/path` olarak üst hizmete iletilir. |
| Ön eki koru | `/sidecars/<id>/path` değişmeden yukarı yönde iletilir. Hizmetin kendi temel yolunu eşleşecek şekilde yapılandırın. |

Kayıt, istemcilerin paylaştığı sunucu yapılandırmasıdır; hizmeti yüklemez veya başlatmaz. Port, görüntüleyen dizüstü/telefon üzerinde değil, arka uç ana bilgisayarındadır. Kaydı kaldırmak ayrı başlatılmış süreci durdurmaz. Sekmeyi kapatmak da durdurmaz.

Ulaşılamıyorsa arka uçtaki işlemi ve bağlantı noktasını kontrol edin. HTML yüklenir ancak asset/WebSockets başarısız olursa, aracın temel yolunu ve önek modunu kontrol edin. Yanlış bir kaydı amaçlanan ayarlarla yeniden oluşturun; Proxy hatasını geçici olarak çözmek için yukarı akışı herkese açık şekilde göstermeyin. SideCar uygulamaları, sunucu hesabının yetkisine sahip bir terminali veya dosyaları açığa çıkarabilir; kullanıcılarına ve yapılandırmalarına güvenin.

SideCar, korumalı alana alınmış bir önizleme değil, CodeNomad'ın güvenilir bir uzantısıdır: sayfası CodeNomad'ın kendi kaynağıyla (origin) çalışır, bu nedenle betikleri oturum açmış erişiminizle CodeNomad'ı kullanabilir. Yalnızca koduna güvendiğiniz hizmetleri kaydedin. CodeNomad kendi oturum açma çerezlerini hizmete iletmez; hizmetin kendi çerezleri ise korunur.

SideCar içeriği (`/sidecars/`) ve SideCar WebSocket'leri, ana bilgisayarda loopback bağlantısı gerektirir. Bunları başka cihazlardan da açmak için ana bilgisayarda **Ayarlar → SideCars** içindeki **SideCars'ı HTTPS üzerinden aç** seçeneğini açın: bu sunucunun HTTPS adresleri veya TLS ters proxy gibi `CODENOMAD_ALLOWED_ORIGINS` içindeki bir HTTPS origin üzerinden oturum açmış tarayıcılar SideCars açabilir. Düz HTTP, `localhost` adresleri ve Uzaktan Kontrol yalnızca ana bilgisayarda kalır. `/api/sidecars` üzerinden kayıt, eşleştirilmiş cihazlar ve kimliği doğrulanmış doğrudan LAN istemcileri için kullanılabilir. Etkin önizleme içeriği (`/previews/`), geçerli bir yetenek belirteciyle doğrudan LAN erişiminde kullanılabilir; [Uzaktan Kontrol](remote-control.md#remote-surface) web önizlemeleri etkin oldukları sürece yetenek belirteçleriyle kullanılabilir kalır. Doğrudan erişim gereksinimleri için bkz. [İzin verilen kaynaklar](remote-access.md#upgrading).

Boş bir sekmede kayıtlı bir sunucuya gözatarken **Gözat**, o sunucunun SideCar'larını listeler ve durumlarını otomatik olarak günceller. Bir SideCar'ı çalışmaya başladığında açabilirsiniz. SideCar, o sunucunun web önizlemesi olarak bir sekmede açılır: kendi kaynağında yalıtılmış, CodeNomad'ın erişimi veya çerezleri olmadan ve hiçbir zaman sistem tarayıcısında değil. Sekmesi yeniden başlatmadan sonra geri yüklenmez.

## OpenVSCode Sunucu tarifi {#openvscode}

1. Arka uç ana bilgisayarda Docker'ı geri döngüye bağlı hizmetle çalıştırın:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. **Ad** `VSCode`, **Port** `8000`, **Protokol** `HTTP`, **Ön ek modu** **Ön eki koru** olacak şekilde kaydedin.
3. Görüntülenen temel yolun `/sidecars/vscode` olduğunu doğrulayın ve ardından SideCar'yi açın.

Bu kabuk örneği ana dizininizi kapsayıcıya bağlar; düzenleyici yalnızca daha dar bir konuma erişmeli ise onu bağlayın. Hizmetin `--server-base-path` değeri kayıtla tam eşleşmelidir. İşiniz bitince kapsayıcıyı ayrıca durdurun; SideCar silmek kapsayıcıyı veya dosyalarını kaldırmaz.

## ttyd terminal tarifi {#ttyd}

1. Arka uç ana bilgisayarında geri döngüye bağlı yazılabilir bir kabuk terminali başlatın:

```sh
ttyd --interface 127.0.0.1 --writable zsh
```

2. **Ad** `Terminal`, **Port** `7681`, **Protokol** `HTTP`, **Ön ek modu** **Ön eki çıkar** olacak şekilde kaydedin.
3. SideCar'yi görüntülenen `/sidecars/terminal` temel yolunda açın.

Terminal, ttyd'yi başlatan hesabın ayrıcalıklarıyla çalışır. `zsh` kullanılamıyorsa farklı bir kabuk seçin. Ttyd'nin varsayılanını değiştirdiyseniz gerçek bağlantı noktasını kullanın ve işiniz bittiğinde ttyd'yi ayrı olarak durdurun. CodeNomad erişimini doğrulayın ve koruyun; yazılabilir bir terminal bir korumalı alan değildir.
