# Görevler

Bir Görev; hedefi, koordinatör konuşmasını, işleri ve sonuçlarını birlikte tutar. Sağ panelde **Görevler** bölümünü açın.

Geçerli çalışma alanı destekliyorsa **Görevler** sekmesi görünür. Liste yüklenemezse **Yeniden dene** seçeneğini kullanın.

## Görevleri gösterme veya gizleme {#activation}

**Sağ paneli özelleştir** menüsünde **Görevler** kutusunu işaretleyerek sekmeyi gösterin veya işareti kaldırıp onaylayarak gizleyin. Bu işlem, bağlı CodeNomad sunucusunda Görevleri de kapatır: ajanlar Görev araçlarını kaybeder ve yeniden işaretleyene kadar hiçbir tur veya zamanlanan çalıştırma başlamaz. Bu sırada kaçırılan çalıştırmalar daha sonra bir kez yapılır. Hiçbir şey silinmez veya duraklatılmaz. Değişiklik başarısız olursa sekme için seçtiğiniz görünürlük korunur. **Sıfırla** yalnızca düzeni değiştirir.

## Görev oluşturma {#create}

Eşleştirilmiş istemciler aynı form ve denetimleri kullanır.

Formu açmak için **Görev oluştur** seçeneğini kullanın. **Oluştur** veya **İptal** seçilene kadar form ağaç görünümünün yerini alır. Oluşturma onaylanırsa görev seçilir; reddedilirse form düzenlenebilir.

Alt ajan veya zamanlanmış çalıştırma dahil, projenin herhangi bir konuşmasındaki ajandan ayrı, tek seferlik veya zamanlanmış bir Görev hazırlamasını isteyin. Konuşması değişmez; varsayılan olarak yeni bir koordinatör konuşması oluşturulur. İlgili CodeNomad arka ucunu kullanılabilir tutun. **Otomatik başlat**, yeni Görevin ilk başlatılmasına izin verir; kurtarma özgün sonucu okur. Ajanlar, düzenleyicide oluşturduklarınız dahil projenin zamanlanmış Görevlerini listeleyebilir, kaydedebilir, duraklatabilir, sürdürebilir ve silebilir. Doğrulanmamış işlem, salt okunur durum sorgusu için özgün isteğini saklar.

### Yapılandırma {#saved-briefs}

Ajanlar, projeye ait her konuşmadan sizin oluşturduklarınız dahil tüm Görevleri okuyabilir. Salt okunur görünümler işleri, sonuçları, temizliği, zamanlanmış çalıştırmaları ve kaynak seçeneklerini kapsar; görüntülemek işi başlatmaz veya yeniden denemez.

Ajanlar ayrıca zamanlamayı tanılayabilir, açık OFF durumunu koruyarak ayarları hazırlayabilir ve doğrulanmış kısmi düzenlemeyi özgün istekle sürdürebilir.

Tek seferlik Missions için ajanlar başlatabilir, sürdürebilir, mevcut adımdan sonra duraklatabilir, hemen kesebilir, durdurabilir, düzenleyebilir, silebilir, hata sonrası koordinasyonu sürdürebilir veya eksik rapor isteyebilir. Sizin oluşturduğunuz Missions da panelle aynı kabul ve revizyon kontrollerine tabidir. Açıkça başka bir seçenek belirtilmedikçe silme işlemi, yönetilen oturumları silme tercihinizi kullanır. Onaylanmamış kontroller ve temizlik özgün kimliklerini korur; ajanlar, doğrulanmış kısmi bir işlemi açıkça sürdürmeden önce kayıtlı durumu okur.

**Yapılandırma**, kayıtlı hedefi, notları, rehberi ve profilleri yükler; adı düzenlenebilir başlık olur. Alanları kontrol edin.

Ajanlar yapılandırmaları okuyabilir, kaydedebilir, değiştirebilir veya yeniden adlandırabilir, kaldırabilir ve onarabilir; mevcut bir Görevin talimatlarını da kaydedebilir. Ayrıca genel veya rehbere özel profil varsayılanlarını değiştirebilir, devralmayı geri getirebilir, geçersiz tercihleri sıfırlayabilir ve görev konuşmalarını silme tercihini değiştirebilir. Kitaplık ve bu tercihler CodeNomad profilinin tüm projelerinde geçerlidir. Projenin alt ajan derinliği, boş yapılandırma bloğunun onarımı dahil 1–10 veya **Devral** seçeneğini destekler. Her değişiklik son okunan değeri denetler ve sonradan yapılan insan düzenlemelerini korur.

