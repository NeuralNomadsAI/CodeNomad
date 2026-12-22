# Tarayıcı önizlemeleri ve SideCars

Iframe önizlemeleri ve SideCars, DNS takma adları dahil CodeNomad'ın kendi dinleme adreslerine ve bağlantı noktalarına bağlantıları reddeder. Uygulamanızın sunucusu için ayrı bir bağlantı noktası kullanın.

## Bir oturum tarayıcısı açın {#session-browser}

1. Konuşmanın araç çubuğunda **Web önizlemesini aç** öğesini seçin.
2. Önizleme araç çubuğundaki **Önizleme URL'si** alanına kimlik bilgisi içermeyen bir `http://` veya `https://` adresi girin. **Git** seçeneğini kullanın veya Enter’a basın. Araç çubuğunda **Geri**, **İleri** ve **Yenile** seçeneklerini kullanın.
3. Konuşmaya dönmek için **Önizlemeyi kapat** seçeneğini kullanın. Kayıtlı URL’yi yüklemek için önizlemeyi aynı sekme ve konuşmada yeniden açın.

Uzak önizlemelerde service worker devre dışıdır.

Konuşmadaki bir `localhost` veya `127.0.0.1` bağlantısına tıklamak, bağlantıyı sistem tarayıcısında açar; orada adres kendi cihazınızı gösterir. Proje sunucusunda önizlemek için **Web önizlemesini aç** seçeneğini kullanın ve URL’yi oraya girin.

Önizlemeyi kapatmadan veya **Burada aç** seçeneğini kullanmadan önce gönderilmemiş form girdileri dahil sayfadaki çalışmanızı kaydedin. Yüzen önizlemeyi taşımak, sunucuyu değiştirmek veya uzak önizlemeye yeniden bağlanmak sayfayı yeniden yükleyebilir.

Masaüstünde, ana pencerede sohbeti görünür tutarken oturumun önizlemesini kayan bir pencereye ayırmak için önizleme araç çubuğunda **Kayan pencere** düğmesini seçin. Yeniden yerleştirmek için **Konuşmaya yerleştir** düğmesini veya konuşma üstbilgisindeki önizleme düğmesini seçin; kayan pencereyi kapatmak önizlemeyi de kapatır. Ajanlar, kayan pencere simge durumuna küçültülse bile önizlemeyi kullanabilir. **Yorum modu** ve **Viewport boyutu** seçicisi önizleme yerleştirilmiş durumdayken kullanılabilir. Önizlemeyi ayırıp yeniden sabitlediğinizde sayfa çalışmaya devam eder. Gönderilmemiş form verileri, seçilen dosyalar ve aracının tarayıcı sekmesi korunur.

Başlangıçta geri yükleme açıksa önizlemesi açık olan bir sekmeyi seçtiğinizde konuşma yeniden bağlanınca sayfa tekrar yüklenebilir. CodeNomad, pencerenin ortak depolama sınırı içinde geçmişteki konumu ve oturum başına en fazla 64 URL’yi kaydeder. Sayfa yeniden yükleneceği için kapatmadan önce form verilerini kaydedin.

Uzak önizleme, proje sunucusunu kullanır ve uygulamanın URL’sini gösterir. Önizlemeyi veya sekmeyi kapattığınızda, sunucu bağlantısını kestiğinizde ya da uygulamadan çıktığınızda sayfa kapanır ve kaydedilmemiş çalışmalar kaybolur. Dahili yükleme adreslerini gizli tutun.

Önizlemeyi kapattığınızda o sunucudaki oturumun adresi ve geçmişi korunur. Önizleme açıkken sekmeyi kapatırsanız aynı önizleme başka bir sekmede de seçili olmadığı sürece ikisi de silinir. Kayıtlı adres bir sunucuyla ilişkilendirilmemişse adresi istediğiniz sunucuda yeniden girin.

Etkin bir konuşmada **Web önizlemesini aç** görünür kalır. Uzak önizleme erişimi ana makinenin ilkesine bağlıdır.

Masaüstünde uzak önizlemeler yerel olanlar gibi davranır: bağlam menüleri, pano, bağlantı sürükleme ve indirmeler çalışır; Windows ve Linux'ta yazdırma ve sayfa iletişim kutuları da çalışır. Bir bağlantıdan kopyalanan veya sayfayla yazdırılan dahili yükleme adresi yalnızca bu bilgisayarda ve önizleme açıkken açılır. Kamera, mikrofon, konum ve bildirimler reddedilmeye devam eder. Kapatmadan önce sayfadaki çalışmayı kaydedin.

