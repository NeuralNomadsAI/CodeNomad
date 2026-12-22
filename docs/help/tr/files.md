# Dosyalar ve Git

**Dosyalar** sağ panel sekmesi çalışma kopyasına göz atmayı, yerel değişiklikleri ve commit geçmişini birleştirir. Satır seçmek merkezi okuyucuyu açmaktan farklıdır.

## Çalışma kopyasına göz atın {#browse-workspace}

1. **Dosyalar** öğesini açın ve **Çalışma alanı** öğesini seçin.
2. Başka çalışma kopyası istiyorsanız **İncelenecek çalışma ağacı** seçimini değiştirin; klasörleri gerektiğinde genişletin.
3. Dosya satırını tıklayarak seçin. Etkin bir oturum olmadan da merkezi önizlemeyi açıp kapatmak için göz simgesini kullanın. Önizlemeyi kapatmak proje görünümüne döner; bir konuşma başlatmak veya seçmek önizlemeyi kapatır.
4. Görünür anlık görüntünün yeniden kontrol edilmesi gerekiyorsa **Yenile** öğesini kullanın.

| Mod | Okur | Konuşma üzerindeki etkisi |
| --- | --- | --- |
| Çalışma alanı | Göz atılan çalışma kopyasındaki dosyalar | Oturumu taşımaz veya dalı kullanıma almaz |
| Değişiklikler | Dizin ve çalışma ağacı değişiklikleri | Git değişiklik işlemleri yalnızca açık eylemlerle gerçekleşir |
| Commitler | Sayfalandırılmış commit geçmişi ve revizyon içerikleri | Salt okunur geçmiş; çalışma kopyasını değiştirmez |

Genişletilmiş klasörler mod değişikliklerinden etkilenmez. Görünür Çalışma alanı klasörleri, arka uç ana bilgisayarında oluşturulan, düzenlenen, yeniden adlandırılan veya silinen dosyaları kendiliğinden algılar; sürekli etkinlik sırasında bu en fazla beş saniyede bir olur. Daraltılmış klasörler ve diğer çalışma ağaçları yalnızca onları gösterdiğinizde yeniden okunur.

Git tarafından yok sayılan dosya ve klasörler varsayılan olarak görünür kalır. Bunları Çalışma alanı ve `@` dosya aramasından gizlemek için **Ayarlar → Gelişmiş → .gitignore dosyalarını dikkate al** seçeneğini açın. `.ignore` kuralları (`!` olumsuzlama dahil) `@` dosya aramasında her zaman geçerlidir ve ikisi de eşleştiğinde `.gitignore` kurallarını geçersiz kılar.

Satır eylemleri arasında **Yolu kopyala** ve istemcinin arka uç yollarının açılmasını desteklediği durumlarda **Varsayılan uygulamayla aç**, **Klasörde göster**, **Dosya yöneticisinde aç** ve **Burada terminal aç** gibi dosya yöneticisi/düzenleyici/terminal eylemleri bulunur. Alan sınırlı olduğunda eylemler **{name} için daha fazla eylem** öğesine taşınabilir; dosya veya klasör adı `{name}`'nin yerine geçer. Uzak bir tarayıcı, sunucu yolunun yerel aygıt yolu olduğunu varsayamaz; bkz. [Uzaktan Kontrol](remote-control.md). Android'de aygıt dosyası eklemek ve ekleri veya tanılama raporlarını kaydetmek yerel Android sistem dosya seçicisini (Storage Access Framework) açar.