Altta **İptal** ve **Oluştur** yanındaki **Yapılandırmayı kaydet**, yeniden kullanılabilir bir yapılandırmayı adlandırır ve kaydeder. **Otomatik başlat** seçimini de içerir; zamanlama ayrıca seçilir. Görevler görünümündeki dişliyle **Ayarlar** bölümünü açın, ardından kayıtlı yapılandırma kitaplığı için **Görevler** seçeneğini seçin. Yapılandırmayı kaldırmak mevcut görevleri ve konuşmaları korur.

Kayıtlı bir yapılandırmayı değiştirmek için adını kullanıp **Değiştir**’i seçin. Aynı adı taşıyan birden fazla yapılandırma varsa önce değiştirmek istediğinizi yükleyin. Kitaplıkta yer olduğu sürece yeni ad ayrı bir kopya kaydeder.

### Hedef, Başlık ve Notlar {#mission-instructions}

- **Hedef**: İstenen sonuç ve nasıl doğrulanacağı.
- **Başlık**: Ağaçta görünen ad. Boş bir görevde hedefin ilk cümlesinden en çok 60 karakter alınır; değiştirilebilir.
- **Notlar**: Ajanlar için isteğe bağlı bağlam, kısıtlar veya ek talimatlar.

### Seçenekler ve rehber {#playbooks}

**Rehber**, koordinatörün çalışma yöntemini seçer; roller ve aşamalar [Rehberler](playbooks.md) sayfasındadır. Seçenekler: Esnek görev, Hata ayıklama, Keşif, Ürün teslimi, İki modeli karşılaştır.

Yerel izinler geçerlidir. Commit, push, pull request ve iş takip sistemi değişiklikleri için Hedef veya Notlar içinde o eylem açıkça istenmelidir.

### Alt ajan derinliği {#profiles}

**Alt ajan derinliği**, projenin tüm OpenCode konuşmalarını etkiler. **Devral** veya 1–10 seçimi hemen kaydedilir. Etkin derinlik ve izinler gözlenen yapılandırmaya bağlıdır. Devralınan etkin derinlik biliniyorsa seçici **Devral ({depth})** gösterir.

Alt ajan derinliği bilgileri etkin kaynağı **OpenCode yapılandırma dosyası:** altında gösterir.

Proje derinliği kaydetmek, alt ajanların bu derinlikte kendi işlerini devretmesine de izin verir ve desteklenen diğer dosya General kısıtlamalarından öncelikli olur. **Devral** eklenen kuralı kaldırır. Kaydetmek OpenCode'u yeniden yüklemez ve çalışan konuşmaları değiştirmez.

### Ajanlar ve modeller {#agents-models}

Her rol için bir **Ajan** / **Model** / **Düşünme** satırını düzenlemek üzere **Ajanlar ve modeller** bölümünü genişletin. Bölüm daraltıldığında da özet seçilen seçenekleri gösterir. Oluşturma, **Ayarlar → Görevler** varsayılanlarıyla başlar; formdaki değişiklikler bu göreve uygulanır.

**Tüm görevler** veya belirli bir rehber için varsayılanları belirleyin. Her değişiklik hemen kaydedilir. Model listeleri konuşmadaki seçicinin görünürlük ve favori ayarlarını izler; liste dışında kalan kayıtlı model seçili kalır.

**İki modeli karşılaştır**, A ve B için farklı modeller gerektirir; yalnızca Düşünme farkı yetmez. Hakem ayrıca seçilmezse koordinatörün modelini kullanır. A veya B'nin hakem olması yanlılık yaratabilir.

