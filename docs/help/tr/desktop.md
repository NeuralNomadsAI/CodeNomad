# Masaüstü pencereleri ve veriler

## Pencereler, sekmeler ve paylaşılan hizmet {#windows-tabs}

Windows ve Linux’ta bir menüyü açıp işaretçiyi başka bir menünün başlığına götürerek o menüye geçebilirsiniz.

1. Geçerli pencerede boş bir sekme açmak için **Yeni sekme** öğesini kullanıp proje seçin.
2. Ayrı bir uygulama penceresi için **Pencere → Yeni pencere** öğesini kullanın: Windows'ta `Ctrl+Shift+N`, Linux'ta `Ctrl+Alt+N` veya macOS'ta `Cmd+Option+N`.
3. Yeni bir pencere açmak yerine açık bir pencereye dönmek için **Ayarlar → Gelişmiş** bölümünde **İkinci başlatmada mevcut pencereye odaklan** öğesini etkinleştirin.

Yerel projelerde **Dosya** menüsü ve **Komut Paleti**, etkin çalışma ağacını dosya yöneticisinde, terminalde veya desteklenen bir düzenleyicide açar. Sistemde bir dosya veya klasör açmak için **Dosyalar → Çalışma alanı** bölümündeki ilgili satırın eylemlerini kullanın.

Proje sekmeleri, seçilen konuşmalar ve düzen bir pencereye aittir. OpenCode oturumları/mesajları paylaşılan yerel OpenCode hizmetine aittir: aynı konuşmayı başka bir pencere görebilir. Proje sekmesini kapatmak projeyi CodeNomad'de kapatır, OpenCode oturumlarını kapatmaz; onları yeniden bulmak için projeyi tekrar açın. Aynı proje bağlantısını gösteren başka bir pencere de sekmesini kapatır ve bir bildirim gösterir; aynı klasörün ayrı açılmış sekmeleri etkilenmez. Bir pencereyi kapatırken veya yeniden yüklerken ya da uygulamadan çıkarken CodeNomad, pencere durumu kaydedildikten sonra sunucudaki proje bağlantılarını serbest bırakır. Başlangıçta geri yükleme, kayıtlı sekmeleri yeniden bağlar; bkz. [Projeler](projects.md). Pencere kapandıktan sonra da OpenCode çalışması ve planlanmış Görevler devam edebilir.

Pencere değiştirseniz bile masaüstü otomasyonu aracının incelediği pencerede kalır. Aracı, `codenomad.inspect({targets:true})` ile bu sunucuya bağlı diğer bilgisayarlardakiler dahil kullanılabilir pencereleri listeleyebilir ve döndürülen kimlikle başka bir pencereyi inceleyebilir.

Aracı ana pencereden **Ayarlar** bölümünü açabilir, `settings` penceresini seçebilir, tercihleri değiştirip pencereyi kapatabilir. Kaydedilmemiş değişiklikler için elle kullanımdaki onaylar geçerlidir.
Uygulama penceresindeki yerel işaretçi ve klavye girdileri ana sayfayla sınırlıdır. Bir konuşmanın web önizlemesi için ayrı önizleme araçlarını kullanın.

