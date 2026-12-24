# Sorular ve izinler

OpenCode soruları, Formları ve izin istekleri, konuşma dökümündeki bekleyen araç kartlarında değil, ileti düzenleyicisinin hemen üstündeki istek panelinde yanıtlanır.

## İsteği bulun ve kaynağını kontrol edin {#request-dock}

1. **Girdi Gerekiyor** / **İzin Gerekiyor** durumundaki konuşmayı seçin veya istek panelini yerinde açmak için proje istek rozetini tıklayın.
2. Genişletmeden veya yanıtlamadan önce istek türünü, konuşma başlığını ve kaynağını okuyun.
3. Birkaç istek beklemede olduğunda **Önceki istek** / **Sonraki istek** öğesini kullanın. **Sohbeti görüntüle** öğesini yalnızca kaynağına gitmek istiyorsanız kullanın.

| Kaynak | Anlam ve davranış |
| --- | --- |
| Açık konuşma | İsteği normal biçimde genişletilebilir |
| **Kaynak: …** üst konuşması belirtilen alt ajan | Açık konuşmanın özyinelemeli alt konuşması yerel bağlamdır; üst konuşma bilgisi görünür kalır |
| Diğer konuşma | Kompakt bir önizleme olarak başlar; Mevcut görüşmeden ayrılmadan yanıtlamak için açıkça genişletin |
| Proje isteği / Hizmet isteği | Formun sahibi olan bir konuşma bulunmayabilir; uydurma konuşma bağlantısı gösterilmez |

**İstekleri daralt** içeriği gizler; hiçbir şeyi reddetmez, iptal etmez veya yanıtlamaz. Genişletilmiş düzenleyici, kayıtlı boyut veya taslağı değiştirmeden ileti düzenleyicisini geçici olarak en düşük yüksekliğe indirir. İçerik sabit yanıt eylemlerinden bağımsız kaydırılır.

## Soruları ve Formları yanıtlayın {#answer-questions-forms}

1. Amaçlanan isteği genişletin ve alanlarını doldurun veya sunulan seçenekleri seçin.
2. Bir seçim alanı özel yanıtlara izin verdiğinde kendi yanıtınız için ek bir alan gösterilir. Tek seçimli yerel bir soruda bu alan birden çok satıra genişler ve satır sonlarıyla virgülleri yazıldığı gibi korur. Çoklu seçim alanında özel değerleri virgülle ayırın. Gerekli tüm soruları yanıtlayın.
3. **Gönder** öğesini seçin; **İptal** öğesini yalnızca yerel iptali istediğinizde bir soru veya Form için kullanın.

Ajanların yerel soruları, konuşmalarının ileti dizisinde **Doğrudan** bölümünde de görünür: aynı alanları orada doldurup **Gönder** öğesini seçin. Bir yerde yanıtlamak veya iptal etmek soruyu her iki yerde de kapatır. CodeNomad sunucusu durdurulmuşken sorulan bir soru yalnızca konuşmadaki istek alanında görünür.

Genişletilmiş yerel bir soruda metin alanları dışındayken `1`–`9` bir seçenek seçer: tek sorulu tek seçimde rakam hemen gönderir, çoklu seçimde seçeneği açıp kapatır ve sonraki numara özel yanıt alanına odaklanır. `Shift+Enter` göndermeden seçer veya değiştirir; `Enter` ilerler ya da her sorunun yanıtı olduğunda gönderir. Tek seçimli bir sorunun özel yanıt alanında `Enter` ve `Shift+Enter` yeni satır ekler, `Ctrl+Enter` / `Cmd+Enter` ise herhangi bir alandan gönderir. Bir soru geldikten, değiştikten veya yeniden açıldıktan sonraki 800 ms boyunca klavyeyle gönderme yoksayılır; panel içinde daha önce bilinçli bir etkileşim yapılırsa bu koruma erken kalkar. İşaretçi kontrolleri, izinler ve diğer Formlar değişmeden kalır.

Yerel soru metinleri 10.000 karaktere kadar salt okunur basit Markdown (vurgu, listeler, alıntılar, satır içi kod ve düz kod blokları) olarak gösterilir; etkileşimli bağlantılar, onay kutuları veya harici medya olmadan düz metin olarak seçilip kopyalanabilir. Bağlantı, görsel, tablo, ham HTML, diyagram içeren veya daha uzun metinler eksiksiz düz metin olarak gösterilir; diğer Formlar düz metin olarak kalır.

Kısmi yanıtlar ve ret taslakları çalışan istemcide kuyruk yenilemeleri ve konuşma değişimleri boyunca korunur. Bunlar gönderilmiş karar veya istemci verileri temizlendikten sonra kurtarma garantisi değildir.

Bazı Formlar, tarayıcı akışı için **Harici formu aç** sağlar. Açılan sayfayı başarılı bir yanıt olarak değerlendirmek yerine isteğin talimatlarını izleyin ve durumuna geri dönün. Rastgele sağlayıcı/yetkilendirme Formlarının mutlaka konuşma eserleri olması gerekmez.