Workspace `.mmd` dosyaları diyagram olarak açılır. Düzenlemek için **Kaynağı göster**, geçerli taslağı önizlemek için **Diyagramı göster** kullanın; Kaydet açık bir işlem olarak kalır. Aynı [Mermaid biçimleri ve sınırları](conversations.md#mermaid) geçerlidir.

Workspace'teki `.html` ve `.htm` dosyaları işlenmiş bir önizleme olarak açılır. Düzenlemek için **Kaynağı göster**, geçerli taslağı görmek için **HTML'ı önizle** kullanın. Önizleme çevrimdışı kalır: dış veya komşu dosyaları yüklemez ve içindeki bağlantılar sayfadan ayrılmaz.

## Dosyalarda metin arayın {#search-file-contents}

1. **Dosyalar** öğesini açın ve aramak istediğiniz klasör veya worktree için **Çalışma alanı** öğesini seçin. Bu işlem etkin bir oturum olmadan da çalışır.
2. **Dosyalarda ara…** alanına tek satırlık birebir Unicode metin girin (boşluklar korunur, en fazla 512 bayt) ve gerektiğinde **Büyük/küçük harf duyarlı** seçeneğini açın.
3. Aramayı başlatmak için **Enter** tuşuna basın veya **Ara** öğesini seçin. Arama sırasında durdurmak için **İptal** öğesini seçin.
4. Dosyayı kaynak okuyucuda 1 tabanlı eşleşen satırda açmak için bir sonuç satırı seçin.

Sonuçlar bir satırdaki tekil eşleşmeleri değil, eşleşen satır sayısını (arama başına en fazla 100 satır) sayar. Her satır, 400 baytlık alıntı bütçesi içinde (daha uzun bir ilk eşleşmeyi sığdırmak için genişletilebilir) eşleşen kısımları vurgular; aramanın kendisi kısaltılmamış olsa bile satır alıntısı yine de kısaltılabilir. Tarama bütçesi veya 100 satır sınırı aramayı erken durdurursa CodeNomad bir kısaltma bildirimi gösterir.

Bir sonucu açmak, okuyucuyu kapattığınızda ileti taslağınızı, kaydedilmemiş dosya taslaklarını, **Çalışma alanı** dosya ağacını ve arama sonuçlarını korur. Sonuçlarınızı **Sonuçları göster** altında saklayarak dosya ağacına dönmek için **Dosyalara dön** düğmesini, sorguyu ve sonuçları temizlemek için **Aramayı temizle** düğmesini kullanın. Bağlı sunucu metin aramasını desteklemiyorsa veya meşgulse CodeNomad yerel taramaya geri dönmeden aramanın kullanılamadığını bildirir. Açık dosya içi arama (**Ctrl/Cmd+F**) ayrı kalır.

## Kaynağı düzenleyin ve güvenle kaydedin {#edit-save}

1. Çalışma Alanındaki bir metin dosyasını göz simgesiyle açın.
2. Markdown için düzenleme yapmak üzere **Kaynağı göster**, işlenmiş görünümü okumak üzere **Markdown'ı önizle** eylemini seçin.
3. Düzenleyin ve **Kaydet** öğesini seçin veya düzenleyici odaklanmışken **Ctrl/Cmd+S** tuşuna basın. **Dosyayı kaydet** atamasını [Klavye kısayolları](shortcuts.md) bölümünde değiştirin veya kaldırın.
4. Dosya harici olarak değiştiyse üzerine yazma onayını inceleyin; taslağınızı bu değişikliğin üzerine yazmadan saklamak için **İptal** öğesini seçin.

Masaüstü uygulaması bir taslak kurtarma penceresi açarsa pencereyi kapatmadan önce listedeki değişiklikleri **Kopyala** ile saklayın.

Kaydetme, bağlantılı çalışma ağacı dahil göz atılan çalışma kopyasındaki gerçek dosyaya yazar; istem göndermez veya düzenlemeyi stage/commit etmez. Çakışma penceresi **Dosya agent tarafından değiştirildi. Agent'ın değişikliklerinin üzerine yazılsın mı?** der; diğer harici yazıcıların değişikliklerine de aynı özeni gösterin. Kaydetme, dosyayı değiştirmeden önce sürümünü denetler; kaydetme sırasında bir değişiklik algılanırsa kaydetme reddedilir ve taslağınız korunur; böylece **Yenile** veya yeniden **Kaydet** seçebilirsiniz.

**Önceki durumu geri yükle** açıksa, masaüstü uygulamasını yeniden başlattıktan sonra aynı projede ve çalışma ağacında aynı dosyayı açarak taslağınızı geri yükleyin. Dosya diskte değişmişse CodeNomad taslağı korur ve çakışmayı gösterir. Özgün dosya yalnızca açıkça kaydettiğinizde değişir. Her masaüstü penceresi toplam 256 KiB içinde en çok 32 dosya taslağı tutar. Kaydedilmemiş dosya taslağı olsa bile pencere kapatılır; korunamayan değişiklikler **Kopyala** düğmeli ayrı bir kurtarma penceresinde açılır. **Yenile**, taslağı atmadan önce onay ister.

Okuyucunun sonundaki kapatma düğmesi konuşmaya döner; ileti düzenleyicisi okuyucunun altında kullanılabilir kalır. Paneli **Sağ panel** ile gizlemek ya da panel için fazla dar bir pencere, okuyucuyu açılan genişlikle açık bırakır; paneli yeniden göstermek onu olduğu gibi korur. Oturumu/çalışma ağacını değiştirmek seçili okuyucuyu temizler, taslağı kaydetme garantisi vermez. Tarayıcı önizlemesi okuyucunun yerini alır; dosya açmak bu görünümü sohbet moduna döndürür.

Windows, macOS ve Linux'ta, ana pencerede konuşma kullanılabilir kalırken dosya okuyucusunu ayırmak için okuyucu araç çubuğunda **Kayan pencere** düğmesini seçin. Dosyayı yazmadan okuyucuyu geri yerleştirmek ve aynı taslağı korumak için **Konuşmaya yerleştir** düğmesini seçin veya belgenin kayan penceresini kapatın; bir web önizlemesinin kayan penceresini kapatmak ise o önizlemeyi kapatır. Başka bir proje sekmesine geçmek kayan pencereyi gizler; okuyucu açık kaldığı sürece ait olduğu sekmeye dönüldüğünde pencere yeniden görünür.

Okuyucunun değiştirilmesi ve kapatılması yalnızca geçerli proje sekmesini etkiler. Aynı projeye ait sekmeler farklı dosyaları okuyabilir veya bir dosyayı sohbet, web ya da Görev içeriğinin yanında tutabilir. Hedef ve model bellekte tutulduğu sürece kaynak/işlenmiş görünüm tercihi, düzenleyici seçimi ve kaydırma konumu sekme geçişlerinde korunur. Dosyalar modu sekme başına geri yüklenir; diff ve satır kaydırma tercihleri ortak kalır.

Kaynak okuyucu, dosya veya proje sekmesi değiştiğinde satır kaydırma tercihini korur ve pencere durumuyla birlikte geri yükler.
Yakın zamanda görüntülenen bir kaynak dosyayı aynı proje sekmesinde yeniden açtığınızda seçim ve kaydırma konumu geri yüklenir.
Dosya yenilendiğinde veya okuyucu yeniden boyutlandırıldığında ilk görünen kaynak satırı ekranda kalır.

## Salt okunur ve sınırlı önizlemeler {#preview-limits}

İşlenmiş Markdown önizlemesinde bir ayrıntı bölümünü açmak veya kapatmak için başlığını seçin. Dosyada `open` belirtilmedikçe ayrıntılar başlangıçta kapalıdır. Göreli yol bağlantıları bağlantılı dosyayı okuyucuda açar; dış `http`/`https` ve `mailto` bağlantıları sistem tarayıcınızda açılır.

1. Göz eylemiyle bir görüntüyü, ikili dosyayı veya geçmiş değişikliği açın.
2. Bir fark için, gerektiği şekilde **Bölünmüş görünüme geç** / **Birleşik görünüme geç**, sözcük kaydırma ve değişmemiş bölge kontrollerini kullanın.
3. Sohbete geri dönmek için okuyucuyu kapatın.

| İçerik | Mevcut davranış |
| --- | --- |
| Markdown kaynağı dahil çalışma alanı metni | Açık Kaydet ile düzenlenebilir |
| Workspace `.html` / `.htm` | Çevrimdışı işlenmiş önizleme; **Kaynağı göster** ile düzenleme |
| Çalışma alanı resmi | Salt okunur önizleme. Yakınlaştırmak ve uzaklaştırmak için **+** ve **−** düğmelerini kullanın, taşımak için resmi sürükleyin veya görünümü sıfırlamak için **Pencereye sığdır** seçeneğini belirleyin. |
| Diğer ikili içerik | Salt okunur, önizlemenin kullanılamadığını belirten alternatif görünüm |
| Değişiklikler/Commitler metin farkı | Her iki tarafı da düzenlemeyen salt okunur karşılaştırma |
| Git görüntü farkı | Tam olarak karşılaştırılan revizyonlardan önceki/sonraki görüntüler |

Önizleme okumaları sınırlıdır; büyük/desteklenmeyen içerik sınırsız yüklenmek yerine kullanılamaz olabilir. Geçmiş görüntülerin yerine hiçbir zaman mevcut çalışma ağacı dosyası kullanılmaz. Yalnızca önizleme almak için revizyonu değiştirmeden dosyayı uygun harici uygulamada açın.

## Stage, unstage ve commit işlemleri {#stage-commit}

1. **Değişiklikler** öğesini seçin ve **Staged Değişiklikler** ile **Değişiklikler** öğesini inceleyin.
2. **Dosyayı stage et** / **Dosyayı unstage et** öğesini kullanın, karşılık gelen seçili dosyalar eylemi için birkaç satır seçin veya satırları bölümler arasında sürükleyin.
3. **Staged Değişiklikler** öğesinin üst kısmına bir mesaj girin ve ardından **Commit** öğesini seçin.

Yanında gösterilen dalın commit'ini düzenlemek için **Değiştir**'i seçin. **Değiştir** Git commit kancalarını çalıştırmaz ve HEAD bir dala bağlı değilse kullanılamaz. HEAD değişirse CodeNomad çalışma ağacını yeniler ve commit mesajı taslağını saklar. Yeniden **Değiştir**'i seçmeden önce güncellenen hedefi inceleyin.

Bir çalışma ağacının kökünde ve alt klasörlerinde açılan sekmeler aynı Git indeksini paylaşır. Açık klasörün dışında stage edilmiş değişiklikler varsa **Commit** reddedilir. Değişiklikleri incelemek ve commit etmek için çalışma ağacının kökünü açın.

Daraltılmış bölüm başlıkları sürükle-bırak hedefi olmaya devam eder. Bölümleri daraltmak veya mod değiştirmek durumlarını ve commit mesajı taslağını korur. Uzun bir bölüm ilk 200 dosyasını gösterir, ardından sonrakileri yerinde açmak için **200 tane daha göster** ile birlikte **480 dosya gösterilmiyor** gibi bir satır gelir; bölüm sayıları tam toplamları göstermeye devam eder ve geçerli, önizlenen ve seçili dosyalar görünür kalır. Shift ile tıklanarak seçilen aralıklar yalnızca gösterilen satırları kapsar; böylece toplu bir eylem göremediğiniz bir dosyayı asla içermez. Stage/unstage göz atılan çalışma ağacının indeksini değiştirir; commit yalnızca stage edilmiş içeriği kaydeder. Unstage, çalışma ağacındaki düzenlemeyi geri almaz.

Özellikle ajanlar veya başka istemci de aynı yere yazıyorsa commit öncesinde stage edilmiş dosyaları inceleyin.

Her çalışma ağacı kendi commit mesajı taslağını saklar. Hazırlanmış değişiklikleri geri alırken onay, boşluk filtresi gizlese bile etkilenen hazırlanmamış değişiklikleri de kapsar.

## Commit geçmişini okuyun {#commit-history}

1. **Commitler** bölümünü seçip mesajını ve değişen dosyalarını okumak için bir commit seçin.
2. Yüklenen seti filtrelemek için **Yüklenen commitleri filtrele…** öğesini veya başka bir sayfa getirmek için **Eski commitleri yükle** öğesini kullanın.
3. Değişen dosyayı göz simgesiyle açın.

Metin geçmişi commit’i ilk üst commit ile, kök commit’i ise boş tabanla karşılaştırır. HEAD ve oturumun konumu korunur. Filtre yüklenmiş commit’lerde arar. Yeni commit’lerden sonra güncel geçmişten başlamak için yenileyin; mevcut sayfalama ilk geçmiş anlık görüntüsünü kullanır.

## Boşluk ve satır sonları {#whitespace-line-endings}

1. **Ayarlar → Gelişmiş → Yalnızca boşluk değişikliklerini gizle** öğesini açın.
2. Değişiklikler listesinden gizlenen, yalnızca boşluk içeren stage edilmemiş düzenlemeleri incelemek istiyorsanız ayarı kapatın.
3. Commit öncesinde gerçek farkı ve stage edilmiş içeriği inceleyin.

Ayar varsayılan olarak açıktır. Ana etkisi, uygun stage edilmemiş, izlenen metin değişikliklerini Değişiklikler listesinden, sayılardan, seçimden, toplu stage ve sürükleme işlemlerinden gizlemektir. Gizlenen dosyalar stage edilmeden kalır. Stage edilmiş dosyalar ile izlenmeyen, eklenen/silinen/yeniden adlandırılan ve ikili dosyalar görünür kalır.

Git’in liste algılaması satır içi boşlukları, yalnızca CRLF değişikliklerini ve eklenen veya kaldırılan son satır sonlarını yok sayabilir. **Yalnızca boşluk değişikliklerini gizle** açıkken fark görüntüleyici girintiyi ve satır sonundaki boşlukları ya da sekmeleri yok sayar. Kapalıyken CodeNomad satırları kırpmadan karşılaştırır: sondaki bir boşluğu sekmeyle değiştirmek satırı değişmiş olarak işaretler. Hazırlama ve commit işlemleri, görüntüleme tercihinden bağımsız olarak gerçek içeriği kullanır.

Fark görüntüleyici, boşluk ayarından bağımsız olarak satırları karşılaştırmadan önce satır sonlarını normalleştirir ve baştaki bayt sırası işaretini kaldırır. Yalnızca bu baytlar değiştiyse CodeNomad satırları vurgulamak yerine bir not gösterir. Kesin farklar önemliyse dosya baytlarını inceleyin.

## Git'i başlat {#initialize-git}

1. **Değişiklikler** veya **Commitler** öğesini depo olmayan bir klasörde açın.
2. **Git'i başlat** öğesini seçin; onay gerekmeden hemen çalışır.
3. Proje/oturum yenilenmesini bekleyin; hazır olduğunuzda stage ve commit işlemlerini açıkça yapın.

Başlatma `.git` dizinini açıkça açılan klasörde oluşturur; üst dizini başlatmaz veya ilk commiti oluşturmaz. Arka uçta Git yoksa yalnızca dizin konuşmaları ve Çalışma Alanına göz atma kullanılabilir kalır; başlatma ve Git işlemleri kullanılamaz. Bkz. [Projeler](projects.md).