Uygulama menüleri, bir pencere yüklendikten sonra CodeNomad'ın arayüz dilini kullanır. **Yardım → CodeNomad hakkında**, sürüm, güncellemeler ve tanılamayla birlikte **Ayarlar → Bilgi** bölümünü açar. **Yardım → CodeNomad'i destekleyin**, [CodeNomad'i destekleyin](sponsor.md) sayfasını tarayıcınızda açar.

## Masaüstü başlatma argümanları {#desktop-cli}

Bu argümanları masaüstü çalıştırılabilir dosyasından (`CodeNomad`) sonra, terminalde ya da Windows kısayolunun **Hedef** alanında kullanın. Örnek dosya yollarını kendi dosya yollarınızla değiştirin.

| Argüman | Etki |
| --- | --- |
| `--new-window` | **İkinci başlatmada mevcut pencereye odaklan** etkin olsa bile aynı profilde (çalışan yerel arka uca bağlanarak) yeni bir uygulama penceresi ister. |
| `--uninstall` *(Windows)* | Kullanıcı başına Windows kurulumunu kaldırır. Sessiz kaldırma için `--quiet` ekleyin. |

**PowerShell** içinde:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

Windows kısayolunun **Hedef** alanına `"C:\path\to\CodeNomad.exe" --new-window` yazın (`&` PowerShell'e aittir). Linux'ta AppImage çalıştırılabilir dosyasını kullanın; örneğin `./CodeNomad-linux-x64-<version>.AppImage --new-window`.

Başka bir CodeNomad sunucusuna bağlanmak veya yerel ve uzak projeleri sekmelerde açmak için boş bir sekmede **Gözat** öğesini ya da **Ayarlar → Sunucular** bölümünü kullanın; bkz. [kayıtlı sunucular](remote-access.md#saved-servers) ve [uzak proje sekmeleri](remote-access.md#remote-project-tabs).

Masaüstü profilleri ve yapılandırması için başlatmadan önce `CODENOMAD_PROFILE` ve `CLI_CONFIG` ayarlayın; [Veri profillerine](#data-profiles) bakın. Arka uç dinleme, TLS ve kimlik doğrulama seçenekleri [sunucu CLI başvurusundadır](server.md#cli-reference).

## Ayarlar ve başlangıçta geri yükleme {#preferences-startup}

1. Yapılandırmak istediğiniz masaüstü penceresinden **Ayarlar** öğesini açın. Yerel pencere kayıtlı bir uzak proje de dahil olmak üzere etkin projenin konumunu kullanır.
2. **Genel** bölümünde **Önceki durumu geri yükle** öğesini açın veya kapatın. Pencere bir değişikliği uygularken anahtar devre dışı kalırsa çıkmadan önce yeniden kullanılabilir olmasını bekleyin.
3. **Kaydedilen başlangıç durumunu temizle** seçeneğini kullanmadan önce bu profildeki tüm açık pencerelerde bulunan önemli gönderilmemiş taslakları başka bir yere kaydedin. İşlem, onay istemeden pencere listesini sıfırlar ve kayıtlı başlangıç verileriyle pencere konumlarını siler.

Geri yükleme; çalışma alanı ve SideCar sekmelerini, etkin oturumları, gönderilmemiş metni, kaydırma konumlarını, panelleri, pencere konumunu ve yakınlaştırmayı geri getirebilir. Sekmeler, taslaklar ve düzen pencere başına kaydedilir. Her açık pencere temizleme işlemini ayrı ayrı uygular. CodeNomad ayarları ve OpenCode konuşmaları korunur.

Her proje sekmesi, aynı konuşma için açılan birden fazla sekme dahil, kendi sağ panel seçimini, Dosyalar modunu ve Görev okuyucusunu/seçimini geri yükler.

Başlangıç durumunu temizlediğinizde veya geri yüklemeyi kapattığınızda profilin tüm açık pencerelerindeki kapalı [web önizlemelerinin](browser-sidecars.md#session-browser) geçmişi silinir. Açık önizlemeler sayfalarını ve gezinme geçmişlerini korur.

**Ayarlar** bölümündeki başlangıç denetimleri, açıldıkları pencereyi; bu pencere kapalı veya belirsizse en son kullanılan pencereyi kullanır. Değişiklikten önce geçerli pencerenin değerleri gösterilir. Belirli bir pencereyi ya da proje konumunu ayarlamak için **Ayarlar** bölümünü oradan açın. **Ayarlar** başlangıçta yeniden açılırsa, proje denetimleri proje açıldıktan sonra bağlanır. Klasör birden fazla sekmede açıksa **Ayarlar** bölümünü istediğiniz sekmeden yeniden açın.

Tarayıcı ve mobil uygulama ayarları ana görünümde gösterir.

[Uzak sekmeleri geri yükleme](projects.md#restore-remote-tabs).

## Masaüstü veri profilleri {#data-profiles}

1. Yerel **Ayarlar → Genel** bölümünde, **Önceki durumu geri yükle** altında **Veri profili** öğesini genişletin. Bu bilgisayardaki tüm profiller boyutu, oluşturulma tarihi ve son kullanımıyla listelenir; açık olan en baştadır.
2. Bir sonraki başlatmanın açacağı profili seçin veya **Yeni profil** öğesini seçip harf veya rakamla başlayan, 1-64 küçük harf, rakam, nokta, kısa çizgi veya alt çizgiden oluşan bir ad girin.
3. Hemen geçmek için **… ile yeniden başlat** öğesini seçin; aksi halde seçilen profil bir sonraki başlatmada açılır. Açık profili yeniden seçmek değişikliği iptal eder.

Başka bir yapılandırmanın profilleri listelenir ancak burada seçilemez. Hatırlanan seçim yoksa paketlenmiş başlatma varsayılan, `dev` ve `dev-v2` profillerinde geri yüklenebilir çalışma arar ve bunlardan en son kullanılanı, hiçbirinde yoksa varsayılanı açar. Profil seçmek profil verilerini taşımaz, birleştirmez veya silmez.

Yürütülebilir dosyayı başlatmadan önce ayarlanan `CODENOMAD_PROFILE` bu seçimi geçersiz kılar; **Veri profili** bu durumda profilleri gösterir ancak birini seçmenize izin vermez. `default` veya `stable` varsayılan profili seçer; geçersiz bir ad ise başka bir profil seçmek yerine başlatmayı engeller. Örneğin, PowerShell'de istenen masaüstü yürütülebilir dosyasını başlatmadan önce:

```powershell
$env:CODENOMAD_PROFILE = "review"
```

Bağımsız bir sunucu yapılandırması için başlatmadan önce `CLI_CONFIG`'yi de ayrı bir yapılandırma dosyasına ayarlayın. Varsayılan `~/.config/codenomad/config.yaml`'dir. Profil adı tek başına o dosyayı veya paylaşılan OpenCode hizmetini değiştirmez.

| Masaüstü veri profiliyle yalıtılmış | Otomatik olarak izole edilmedi |
| --- | --- |
| Pencere/sekme geri yükleme durumu, gönderilmemiş taslaklar ve masaüstü tekil/arka uç kapsamı | OpenCode oturumları, mesajları, sağlayıcı kimlik bilgileri ve yürütme |
| İşletim sistemi sınırlarına tabi olarak bu profille ilişkili gömülü WebView önizleme ve SideCar depolaması | Yapılandırma paylaşılmışsa CodeNomad yapılandırması/tercihleri, ses hizmeti anahtarları, SideCars ve uzantı etkinleştirmesi |
| Profil/yapılandırma kapsamı içindeki yerel önizleme depolaması | Açılan projelerdeki dosyalar; uzak sunucuların verileri |

macOS 14 ve sonraki sürümlerde gömülü WebKit önizlemeleri ve SideCar’lar, profil klasörlerinin dışında macOS tarafından yönetilen her profile özel `WKWebsiteDataStore` kapsayıcılarını kullanır. Önceki sürümlerde web önizlemeleri paylaşılan WebKit depolamasını, SideCar’lar ise kalıcı olmayan depolamayı kullanır. Profil adlarını hesapları güvenli biçimde birbirinden ayırmak için kullanmayın. Yüklü sürüm ve **Güncelleme akışı** başka bir veri profili seçmez. Paketlenmemiş hata ayıklama derlemeleri, açıkça başka bir profil seçilmedikçe `dev` profilini kullanır.

## Kayıtlı bir profili sil {#delete-profiles}

1. **Veri profili** öğesini yukarıdaki gibi genişletin ve gerekirse listeyi yenileyin.
2. Kaldırılacak profildeki silme düğmesini seçin. Açık profilde bu düğme yoktur.
3. İhtiyacınız olan taslakları başka bir yere kaydettikten ve gerekli oturumları koruduktan sonra onaylayın. Profili silmek, gönderilmemiş taslaklarını kalıcı olarak siler. Yeniden denemeden önce varsa tamamlanmamış kaldırma raporunu inceleyin.

Silme işlemi, başka bir yapılandırmadan listelenenler dahil, profilin kayıtlı sekmelerini, taslaklarını, düzenini ve profil klasörlerindeki web verilerini kaldırır. Açık profil, OpenCode konuşmaları ve proje dosyaları korunur. Açık veya durumu bilinmeyen bir profili silmek için ilgili CodeNomad pencerelerini kapatın, listeyi yenileyin ve tekrar deneyin. Tanınmayan içerik saklanır ve raporlanır.

macOS’ta bir profili silmek, sistemin yönettiği WebKit deposunu ve site verilerini olduğu gibi bırakır. Açık profilin başlangıç verilerini sıfırlamak için [**Kaydedilen başlangıç durumunu temizle**](#preferences-startup) bölümüne bakın.

## Yakınlaştırma ve panel geometrisi {#zoom-panels}

Kaydırma çubuğunu görmek için imleci alana sığmayan içeriğin üzerine getirin. Geniş bir Markdown tablosunda konuşmayı kaydırmadan diğer sütunları görmek için alttaki çubuğu sürükleyin.

1. **Görünüm → Yakınlaştır**, **Uzaklaştır** veya **Gerçek boyut** öğesini kullanın (Windows ve Linux'ta `Ctrl++`, `Ctrl+-`, `Ctrl+0`; macOS'ta `Cmd++`, `Cmd+-`, `Cmd+0`).
2. Paneller arasında geçiş yapmak için sabit dış başlık köşelerinde **Sol panel** ve **Sağ panel** öğesini kullanın. Bu düzen izin verdiğinde çekmeceleri sabitleyin/sabitlemeyi kaldırın.
3. Kontroller sığmıyorsa yakınlaştırmayı azaltın veya pencereyi genişletin; dar düzenler kontrolleri menülere taşır ve sığmayan panelleri kapatır.

Ana masaüstü pencereleri minimum bir içerik boyutu (480 × 360 mantıksal piksel) uygular ve uygulama yakınlaştırması %50 ile %200 arasında ölçeklenir. **Ayarlar** ve tarayıcı önizleme pencerelerinin boyut kuralları ayrıdır.

Paneller konuşma için en az 390 piksel genişlik bırakır. Sığmayan sabit paneller sağdaki önce olmak üzere kapanır; sabitken kendiniz kapatmadıysanız yer açıldığında geri döner. Yer yokken açtığınız panel konuşmanın üzerinde yüzer. Konuşma genişliği 420 pikselin altına indiğinde zaman çizelgesi gizlenir ve kayıtlı tercihi korunur. 480 pikselin altında başlık eylemleri her zaman taşma menüsüne geçer; yer darsa daha büyük genişliklerde de geçebilir. Bu düzen değişiklikleri istem taslağınızı ve yerel oturumunuzu korur. Bkz. [Ayarlar ve düzen](settings.md) ve [Tarayıcı önizlemeleri ve SideCar’lar](browser-sidecars.md).