Tamamlanan OpenCode soru araçları geçmişte soruyu, seçili yanıtı, seçenek açıklamalarını ve özel metni aynen gösterir. **Diğer seçenekler** seçilmeyen alternatifleri erişilebilir tutar. Bu tamamlanmış sonuçlar canlı istek panelinden ayrıdır.

## Bir izni onaylama veya reddetme {#permission-decisions}

1. İstenen işlemi, kaynakları ve **İstenen diff** öğesini okuyun. Hangi görüşmenin kararı alacağını kontrol edin.
2. İsteğe bağlı olarak bir reddi veya daha güvenli bir alternatifi açıklayan geri bildirimi girin.
3. **Bir Kez İzin Ver** veya **Reddet** seçeneğini kullanın. İstek onayın kaydedilmesine izin veriyorsa **Her Zaman İzin Ver** gösterilir.

| Seçim | Yerel etki | Güvenlik sınırı |
| --- | --- | --- |
| Bir Kez İzin Ver | Bu izin isteğini onaylıyor | İlgisiz gelecekteki operasyonlar için genel onay değil |
| Her Zaman İzin Ver | Geçerli oturum bağlamında eşleşen istekler için OpenCode kalıcı onay seçimini gönderir | CodeNomad veya işletim sistemi genelinde güven anahtarı değildir; yetkilendirilen kaynağı/deseni inceleyin |
| Reddet | İsteğe bağlı geri bildirimle isteği reddeder | Bu istekten önce gerçekleştirilen işi geri almaz |

İzin onayı aracın hemen çalışmasını sağlayabilir. İstenen içerik doğrulanamadığında fark ve okuma sınırları ya da kaynak kimliği denetimleri onayı engelleyebilir. Onaylamadan önce yenileyip asıl isteği inceleyin.

Başka bir istemci isteği sonuçlandırırsa istek buradan kaybolabilir. Zaman aşımından veya başarısız bir yanıttan sonra tekrar yanıt vermeye karar vermeden önce kesinti panelinin bekleyen isteği güncellemesini bekleyin.

### Korumalı otomasyon ve yayınlama ayrıntılarını inceleme {#protected-permission-details}

Gözetimsiz zamanlanmış otomasyonlara ve yapı yayınlamalarına yönelik korumalı istekler, siz incelemeyi talep edene kadar yalnızca özetlerini (işlem, kaynaklar ve varsa **Her Zaman İzin Ver kapsamı**) gösterir. İsteğe bağlı olarak tam ayrıntıları almak için paneli genişletin ve **Ayrıntıları yükle** (yükleme hatasından sonra **Yeniden dene**) düğmesini seçin. Paneli daraltmak, başka bir isteğe geçmek, yenilemek, çevrimdışı olmak veya reddetmek yüklenen ayrıntıları temizler.

- **Gözetimsiz otomasyonlar**, **Gözetimsiz zamanlanmış çalıştırma** göstergesini, **Otomasyon** adını, **Tetikleyici** zamanlamasını (`at`, `every` veya `cron`, tanımlıysa saat dilimiyle birlikte) ve tam **Shell komutu** ya da tam **Kod** ile bildirilen tüm **Araçlar** listesini gösterir. Uzun komutlar veya kodlar sayfalara bölünür (**Önceki sayfa** / **Sonraki sayfa**) ve herhangi bir **İstenen diff** bölümünden ayrı olarak kendi **Komutu kopyala** / **Kodu kopyala** eylemine sahiptir. Komuta, koda, uzun araç listesine veya diff alanına odaklanmak için `Tab` tuşuna basın; görüntülenen sayfayı ok tuşlarıyla veya `Page Up`/`Page Down` ile kaydırın.
- **Yapı yayınlamaları**, **Görünürlük** (**Yerel**, **Özel** veya **Herkese açık**), **Başlık**, **Sağlayıcı** ve **Hedef** bilgilerini gösterir.

Ayrıntılar yüklendiğinde **Bir Kez İzin Ver** ve **Her Zaman İzin Ver** kullanılabilir olur. Komut, kod veya diff birden fazla sayfaysa önce son sayfaya gidin ya da metnin tamamını kopyalayın. Ayrıntılar kullanılamadığında yalnızca isteğe bağlı geri bildirimle **Reddet** kullanılabilir.

## İzin makbuzlarını okuma {#permission-receipts}

1. Yerel araç kartları gizlenmiş olsa bile, ilgili konuşma dökümü içeriğinin yanında **İzin kararları** öğesini arayın.
2. Kaynak mesajı olmayan kararlar için **Oturum izin kararları** öğesini açın.
3. Bir sayfa hiç makbuz eklemese bile düğme göründüğü sürece **Daha fazla karar yükle** seçeneğini kullanmaya devam edin. Okuma hatasından sonra **Yeniden dene** seçeneğini kullanın.

Makbuzlar bilinen istekleri ve kaynakları, doğrulanmış kararı ve varsa gerekçeyi ve kararın kaynağını kaydeder. **CodeNomad'da verilen karar** ve **Otomatik karar** bu kaynaklara atfedilen yanıtları belirtir. **Yerel karar** OpenCode’da gözlemlenen bir izin yanıtını kaydeder.

