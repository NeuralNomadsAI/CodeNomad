# Görevler

Görev, tek bir konuşma için fazla büyük işler içindir. Bir hedef verirsiniz, koordinatör ajan onu başka ajanlar için işlere böler ve çalışma bitince size rapor verir.

Örneğin "Add offline mode" adlı bir Görev, dördü paralel olmak üzere on iş çalıştırdı. `npm run preview` komutunu çalıştırmak için bir izin istedi ve inceleme bir hata bulunca bir düzeltme işi ekledi.

## Görev oluşturun {#create}

1. Sağ panelde **Görevler** bölümünü açın ve **Görev oluştur** seçeneğini seçin.
2. **Hedef** alanına istediğiniz sonucu ve nasıl kontrol edileceğini yazın.
3. **Otomatik başlat** seçeneğini açın, sonra **Oluştur** seçeneğini seçin.

Diğer her şeyin bir varsayılanı vardır. İsterseniz [seçenekleri ayarlayabilir](#mission-instructions) veya [zamanlamayla çalıştırabilirsiniz](#daily-schedules).

Projenin herhangi bir konuşmasındaki bir ajandan da Görev oluşturmasını isteyebilirsiniz. Zamanlaması yoksa hemen başlar: önce kontrol etmek istiyorsanız ajandan başlatmamasını isteyin. Kendi konuşmasını alır veya isterseniz mevcut konuşmayı kullanır. Ajanlar projenin Görevlerini listeleyebilir, değiştirebilir, duraklatabilir, sürdürebilir, durdurabilir ve silebilir.

## Başlatın {#automatic-start}

**Otomatik başlat** kapalıyken (varsayılan) Görev **Hazır** durumunda bekler. Kontrol edin, seçin ve **Başlat** seçeneğini seçin.

CodeNomad bir oluşturmayı doğrulayamazsa yeniden denemeden önce **Durumu denetle** seçeneğini seçin.

## Takip edin {#tracking}

Liste en yeni Görevleri önce gösterir; birini bulmak için **Görevleri filtrele** alanını kullanın. İşlerini görmek için bir Göreve tıklayın. Görev seçiliyken:

- **Özet**, neyin başarıldığını, engelleri ve koordinatörün son raporunu gösterir.
- Özetin üstündeki **Düğüm görünümü**, görevi, işleri, döngüleri ve alt görevleri kaydırılıp yakınlaştırılabilen bir grafikte gösterir (sürükleme, Shift+sürükle ile **Alan yakınlaştır**, **Grafiği sığdır**). Üst çubukta **Mermaid kopyala** ve **SVG dışa aktar** bulunur. Çok turlu döngüler **Daraltılmış** ve **Genişletilmiş** arasında geçer; alt görevler yerinde genişletilir veya gezinme yoluyla açılır. Bir düğüme tıklamak yan veya alt inceleyicide durum, karar, profil ve tam atama iletisini açar, gelecek adımları (başlık, özet ve rol) düzenlemenizi, bekleyen istekleri yanıtlamanızı (**Yanıtla**), iletiyle engeli kaldırıp devam etmenizi, tamamlanan veya başarısız adımları yeniden çalıştırmanızı veya koordinatöre kısa bir talimat göndermenizi sağlar; Enter veya çift tıklama işin tam sayfasını açar.
- **Konuşmayı aç** koordinatörü gösterir. Oradan ona yazabilirsiniz.
- Bir iş için **Görevin konuşmasını aç** seçeneğini seçin.

Düğüm görünümünde üzerinde çalışılan iş "Atandı" gösterir. "Sırada" başlayabilir, "Bekliyor" başka bir işe bağlıdır ve "Geri çekildi" plandan çıkarılmıştır.

Liste yüklenmezse **Yeniden dene** seçeneğini seçin.

## Yanıtlayın {#questions}

Bir Görev, **Hedef** veya **Notlar** alanı istemedikçe yol boyunca size soru sormaz. Koordinatör kendisi karar verir ve önemli seçimleri sonunda size bildirir.

Ajanlarının yine de [izne](permissions.md) ihtiyacı olabilir. İsteği açmak için bekleyen Görevi veya işi seçin, sonra yanıtlayın.

**Gözetimsiz mod** açıkken (görev veya zamanlama düzenleyicisinde), etkin bir izin veya form isteği ajanları kesmeden görevi yanıt bekliyor olarak duraklatır ve yanıtladığınızda otomatik sürdürür (elle duraklatmadığınız sürece). Yalnızca engellenmiş iş kaldığında inceleyicide **Engeli kaldır ve devam et** ile yanıtınızı bekler.

Bir karar işi, kararı sizin mi koordinatörün mü verdiğini belirtir. Sonucu ve kanıtları okumak için onu seçin.

## Duraklatın veya sonlandırın {#controls-recovery}

Listenin üstündeki düğmeleri kullanın:

- **Duraklat**, sürmekte olan işin bitmesine izin verir ve yeni bir şey başlatmaz. Devam etmek için **Sürdür** seçeneğini seçin.
- **Diğer eylemler** altındaki **Şimdi kes**, çalışan konuşmaları hemen durdurur. Yarım bıraktıklarını kontrol edin.
- **Görevi kalıcı olarak durdur**, onayınızdan sonra Görevi bitirir. Bir çalıştırma sırasında durdurulan zamanlanmış Görev yeniden başlatılmaz.
- **Zamanlamayı kalıcı olarak durdur**, iki çalıştırma arasında zamanlamayı bitirir. Görev listede kalır.

Bir Görevi duraklatmak veya durdurmak, başlattığı alt Görevleri de duraklatır veya durdurur.

Bir işlem doğrulanmazsa yenisini oluşturmak yerine **Durumu denetle** seçeneğini seçin. Başarısız bir Görev **Kesintiye uğrayan görevi kurtar** seçeneğini sunabilir.

## Seçenekleri ayarlayın {#mission-instructions}

- **Başlık**: isteğe bağlı, en fazla 60 karakter. Yoksa liste hedefin ilk cümlesini gösterir.
- **Notlar**: koordinatör için bağlam. Her işin uyması gereken bir sınırı **Hedef** alanına yazın.
- **Üst görev**: bunu bir [alt Görev](playbooks.md#sub-missions) yapar.

Bir Görevi sonradan değiştirmek için **Diğer eylemler → Seçili görevi düzenle** yolunu izleyin, sonra **Kaydet** seçeneğini seçin.

### Rehber seçin {#playbooks}

**Rehber**, koordinatörün çalışma biçimidir: varsayılan **Esnek görev**, ayrıca **Hata ayıklama**, **Keşif**, **Ürün teslimi** veya **İki modeli karşılaştır**. Bkz. [Rehberler](playbooks.md).

İşlere, **Hedef** istemedikçe commit atmamaları, push yapmamaları, pull request açmamaları veya issue değiştirmemeleri söylenir. Bu bir kilit değil, bir talimattır: ajanların neler yapabileceğine [izinler](permissions.md) karar verir.

### Ajanları ve modelleri seçin {#agents-models}

Her rolün **Ajan**, **Model** ve **Düşünme** düzeyini ayarlamak için **Ajanlar ve modeller** bölümünü açın. Başlığı etkin seçimi gösterir ve düzenlerken kaydetme işlemi güncelleyecekse `mevcut → yeni` biçiminde görünür.

- Varsayılanlarınızı **Ayarlar → Görevler** bölümünde **Genel** veya tek bir rehber için belirleyin. **Devral** üzerindeki alanlar önce rehberi, sonra **Genel** ayarını izler; çözümlenen değerleri bu Göreve kopyalamak için **Seçimleri sabitle** düğmesini seçin.
- Düzenlenen bir Görevi kaydetmek gelecek görevleri günceller ve koordinatörün kendine özel bir konuşması varsa boşta olduğunda bu konuşmayı da günceller. Paylaşılan konuşma kendi seçimini korur.
- **İki modeli karşılaştır** iki farklı model gerektirir; **Model A** ve **Model B** genel modeli devralmaz. Kör hakem, başka birini seçmezseniz koordinatörün modelini kullanır.

### Yapılandırmayı kaydedin {#saved-briefs}

**Yapılandırmayı kaydet**; hedefi, notları, rehberi, ajanları ve **Otomatik başlat** ayarını saklar, zamanlamayı saklamaz. **Bir yapılandırma seçin** formu onunla doldurur.

Birini güncellemek için aynı adla kaydedin ve **Değiştir** seçeneğini seçin. Kaldırmak için **Ayarlar → Görevler** bölümünü kullanın.

### Alt ajan derinliğini sınırlayın {#profiles}

**Ayarlar → Görevler** bölümündeki **Alt ajan derinliği**, ajanların kaç düzey alt ajan başlatabileceğini belirler. Yalnızca Görevlere değil, projenin tüm OpenCode konuşmalarına uygulanır.

**Devral** seçeneğini veya en fazla 10 olan bir sayı seçin. Seçim hemen kaydedilir ve çalışan konuşmalar değişmez. Bir sayı, başka bir yapılandırma dosyası yasaklasa bile General alt ajanlarının o derinliğe kadar kendi alt ajanlarını başlatmasına da izin verir. Bilgi düğmesi geçerli derinliği ve ilgili dosyaları gösterir.

## Zamanlamayla çalıştırın {#daily-schedules}

Bir Görev tekrar tekrar veya bir projede bir şey değiştiğinde çalışabilir.

1. Formda **Şu durumda başlat** altında **Zamanlama** seçeneğini seçin. Zamanlama, her gün 09:00 olarak başlar.
2. Zamanlamayı değiştirin, **Otomatik başlat** seçeneğini açın, sonra **Oluştur** seçeneğini seçin.

**Otomatik başlat** açıkken Görev ilk tarihini bekler. Kapalıyken duraklatılmış olarak oluşturulur.

Listede tek satır olarak kalır ve tek bir koordinatör konuşmasını korur. Sonraki başlatmayı, **Önceki çalıştırmalar** listesini (son 20'si; başarısız olanların nedeniyle), **Duraklat**, **Sürdür** ve **Seçili görevi düzenle** öğelerini görmek için seçin.

Bilgisayar ve CodeNomad sunucusu çalışıyor olmalıdır. Bkz. [neler çalışmaya devam eder](#lifetime).

### Ne zaman başlayacağını seçin {#native-scheduling}

Seçenekler: **Her gün**, **Her N saatte**, **Her N dakikada**, **Seçilen hafta günleri**, **Her ayın belirli günü**, **Bir kez, belirli tarihte** ve **Gelişmiş (cron)**.

- **Kayıtlı saat dilimi (IANA)** alanını kontrol edin: yerel saat diliminizle başlar.
- **Her ayın belirli günü**, o günü bulunmayan ayları atlar.
- **Bir kez, belirli tarihte** bir olayla birleştirilemez.
- **Ölçüt ekle** başka bir zamanlama veya olay ekler.

### Bir olayda başlatın {#scheduling-conditions}

Bir ölçütün türünde bir olay seçin:

- **Belirtilen dosyalar değişir**: projenin dosyaları, her satıra bir yol, en fazla 128.
- **Yerel dalda yeni commit'ler** veya **Uzak dalda yeni commit'ler**.
- **Depo etkinliği**: GitHub, GitLab veya Gitea'da yeni ya da birleştirilmiş bir pull request (merge request) veya yeni bir issue.
- **Yeni GitHub pull request**, **Yeni GitHub issue**, **Yeni GitHub bildirimi** veya **Yeni Dependabot uyarısı**.

Tek başına kullanılan olaylar 15 dakikada bir kontrol edilir. Bir zamanlamadan sonraya konan olay, onun koşuludur ("eğer"): her tarihte Görev yalnızca bir şey değiştiyse başlar. Aynı türdeki ölçütler "veya" ile bağlanır.

İlk kontrol yalnızca mevcut durumu kaydeder; bu yüzden önceki değişiklikler hiçbir şey başlatmaz.

Bir forge'u okumak için CodeNomad, sunucuyu çalıştıran bilgisayardaki `gh`, `glab` veya `tea` araçlarını kullanır. github.com, gitlab.com, codeberg.org ve gitea.com üzerindeki herkese açık depolar bunlar olmadan okunabilir. GitHub bildirimleri ve Dependabot uyarıları, bunlara erişimi olan oturum açmış bir `gh` gerektirir.

### Çalıştırmalar, bekleme ve sınırlar {#scheduling-limits}

**Koordinatör oturumu** altında **Yeni oturum**, Göreve kendi konuşmasını verir. **Mevcut oturum** ise projenin konuşmalarından birini kullanır; o konuşma geçmişini, modelini ve izinlerini korur. Aynı konuşmayı paylaşan Görevler sırayla çalışır.

- Çalıştırmalar asla üst üste binmez. Görev çalışırken veya duraklatılmışken zamanı gelen başlatma, o çalıştırmanın bitmesini bekler.
- Sunucu durmuşken kaçırılan başlatmalar bir kez gerçekleşir. Siz duraklatmışken geçen tarihler, tek seferlik başlatma dışında atlanır.
- Her başlatma işi yeniden planlar ve bitmemiş işleri korur.

Formun gösteremediği bir zamanlama **Kayıtlı zamanlama ilkesi** olarak görünür ve siz değiştirene kadar aynı kalır.

## İşaretleri anlayın {#status-colours}

Bir Görevin satırı durumunu söyler: "Sürüyor", "Duraklatıldı", "Hazır", "Zamanlanmış çalıştırma bekleniyor", "Kesintiye uğradı", "Tamamlandı", "Başarısız" veya "Durduruldu". Zamanlanmış Görevde bir yineleme simgesi bulunur.

Biten bir işin işaretini temizlemek için onu seçin veya **Okundu olarak işaretle** seçeneğini seçin.

## Raporları okuyun {#briefings}

**Özet**, kaydedilen başarıları, bildirilen engelleri ve son raporu listeler. Zamanlanmış bir Görevde **Önceki çalıştırmalar** da bulunur.

## Bir Görev kendini duraklattığında {#coordinator-goal}

Tur sayısında sınır yoktur. CodeNomad, koordinatörünü kestiğinizde veya ilerleme olmayan beş turdan sonra Görevi duraklatır. Başarısız bir turun ardından 1, 4, 16 ve 64 dakika sonra yeniden dener, ardından duraklatır. Devam etmek için **Sürdür** seçeneğini seçin.

## Ona önceki bağlamı verin {#context-flow}

Yeni bir Görev diğer konuşmalarınızı bilmez. Önemli olanları **Hedef** veya **Notlar** alanına yazın.

### Ajanlardan eski konuşmalarda arama yapmasını isteyin {#context-search}

CodeNomad çalışırken ajanlar projenin kayıtlı konuşmalarında arama yapabilir. Önceki sonuçlar önemliyse bunu isteyin.

## Neler çalışmaya devam eder {#lifetime}

Siz bir projeyi veya tüm pencereleri kapattığınızda, bilgisayar açık kaldığı sürece Görevler devam eder. **Ayarlar → Genel → CodeNomad çalışırken bilgisayarı uyanık tut**, zamanlanmış çalıştırmalar arasında uykuya geçmesini de engeller.

CodeNomad sunucusu durduğunda, çalışmakta olan bir ajan turunu bitirir. Sunucu dönünce Görev devam eder; duraklattığınız veya durdurduğunuz şeyler öyle kalır. Eski bir sürüme dönmek için [Güncellemeler](updates.md) sayfasına bakın.

## Görevi silin {#cleanup}

Görevi seçip **Seçili görevi sil…** seçeneğini seçin, sonra onaylayın. Bu, çalışmasını durdurur ve alt Görevlerini de kaldırır. **Bir daha sorma**, **Ayarlar → Genel** bölümünde **Bir görevi silmeden önce onay iste** seçeneğini yeniden açana kadar soruyu atlar.

Konuşmaları saklanır. CodeNomad'ın bunun için oluşturduklarını, alt oturumlar dahil silmek için **Ayarlar → Görevler** bölümünde **Bir görevi silmek, görev düğümlerinin konuşmalarını da siler** seçeneğini açın. Kendi seçtiğiniz veya bitmemiş başka bir Görevin kullandığı konuşma saklanır.

## Görevleri gösterin veya gizleyin {#activation}

**Sağ paneli özelleştir** içinde **Görevler** seçeneğini kapatın ve onaylayın. Bu, Görevleri sunucuda kapatır: hiçbir şey başlatılmaz ve ajanlar Görev araçlarını kaybeder. Hiçbir şey silinmez. Kaldığınız yerden devam etmek için yeniden açın.
