# Konuşmalar

Konuşma, bir ajandan bir şey istediğiniz ve çalışmasını takip ettiğiniz yerdir. Tek bir klasöre aittir ve kendi ajanını, modelini ve taslağını korur. Uygulama buna oturum da der.

## Konuşma başlatın veya yeniden açın {#navigate-conversations}

- Yeni bir konuşma için **Yeni Oturum** seçeneğini seçin. Varsayılan ajanınız ve izinlerinizle başlar.
- Bir konuşmayı yeniden açmak için **Oturumlar** altından seçin. Liste uzunsa **Oturum ara…** alanını kullanın. Bir konuşmaya döndüğünüzde okumaya kaldığınız yerden devam edersiniz.

Bu klasörde bir görevin başlattığı veya başka bir cihazdan başlattığınız konuşmalar listede otomatik olarak görünür. Göremediğiniz bir konuşma başka bir klasöre veya worktree'ye ait olabilir ya da [arşivlenmiş](#archive) olabilir.

**Önceki durumu geri yükle** açıkken masaüstü ve mobil uygulamalar konuşmayı kaldığınız yerden açar. O mesaj artık yoksa son mesajları görürsünüz.

## Yazın ve ekleyin {#drafts-attachments}

Mesaj alanına yazın ve göndermek için Enter'a basın. Yeni satır için Shift+Enter kullanın. Konuşma değiştirdiğinizde taslağınız kendi konuşmasında kalır.

- **Bu cihazdaki dosya ve görseller**: yapıştırın, mesaj alanına sürükleyip bırakın (tarayıcıda da) veya **Diğer eylemler → Dosya ekle…** seçeneğini seçin. En fazla 10 dosya ve toplam 20 MiB.
- **Projenin dosyaları**: `@` ve adın bir kısmını yazın. Yalnızca belirli satırları eklemek için `#10-25` ekleyin.
- **Ajan veya beceri**: `@` ve adını yazın.
- **Bir mesajın parçası**: metni seçin, sağ tıklayın ve **Alıntı olarak ekle** ya da **Kod olarak ekle** seçeneğini seçin.

Göndermeden önce metnin üstündeki ekleri kontrol edin. Bir dosya reddedilirse bir bildirim nedenini söyler, diğerleri kalır.

### Taslaklar ve dosyalar hakkında ayrıntılar {#draft-details}

- Taslaklar bu cihazda kalır. **Önceki durumu geri yükle** açıkken uygulamayı yeniden başlattığınızda veya tarayıcı sekmesini yeniden yüklediğinizde dosyaları ve görselleri de geri gelir.
- `@`, taslağa zaten eklenmiş görsel, ses ve videoları da bulur ve `[Image #1]` gibi bir işaret ekler; böylece hangisini kastettiğinizi söyleyebilirsiniz.
- `@file#10-25` sonrasında **Tab** yalnızca adı tamamlar, **Shift+Enter** ise metni eklemeden yolu yazar. Bir dosya en fazla 5 MiB okunabilir.
- Bir görseli yakınlaştırmak için **Görseli büyüt** seçeneğine tıklayın. Ok tuşları sonrakini gösterir, **Esc** kapatır.
- **Diğer eylemler → Prompt metnini temizle** taslağı boşaltır.

## Ajanı, modeli veya düşünme düzeyini değiştirin {#agent-model-thinking}

Henüz hiç konuşma olmayan bir klasörde bile mesaj alanının altındaki seçicileri kullanın. İstediğiniz zaman değiştirebilirsiniz: ilk mesajınızdan önce seçim yeni konuşmaya uygulanır, mevcut bir konuşmada ise geçmişini koruyarak bir sonraki mesajınızdan itibaren geçerli olur.

