# Dosyalar ve Git

Projenizin dosyalarını okuyup düzenleyin, ajanların neyi değiştirdiğini kontrol edin ve commitleyin. Sağ panelde **Dosyalar** bölümünü açın: **Çalışma alanı** dosyaları, **Değişiklikler** henüz commitlenmemiş olanları, **Commitler** geçmişi gösterir.

## Dosyalara göz atın {#browse-workspace}

1. **Çalışma alanı** seçeneğini seçin ve klasörleri açın.
2. Bir dosyayı konuşmanın yanında okumak için üzerindeki göz düğmesini seçin. Kapatmak için yeniden seçin.

Başka bir worktree'yi okumak için **İncelenecek worktree** listesinden seçin. Konuşma olduğu yerde kalır.

Dosya ve klasörlerde **Yolu kopyala** gibi eylemler bulunur. Masaüstü uygulamasında, bu bilgisayardaki bir proje için bunları sisteminizle de açabilirsiniz.

Başka bir bilgisayardaki bir projenin dosyasında **Bir kopyasını aç**, tarayıcıda ise **Bir kopyasını indir** bulunur. Masaüstü uygulaması kopyayı **İndirilenler/CodeNomad** klasörüne kaydeder, telefon paylaşım menüsünü açar ve kopyada yapılan değişiklikler aslını etkilemez.

### Dosya listesi hakkında ayrıntılar {#file-list-details}

- Diskte yapılan değişiklikler, açık klasörlerde en fazla beş saniyede bir kendiliğinden görünür. **Yenile** hemen kontrol eder.
- Git'in yok saydığı dosyalar gösterilir. Gizlemek için **Ayarlar → Gelişmiş → .gitignore dosyalarını dikkate al** seçeneğini açın.

## Dosyalarda metin arayın {#search-file-contents}

**Çalışma alanı** görünümünde **Dosyalarda ara…** alanına yazıp Enter'a basın. Dosyayı ilgili satırda açmak için bir sonuç seçin. **Dosyalara dön** sonuçlarınızı saklar; **Sonuçları göster** onları geri getirir.

Arama, en fazla 512 bayt olan tek satırlık tam metni alır; isterseniz **Büyük/küçük harf duyarlı** seçeneğini kullanın. En fazla 100 eşleşen satır döndürür ve sonuçlar kesildiğinde bunu söyler.

## Düzenleyin ve kaydedin {#edit-save}

1. Bir metin dosyası açın. Markdown, HTML veya Mermaid (`.mmd`) için **Kaynağı göster** seçeneğini seçin.
2. Düzenleyin, sonra **Kaydet** seçeneğini seçin veya Ctrl+S'ye basın (macOS'ta Cmd+S). Kısayolu değiştirmek için [kısayollar](shortcuts.md) sayfasına bakın.

Dosya bu arada diskte değiştiyse CodeNomad üzerine yazmadan önce sorar. Taslağınızı korumak ve dosyaya dokunmamak için **İptal** seçeneğini seçin. Kaydetmek hiçbir şeyi stage etmez veya commitlemez.

### Taslaklar hakkında ayrıntılar {#file-drafts}

- Masaüstü uygulamasında **Kayan pencere**, sohbet ederken okumanızı veya düzenlemenizi sağlar. **Konuşmaya yerleştir** dosyayı geri getirir.
- **Önceki durumu geri yükle** açıkken kaydedilmemiş taslaklar yeniden başlatmadan sonra geri gelir; en fazla 32 dosya ve toplam 256 KiB.
- Pencereyi kapatırken bir taslak saklanamazsa ayrı bir pencere onu **Kopyala** ile almanızı sağlar.
- **Yenile**, bir taslağı atmadan önce sorar.

## Diğer dosyaları ve diffleri önizleyin {#preview-limits}

