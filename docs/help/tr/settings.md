# Ayarlar ve düzen

Masaüstündeki **Ayarlar** penceresi, proje ayarları, sağlayıcılar ve istatistikler için seçili projenin sunucusunu kullanır. **Bellek** ve **Düzenle**, yerel ve doğrudan bağlantılarda bu sunucuyu kullanır. Kayıtlı sunucu aktarıcısı üzerinden bu özellikler kullanılamaz. Sunucu erişilemiyorsa proje denetimleri devre dışı kalır. Cihaz ayarları ve SideCar’lar yerelde kalır. Görsel ve web araması ayarları proje sunucusunu ve genel varsayılanlarını izler.

## Ayarları açın ve kapsamını belirleyin {#open-settings}

1. Sekme çubuğundaki **Ayarları aç** dişlisini kullanın. Pencereyi kapatmak için dişliye tekrar tıklayın. Masaüstü uygulaması kayıtlı bir uzak projeden de yerel pencere açar. Tarayıcı ve mobil uygulama ayarları ana görünümde gösterir.
2. Bir bölüm seçin. Model seçicide **Provider'ları yönet** ve bildirim geçmişindeki dişli kendi bölümlerini doğrudan açar. Görevler panelindeki dişli **Ayarlar** ekranını açar; orada **Görevler** bölümünü seçin.
3. Ayrılmadan önce ayarın kapsamını ve herhangi bir **Kaydet** eylemini kontrol edin.