- **Ajan**: nasıl çalışacağı. Örneğin Plan ve Build birer ajandır.
- **Model**: yalnızca [Sağlayıcılar](providers.md#models) bölümünde görünür bıraktığınız modeller listelenir.
- **Düşünme**: model seçenek sunuyorsa ne kadar akıl yürüteceği. Yeni alt ajanlar, kendi modelleri yoksa aynı düzeyi kullanır.

## Ajan çalışırken gönderin {#follow-ups}

Beklemeniz gerekmez. Çalışma sırasında gönderilen bir mesaj **Yönlendiriliyor** olarak görünür: ajan ilerledikçe onu dikkate alır.

Bunun yerine mevcut iş bittikten sonra ele alınması için **Diğer eylemler → Mesajı kuyruğa ekle** seçeneğini seçin veya Alt+Enter'a basın (macOS'ta Cmd+Shift+Return). Bunu varsayılan yapmak için **Ayarlar → Genel** bölümünde **Gönderilen istemleri kuyruğa al** seçeneğini açın; o zaman aynı kısayol yönlendirme yapar.

Bir mesaj beklerken onu kopyalayabilir, düzenleyebilir veya kaldırabilir ya da yönlendirme ile kuyruk arasında değiştirebilirsiniz.

Ajanı durdurmak için Esc'ye iki kez basın veya **Oturumu durdur** seçeneğini seçin. Yaptıkları olduğu gibi kalır. Bir mesajda hâlâ **Yönlendiriliyor** görünüyorsa ajan ardından ona geçer.

## Geri alın, yineleyin veya fork'layın {#fork-errors}

- **Geri al**, mesajlarınızdan birinin öncesine döner. O mesajda **Buraya kadarki değişiklikleri geri al (mesajları siler)** seçeneğini seçin veya son mesaj için `/undo` yazın. Metni, değiştirebilmeniz için mesaj alanına döner.
- **Yinele**, yeni bir mesaj gönderene kadar geri aldığınızı geri getirir: **Son Mesajı Yinele** seçeneğini seçin veya `/redo` yazın. Dosyaları da geri alma öncesindeki hâline döndürür; dolayısıyla sonradan yapılan düzenlemeler kaybolur.
- **Fork**, seçtiğiniz bir noktadan yeni bir konuşma başlatır ve aslına dokunmaz. **Bu mesajdan sonra fork'la** seçeneğini seçin.

**Geri alma dosyaları da geri yükler.** O mesajdan sonra ajan çalışırken değişen her dosya, kim değiştirmiş olursa olsun, önceki hâline döner. Sizin veya başka bir konuşmanın o zamandan beri dosyada yaptığı değişiklikler de kaybolur. Hiçbir dosyaya dokunmadan geri dönmek için fork kullanın.

Bunun için bir Git deposu gerekir. Git olmayan bir klasörde dosyalar olduğu gibi kalır. Git'in yok saydığı dosyalar ve 2 MiB'tan büyük yeni dosyalar da öyle kalır.

