# Konuşmalar

Mesajlar Markdown, Unicode LaTeX matematik ifadeleri, kod, farklar ve desteklenen araç sonucu görüntülerini işler. Satır içi (`$...$`, `\(...\)`) ve blok (`$$...$$`, `\[...\]`) LaTeX ifadeleri para birimlerine, kabuk değişkenlerine ve koda dokunmadan okunaklı Unicode tipografisiyle gösterilir. Çok dosyalı yamalar değişiklikleri görüntüleme sınırına kadar dosya dosya gösterir; araç çıktısı kopyalandığında tüm dosyalar dahil edilir. **Mesaj içeriği** saklanan parçaları silmeden görünürlüğü değiştirir; [Geçmiş](history.md#operation-reference) görünüm kontrolleriyle temizliği ayırır.

Akıl yürütme ve araç başlıkları her adımın ne kadar sürdüğünü gösterir; süre, adım çalışırken canlı olarak sayılır ve bir saniyenin altındaki süreler gösterilmez. **Mesaj içeriği** içinde **Tokenlar** gösterildiğinde (**Her şey** hazır ayarı bunu gösterir), her ajan mesajı son metninden sonra tek bir token ve maliyet satırıyla biter. Bu satır, yüklenmiş konuşma dökümü içinde mesajı ve **Bu yanıttan araçları ve akıl yürütmeyi kaldır** eyleminin kapsadığı araçları ve akıl yürütmeyi içeren mesajları toplar; akıl yürütme ve önbellek sayıları için satırı genişletin.

## Mermaid diyagramları {#mermaid}

Geniş akış şemaları, kullanılabilir genişliğe sığmak için yukarıdan aşağıya düzenlenebilir.

CodeNomad, `mermaid` ve `mmd` bloklarını tamamlanan satırlar geldikçe çizer. Bir satır çizilemezse son geçerli diyagram blok kapanana kadar görünür kalabilir. Kod başlığında **Kaynağı göster** / **Diyagramı göster** kullanın; Kopyala kaynak metni korur. Mimari, kanban ve packet diyagramları kaynaklarını gösterir. Çizim yereldir, ağ erişimi yoktur; sınır 50.000 karakter ve 500 kenardır.

## Konuşmaları bulma ve gezinme {#navigate-conversations}

1. **Session'lar** altında satır seçin veya üst konuşma başlatmak için **Yeni session** eylemini kullanın.
2. Üst konuşmanın okuna tıklayarak alt oturumlarını rozetlerini koruyarak genişletin veya daraltın. Açık ya da kapalı, ok alt konuşmalarının en acil durumunu gösterir: girdi bekliyor, çalışıyor, sıkıştırılıyor veya boşta; erişilebilir etiketi bunları sayar. Oka sağ tıklayıp **Okundu olarak işaretle** öğesini seçerek konuşmanın ve tüm alt oturumlarının **Boşta** ve **Kesildi** rozetlerini tek seferde temizleyin.
3. Listeyi daraltmak için **Session ara…**, **Ana oturumlar** / **Alt oturumlar**, çalışma ağacı filtresini ve **Etkinlik**, **Ad** veya **Çalışma ağacı** sıralamasını kullanın. Arama sonuçlarında, birden fazla konuşmayı tek seferde seçmek veya seçimini kaldırmak için satırların onay kutularının üzerinde sürükleyin.
4. Görüntülediğiniz konuşmaları yeniden ziyaret etmek için kenar çubuğundaki **Geri** ve **İleri** öğesini kullanın.

Konuşmayı açmadan gördüğünüzü belirtmek için **Boşta** veya **Kesildi** rozetine tıklayın (**Temizle**); odaklanmışken Enter/Boşluk da kullanılabilir. Fare veya kalemle bir rozeti basılı tutup diğerlerinin üzerinden sürükleyerek birkaçını temizleyin; dokunarak sürükleme kaydırmaya devam eder. Çalışma ve bekleyen girdi/izin göstergeleri görünür kalır. Görüntülemek **Boşta** rozetini temizler; **Kesildi** için açık bir temizleme hareketi gerekir. Onaylar bu pencerenin oturum durumuyla kaydedilir; yeni bir kesinti rozeti yeniden gösterir.

Normal gezinme hiyerarşiktir; arama/filtre sonuçları her konuşmanın kendi kimliği ve çalışma ağacıyla düz listelenir. **Ayarlar → Genel** içindeki **Alt oturumları otomatik genişlet** varsayılan olarak açıktır. Alt oturumlar çalışmaya, sıkıştırmaya veya girdi beklemeye başladığında seçili konuşmanın görünen dalları açılır. Etkinliğin dalları açmasını önlemek için seçeneği kapatın; elle genişletme ve açık gezinme kullanılabilir kalır. Otomatik açılanlar dahil açık dallar geri yüklemek üzere kaydedilir.

Geri/İleri, liste sırası değil, proje sekmesi başına, pencere başına ziyaret geçmişidir. Paletin **Önceki Session** / **Sonraki Session**'si bunun yerine görünür listeyi döndürür.

## Konuşmaları favorilerde tutun {#favorites}

Eylemleri görmek için işaretçiyi oturum satırının üzerine getirin veya satıra odaklanın. Dokunmatik ekranda eylemler doğrudan görünür. Yıldız düğmesini kullanın veya yer darsa **Diğer eylemler** (⋯) menüsünden **Favorilere ekle** ya da **Favorilerden çıkar** seçeneğini seçin.

Oturum ağacında önce yanıtınızı bekleyen istekler gelir. Favoriler yalnızca aynı üst oturuma bağlı, aynı düzeydeki oturumlar arasında öne çıkar. Dallar açık veya kapalı kalır. Aramada **Etkinlik**, gösterilen alt oturumlar dâhil eşleşen favorilere öncelik verir. **Ad** ve **Çalışma ağacı** kendi sıralamalarını kullanır.

Oturum aramasında **Yalnızca favoriler** seçeneğini kullanın. Gizli eşleşmeleri gösterme düğmesi aramayı, çalışma ağacını ve diğer filtreleri değiştirmeden her iki oturum türünü açar. **Sıfırla**, varsayılan filtre ve sıralamayı geri yükler.

Aynı CodeNomad sunucusunda aynı klasörü açan pencereler favorileri paylaşır. Oturum temizliği favorileri ve üst oturumlarını korur; açıkça silmek yine mümkündür.

## Konuşmayı dışa aktarma {#export-conversation}

Konuşmayı açın ve **Komut Paleti** içinde **Konuşmayı dışa aktar (JSON)** seçeneğini belirleyin. **Hassas verileri kısmen gizle** varsayılan olarak işaretlidir. Kimlikler, alt yollar ve izinler görünür kalabilir. Dosyayı paylaşmadan önce kontrol edin. İşareti kaldırırsanız dosya özel mesajlar, komutlar ve gizli bilgiler içerebilir.

**Dışa aktar** seçeneğini ve ardından kayıt konumunu seçin. Web’de **JSON indir** seçeneğini kullanın. Dosya, görünür geçmişin dışındakiler de dahil olmak üzere OpenCode’un kaydetmeyi tamamladığı mesajları içerir. Devam eden yanıtlar, kabuk komutları ve sıkıştırmalar dışarıda bırakılır. 32 MiB üzerindeki dışa aktarma işlemleri reddedilir.

## Konuşmayı içe aktarma {#import-conversation}

**Komut Paleti** içinde **Konuşmayı içe aktar…** seçeneğini ve ardından dışa aktarılmış bir JSON dosyası seçin. Konuşma, yeni konuşmalar için kendi ayarlarınızla geçerli projede açılır: dosyada kayıtlı izinler, aracı ve model yok sayılır. Zaten sahip olduğunuz bir konuşma değiştirilmez. 32 MiB üzerindeki dosyalar reddedilir.

## Arşivleme ve geri yükleme {#archive}

Geçmişi koruyup etkin olmayan dalı normal listeden gizlemek için satır eylemlerinden **Oturumu arşivle** seçeneğini kullanın. Seçili konuşma, çalışan işler ve yanıt bekleyen soruları olan konuşmalar erişilebilir kalır. Arşivleme işi durdurmaz, mesajları silmez ve alt oturumların kendi arşiv durumlarını değiştirmez.

Oturum aramasını açıp **Arşivlenmiş oturumlar** veya **Tüm oturumlar** seçeneğini kullanın. Satırlar **Arşivlendi** olarak işaretlenir ve **Oturumu geri yükle** eylemini sunar. Arşivlenmiş üst oturumların altındakiler dahil çocukları bağımsız bulmak için alt oturumları etkinleştirin. **Arşivlenmemiş oturumlar**, her konuşmanın kendi durumuna göre filtreler. Etkin olmayan dalı normal listeye döndürmek için arşivlenmiş üst oturumu geri yükleyin.

## Ajan, Model ve Düşünme seçimi {#agent-model-thinking}

1. Göndermeden önce ileti düzenleyicisinin altındaki ajan ve model seçicilerini kullanın.
2. Model varyant sunuyorsa **Düşünme** düzeyini seçin; **Varsayılan** OpenCode varsayılanını kullanır. Düzey tüm sekmelerde aynı konuşma için geçerlidir. Ayrı bir model atanmamışsa yeni alt ajanlar bu düzeyi devralır.
3. Bir sonucu teşhis ederken sonraki istemi gönderin ve yanıtın aracı/model meta verilerini kontrol edin.

Yeni bir konuşma, siz başka birini seçmedikçe OpenCode'un varsayılan olarak çözümlediği ajanla başlar; bu varsayılanı bir eklenti belirleyebilir. Alt ajan profilleri ajan seçicisinde ve `@` seçicisinde **alt ajan** rozetiyle işaretlenir. Seçicilerin araç ipuçları kısayollarını gösterir.

Bunlar daha önceki yanıtlara yönelik düzenlemeler değil, sonraki gönderimlere yönelik yürütme seçenekleridir. Eski bir zaman çizelgesi pasajını okumak, ileti düzenleyicisinin mevcut seçimlerini tarihsel meta verilerle değiştirmez. Model görünürlüğü, sık kullanılanlar ve sağlayıcı bağlantıları [Sağlayıcılar](providers.md)'de yönetilir.

## Taslaklar ve ekler {#drafts-attachments}

Mesajdaki metni seçip seçime sağ tıklayın. Telefonda seçenekler otomatik olarak görünür. **Alıntı olarak ekle** ve **Kod olarak ekle** metni imlecin bulunduğu yere ekler veya taslakta seçili kısmın yerine koyar. **Kopyala** yalnızca seçili metni panoya aktarır.

Başlangıçta geri yükleme açıksa masaüstü uygulaması, ek sınırları dahilinde kayıtlı taslaklardaki dosyaları ve yapıştırılan görselleri geri yükler.

Ekli bir görseli önizlemek için üzerine gelin veya ekli görselde ya da araç görselinde **Görseli büyüt** seçeneğini kullanın.
Yakınlaştırmak ve uzaklaştırmak için **+** ve **−** düğmelerini kullanın; görseli pencereye sığdırmak için yüzdeye tıklayın. Pencereye sığdırılmış ölçekte, aynı yanıttaki veya aynı ek grubundaki görseller arasında geçmek için **←** ve **→** tuşlarını kullanın. **Esc** önce yakınlaştırmayı sıfırlar, ardından önizlemeyi kapatır.

1. Seçili konuşmada yazın. Konuşma değiştirmek taslağı göndermez, korur.
2. Bu cihazdaki dosyalar için ileti düzenleyicisinin **Diğer eylemler** menüsünde **Dosya ekle…** öğesini seçin ya da dosyaları bırakın veya yapıştırın; proje dosyalarını, aracıları veya becerileri seçmek için `@` yazın.
3. Ek çiplerini inceleyin ve bir sonraki gönderimde kullanılması amaçlanmayan her şeyi kaldırın.

| Giriş | Kaynak ve etki |
| --- | --- |
| Cihaz eki | Seçici, bırakma veya pano, kullanıcı arayüzünü çalıştıran cihazdaki baytları okur; bu bir sunucu yolu değil. Bu taslağa ekli görsel, ses veya video dosyalarına **Ekler** altında başvurmak için `@` yazın; ek çoğaltılmadan `[Image #1]` gibi bir işaretçi eklenir |
| Proje `@` referansı | Çalışma ağacı dahil konuşmanın arka uçtaki projesi/Location bağlamında çözümlenir. `#7` veya `#10-25` ekleyip sonucu seçmek bu satırların UTF-8 metin anlık görüntüsünü ekler (en fazla 5 MiB okuma, ek bütçesine sayılır); **Tab** okumadan tamamlar ve **Shift+Enter** yalnızca yolu korur |
| Ajan anma | Geçmiş mesajları değiştirmeden seçili ajan referansını ekler |
| Beceri | Location bağlamının becerilerini ada/açıklamaya göre arar ve çıkarılabilir bir beceri seçimi ekler |

Cihaz dosyalarının okunabilir olması ve ek bütçesine uygun olması gerekir: her biri en fazla 20 MiB, 10 dosya ve toplamda 20 MiB. Reddedilen bir dosya eklenmez; Tüm seçimin başarılı olduğunu varsaymak yerine bildirimi inceleyin.

**Doğrudan** içindeki bir ileti dizisi de aynı sınırlarla dosya alır: dosyaları yanıt alanına yapıştırın veya bırakın ya da **Dosya ekle…** seçeneğini kullanın. Dosyalı bir mesaj başarısız olduğunda **Tekrar dene** düğmesi yalnızca uygulama dosyaları hâlâ elinde tutarken görünür. Gönderilen bir görsel kendi mesajında görünür; büyütmek için seçin. Yeniden başlattıktan sonra veya başka bir cihazda bunun için dizinin projesi açık olmalıdır; aksi halde yalnızca dosya adı görünür.

Bir beceri seçildiğinde `@query` jetonu kaldırılır ve bir çip eklenir. Gönderme işlemi, OpenCode tarafından gönderilen mesajla birlikte depolanan talimatları değil, ileti düzenleyicisi seçimini temizler. Geçmiş mesajlar beceri etiketlerini korur.

Mesaj göndermek, yukarı kaydırmış olsanız bile konuşmayı sona döndürür. Masaüstünde gönderme, klavye odağını konuşmaya taşır; böylece oklar, sayfa tuşları ve Boşluk konuşmayı kaydırır. Bir karakter yazmak, o karakterle birlikte ileti düzenleyicisine döner. **Diğer eylemler** içindeki **Prompt metnini temizle** (varsayılan **Ctrl/Cmd+K**) ileti düzenleyicisinin taslağını temizler.

Taslaklar paylaşılan OpenCode mesajları değil, istemci çalışma durumudur. Başlangıçta geri yükleme desteklenen ileti düzenleyicisi durumunu koruyabilir; ancak gönderilmemiş taslak veya eki yedek saymayın ve başka cihazda göründüğünü varsaymayın. Başlangıç verilerini temizlemeden veya geri yüklemesi kapalı istemciyi kapatmadan önce önemli metni kaydedin; bkz. [Masaüstü](desktop.md).

## Yanıtlardan dosya açma {#open-files-from-replies}

1. Aracı yanıtları proje dosyalarına göreli ve mutlak yollarla bağlantı verir.
2. Düz metin olarak veya satır içi kod içinde yazılan bir yol da, sohbetin worktree'sinin dosyayı içerdiği bilindiğinde bağlantı olur; herhangi bir yazı sisteminden dosya adları da tanınır. Var olmayan yollar düz metin olarak kalır. Masaüstü uygulamasında, bu bilgisayardaki bir proje için klasörler de bağlantıya dönüşür.
3. Düz bir tıklama, bağlantılı dosyayı sohbetin worktree'sinden okuyarak dosya önizlemesinde açar.
4. Masaüstü uygulamasında, bu bilgisayardaki bir proje için dosya önizlemesi gösterebildiği metin dosyalarını ve görselleri açar. Klasörler, diğer dosyalar (videolar, PDF'ler…), worktree dışındaki yollar ve `file:` bağlantıları, Ctrl/⌘ tıklama ve orta tıklamada her zaman olduğu gibi sisteminizle açılır; açılamazlarsa bir hata görünür.
5. Diğer durumlarda değiştirici tıklamalar (Ctrl/⌘, Shift, orta tıklama) ve oturumun worktree'si dışındaki bağlantılar normal bağlantı davranışını korur.

## Komutlar ve Shell modu {#commands-shell}

1. `/` yazın, özel bir komut seçin ve bağımsız değişkenlerini girin. Mevcut taslağı bağımsız değişken olarak kullanmak için taslağın başına `/` yazıp komutu seçin. İmleçten sonraki metin korunur.
2. Doğrudan kabuk komutu için boş ileti düzenleyicisinin başına `!` yazın — ya da ileti düzenleyicisi boşken konuşmayı okurken `!` yazın — böylece alan odaklanır ve **Shell modu** açılır.
3. Komutu gönderin. Komut ve çıktısı, sohbet içinde bir aracı kabuk çağrısı gibi görünür. Shell modundan çalıştırmadan çıkmak için Escape veya boş alanda Backspace kullanın.

Yalnızca bilinen eğik çizgi komut adları özel komut yolunu kullanır; bilinmeyen `/text` sıradan istemdir. Dosya/görüntü ekleri bu yolla gönderilmez ve sonraki istem için kalır; argümanlarda kullanılan yapıştırılmış metin argümanlara çözümlenir.

Shell modu, modelin bir komut önerme isteğini değil, yerel bir oturum kabuğu isteğini çalıştırır. Yürütme ana bilgisayarında dosyaları değiştirebilir ve işlemleri başlatabilir. Profil ortamı ayarları bir sonraki istemden, özel komuttan veya kabuk isteğinden önce uygulanır; mevcut bir hizmeti yeniden başlatmazlar. Bkz. [Entegrasyonlar](integrations.md) ve [OpenCode kurulumu](opencode.md).

## Takipleri yönlendirin, sıraya koyun ve düzenleyin {#follow-ups}

1. **Ayarlar → Genel** bölümünde, oturum meşgulken gönderilen takipleri kuyruğa almak için **Gönderilen istemleri kuyruğa al** seçeneğini açın; çalışan görevi yönlendirmek için kapalı bırakın (varsayılan).
2. Oturum meşgulken bu davranışı kullanarak bir takip gönderin. Diğer davranış için ileti düzenleyicisinin **Diğer eylemler** menüsünde **Mesajı kuyruğa ekle** veya **Şimdi yönlendir** öğesini seçin ya da alternatif gönderme kısayolunu kullanın (Windows ve Linux'ta varsayılan **Alt+Enter**, macOS'ta **Cmd+Shift+Return**; bkz. [Kısayollar](shortcuts.md)).
3. İstem kuyruğunda, giriş hala beklemedeyken **Kopyala**, **Şimdi yönlendir**, **Kuyruğa al**, **Kuyruktaki promptu düzenle** veya **Kuyruktaki promptu kaldır** öğesini kullanın. CodeNomad'ın henüz OpenCode'a iletmediği bir istem, düzenleme dışında aynı eylemleri sunar.

| Teslimat | Etki |
| --- | --- |
| Yönlendir | Devam eden yürütme için yerel yönlendirme girişi |
| Kuyruk | Sonradan işlenmek üzere tutulan OpenCode takip girdisi |

Oturum boşta ise normal gönderme, bu anahtardan bağımsız olarak standart hemen gönderme yolunu kullanır ve **Diğer eylemler** alternatifi kullanılamaz. Düzenleme bekleyen istemi ve kaldırılabilir eklerini ileti düzenleyicisine getirir; **Düzenlemeyi iptal et** düzenleme akışından çıkar. OpenCode tarafından işlenmiş istem artık düzenlenebilir bekleyen kayıt değildir. Kaydı kaldırmak yapılmış işi geri almaz.

Gönderme girişimi bittiği hâlde gönderim doğrulanmadıysa **Taslak olarak sakla** seçeneğini seçin. CodeNomad bir kez kontrol eder: Oturum boştaysa ve OpenCode tam olarak bu kimliğe sahip mesajın bulunamadığını bildirirse taslağı yeniden gönderebilirsiniz. Oturum hâlâ çalışıyorsa, mesaj bulunduysa veya kontrol başarısız olursa CodeNomad gönderimin neden engellendiğini gösterir. Hiçbir şey otomatik olarak gönderilmez. İlk mesaj hâlâ ulaşabilir veya zaten işlenmiş olabilir; yeniden göndermeden önce konuşmayı ve mesaj kuyruğunu kontrol edin.

## /btw ile yan soru sorun {#side-question}

1. Mevcut bir görüşmede `/btw your question`'yi veya yan soru penceresini açmak için `/btw`'yi gönderin.
2. Cevabı okuyun, **Yanıtı kopyala** öğesini kullanın veya beklemedeyken **Soruyu iptal et** öğesini seçin.
3. İşiniz bittiğinde pencereyi kapatın.

Bu, oturum bağlamını kullanan ayrı bir model isteğidir. Bir araç döngüsü çalıştırmaz, eylemde bulunmaz veya sorusunu/cevabını konuşmaya eklemez. Dosya/resim ekleri ileti düzenleyicisinde kalır; Soruda kullanılan yapıştırılan metin metin olarak dahil edilir.

Yan soru penceresi, ileti düzenleyicisini kaydırmadan konuşmanın üzerinde kalıcı olmayan bir katman olarak yüzer; kapatmak için **Escape** tuşuna basın ve yeni bir model isteği başlatmadan son yanıtı yeniden açmak için `/btw` gönderin. Kapatmak ana oturumu kesmeden bekleyen yan isteği iptal eder. Etkin konuşmadan ayrılmak bu geçici pencereyi temizler; gerekeni önce kopyalayın.

## /goal ile bir hedefe doğru çalışmayı sürdürün {#goal}

1. `/goal` ve ardından bir hedef gönderin, örneğin `/goal Make every test pass`. Oturum, OpenCode'un hedef denetçisi hedefe ulaşıldığına karar verene kadar tur tur çalışmayı sürdürür.
2. Görüşmenin bir hedefi olduğu sürece **Durum**, onu **Tokenlar** üzerinde tek bir satırda gösterir: durumu (**Etkin**, **Duraklatıldı** veya **Ulaşıldı**), hedef ve izin verilen en fazla turdan kullanılan turlar. Hedefin tamamını, son değişikliğin nedeniyle (hedefin neden duraklatıldığı veya neden ulaşıldığı gibi) birlikte okumak için hedefin üzerine gelin veya ona odaklanın.
3. O satırda **Hedefi duraklat** veya **Hedefi sürdür** öğesini kullanın ya da `/goal pause` veya `/goal resume` gönderin. Hedefi kaldırmak için **Hedefi temizle** öğesini veya `/goal clear` komutunu kullanın.

Bir hedef kendi görüşmesine aittir: alt oturumlar ve çatallar hedefsiz başlar. OpenCode; oturumu durdurduğunuzda, bir çalıştırma başarısız olduğunda, ilerleme durduğunda, tur sınırına ulaşıldığında veya hizmet yeniden başladığında hedefi kendisi de duraklatır; devam etmek için sürdürün. Duraklatmak veya temizlemek, yapılmış işi geri almaz. Hedef yoksa veya hedef desteği olmayan bir OpenCode hizmetinde satır görünmez.

## /automation ile oturum otomasyonlarını izleyin {#automations}

1. Bir konuşmada `/automation` ile (veya ajanın otomasyon araçlarıyla) zamanlanmış ya da olay tabanlı otomasyonlar oluşturun veya yönetin.
2. Konuşmanın otomasyonları olduğu sürece **Durum**, bunları **Tokenlar** üzerinde (etkin bir hedef varsa **Hedef** altında) listeler: her satır durumu (**Etkin**, **Duraklatıldı** veya **Tamamlandı**), adı, sonraki çalıştırmayı ya da kuralı ve çalıştırma sayısını gösterir. Tamamlananlar açılana kadar **Tamamlananlar (N)** altında katlı kalır.
3. Tetikleyiciyi, zamanlamayı ve son çıktıyı görmek için satırın üzerine gelin veya odaklanın ya da ayrıntı penceresini açmak için tıklayın. Satırdaki **Şimdi çalıştır** (OpenCode desteklediğinde etkin zamanlanmış otomasyonlar için), **Otomasyonu duraklat**, **Otomasyonu sürdür** veya **Otomasyonu sil** düğmeleriyle doğrudan yönetin. Bir çalıştırma sürerken satır **Çalışıyor** gösterir ve **Şimdi çalıştır** düğmesini gizler.
4. **Otomasyonu düzenle**, zamanlanmış bir istem otomasyonunun adını, zamanlamasını, istemini ve bitişini değiştirir; geçmişi korunur. Zamanları `2027-01-31T09:00` veya `in 8 hours` biçiminde yazın; bitişi kaldırmak için **Bitiş** alanını boşaltın. Kabuk, kod ve olayla tetiklenen otomasyonlar aracı üzerinden değiştirilir. Otomasyon bu sırada değiştiyse hiçbir şey kaydedilmez.

Yalnızca etkin konuşmaya ait otomasyonlar gösterilir. Bir otomasyonu silmek geri alınamaz ve yapılmış işi geri çevirmez. Otomasyon yoksa veya otomasyon API'sini sunmayan bir OpenCode hizmetinde blok görünmez.

## Oturum arka plan işlerini izleyin {#background-jobs}

1. Etkin bir konuşmada sağ panelden **Durum** sekmesini açın ve çalışma ağacına bağlı **Arka Plan Shell'leri** bölümünden ayrı olarak **Arka Plan İşleri** bölümünü genişletin.
2. Her satır shell dışı bir arka plan görevini (**Alt ajan**, **Görsel**, **Video** veya **Kod Modu**), durumunu (**Çalışıyor**, **Tamamlandı**, **Başarısız** veya **İptal edildi**), başlığını, bildirildiğinde gerçek ilerleme çubuğunu, aşama veya durum iletisini ve çalışırken kalan süre tahminini gösterir. Sınırlı tam ayrıntıları görmek için satırın üzerine gelin, odaklanın, `Enter` veya `Space` tuşuna basın ya da satıra dokunun.
3. 32'den fazla iş listelendiğinde tüm girdiler arasında gezinmek için **Önceki sayfa** ve **Sonraki sayfa** düğmelerini kullanın. **Arka Plan İşleri** bölümünü daraltın, gizleyin veya **Sağ paneli özelleştir** üzerinden sırasını değiştirin.

Çalışan satırda, o işi onay istemeden durduran bir **Durdur** düğmesi bulunur; satır ardından OpenCode'un bildirdiği durumu gösterir. OpenCode işleri iptal edemiyorsa düğme görünmez. Bölüm başlangıçta daraltılmış olarak açılır, yalnızca etkin konuşma için genişletildiğinde yüklenir, konuşma değiştirildiğinde yeniden daralır, açıkken iş güncelleme olaylarıyla yenilenir, iş olmadığında **Arka plan işi yok.** durumunu gösterir ve geçici bir okuma hatasında **Yeniden dene** sunar. OpenCode hizmeti bu rotayı sunmuyorsa bölüm gizli kalır.

## Başarısız bir çalıştırmayı çatallayın, geri alın ve kurtarın {#fork-errors}

Geri alma, seçilen mesajı ve sonrasındaki her şeyi kaldırır, mesajın metnini de taslağın yerine yazma alanına koyar. Önce devam eden yanıtı durdurur. Git deposunda dosyalar da geri alınır: kaldırılan yanıtların değiştirdiği dosyalar önceki durumlarına döner; sizin veya aynı klasördeki başka bir konuşmanın o zamandan beri bu dosyalarda yaptığı değişiklikler kaybolur. Git'in yok saydığı dosyalar ile 2 MiB'tan büyük yeni dosyalar olduğu gibi kalır; Git bulunmayan bir klasörde ise tüm dosyalar olduğu gibi kalır. Yeni bir mesaj gönderene veya konuşmayı sıkıştırana kadar, konuşmanın üzerindeki **Son Mesajı Yinele** mesajları ve dosyaları geri yükler; bu dosyalarda sonradan yapılan değişikliklerin yerini alır. Hiçbir dosyaya dokunmadan geri dönmek için, tutmak istediğiniz son yanıtta **Bu mesajdan sonra fork'la** öğesini kullanın. Geri alma ve araçları ve akıl yürütmeyi kaldırma, sunucu desteği gerektirir.

1. Bu noktadan ayrı bir konuşma başlatmak için **Bu mesajdan sonra fork'la** öğesini seçin. Kopya, oturum listesinin en üst düzeyinde görünür. İlk konuşma olduğu gibi kalır. Uzun bir konuşmanın kopyalanması zaman alır: düğme kopyalamanın sürdüğünü gösterir ve çalışmaya devam edebilirsiniz. Hâlâ ilk konuşmadaysanız kopya hazır olunca açılır; değilseniz oturum listesinde görünür.
2. Geri almak için **Buraya kadarki değişiklikleri geri al (mesajları siler)** öğesini dikkatlice inceleyin. Son tur yüklendiğinde geri alınabilecek bir kullanıcı mesajı varsa palette **Son Mesajı Geri Al**, hazırlanmış bir geri alma işlemi varsa **Son Mesajı Yinele** kullanılabilir.
3. Yürütme başarısız olursa, tekrar göndermeden önce yanıt hatasını ve tüm **Gönderme başarısız** ayrıntılarını inceleyin.

Çatallama seçilen noktaya kadar konuşma bağlamını kopyalar; Git çalışma ağacı oluşturmaz veya dosyaları yalıtmaz. Özgün akışı yeniden yazmadan alternatif konuşma istiyorsanız çatallama kullanın.

Geri sayım içeren bir **Yeniden deneniyor** durumu, OpenCode'un bir sağlayıcı hatasını kendiliğinden yeniden denediği anlamına gelir; tekrar göndermek yerine bekleyin veya oturumu durdurun. Başarısız çalıştırma araçları zaten yürütmüş olabilir: yeniden denemeden önce [Dosyalar](files.md), bekleyen [istekler](permissions.md) ve OpenCode etkinliğini inceleyin. **Session'ı durdur** yürütmeyi keser, dosya veya dış hizmet değişikliklerini geri almaz.

**Yeniden bağlanıyor**, CodeNomad'ın olay akışını yeniden kurduğunu veya konuşma geçmişini yenilediğini gösterebilir. Zaten yüklenmiş bir konuşmada, bağlantı kesildiğinde daha eski bir sayfa isteği sürmüyorsa yeniden bağlandıktan sonra geçmiş güncellenirken normal mesajlar gönderebilirsiniz. `/undo` gibi geçmişi kullanan işlemler yenilemenin tamamlanmasını bekler. Gönderim reddedilirse taslak korunur ve hata gösterilir. Gönderim doğrulanmadıysa [**Taslak olarak sakla**](#follow-ups) ile kontrol edin. Doğrulanmamış bir eğik çizgi komutu alındısını bekler. Yeniden bağlanınca hiçbir şey otomatik olarak tekrar gönderilmez.

Otomatik kaydetme, kapalı konuşmalardaki doğrulanmamış mesaj veya komutların en eski gönderim kayıtlarını kaldırabilir. Kaldırılan kayıtlar yeniden başlatmadan sonra gönderimi engellemez.