Karar kayıtları OpenCode mesajı veya izin kuralı düzenleyicisi değil, salt okunur CodeNomad açıklamalarıdır. OpenCode tam geçmiş araması, mesaj kopyalama ve dışa aktarmaya dahil edilmezler. CodeNomad çevrimdışıyken kaçırılan kararları yeniden kuramazlar; başarılı araç sonucu eksik kaydın yerine geçmez. Oturumun silinmesi karar kayıtlarını da kaldırır.

## Konuşma izin modu {#conversation-mode}

Bir konuşma seçin, **Durum → İzinler** bölümünü açın ve bir moda tıklayın. Kapalı bölüm bilinen son modu gösterir.

- **Özerk** — OpenCode’un izin kurallarını uygular.
- **Denetimli** — Ajan dosyaları değiştirmeden veya kabuk komutlarını çalıştırmadan önce onay ister. Bu işlemlere ilişkin genel, proje ve konuşma yasakları geçerli kalır; izin veren kurallar onay isteğine dönüşür. OpenCode’a kaydedilen **Her Zaman İzin Ver** onayları, eşleşen istekler için geçerli kalır.

Her iki mod da OpenCode’un oturum kurallarını kullanır. Aynı hizmette aynı konuşmayı açtığınızda bu kurallar OpenCode’un terminal arayüzünde de geçerlidir. **Özerk** moda dönmek yalnızca denetim için eklenen kuralları kaldırır. OpenCode yapılandırma dosyaları değişmez. CodeNomad hiçbir modda istekleri otomatik olarak onaylamaz.

**Denetimli** modunda okumalar, proje dışına erişim ve MCP araçları kendi kurallarına uyar. Açık isteklerde, oluşturuldukları sıradaki kurallar geçerli kalır.

Bir alt ajanda **İzinler**, kök konuşmanın modunu gösterir ve değiştirir. Mod değişince mevcut alt ajanlar kurallarını korur. Bir alt ajan başka bir alt ajan başlattığında, yeni ajan doğrudan üst ajanının kurallarını kopyalar.

Çatallanan konuşma kaynak konuşmanın kurallarını kopyalar ve kendi modu vardır. CodeNomad hangi kuralların kaldırılacağını doğrulayamazsa kurallar korunur ve mesaj göndermeye devam edebilirsiniz.

Mod doğrulanmadıysa **İzinleri yeniden yükle** seçeneğini kullanın. Başlangıç modunu seçmek için [Yeni konuşmalar için özerk izinler](settings.md#new-conversation-permissions) bölümüne bakın.

## Kayıtlı Her Zaman İzin Ver kurallarını görüntüleme {#saved-rules}

Projenin kayıtlı **Her Zaman İzin Ver** onaylarını salt okunur olarak incelemek için **Durum → İzinler** bölümünü açın ve **Her Zaman İzin Ver kuralları** öğesini genişletin. Bu görünüm, hiçbir konuşma seçili olmasa bile açık her projede çalışır.

- Liste yalnızca **Her Zaman İzin Ver kuralları** genişletildiğinde yüklenir. Daraltmak, sürmekte olan okumayı iptal eder. Yenilemek için **Kayıtlı kuralları yeniden yükle** (hata sonrasında **Yeniden dene**) düğmesini kullanın.
- Bir konuşma bağlı bir worktree içindeyse CodeNomad ana çalışma kopyasına düşmek yerine doğrudan o worktree’nin kayıtlı kurallarını okur.
- **Bu proje için kayıtlı kural yok.** yalnızca doğrulanan boş bir yanıttan sonra görünür. Erişim reddi, kimlik doğrulama hatası, sunucu desteğinin olmaması, kapatılmış proje, boyut sınırını aşan liste ve okuma hataları ayrı durumlar olarak gösterilir ve önceden gösterilen kuralları temizler.

## Eksik veya eski istekleri kurtarma {#request-recovery}

1. Bağlantı göstergesini kontrol edin ve aynı arka uca/projeye yeniden bağlanın.
2. Kurtarmanın bekleyen yerel istekleri uzlaştırmasına izin verin; Kapsamın eksik olması durumunda bilinen talepler ve taslaklar korunur.

Geçici kurtarma hataları bildirim oluşturmadan arka planda yeniden denenir. Dahili OpenCode eklentisi bekleyen istekleri listeleyemezse, kurtarma başarılı olana kadar tarayıcı sekmesinde arka uç başına yalnızca bir bildirim gösterilir.

Eksik bir yanıt, yetkili bir boş kuyruk değildir ve eksik eklenti bildirimi bir istemin, yanıtın veya onayın tekrarlanmasına izin vermez. Yapılandırmanın yeniden yüklenmesi yerel Formları/izinleri iptal edebilir; bunu rutin bir istek yenileme düğmesi olarak kullanmayın. Bkz. [Sorun Giderme](troubleshooting.md) ve [OpenCode kurulumu](opencode.md).