Fork konuşmayı kopyalar, dosyaları değil: iki konuşma aynı klasörde çalışır. Dosyalarını ayırmak için [worktree](projects.md#select-create-worktree) kullanın.

## Bir yanıt başarısız olur veya durursa {#failed-reply}

- Geri sayımlı **Yeniden deneniyor**: OpenCode kendiliğinden yeniden deniyor. Bekleyin veya oturumu durdurun.
- **Gönderme başarısız**: metniniz hâlâ mesaj alanındadır. Hatayı okuyun, sonra yeniden gönderin.
- **Yeniden bağlanıyor**: CodeNomad arayı kapatıyor. Hiçbir şey iki kez gönderilmez.
- **Taslak olarak sakla**: CodeNomad mesajınızın ulaştığını doğrulayamadı. Kontrol etmek için bunu seçin. CodeNomad, OpenCode'un mesajı hiç almadığını doğruladıktan sonra yeniden gönderebilirsiniz.

Başarısız olan bir ajan dosyaları çoktan değiştirmiş olabilir. Yeniden istemeden önce [Dosyalar](files.md) bölümüne bakın.

## Komutları kullanın {#commands-shell}

Kullanılabilir komutları görmek için `/` yazın:

- `/compact`: bağlamda yer açmak için konuşmayı özetler. Önceki mesajlar okunabilir kalır.
- `/undo` ve `/redo`: geri dönün, sonra yeniden ileri gidin.
- `/btw`: [araya bir soru sorun](#side-question).
- OpenCode'unuz sunuyorsa `/goal` ve `/automation`: [bir sonuca ulaşana kadar sürdürün](#goal) veya [sonra çalıştırın](#automations).
- Kendi [özel komutlarınız](integrations.md).

### Kendiniz bir kabuk komutu çalıştırın {#shell-mode}

Boş mesaj alanına `!`, ardından komutunuzu yazın. Komut hemen konuşmanın klasöründe çalışır ve çıktısı konuşmaya eklenir. Hiçbir şey çalıştırmadan çıkmak için Esc'ye basın.

### /btw ile araya soru sorun {#side-question}

Ajan çalışırken `/btw` ve sorunuzu gönderin. Yanıt kendi penceresinde açılır ve konuşmanın parçası olmaz. Model konuşmadan yola çıkarak yanıtlar, ancak araç kullanamaz ve dosya değiştiremez. Saklamak istediklerinizi kopyalayın: başka bir konuşmaya geçtiğinizde pencere temizlenir.

## Bir hedefe doğru çalışmayı sürdürün {#goal}

`/goal` ve istediğiniz sonucu gönderin, örneğin `/goal Make every test pass`. OpenCode hedefe ulaşıldığına karar verene kadar ajan tur tur devam eder.

**Durum**, hedefi, ilerlemesini ve duraklatma, sürdürme veya temizleme düğmelerini gösterir. OpenCode; oturumu durdurduğunuzda, bir çalıştırma başarısız olduğunda veya ilerleme durduğunda, azami tur sayısına ulaşıldığında ya da OpenCode yeniden başladığında hedefi kendisi de duraklatır. Devam etmesi için hedefi sürdürün.

Birkaç ajan arasında paylaşılan daha uzun işler için [Görev](missions.md) kullanın.

## Bir şeyi sonra veya tekrar tekrar çalıştırın {#automations}

Ajandan isteyin veya `/automation` kullanın; örneğin bir derlemeyi saatte bir kontrol etmek için. Sonuç bu konuşmaya gelir.

**Durum**, konuşmanın otomasyonlarını listeler. Oradan birini hemen çalıştırabilir, duraklatabilir, değiştirebilir veya silebilirsiniz. Komut çalıştıran veya bir olayı bekleyenler ajan aracılığıyla değiştirilir.

Bir otomasyon tek bir konuşmaya aittir. Plan ve birkaç ajan gerektiren yinelenen işler için [zamanlanmış bir Görev](missions.md#daily-schedules) kullanın.

## Arka planda neler çalıştığını görün {#background-jobs}

Sağ panelde **Durum** bölümünü açın:

- **Arka Plan İşleri**: bu konuşma için sürmekte olan alt ajanlar, görseller ve videolar. Ayrıntıları için birini seçin veya **Durdur** seçeneğini seçin.
- **Arka Plan Kabukları**: geliştirme sunucusu gibi, bu klasörde hâlâ çalışan komutlar. Çıktısını okumak için birine tıklayın. **Durdur ve kaldır** komutu sonlandırır.

Uzun bir komutu bekleyen ajanı serbest bırakmak için Ctrl+B'ye basın (macOS'ta Cmd+B): komut arka planda devam eder.

## Ajanın andığı dosyaları açın {#open-files-from-replies}

Yanıttaki dosyaya tıklayarak CodeNomad'da okuyun. Proje dışındaki dosyalar salt okunurdur. Masaüstünde yerel klasörleri ve CodeNomad'ın gösteremediği dosyaları sistem açar.

[Dışarıda açma](browser-sidecars.md#links) yerel dosyanın aslını kullanır. Uzak dosyanın yalnızca dışarıda açıldığında kopyası oluşturulur. Bilgisayarda **İndirilenler/CodeNomad** klasörüne kaydedilir, telefonda paylaşım menüsü açılır, tarayıcıda bağlantı menüsündeki **Bir kopyasını indir** ile indirilir. Kopyada yapılan değişiklikler aslını etkilemez.

## Konuşmalarınızı düzenleyin {#organize}

### Listeyi okuyun {#session-list}

Ajan işinin bir kısmını alt ajana verebilir; alt ajan, ilk konuşmanın altında kendi konuşmasını alır. Bu alt oturumları göstermek veya gizlemek için ok simgesine tıklayın.

- **Çalışıyor** durumundaki ve sıkıştırılan konuşmalar meşguldür.
- Yanıtınızı bekleyen konuşma listede en başta gelir.
- **Boşta**, ajanın siz en son baktıktan sonra işini bitirdiği anlamına gelir. Konuşmayı açmak rozeti temizler.
- **Kesildi**, işin bitmeden durduğu anlamına gelir. Temizlemek için rozete tıklayın.

Birçok rozeti temizlemek için fareyle üzerlerinden sürükleyin veya bir ok simgesine sağ tıklayıp **Okundu olarak işaretle** seçeneğini seçin.

Worktree'ye göre veya **Ana oturumlar** ve **Alt oturumlar** ile filtreleyebilir; **Etkinlik**, **Oluşturulma**, **Ad** ya da **Worktree** ile sıralayabilirsiniz. Seçilen sıralama filtre çubuğu kapatıldıktan sonra da etkin kalır. Arama sonuçlarında birkaç konuşmayı seçmek için onay kutularının üzerinden sürükleyin. **Geri** ve **İleri**, ziyaret ettiklerinize döner.

Alt oturumlar çalışmaya başladığında listede açılır. Kapalı kalmaları için **Ayarlar → Genel** bölümünde **Alt oturumları otomatik genişlet** seçeneğini kapatın.

### Favoriler {#favorites}

İşaretçiyi bir konuşmanın üzerine getirin ve yıldızı seçin. Favoriler listede önce gelir ve temizlik onları korur.

### Arşiv {#archive}

Hiçbir şey silmeden bir konuşmayı listeden çıkarmak için **Oturumu arşivle** seçeneğini seçin. Yeniden bulmak için **Oturum ara…** alanını açın, **Arşivlenmiş oturumlar** seçeneğini, ardından **Oturumu geri yükle** seçeneğini seçin.

### Dışa aktarma {#export-conversation}

Komut paletini açın ve **Konuşmayı dışa aktar (JSON)** seçeneğini seçin. **Hassas verileri kısmen gizle** açıktır: her şeyi değil, çoğunu gizler; bu yüzden paylaşmadan önce dosyayı okuyun. Hâlâ yazılmakta olan yanıt dosyaya girmez.

### İçe aktarma {#import-conversation}

Komut paletinde **Konuşmayı içe aktar…** seçeneğini, ardından dışa aktarılmış dosyayı seçin. Konuşma, geçerli projede kendi izinleriniz, ajanınız ve modelinizle açılır. Dosyalar her iki yönde de 32 MiB ile sınırlıdır.

## Mesajların gösterdikleri {#message-display}

Yanıtlar biçimlendirilmiş metin, kod, diff, görsel ve matematik gösterir. Akıl yürütme ve araçlar ne kadar sürdüklerini gösterir. Daha çok veya daha az ayrıntı görmek için **Mesaj içeriği** seçeneğini kullanın: gizler, asla silmez. **Her şey** hazır ayarı her yanıtın token sayısını ve maliyetini de ekler.

Genişletmek için bir düşünce veya araç satırı seçin; gruplanmış düşünce satırları toplam süreyi ve adım sayısını gösterir. Masaüstünde bir araç satırının üzerine gelmek veya odaklanmak, durum ve süreyi işlem düğmeleriyle değiştirir (çalışan bir araç arka plan işlemini görünür tutar). Dokunmatik veya dar ekranlarda ya da bir panel yüzer durumdayken durum ve süreyi görünür tutarak işlemler için satır sonundaki **⋯** simgesine dokunun. Kompakt ekranlarda tamamlanan ve çalışan araç satırları yalnızca simge ve süreyi gösterir; hata ve bekleyen satırlar etiketlerini korur.

### Diyagramlar {#mermaid}

Ajanlar Mermaid ile diyagram çizebilir. Arkasındaki metni okumak için **Kaynağı göster** seçeneğini seçin. Diyagramlar cihazınızda çizilir. Çok büyük olanlar ile mimari, kanban ve packet türleri yalnızca kaynaklarını gösterir.