Ana makinedeki **Ayarlar → Uzak Erişim → Uzaktan Kontrol** bölümünde **Web önizlemeleri** varsayılan olarak açıktır. Kapatmak erişimi engeller, etkin önizlemeleri ve WebSocket bağlantılarını sonlandırır. **Web önizlemesini aç** düğmesi görünür kalır. Eşleştirilmiş tarayıcıda oturumu kapatmak cihaz çerezini temizler ve o cihazın önizleme erişimini iptal eder. Cihazın erişimini [ana makinede **İptal et**](remote-control.md#paired-devices) ile de sonlandırabilirsiniz.

## Paylaşılan oturum açma işlemleri ve otomasyon sınırları {#signins-automation}

Masaüstü otomasyonu yeniden başlatması (`codenomad.act`, `restart`), incelenen profili, yapılandırmayı ve derlemeyi yeniden açar. Özgün pencere geri yüklenirse yeniden incelenir; yüklenmezse araç pencerenin bulunmadığını bildirir ve başka bir pencereyi incelemez. Yeniden bağlanma sırasında başarıyla tamamlanan inceleme önceliklidir.

Yeniden başlatma iptal edilirse `codenomad.inspect` ile `targets: true` kullanarak açık pencereleri listeleyin, ardından istediğiniz pencereyi `target` değeriyle inceleyin.

Yerel önizlemeler aynı masaüstü motoru ve profil/yapılandırma kapsamındaki projeler/oturumlar arasında çerezleri, oturum açma bilgilerini ve site depolamasını paylaşır; bunlar güvenilir CodeNomad arayüzünden ayrıdır. Önizlemede siteden çıkış yapmak aynı depoyu kullanan diğer önizlemeleri etkiler. Belgeler, formlar, oturum depolaması, gezinme geçmişi ve otomasyon bağlantıları her oturuma aittir.

Her masaüstü penceresinde oturum başına en fazla bir yerel önizleme olabilir. Yinelenen bir sekme **Önizleme başka bir sekmede açık** gösterirse, önizlemeyi bulmak için **Sekmeye git**, bu sekmeye taşımak için **Burada aç** seçeneğini kullanın. Aynı sunucuda doğrudan bağlanan yerleşik önizleme sayfayı açık tutar. Yüzen önizleme kayıtlı adreste yerleşik olarak yeniden açılır. Önizlemenin bulunduğu sekmeyi kapatmak canlı sayfayı sonlandırır ve başka bir sekmenin önizlemeyi açmasına olanak verir.

Aynı oturumun önizlemesi birden çok pencerede açıksa otomasyon önce erişilebilir bir sayfayı, sonra etkin bir önizlemeyi, son olarak da en son kullandığı pencereyi tercih eder.

Proje masaüstü uygulamasına bağlıyken ajanlar OpenCode'un tarayıcı araçlarıyla (2.4.2 veya üzeri) kendi oturumlarının önizlemesini açabilir, sayfalarda gezinebilir ve anlık görüntü alabilir. Proje veya konuşma değiştiğinde önizleme aynı sayfayı korur. Windows'ta giriş ve PNG yakalama arka planda da çalışır. WebView2, önizleme gizliyken bir işlemi reddederse tekrar denemeden önce önizlemeyi gösterip sayfayı inceleyin. Yerel bir önizlemede OpenCode WSL'de çalışsa bile `localhost` bu bilgisayarı ifade eder. Kayıtlı uzak projenin önizlemesi o projenin sunucusundan geçer; burada `localhost` uzak sunucudur.

Ajan önizlemede işlem yapmadan veya ekran görüntüsü almadan önce bir anlık görüntü alır. Önizleme değişirse komut başka bir önizlemeyi kullanmak yerine durur.

Windows'ta ajan, dosya seçme penceresini açmadan `browser.files.upload` ile gömülü önizlemedeki bir forma dosya ekleyebilir. Araç, OpenCode'un çalıştığı bilgisayardan en fazla sekiz dosya (toplam 5 MiB) kabul eder ve bu dosyaları okuma izni gerektirir.

| İstemci | Önizleme uygulaması | Ajan tarayıcı otomasyonu | Mobil ön ayarlar |
| --- | --- | --- | --- |
| Windows masaüstü | Gömülü WebView2 önizlemesi; indirmeler, iletişim kutuları ve yazdırma | Açma, gezinme, anlık görüntü, yerel giriş, PNG yakalama ve dosya alanından yükleme. JavaScript (`browser.evaluate`) doğrudan önizlemelerde kullanılabilir. | Android/Chromium kimliği, dokunma ve piksel yoğunluğu emülasyonu |
| macOS ve Linux masaüstü | Gömülü WKWebView (macOS) veya WebKitGTK (Linux, X11 penceresi gerekli) önizlemesi; indirmeler; Linux'ta iletişim kutuları ve yazdırma | Açma, gezinme, anlık görüntü ve betikle seçim. Yerel fare ve klavye girişi, PNG yakalama, dosya yükleme ve JavaScript değerlendirmesi desteklenmez. | WebKit mobil kimliği ve CSS görünümü; yerel yoğunluk/giriş sınırları |
| Android uygulaması | Gömülü Android WebView önizlemesi | Yerel masaüstü önizleme hedefi yok | Kullanılabilir önizleme alanına sığar |
| Web tarayıcısı / uzak görünüm | Alternatif iframe görünümü | Yerel masaüstü önizleme hedefi yok | Yalnızca boyutlar |

Önizleme araç çubuğunda **Yorum modu**nu açın (masaüstü ve web önizlemelerinde kullanılabilir), sayfada bir öğe seçin, notunuzu yazın ve konuşma taslağına eklemek için **Yorum ekle**yi seçin. Tarayıcı görünümünde iframe yerleştirmeyi engelleyen siteleri harici bir tarayıcıda açın.

Masaüstünde yeni sekmeler aynı önizlemede açılır. **Geri** önceki sayfaya döner. Doğrudan web önizlemesinde oturum açma gibi açılır pencereler ve bir aracının açtığı ek URL’ler, kendi tarayıcı sekmesi kimliğine sahip ayrı yüzen alt pencerelerde (oturum başına en fazla sekiz adet) açılır; böylece ilk sayfadaki form bilgileri korunur. Ana önizlemeyi kapatmak alt pencerelerini de kapatır. Uzak önizlemeler ve SideCar’lar tek görünümde kalır. Windows’ta site tarafından başlatılan açılır pencereler ve yeni sekme istekleri için kullanıcı hareketi gerekir.

Yazılan veya geri yüklenen adresler kimlik bilgisiz HTTP(S) ile sınırlıdır; siteler boş ve aynı kökenli blob belgeleri de açabilir. Dosya ve uygulama şemaları engellenir. Masaüstü önizleme indirmeleri, indirme klasörüne kaydedilir ve mevcut dosyalar korunur; sonucu elle açın. Android’de uzak önizlemeler indirmeleri engeller; kısıtlanmamış önizleme uygun indirme adreslerini sistemde açılmak üzere iletir. Kamera, mikrofon, konum ve bildirimler reddedilir; sınıflandırılmış izinler onay ister, bilinmeyen istekler hata gösterir. Windows ve Linux'ta önizlemeler sayfanın `alert`, `confirm` ve `prompt` iletişim kutularını ve yazdırmayı destekler.

İlgili CodeNomad penceresini kapatmadan veya yeniden yüklemeden önce sayfadaki çalışmanızı kaydedin.

## Altı görünüm alanı şablonundan birini seçin {#templates}

1. Önizleme araç çubuğundaki kompakt **Viewport boyutu** tetikleyicisini açın (geçerli cihaz simgesi ve ok olarak gösterilir).
2. İşaretçiyle veya ok tuşları ve Enter ile listeden hazır ayar seçin (`Escape` listeyi kapatır ve odağı geri verir). İstediğiniz yöne göre dikey veya yatay hazır ayarı seçin.
3. Masaüstü önizlemelerinde mobil öykünmeye girerken, değiştirirken veya çıkarken yeniden yükleme beklenir.

- **Duyarlı viewport** kullanılabilir önizleme alanını kullanır.
- **Masaüstü viewport'u (1440 x 900)**
- **Tablet viewport'u (768 x 1024)**
- **Tablet yatay (1024 x 768)**
- **Mobil viewport (390 x 844)**
- **Mobil yatay (844 x 390)**

Windows’ta mobil hazır ayarlar önizlemeye Android/Chromium kimliği, yön, dokunma ve DPR 2,75 uygular. macOS ve Linux’ta mobil WebKit kimliğini uygular ve CSS görünüm alanını uygulamanın yakınlaştırmasından bağımsız ayarlar; yerel yoğunluk ve giriş sınırları geçerlidir. Üç platformda da mobil benzetim açıldığında, değiştiğinde veya kapandığında sayfa yenilenir. Tarayıcı iframe’inde yalnızca boyut değişir. Bu profiller yerleşim için referans sağlar; telefon klavyeleri, sistem çubukları ve mobil işletim sistemi metin ayarlarını kapsamaz. Hazır ayarı değiştirmeden önce sayfadaki çalışmayı kaydedin.

## SideCar kaydedin {#register-sidecar}

1. Web aracını CodeNomad arka ucunun ana bilgisayarında ayrı olarak başlatıp `127.0.0.1:<port>` adresinde dinlemesini sağlayın.
2. **Ayarlar → SideCars** öğesini açın. **Ad** ve **Port** öğesini girin; türetilen **Temel yol** öğesini (`/sidecars/<id>`) kontrol edin.
3. **Protokol** öğesini yukarı akış hizmetiyle eşleşecek şekilde ayarlayın ve **Ön ek modu** öğesini seçin.
4. **SideCar ekle** seçeneğini, ardından çalışan hizmetin yanındaki **Önizlemeyi aç** seçeneğini kullanın. [proje sekmeleri](projects.md#open-project).

SideCar’lar, kayıtlı bir sunucuda çalışsalar bile açıldıkları cihazın **Son sekmeler** listesinde görünür.

| Seçim | Kesin etki |
| --- | --- |
| HTTPS (varsayılan biçim) | CodeNomad, `https://127.0.0.1:<port>` olarak yukarı akışa bağlanır. |
| HTTP | CodeNomad hizmete `http://127.0.0.1:<port>` üzerinden bağlanır. Genel CodeNomad bağlantısı kendi TLS ayarını korur. |
| Ön eki çıkar (varsayılan) | `/sidecars/<id>/path`, `/path` olarak üst hizmete iletilir. |
| Ön eki koru | `/sidecars/<id>/path` değişmeden yukarı yönde iletilir. Hizmetin kendi temel yolunu eşleşecek şekilde yapılandırın. |

Kayıt, istemcilerin paylaştığı sunucu yapılandırmasıdır; hizmeti yüklemez veya başlatmaz. Port, görüntüleyen dizüstü/telefon üzerinde değil, arka uç ana bilgisayarındadır. Kaydı kaldırmak ayrı başlatılmış süreci durdurmaz. Sekmeyi kapatmak da durdurmaz.

Erişilemiyorsa sunucudaki işlemi ve bağlantı noktasını denetleyin. HTML yükleniyor ama kaynaklar veya WebSocket bağlantıları çalışmıyorsa aracın temel yolunu ve önek modunu kontrol edin. Kaydı düzeltmek için **Ayarlar → SideCars** bölümündeki mevcut SideCar satırında **Düzenle** seçeneğini kullanın. Kaynak hizmeti geri döngü adresine bağlı tutun. SideCar uygulamaları, sunucu hesabının yetkileriyle terminal veya dosya erişimi sunabilir; kullanıcılarına ve yapılandırmalarına güvendiğinizden emin olun.

SideCar, korumalı alana alınmış bir önizleme değil, CodeNomad'ın güvenilir bir uzantısıdır: sayfası CodeNomad'ın kendi kaynağıyla (origin) çalışır, bu nedenle betikleri oturum açmış erişiminizle CodeNomad'ı kullanabilir. Yalnızca koduna güvendiğiniz hizmetleri kaydedin. CodeNomad kendi oturum açma çerezlerini hizmete iletmez; hizmetin kendi çerezleri ise korunur.

SideCar sayfaları (`/sidecars/`) ve WebSocket bağlantıları varsayılan olarak ana makinenin geri döngü adresini kullanır. Bunları başka bir cihazdan açmak için ana makinede **Ayarlar → SideCars** bölümünde **SideCars'ı HTTPS üzerinden aç** seçeneğini açın ve [doğrudan HTTPS ile eşleştirilmiş bir tarayıcı](remote-control.md#direct-https) kullanın. [Uzaktan Kontrol tüneli](remote-control.md#remote-surface) bu sayfaları ve WebSocket bağlantılarını engeller. Eşleştirilmiş cihazlar kayıt API’sini (`/api/sidecars`) kullanmaya devam edebilir. Web önizlemeleri (`/previews/`) kendi erişim belirteçlerini kullanır ve etkin oldukları sürece erişilebilir.

Boş bir sekmede **Gözat → SideCars**, ana bilgisayarın ayarlarını açar. **Sunucu** ile bilgisayarı değiştirip o bilgisayarda SideCar ekleyebilir, düzenleyebilir veya silebilirsiniz. Uzak SideCar’lar CodeNomad’a veya çerezlerine erişimi olmayan yalıtılmış önizleme sekmelerinde açılır.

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