| Dosya | Gördüğünüz |
| --- | --- |
| Markdown | Biçimlendirilmiş sayfa. Konuşmadaki gibi [bağlantıların nerede açılacağını seçebilirsiniz](browser-sidecars.md#links). |
| HTML | Masaüstünde ve tarayıcıda, çevrimdışı işlenmiş bir sayfa: başka dosya yüklemez ve bağlantıları sayfadan dışarı çıkmaz. |
| Mermaid | [Yanıtlardakiyle aynı sınırlara](conversations.md#mermaid) sahip bir diyagram. |
| Görsel | **+** ve **-** yakınlaştırır, sürüklemek taşır, **Pencereye sığdır** sıfırlar. |
| Video | Dosyayı bir yanıttan veya dosya listesinden açın. **Oynat** düğmesine basın, kaydırıcıyı sürükleyin veya sesi kapatın. Desteklenen biçimler cihazınıza bağlıdır. |
| Diğer ikili dosyalar | Önizleme yok. |

Videolar başka bir bilgisayarda olsa bile izledikçe yüklenir. Bağlantı yeniden kurulduğunda video değişmemişse kaldığınız yerde duraklatılmış olarak açılır. Diğer önizlemeler için sınır 5 MiB'tır.

Video oynatılamazsa **Yenile** seçeneğini, yerel dosyalar için de **Varsayılan uygulamayla aç** seçeneğini kullanabilirsiniz. Linux uygulaması GStreamer kullanır. Ubuntu’da H.264 ve AAC içeren MP4 dosyalarını oynatmak için `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good` ve `gstreamer1.0-libav` paketlerini yükleyin.

## Değişiklikleri inceleyip commitleyin {#stage-commit}

**Değişiklikler** ve **Commitler** için açık bir konuşma gerekir.

1. **Değişiklikler** seçeneğini seçin, sonra diff'ini okumak için bir dosyadaki göz düğmesini seçin.
2. Dosyayı bir sonraki commite koymak için **Dosyayı stage et** seçeneğini seçin veya **Staged Değişiklikler** bölümüne sürükleyin. **Dosyayı unstage et**, düzenlemenizi kaybetmeden dosyayı çıkarır.
3. **Staged Değişiklikler** bölümünün üstüne bir mesaj yazın ve **Commit** seçeneğini seçin. Yalnızca staged içerik commitlenir.

Bir değişikliği atmak için dosyanın menüsünü açıp **Değişiklikleri At** seçeneğini seçin. Bu geri alınamaz ve yeni bir dosya silinir. Staged bir dosyayı atmak diğer düzenlemelerini de atar; onay ekranı bunu belirtir.

Özellikle ajanlar çalışırken, commitlemeden önce staged dosyaları kontrol edin.

### Ayrıntılar ve sınırlar {#commit-details}

- Birkaç dosyayı birlikte stage etmek için Ctrl veya Shift ile tıklayın (macOS'ta Cmd).
- **Değiştir**, yanında gösterilen dalın son commitini düzeltir (amend). Git hook'larını atlar ve bir dal gerektirir; kopuk (detached) HEAD olmaz.
- Uzun bir liste 200 dosya gösterir, sonra **200 tane daha göster** gelir. Toplu işlemler yalnızca görebildiğiniz dosyaları kapsar.
- Her worktree kendi commit mesajını saklar.
- Projeniz bir deponun içindeki bir klasörse ve klasör dışındaki dosyalar staged durumdaysa **Commit** reddedilir. Onları commitlemek için tüm depoyu açın.

## Commit geçmişini okuyun {#commit-history}

**Commitler** seçeneğini seçin, bir commit seçin, sonra dosyalarından birindeki göz düğmesini seçin. Her dosya commitin ilk üst commitiyle karşılaştırılır. Hiçbir şey checkout edilmez.

**Yüklenen commitleri filtrele…** yalnızca listelenmiş commitlerde arar. **Eski commitleri yükle** daha fazlasını ekler, **Yenile** yeni olanları gösterir.

## Boşluklar ve satır sonları {#whitespace-line-endings}

**Ayarlar → Gelişmiş → Yalnızca boşluk değişikliklerini gizle** açıktır. Bu durumda **Değişiklikler**, yalnızca boşluk veya satır sonu bakımından farklı olan unstaged dosyaları listelemez; diffler de girintiyi ve satır sonundaki boşlukları yok sayar. Görmek için kapatın. Staged, yeni, silinmiş, yeniden adlandırılmış ve ikili dosyalar her zaman listelenir; commitler her zaman gerçek içeriği kullanır.

Diffler satır sonlarını veya bayt sırası işaretini (BOM) asla vurgulamaz. Başka bir şey değişmediyse bir not bunu belirtir.

## Git'i başlatın {#initialize-git}

Depo olmayan bir klasörde **Değişiklikler** veya **Commitler** bölümünü açın ve **Git'i başlat** seçeneğini seçin. Açtığınız klasörde hemen çalışır ve ilk commit oluşturmaz.

Bunun için projenizin bulunduğu bilgisayarda [Git kurulu](install.md#requirements) olmalıdır.