[Görevi zamanlamak](missions.md#native-scheduling) için koordinatöre ve rehberdeki her role açıkça bir ajan ve model seçin.

### Otomatik başlat {#automatic-start}

**Otomatik başlat**, Zamanlama dışındadır ve varsayılan olarak kapalıdır. Kapalıyken görev duraklatılmış oluşturulur ve daha sonra ▶ ile başlatılır. Açıkken oluşturma doğrulanınca olağan kontroller ve otomatik zamanlama hazırlığıyla başlatma istenir.

Tek seferlik bir görevin otomatik başlangıcı doğrulanmazsa yeniden denemeden önce oluşturulan görevde **Durumu denetle** seçeneğini kullanın.

### Koordinatör özerkliği {#coordinator-goal}

Görevler işler ilerledikçe tur sınırı olmadan sürer. Koordinatör alt görev raporlarını bekler ve ilerleme olmayan beş turdan sonra duraklar. Görev kontrollerinden devam edin. Yalnızca zamanlanmış alt görevleri kalan bir görev, yeni tur olmadan etkin kalır.

## Zamanlama {#daily-schedules}

Yinelenen bir zamanlaması veya olayı olan görev listede tek satır olarak kalır: her başlatma, aynı koordinatör konuşmasında öncekinin yerini alır ve önceki hâlâ etkinken bekler. Ayrıntısında **Şu durumda başlat**, **İstenen durum**, sonraki uyanma veya denetim, **Başlatılan geçişler** ve **Önceki çalıştırmalar** (en fazla 20 önceki başlatmanın tarihi ve sonucu; kaydedildiyse başarısız çalıştırmaların altında nedeni) görünür. **Otomatik başlat** kapalıyken duraklatılmış olarak oluşturulur. **Seçili görevi düzenle** panel içinde bir düzenleyici açar; sonraki başlatmada kaydedilen değişiklikler kullanılır. **Seçili görevi sil…** önce zamanlamasını kaldırır. Görevi duraklatmak, sürdürmek veya durdurmak için [araç çubuğundaki düğmeleri](#controls-recovery) kullanın.

### Ölçütler {#native-scheduling}

Oluşturma formunda **Şu durumda başlat** altında **Zamanlama** seçeneğini seçin. İlk ölçüt **Zamanlama** olur ve başlangıçta **Her gün** `09:00` (**Cron ifadesi** alanında `0 9 * * *`) ayarlanır.

**Cron ifadesi** alanını doldurmak için bir yineleme kısayolu (**Her gün**, **Her N saatte**, **Her N dakikada**, **Seçilen hafta günleri** veya **Her ayın belirli günü**) seçin ya da **Cron ifadesi** alanını doğrudan düzenleyin (**Gelişmiş (cron)**). **Her ayın belirli günü**, seçilen günün bulunmadığı ayları atlar. Zamanlama için **Kayıtlı saat dilimi (IANA)** her zaman gösterilir; başlangıçta algılanan yerel saat dilimi, algılanamazsa `UTC` kullanılır. **Bir kez, belirli tarihte**, görevi girilen **Tarih** ve saatte, zamanlamanın saat diliminde yalnızca bir kez başlatır; bir olay koşuluyla birleştirilemez.

**Ölçüt ekle** yeni bir zamanlama satırı ekler. **Zamanlama** ile olay ölçütleri arasında seçim yapmak için satırın tür seçicisini kullanın; tür değişince o satırın alanları sıfırlanır. Satırları ↑ ve ↓ ile sıralayın, çöp kutusu düğmesiyle kaldırın. En az bir ölçüt bırakın.

CodeNomad sunucusu çalıştığı ve OpenCode kullanılabilir olduğu sürece zamanlama çalışır.

### Olaylar ve birleşimler {#scheduling-conditions}

**Depo etkinliği** için sağlayıcı düğmesiyle GitHub, GitLab ve Gitea arasında; olay düğmesiyle açılan veya birleştirilen çekme/birleştirme istekleri ve yeni sorunlar arasında geçiş yapın. **Git** alanına ana makine adını, **Depo** alanına `owner/repository` yazın. **Yazar (isteğe bağlı)** alanı `dependabot[bot]` gibi adları kabul eder.

Denetimler tüm pencereler kapalıyken de CodeNomad sunucusunun çalıştığı bilgisayardaki `gh`, `glab` veya `tea` aracını kullanır. Herkese açık depolara anonim erişilebilir; kendi barındırdığınız hizmet için o ana makinede CLI ile oturum açın. Yeni çekme istekleri, sorunlar, bildirimler ve Dependabot uyarıları için ayrı GitHub ölçütleri vardır. Bildirim ve uyarı denetimleri, [bildirim erişimi](https://docs.github.com/en/rest/activity/notifications) veya [uyarı okuma izni](https://docs.github.com/en/rest/dependabot/alerts) ile oturum açılmış `gh` kullanır. Okunma durumu korunur; giderilen veya kapatılan uyarılar da dahil edilir. Hesap genelindeki bildirimleri izlemek için **GitHub deposu (isteğe bağlı)** alanını boş bırakın.

**Yerel dalda yeni commit'ler** için **Depo** alanına yerel depo klasörünü, **Dal** alanına dal adını yazın. **Uzak dalda yeni commit'ler** için düğmeyle sağlayıcıyı seçin, ardından **Git**, **Depo** (`owner/repository`) ve **Dal** alanlarını doldurun. **Belirtilen dosyalar değişir** için **Göreli dosya yolları (satır başına bir tane)** alanına projeye göre tek bir göreli yol girin. Tek satırlı alan, yapıştırılan satır sonlarını kaldırır. Her dosya için ayrı bir ölçüt ekleyin.

- **veya**: Bitişik zamanlamaları veya bitişik olayları birleştirir.
- **eğer**: Zamanlamadan sonraki olaylar koşul olur. Planlanan saatte, o zamanlamanın kayıtlı kontrol noktasından beri bu olaylardan biri değişmiş olmalıdır.

Formda oluşturulan yalnızca olay tabanlı zamanlamalar baştaki tetikleyicileri 15 dakikada bir kontrol eder (kayıtlı zamanlamalar başka bir aralık kullanabilir). İlk planlı kontrol taban çizgisini oluşturur; bu kontrolden önceki değişiklikler başlatma yapmadan taban çizgisinin parçası olur; kontrol noktası bir başlatma tetiklendiğinde ilerler, bu nedenle başarısız bir başlatma aynı olay için yeniden tetiklenmez. Geçişler çakışmaz.

### Sayaçlar ve geçmiş {#scheduling-limits}

**Koordinatör oturumu** varsayılanı **Yeni oturum** seçeneğidir. Programlanmış görev, her başlatmada aynı konuşmayı kullanır. **Mevcut oturum** seçeneğiyle açık çalışma kopyasından uygun bir kök konuşma seçin; görev o konuşmanın Location konumunu kullanır. Her başlatma koordinatör profilini kullanır ve konuşma geçmişiyle izinleri korur. Görev denetimleri o konuşmada zaten süren işi de etkiler. Birden çok görev aynı konuşmayı kullanabilir: orada sırayla çalışırlar. Önceki başlatma hâlâ çalışırken veya duraklatılmışken yeni bir başlatmanın zamanı gelirse, onun bitmesini bekler.

Bir ajandan zamanlamayı kendi geçerli kök konuşmasıyla hazırlamasını isteyebilirsiniz. Geçişler, konuşma boşta kalana kadar bekler.

Düzenleyicinin gösteremediği kayıtlı ilke, açıkça değiştirilene kadar **Kayıtlı zamanlama ilkesi** altında kalır. Bitiş tarihi, başlatma sınırı veya token bütçesi olan kayıtlı bir görev duraklatılmış olarak geri gelir; notlarında artık geçerli olmayan sınırlar yazar.

Hemen başlatılacak bir görev için **Takip edilen konuşmalar** bölümünde **Konuşma ekle** seçeneğini kullanıp bir konuşma seçin. **Başlat** düğmesini kullanmadan önce seçimi değiştirebilir veya × ile kaldırabilirsiniz.

Uzak dal denetimi, yerel fetch yapmadan girdiğiniz depoyu doğrudan okur. Denetimler arasındaki birden çok commit tek bir çalıştırma başlatır.

## Ağaç ve sonuçlar {#tracking}

Şevron, görevin alt işlerini açar veya daraltır. Satıra tıklamak görevi veya işi seçer; seçimle ilgili eylemler başlıkta kalır. İşi olmayan görevde şevron yoktur. **Görevleri filtrele** yüklenen görevleri en yeniden en eskiye doğru filtreler.

Göz simgesi orta okuyucuda **Özet** görünümünü açıp kapatır ve açıkken seçiminizi izler. Koordinatöre gitmek için görevi seçip **Konuşmayı aç** seçeneğini kullanın. Alt iş için o işi seçip varsa **Görevin konuşmasını aç** seçeneğini kullanın. Konuşma modu da seçiminizi izler. Her mod diğerini kapatır. İzlemeyi durdurmak için etkin düğmeye tekrar basın. **Diğer eylemler** (⋯) menüsünde kullanılabilir kesme, yapılandırma kaydetme ve düzenleme komutları yer alır.

Okuyucunun üstündeki **Düğüm görünümü**, görevi bir grafik olarak gösterir: her alt iş için bir düğüm ve her alt işten ona bağlı olanlara bir ok. Başka hiçbir alt işle bağlantısı olmayanlar en sonda yer alır. Görev ilerledikçe düğümler belirir ve durumları değişir. Bir alt işi okumak için düğümüne, bir alt görevin kendi grafiğini görmek için onun düğümüne tıklayın. Bir alt işten **Düğüm görünümü** sizi grafiğe geri götürür. Bu görünüm görevde hiçbir şeyi değiştirmez.

Seçim, genişletilmiş bölümler ve okuyucu her proje sekmesine aittir ve onunla birlikte geri yüklenir. Aynı projeye ait sekmeler farklı raporları okuyabilir veya birinde raporu, diğerinde konuşmayı, dosyayı ya da web önizlemesini tutabilir. Okuyucuyu açmak veya kapatmak yalnızca o sekmeyi değiştirir; Görev çalışmaları ve tamamlanan sonuçların okundu onayları pencere içinde ortak kalır.

Görevler ve seçili görevin alt işleri otomatik yüklenir. Yenileme başarısız olursa önceki liste görünür kalır. Yenilemek için **Yeniden dene** seçeneğini kullanın.

### Renkler ve durumlar {#status-colours}

Bayrak görevin durumunu, şevron işlerin dikkat durumunu gösterir. Yinelenen kayıtta tekrar simgesi bulunur.

| Renk ve şekil | Anlamı |
| --- | --- |
| Kırmızı | Bir soru veya izin isteği yanıtınızı bekliyor. İstek panelini açmak için ilgili görevi veya işi seçin. |
| Sarı | OpenCode’da çalışmanın sürdüğü gözlendi. |
| Turuncu duraklatma simgesi | Siz sürdürünceye kadar duraklatıldı. |
| Turuncu uyarı üçgeni | Kesintiye uğradı; devam etme eylemi kullanılabilir. |
| Yeşil | Bir görev, iş veya başarılı zamanlanmış çalıştırma bu pencerede incelenmeyi bekliyor. |
| Vurgu renkli kum saati | **Zamanlanmış çalıştırma bekleniyor**: sonraki uyandırma doğrulandı. Renk palete bağlıdır. |
| Yalnız vurgu renkli simge | Hazır görev veya henüz başlamamış iş. |
| Nötr | Tamamlanan çalışma incelendi veya zamanlama durdu. Durum metnini okuyun. |

Seçim veya yeşil iş simgesine tıklama/süpürme sonuçları onaylar; şevron menüsünde **Okundu olarak işaretle** bulunur. **İncelenecek başarılı çalıştırma** için etkin pencerede tekrarlanan satırı açıkça seçin veya **Okundu olarak işaretle** kullanın. Zamanlama etkinse simge beklemeye, aksi durumda nötre döner. Zaten seçili satıra gelen yeni sonuçlar okunmamış kalır.

Geri çekilen işin geçmişi tutulur.

### Sorular ve kararlar {#questions}

Koordinatörden soruları kendisinin çözmesi ve seçimlerini kaydetmesi istenir. Tek seferlik bir görevin ilk işinden önce size bir kez sorabilir, sonrasında yalnızca hedefiniz veya **Notlar** bunu isterse sorar. Kesinti panelinden yanıtlayın. Raporun sonucunu ve **Özet** bölümünü okumak için karar görevini seçin. Varsa **Önerilen sonraki adımlar** ve **Kanıt** bölümlerini de okuyabilirsiniz. Güncel raporu olmayan tamamlanmış bir görevde **Tamamlandı** ve varsa **Koordinatör notu** görünür. Bkz. [Rehberler](playbooks.md).

### İlerleme ve özet {#briefings}

Kaydedilen başarıları, bildirilen engelleri ve koordinatörün son özetini izlemek için orta okuyucuda **Özet** görünümünü açın ya da koordinatöre doğrudan yazmak için **Konuşmayı aç** seçeneğini seçin.

## Bağlam ve sonuçlar {#context-flow}

Yeni görev ve geçişlerin kendi planı vardır. Yararlı geçmiş sonuçları Hedef veya Notlara koyun.

### Önceki konuşmaları arama {#context-search}

CodeNomad çalışırken ajanlar kayıtlı proje konuşmalarını arayabilir. Önceki sonuçlar önemliyse bunu isteyin; tam bağlam otomatik devralınmaz.

## Kapatma ve yeniden başlatma {#lifetime}

Bir projeyi veya tüm pencereleri kapatmak Görevleri durdurmaz: CodeNomad sunucusu turlarını ve takvimlerini sürdürür. Sunucunun kendisi durursa çalışmakta olan ajan turunu bitirir, sunucu geri geldiğinde Görevler devam eder; bu sırada kaçırılan zamanlanmış çalıştırmalar bir kez yapılır. Duraklattığınız veya durdurduğunuz şeyler öyle kalır.

Görevlerin henüz sunucuda çalışmadığı bir CodeNomad sürümüne dönerseniz, güncelleme anındaki hâlleriyle ve normalde duraklatılmış olarak geri gelirler: kontrol edip sürmesi gerekenleri devam ettirin.

Çalışan tek seferlik Görev, projeyi açık tutan bir CodeNomad penceresi yokken de işlerini atamayı ve raporlarını iletmeyi sürdürür. CodeNomad'da değiştirilen ortam değişkenleri ve izin ayarları, proje açıldığında bu konuşmalara yeniden uygulanır.

## Duraklatma, durdurma ve doğrulanmamış işlemler {#controls-recovery}

⏸ **Duraklat**, etkin konuşmaların mevcut adımlarını tamamlamasına izin verir. Yeni işler ve zamanlanmış başlatmalar, ▶ **Sürdür** seçeneğini belirleyene kadar bekler. **Şimdi kes** hemen kesme isteği gönderir. Kesintiden sonra araç etkileri sürebilir; kısmi sonuçları inceleyin.

■ **Görevi kalıcı olarak durdur**, onayınızdan sonra mevcut çalıştırmayı sonlandırır ve görevin durumunu **Durduruldu** olarak değiştirir. Zamanlanmış bir çalıştırma sırasında etkin zamanlamaları da kaldırır ve sonraki başlatmaları iptal eder.

Çalıştırmalar arasında ■ **Zamanlamayı kalıcı olarak durdur** onay ister, ardından zamanlamayı kaldırır. Görev listede kalır.

Doğrulanmamış asıl isteği koruyun: Yerel program görünümü veya düzenleyici açıkken CodeNomad sonuçlanana kadar isteği otomatik yeniden okur ve yalnızca tam olarak kaydedilmiş kısmi bir hazırlığı kendiliğinden yeniden dener. Sunulduğunda tek seferlik Görev denetimleri için **Durumu denetle**, sıradan tek seferlik oluşturma için **Görev haritasını yenile** seçeneğini kullanın; yerine başka işlem oluşturmayın.

Kesintiye uğramış veya başarısız tek seferlik bir görevde **Kesintiye uğrayan görevi kurtar** görünebilir. Uygun işler için eksik rapor yeniden istenebilir.

## Düzenleme, silme ve konuşma temizliği {#cleanup}

İş konuşması temizliği tek seferlik Görevlerin seçeneğidir. Yerel programları silmek konuşmalarını korur.

**Diğer eylemler → Seçili görevi düzenle** seçeneğini kullanın. Oluşturma formunda başlık, hedef, notlar, üst görev, çalışma planı, ajanlar, modeller ve düşünme düzeyleri görünür. Zamanlama ekleyebilir, değiştirebilir veya kaldırabilir, çalıştırmalar arasında otomatik başlatmayı ayarlayabilirsiniz. Kaydettiğinizde aynı görev güncellenir ve koordinatörün konuşması korunur.

Silmeden önce işi durdurun. Tek seferlik Görev onaydan sonra kaldırılır; **Bir daha sorma** soruyu, **Ayarlar → Genel** bölümünde **Bir görevi silmeden önce onay iste** seçeneğini yeniden açana kadar atlar. Programı silmek önce gelecek başlatmaları kapatır.

Uygun alt iş konuşmalarını da kaldırmak için **Ayarlar → Görevler** bölümünde **Bir görevi silmek, görev düğümlerinin konuşmalarını da siler** seçeneğini açın. Koordinatör konuşmaları, yeniden kullanılan veya paylaşılan konuşmalar ve sahipliği belirlenemeyen konuşmalar korunur. **Konuşma temizliği** kalan temizliği ve yeniden deneme seçeneklerini gösterir. Kayıtlı yapılandırmayı kaldırmak görevi korur.