Her değişikliği siz yaptıkça kaydeden Görev tercihleri dahil, çoğu seçim hemen uygulanır. Ses sağlayıcıları, ses adları, özel palet renkleri ve Yapılandırma Dosyaları için **Kaydet** düğmesine basın. Kısa açıklama için ayar başlığının yanındaki **i** simgesine tıklayın, Enter'a basın veya dokunun; tekrarlamak açıklamayı kapatır. Ayarın kendi yardım bölümü varsa **i** bu bölümü arayüz dilinde sistem tarayıcısında ya da ayrı bir sekmede açar. **Ayarlar → Bilgi** bölümünde ayrıca **CodeNomad'i destekleyin** kartı bulunur: **Sponsor olun veya katkıda bulunun**, [CodeNomad'i destekleyin](sponsor.md) sayfasını açar.

| Durum | Neyi yönetir |
| --- | --- |
| CodeNomad yapılandırması | Paylaşılan arayüz tercihleri ve ses sağlayıcıları, ses seçimleri, SideCars, Uzaktan Kontrol ve Ortam Değişkenleri gibi **Sunucu ayarı** olarak işaretlenen seçenekler. |
| Ses motorları | [Masaüstü dikte motoru](voice.md#desktop-dictation) cihazdaki tüm projeler için geçerlidir. [Sohbet motoru](voice.md#conversation), masaüstü profiline veya tarayıcı profili ile bağlı sunucuya göre seçilir. |
| Pencere/proje sekmesi düzeni | CodeNomad görünüm durumu: açık paneller, seçili sekmeler, okuyucu durumu ve geri yüklenebilir taslaklar ile düzen. |
| Genel/Proje OpenCode ayarları | Görüntülenen kapsamda yerel eklenti/yapılandırma değişiklikleri. Proje kontrolleri etkin bir proje/Location gerektirir. |
| Masaüstü veri profili | Yerel pencereler, yapılandırma dosyasından ve paylaşılan OpenCode hizmetinden bağımsız olarak geri yükleme durumu ve tarayıcı depolaması. Bkz. [Masaüstü pencereleri ve veriler](desktop.md). |

Seçilen sağ panel sekmesi ve Dosyalar modu her proje sekmesi için ayrı kaydedilir. Son açık seçimleriniz yeni sekmelerin varsayılanlarını belirler; panel boyutları, sekme sırası, özelleştirme ve görünüm ortak düzen ve tercihler olarak kalır.

**İstatistikler**, varsayılan olarak son 7, 30, 90 veya 365 gün için **Araçlar** ayarı **Yok** iken **Tüm hizmet** (bağlı OpenCode hizmetindeki tüm projeler, bağımsız klonlar ve alt oturumlar) kapsamını gösterir. Açık çalışma alanının OpenCode projesini filtrelemek için **Kapsam** altında **Geçerli proje** seçeneğini kullanın (paylaşılan genel kapsamdaki çalışma alanları hizmete geri dönmek yerine hata bildirir); **Özet** toplamlarını veya araç başına **Ayrıntı** tablosunu (medyan süre dahil) görmek için **Araçlar** seçimini kullanın; kesintisiz ve çakışmayan dönem pencereleri arasında kesin tarihleriyle gezinmek için **Önceki dönem**, **Sonraki dönem** ve **En güncel** kontrollerini kullanın (**Sonraki dönem**, siz **En güncel** seçeneğini belirleyene kadar ilk pencereye hizalı kalır). Açık bir proje gerektirir ve sağlayıcı faturalarını veya abonelik haklarını değil, OpenCode'un kaydettiği token ve maliyetleri gösterir; daha önce kaydedilmiş toplamlar yalnızca varsayılan hizmet görünümü yenilenirken görünebilir. Uzun model veya araç tabloları **İlk**, **Önceki**, **Sonraki** ve **Son** düğmeleriyle döndürülen tüm öğelerde 25 satırlık sayfalar halinde gezinir ve sunucu boyut sınırını aşan pencereler daha kısa bir dönem veya daha az araç ayrıntısı ister. Plan kotaları **Kullanım** Durum bölümüne aittir.

## Dil ve görünüm {#language-appearance}

1. **Genel** bölümünde **Dil** öğesini seçin: İngilizce, İspanyolca, Fransızca, Rusça, Japonca, Basitleştirilmiş Çince, İbranice, Almanca, Nepalce veya Türkçe.
2. **Renk şeması** bölümünde **Mod** seçin: **Otomatik**, **Koyu** veya **Açık**. Otomatik işletim sistemini takip eder.
3. **Mod** yanındaki **Kontrast** seçimini yapın: **Otomatik** (varsayılan) sistemin kontrast tercihini izler; **Açık** tüm paletlerde kontrastı artırır; **Kapalı** normal kontrastı kullanır.
4. Görüntülenen görünüm için bir palet seçin. Açık ve koyu seçimler bağımsız olarak kaydedilir; Otomatik eşleşeni kullanır.
5. Özel renkler için renk örneklerini ve **Kaydet** öğesini kullanın; **Sıfırla** yerleşik bir paletin renklerini geri yükler. Ayrı bir paleti adlandırmak için **Yeni**, oluşturduğunuz bir paleti kaldırmak için **Sil** öğesini kullanın.
6. **Yazı tipleri** bölümünde isteğe bağlı olarak **Arayüz yazı tipi** ve **Eş aralıklı yazı tipi** için virgülle ayrılmış yazı tipi adları girip **Kaydet** öğesini seçin (veya Enter tuşuna basın). **Sıfırla** varsayılan yazı tiplerine döner.

Kontrast, renkler için **Kaydet** işleminden bağımsız olarak hemen uygulanır ve kaydedilir. Seçili paleti, düzenlenebilir renkleri ve konuşma taslağını koruyarak görünümü uyarlar. **i**, Otomatik modunda geçerli kontrast durumunu gösterir.

Kullanıcı arayüzü, bir konuşmayı yeniden başlatmadan güncellenir. İbranice sağdan sola düzeni kullanır; kod ve teknik değerler kendi yönlerinde okunabilir durumda kalır. Dil seçimi, mevcut mesajların veya aracı talimatlarının dilini değil, arayüz metnini değiştirir. Yerel masaüstü menüleri, bir CodeNomad penceresi yüklendikten sonra arayüz diline geçer. Web uygulamasında, Ayarlar'da bir dil seçilene kadar arayüz tarayıcının dilini izler; bu seçim oturum açmadan önce de yapılabilir ve bağlı bir sunucunun ayarları geçerli olana kadar cihazda saklanır; adrese `?locale=<code>` eklemek bu davranışı geçersiz kılar.

Renklerin okunması zorlaşırsa **Kontrast → Açık** seçin. Yerleşik bir palet seçebilir veya düzenlenen paleti sıfırlayabilirsiniz. Paletler arasında geçiş yapmak, kaydedilmemiş renk düzenlemelerini iptal etmenizi isteyebilir; konuşma taslağınız korunur.

## Bilgisayarı uyanık tutma {#keep-computer-awake}

Yerel masaüstü uygulamasında **Ayarlar → Genel → CodeNomad çalışırken bilgisayarı uyanık tut** varsayılan olarak kapalıdır. Tüm pencereler kapalıyken veya oturum açıldığında başlatıldıktan sonra bile yerel masaüstü sunucusu tamamen kapatılana kadar çalıştığı sürece Windows, macOS ve Linux’ta sistem uykusunu önlemek için açın. Kapalıyken etkin ajan oturumları, çalışan görevler ve görüntülenen konuşmadaki arka plan kabuğu sistem uykusunu yine önler; iş bittiğinde sistem normal şekilde uykuya geçer. Ekran her iki durumda da kapanabilir.

## Yeni konuşmalar için özerk izinler {#new-conversation-permissions}

**Ayarlar → Genel** bölümündeki **Yeni konuşmalar için özerk izinler** seçeneği varsayılan olarak etkindir; böylece CodeNomad’da oluşturduğunuz yeni ana konuşmalar **Özerk** modda başlar. **Denetimli** modda başlatmak için işareti kaldırın. Mevcut konuşmalar değişmez. Bir konuşmanın modunu değiştirmek için o konuşmada [Durum → İzinler](permissions.md#conversation-mode) bölümünü açın.

## Kalıcı ajan belleği {#agent-memory}

Belleği yerel veya doğrudan bağlantıyla inceleyip düzenleyin. Uzaktan Kontrol veya doğrudan HTTPS kullanan eşleştirilmiş tarayıcılar ve yüklü PWA’lar için ana makinenin `config.yaml` dosyasında `ui.settings.multiBackend: true` gerekir.

**Ayarlar → Genel** bölümünde **Bellek** öğesini açın. Bellek varsayılan olarak kapalıdır. Ajanın konuşmalar arasında yararlı bilgileri ve tercihleri saklaması için açın. Seçim bağlı CodeNomad yapılandırmasına uygulanır; kapatıldığında kayıtlar ve geçmiş korunur. Bellek kapalıyken ajanlar bellek aracını kullanamaz. Değişiklik yeniden başlatmadan birkaç saniyede uygulanır. Sonraki istemde CodeNomad, konuşmaya önceden eklenmiş bellek talimatlarını kaldırmayı dener. Temizlik başarısız olursa bu talimatlar konuşmaya bağlı kalabilir.

- **Hakkınızda**: bu yapılandırmayı kullanan projeler arasında paylaşılan en fazla 60 kayıt.
- **Proje**: en fazla 200 kayıt. Masaüstü **Ayarlar** penceresinde seçilen proje veya gömülü ayarlarda ana pencerenin etkin projesi kullanılır. Sunucu depoyu normalleştirilmiş uzak Git adresiyle, yoksa yerel yolla tanır. Çalışma ağaçları belleği paylaşır. Bu kapsamı seçmek için bir proje açın.

1. Kapsamı seçin, kayıt sayısını (örneğin **7/200**) açın ve bir kayıt seçin. **Yeni** ve **Değiştirildi**, bu tarayıcı veya masaüstü görünümünde kapsamın kayıtlarının son gösteriminden sonraki değişiklikleri gösterir; daraltılmış sayaç satırı da bunları gösterir ve geçerli ziyaret boyunca görünür kalırlar.
2. **Başlık**, **Tür** (**Bilgi**, **Tercih** veya **Referans**) ve **Metin** alanlarını düzenleyip **Kaydet** seçeneğini kullanın. Başlık 60, metin 2.000 karakterle sınırlıdır. **İptal** kayıtlı içeriği geri getirir. Kayıt başka yerde değiştiyse **Yeniden yükle** ile inceleyip sonra kaydedin.
3. Kaldırmak için kaydın işlem menüsünü açıp **Unut** işlemini onaylayın. Kayıt etkin bellekten çıkar; yerel Git eski metin dahil geçmişi korur. Unutmak ajanın kullanımını sonlandırır, güvenli veri silme değildir.
4. Bellek doluysa yeniden denemeden önce kayıtları birleştirin veya unutun. Eşleşen başlıklar ya da büyük ölçüde örtüşen metinler mevcut bir kaydı değiştirir; Git önceki metni saklar.

**İnceleme gerekli**, korumaları aşabilecek veya kimlik bilgilerini açığa çıkarabilecek şüpheli talimatları işaretler. Bu kayıtlar burada düzenlenebilir, sınıra dahil edilir ve ajanın başlık listesinden ve okumalarından çıkarılır. Her okumada kontrol edilirler; içeriği düzeltip kaydedin veya **Unut** seçeneğini kullanın.

**Düzenle** onay ister, ardından seçilen kapsamı doğrulayıp birleştirmek için **Ayarlar** bölümünde gösterilen projede yeni bir konuşma açar. Doğrulanamayan kayıtları ve dış referansları korur, değişiklikleri bildirir. Açık bir proje ile en az bir işaretlenmemiş kayıt içeren etkin, okunabilir ve yazılabilir bellek gerekir.

Belleği ajan yönetir. Zaten `.claude/…/MEMORY.md` gibi başka bir yerde bellek tutuyorsa ona bir **Referans** kaydeder; dış bellek dosyaları kendi yönetimlerinde kalır. Depolama yalnızca yereldir, uzak eşitleme yapılmaz. Yapılandırma ve profil sınırları için [Masaüstü pencereleri ve verileri](desktop.md) bölümüne bakın.

## Paneller ve Durum bölümleri {#panels-status}

**Durum** varsayılan olarak ilk sıradadır; kaydedilmiş sekme sırası önceliklidir. Sekme kullanılabilir kalır. **Sağ paneli özelleştir** içindeki oku, bölümlerin kendisini gizlemeden bölüm onay kutularının listesini daraltır veya genişletir.

Sabitlenmiş bir paneli yeniden boyutlandırmak için iç kenarını sürükleyin.

1. Panelleri göstermek/gizlemek için dış başlık köşelerindeki **Sol panel** ve **Sağ panel** kontrollerini veya **Görünüm** menüsündeki karşılıklarını kullanın.
2. Sağ panelde **Sağ paneli özelleştir** öğesini açın. Yerleşik sekmeleri ve Durum bölümlerini seçmek için onay kutularını kullanın; en az bir Durum bölümü görünür durumda kalır. Birkaçını tek seferde değiştirmek için işaretçiyle bu onay kutularının üzerinde sürükleyin.
3. Yeniden sıralamak için sağ panel sekmelerini sürükleyin. Yerleşik düzen seçeneklerini geri yüklemek için **Sıfırla** öğesini kullanın.

Tüm Durum bölümlerini tutamacından sürükleyerek veya Yukarı/Aşağı tuşlarıyla sıralayın. Görünürlük ve sıra yeniden yüklemelerde korunur.

Durum; belirteç bilgilerini, **İzinler** bölümünü, sağlayıcı Kullanımı, arka plan kabuklarını, MCP ve Eklentileri içerir. Görüşmenin bir [hedefi](conversations.md#goal) olduğu sürece bu bölümlerin üzerindeki bir hedef satırı onu gösterir; bu satır bir bölüm değildir, gizlenemez ve taşınamaz. Bir bölümün gizlenmesi, o bölümün hizmetini devre dışı bırakmaz veya izinleri iptal etmez. Dar düzenler, konuşmayı sıkıştırmak yerine artık sığmayan panelleri kapatır; orada açılan bir panel konuşmanın üzerinde yüzer ve bir yüzer panelin açılması diğerini kapatır.

Yerleşik düzen pencereye aittir. [Görevler onay kutusu](missions.md#activation) eklentinin genel etkinliğini de değiştirir ve kutular üzerinde sürüklerken atlanır. Uzantı onay kutuları, yapılandırmayı kullanan tüm projelerde kodu etkinleştirir. **Sıfırla** uzantı onayını değiştirmez. Bkz. [Panel uzantıları](extensions.md).

## Konuşma dökümü ayrıntıları ve ileti düzenleyicisi boyutu {#transcript-composer}

1. Konuşma dökümü ayrıntısı varsayılanlarını seçmek için **Sohbet** öğesini açın. Ön ayarlar **Hiçbir şey**, **Minimal**, **Dengeli** ve **Her şey**'dir; bireysel değişiklikler **Özel** öğesini üretir.
2. Her satırın **Varsayılan durum** ayarını (**Gizli**, **Daraltılmış** veya **Genişletilmiş**) belirleyin ya da aynı ayarları kullanan **Mesaj içeriği** açılır penceresini kullanın. **Araç grupları** için **Devre dışı** her çağrıyı ayrı kartta gösterir; **Daraltılmış** ve **Genişletilmiş** grupların başlangıç durumunu belirler.
3. **Genel** bölümünde gerektiği gibi **Mesaj zaman çizelgesini göster**, **İlk/en son mesaj oklarını zaman çizelgesinin altına yerleştir**, **Araç çağrısı diff'lerini böl** ve **Gönderilen istemleri kuyruğa al** (oturum çalışırken gönderilen istemleri yönlendirmek yerine kuyruğa alır) seçeneklerini işaretleyin.
4. Yeniden boyutlandırma kontrolünü kullanarak ileti düzenleyicisini yeniden boyutlandırın; uzun taslaklar alanın içinde kayar.

Zaman çizelgesinde, konuşmada gösterilen her yanıt, akıl yürütme, araç, sıkıştırma ve sistem bağlamı için aynı sırayla bir işaretçi bulunur. İşaretçiler **Mesaj içeriği** ayarlarını izler: orada bir araç türünü, akıl yürütmeyi veya sistem mesajlarını gizlemek, bekleyen izni olan araç dışında bunların işaretçilerini de gizler; **Hiçbir şey** tüm araç işaretçilerini gizler. Görünürlük ve genişletme ayarları yalnızca sunumu değiştirir. Saklanan araçları/akıl yürütmeyi kaldırmaz veya model bağlamını sıkıştırmaz. Yıkıcı işlemler için bkz. [Geçmiş ve temizleme](history.md).

İleti düzenleyicisinin yüksekliğini elle ayarlarken ekran klavyesi kapalıyken konuşma alanının yüksekliği esas alınır: en az %8 (44 pikselden az olamaz), en çok %60. Dar bir düzen veya uzun metin bu sınırları yükseltmez. Klavye açıldığında kontroller ve mesajlar için yer bırakmak üzere alan geçici olarak küçülebilir; kayıtlı yükseklik oranı değişmez. Genişletilmiş izin/soru, kayıtlı yüksekliği veya taslağı değiştirmeden düzenleyiciyi geçici küçültür. Yeniden boyutlandırmaya dönmek için isteği daraltın veya sonuçlandırın.

## Bildirimler ve rozetler {#notifications}

Başka bir CodeNomad sunucusundaki proje sekmesinin bildirimleri sunucu adını içerir. **Sohbeti görüntüle** tam olarak o projeyi ve konuşmayı açar; sunucuyu ayırmak bildirimlerini temizler.

Görevlerin teknik oturumları sıkıştırıldığında bildirim gösterilmez.

1. **Bildirimler** öğesini açın. Her bildirim türü için nerede görüneceğini işaretleyin: **Ekranda** (geçici bir baloncuk), **Geçmiş** (sekme çubuğundaki zilin bildirim geçmişinde saklanır) ve **Sistem** (işletim sistemi bildirimi). Birkaçını tek seferde ayarlamak için bir kutu satırı veya sütunu üzerinde sürükleyin.
2. Bir **Sistem** kutusunu işaretlemek gerekirse izin ister. **Sistem bildirimleri** altında, izin eksikken **İzin iste** yeniden izin ister.
3. Bu pencere odaktayken de sistem bildirimlerini almak için **Uygulama odaktayken bildir** seçeneğini etkinleştirin. Aksi halde pencere ekranda açık kalsa bile odakta olmadığında bildirimler görünür.

Varsayılan olarak **Bir oturum yanıtınızı bekliyor** ve **Bir oturum tamamlandı** yalnızca Sistem'e gider; böylece geçici oturum durumları Geçmiş'te birikmez. Bunlar alt ajanları değil ana oturumları ilgilendirir ve sizin durdurduğunuz bir oturum duyurulmaz. Hatalar, tablo ne gösterirse göstersin her zaman ekranda ve Geçmiş'te görünür; kısa ilerleme mesajları ise yalnızca ekranda kalır.

Tarayıcı/İşletim Sistemi izni cihaza ve uygulama kaynağına aittir; kaydedilmiş bir tercih bir reddi geçersiz kılamaz. Engellenirse tarayıcı veya işletim sistemi ayarlarında bildirimleri etkinleştirin ve ardından buraya geri dönün. Android uygulaması dahil desteklenmeyen ortamlarda **Sistem** sütunu ve **Uygulama odaktayken bildir** devre dışı kalır (uygulama içi bildirimler ve geçmiş çalışmaya devam eder).

Yalnızca Geçmiş'e yönlendirilen bildirimleri sayan zil/okunmamış geçmiş sayısı, tarayıcı favicon noktasını ve yerel uygulama rozetini yönlendirir. Bir konuşmayı görüntülemek bildirimlerini okundu olarak işaretler. **Uygulama simgesi** altında **Konuşma durumunu göster**, simgenin bunun yerine yanıt bekleyen veya bitip henüz görüntülenmemiş konuşmaları saymasını sağlar; Windows'ta görev çubuğu düğmesi ayrıca bir konuşma beklerken kehribar, çalışırken hareketli bir çubuk gösterir.

Sistem bildirim eylemlerini destekliyorsa, bildirime tıkladığınızda konuşma hâlâ açıksa gösterilir. Pencerenin öne gelip gelmemesi masaüstü ortamına bağlıdır.

Desteklenen bir HTTPS tarayıcısında veya yüklü web uygulamasında (iOS’ta önce CodeNomad’ı Ana Ekrana ekleyin) **Anlık bildirimler** bölümü **Doğrudan mesajlar**, **Yanıt gerekiyor** ve **Oturum tamamlandı** için arka plan Web Push uyarılarını etkinleştirmenizi sağlar. Anlık uyarılar mesaj metni veya oturum kimliği olmadan genel etiketler gösterir; bir bildirimi açmak kimlik doğrulamanın ardından ilgili doğrudan mesaj başlığını veya konuşmayı açar ve cihazın eşleşmesini kaldırmak veya yetkisini iptal etmek aboneliği otomatik olarak sonlandırır.

## Gelişmiş seçenekler {#advanced}

Bir anahtarın neden devre dışı olduğunu görmek için yanındaki **i** simgesine tıklayın veya dokunun. Yapılandırma düzenleyicisi JSON/JSONC söz dizimi hatalarının satırını gösterir ve kaydetmeye izin verir.

Yapılandırma düzenleyicisi, çalışan bir OpenCode hizmetine bağlantı gerektirir. Kaydetme sırasında çakışma veya olası bir kısmi yazma bildirilirse CodeNomad taslağınızı korur. Dosyayı yeniden yüklemeden önce saklamak istediğiniz değişiklikleri kopyalayın. Eski sunucular diskteki değişiklikleri denetlemeden kaydedebilir. Eski bir sunucunun yanıtı kaybolursa yeni istemci kaydı doğrulayamaz; sunucu çözümlenen dosya yolunu veya içeriğin özet değerini döndürmez.

1. **Gelişmiş** öğesini açın.
2. Yalnızca ihtiyacınız olan seçenekleri işaretleyin veya işaretini kaldırın; her değişiklik CodeNomad tercihleri aracılığıyla kaydedilir. Oturum yürütme ortamını değiştirmek için sondaki katlanmış **Ortam Değişkenleri** grubunu genişletin.

| Seçenek | Etki ve dikkat |
| --- | --- |
| Boş oturumları otomatik temizleme | Yeni bir oturum oluşturduğunuzda geçerli projedeki boş oturumlar temizlenir. Diğer sunuculara bağlı sekmelerin gezinme geçmişi korunur. Boş oturumları saklamak için bu seçeneği kapalı bırakın. |
| Alt aracı boşta işaretleyicilerini tut | Görünmeyen boşta kalma işaretlerini beş saniye sonra gizlemek yerine görüntülenene kadar korur. |
| Mevcut pencereyi ikinci başlatmaya odakla | Yalnızca yerel masaüstü; sekme oluşturmayı değil, ikinci başlatma penceresi davranışını değiştirir. |
| Sağlayıcı kredi bakiyesi | Kullanımdaki ek bakiyeleri gösterir; kredi satın almaz veya hesap değiştirmez. |
| Yalnızca boşluk değişikliklerini gizle | Stage edilmemiş, yalnızca boşluk/satır sonu değişen dosyaları Değişiklikler ve toplu işlemlerinden çıkarır; stage edilmiş dosyalar görünür kalır. Bkz. [Dosyalar](files.md). |
| .gitignore dosyalarını dikkate al | Varsayılan olarak kapalıdır. Etkinleştirildiğinde Git tarafından yok sayılan dosya ve klasörleri Dosyalar panelinden (Çalışma alanı) ve `@` dosya aramasından gizler; `.ignore` kuralları (`!` olumsuzlama dahil) `@` aramasında her zaman geçerlidir. Bkz. [Dosyalar](files.md). |
| Uzun asistan yanıtlarını beklet | Bir akış yanıtı görünümün ötesine geçtiğinde otomatik takibi durdurur. |
| Ortam Değişkenleri | Her istem veya oturum komutundan önce sunucu tarafında uygulanır; okumalar halihazırda çalışmakta olan yürütmeyi güncellemez. Bkz. [OpenCode kurulumu](opencode.md). |

Klavye ayarları için [Klavye kısayolları](shortcuts.md) bölümüne bakın. **Ses**, [Dikte, Oynatma ve Sohbet](voice.md) kartlarını içerir. Başlangıçta geri yükleme ve masaüstü profilleri için [Masaüstü pencereleri ve veriler](desktop.md) bölümüne bakın.
