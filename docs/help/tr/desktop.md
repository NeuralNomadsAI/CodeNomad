# Masaüstü pencereleri ve veriler

## Pencereler, sekmeler ve paylaşılan hizmet {#windows-tabs}

1. Geçerli pencerede boş bir sekme açmak için **Yeni instance** öğesini kullanıp proje seçin.
2. Ayrı bir uygulama penceresi için **Pencere → Yeni pencere** öğesini kullanın: Windows'ta `Ctrl+Shift+N`, Linux'ta `Ctrl+Alt+N` veya macOS'ta `Cmd+Option+N`.
3. Yeni bir pencere açmak yerine açık bir pencereye dönmek için **Ayarlar → Gelişmiş** bölümünde **İkinci başlatmada mevcut pencereye odaklan** öğesini etkinleştirin.

Yerel projelerde **Dosya** menüsü ve **Komut Paleti**, etkin çalışma ağacını dosya yöneticisinde, terminalde veya desteklenen bir düzenleyicide açar. Sistemde bir dosya veya klasör açmak için **Dosyalar → Çalışma alanı** bölümündeki ilgili satırın eylemlerini kullanın.

Proje sekmeleri, seçilen konuşmalar ve düzen bir pencereye aittir. OpenCode oturumları/mesajları paylaşılan yerel OpenCode hizmetine aittir: aynı konuşmayı başka bir pencere görebilir. Proje sekmesini kapatmak projeyi CodeNomad'de kapatır, OpenCode oturumlarını kapatmaz; onları yeniden bulmak için projeyi tekrar açın. Aynı proje bağlantısını gösteren başka bir pencere de sekmesini kapatır ve bir bildirim gösterir; aynı klasörün ayrı açılmış sekmeleri etkilenmez. Bir pencereyi kapatırken veya yeniden yüklerken ya da uygulamadan çıkarken CodeNomad, pencere durumu kaydedildikten sonra sunucudaki proje bağlantılarını serbest bırakır. Başlangıçta geri yükleme, kayıtlı sekmeleri yeniden bağlar; bkz. [Projeler](projects.md). Kapanan pencereleri bir temsilcinin veya planlanmış Görevin durduğunun kanıtı olarak kullanmayın.

Pencere değiştirseniz bile masaüstü otomasyonu aracının incelediği pencerede kalır. Aracı, `codenomad.inspect({targets:true})` ile kullanılabilir yerel pencereleri listeleyebilir ve döndürülen kimlikle başka bir pencereyi inceleyebilir.
Uygulama penceresindeki yerel işaretçi ve klavye girdileri ana sayfayla sınırlıdır. Bir konuşmanın web önizlemesi için ayrı önizleme araçlarını kullanın.

Uygulama menüleri, bir pencere yüklendikten sonra CodeNomad'ın arayüz dilini kullanır. **Yardım → CodeNomad hakkında**, sürüm, güncellemeler ve tanılamayla birlikte **Ayarlar → Bilgi** bölümünü açar. **Yardım → CodeNomad'i destekleyin**, [CodeNomad'i destekleyin](sponsor.md) sayfasını tarayıcınızda açar.

## Masaüstü başlatma argümanları {#desktop-cli}

Bu argümanları masaüstü çalıştırılabilir dosyasından (`codenomad-rune`) sonra, terminalde ya da Windows kısayolunun **Hedef** alanında kullanın. Örnek dosya yollarını kendi dosya yollarınızla değiştirin.

| Argüman | Etki |
| --- | --- |
| `--new-window` | **İkinci başlatmada mevcut pencereye odaklan** etkin olsa bile aynı profilde (çalışan yerel arka uca bağlanarak) yeni bir uygulama penceresi ister. |
| `--uninstall` *(Windows)* | Kullanıcı başına Windows kurulumunu kaldırır. Sessiz kaldırma için `--quiet` ekleyin. |

**PowerShell** içinde:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad Rune\codenomad-rune.exe" --new-window
```

Windows kısayolunun **Hedef** alanına `"C:\path\to\codenomad-rune.exe" --new-window` yazın (`&` PowerShell'e aittir). Linux'ta AppImage çalıştırılabilir dosyasını kullanın; örneğin `./CodeNomad-Rune-linux-x64-<version>.AppImage --new-window`.

Başka bir CodeNomad sunucusuna bağlanmak veya yerel ve uzak projeleri sekmelerde açmak için boş bir sekmede **Gözat** öğesini ya da **Ayarlar → Sunucular** bölümünü kullanın; bkz. [kayıtlı sunucular](remote-access.md#saved-servers) ve [uzak proje sekmeleri](remote-access.md#remote-project-tabs).

Masaüstü profilleri ve yapılandırması için başlatmadan önce `CODENOMAD_PROFILE` ve `CLI_CONFIG` ayarlayın; [Veri profillerine](#data-profiles) bakın. Arka uç dinleme, TLS ve kimlik doğrulama seçenekleri [sunucu CLI başvurusundadır](server.md#cli-reference).

## Tercihler ve başlangıç geri yüklemesi {#preferences-startup}

1. Yapılandırmak istediğiniz masaüstü penceresinden **Ayarlar** öğesini açın. Yerel pencere kayıtlı bir uzak proje de dahil olmak üzere etkin projenin konumunu kullanır.
2. **Genel** bölümünde **Önceki durumu geri yükle** öğesini açın veya kapatın.
3. Bu pencerenin kayıtlı düzenini unutmak için **Kaydedilen başlangıç durumunu temizle** öğesini kullanın. Onay istemeden hemen uygulanır.

Geri yükleme, çalışma alanı/SideCar sekmelerini ve etkin oturumları, gönderilmemiş metni, kaydırma konumlarını, panelleri, pencere yerleşimini ve yakınlaştırmayı yeniden açabilir. Bu, yerel konuşma veritabanının bir kopyası değil, pencere başına istemci durumudur. Temizlendiğinde kayıtlı sekmeler, taslaklar ve düzen kaldırılır; CodeNomad yapılandırmasını veya OpenCode konuşmalarını silmez. Gönderilmemiş önemli taslakları önce başka bir yere kaydedin.

Her proje sekmesi, aynı konuşma için açılan birden fazla sekme dahil, kendi sağ panel seçimini, Dosyalar modunu ve Görev okuyucusunu/seçimini geri yükler. Kaydedilen tarayıcı URL'leri ve geçmişi istek üzerine yeniden açılır; bkz. [Tarayıcı önizlemeleri ve SideCars](browser-sidecars.md#session-browser).

Tercihler penceresinin ayrı bir geri yükleme durumu yoktur: bu kontroller, Tercihler'i açan pencereyi hedefler. Bu pencere kapanmışsa veya Tercihler başlangıçta yeniden açıldığı için bilinmiyorsa, kontroller en son kullanılan pencereyi izler; başka bir pencere için hazırlanan değişiklik asla uygulanmaz, kontroller önce yeni pencerenin değerini gösterir. Belirli bir pencereyi yapılandırmak için Tercihler'i o pencereden açın. Proje kapsamlı ayarlar aynı şekilde açıcının Location'sini kullanır; biri olmadan kullanılamaz durumda kalırlar. Tercihler başlangıçta yeniden açıldığında, bu ayarlar ilgili proje açılmayı bitirince yeniden bağlanır; klasör hâlâ başlatılırken veya birkaç sekmede açıkken, Tercihler'i amaçlanan pencereden açana kadar kullanılamaz kalırlar.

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

macOS 14 ve sonraki sürümlerde gömülü WebKit önizlemeleri ve SideCar'lar, profil klasörlerinin dışında macOS tarafından yönetilen profil başına `WKWebsiteDataStore` kapsayıcılarını kullanır; tanımlı depoları bulunmayan daha eski macOS sürümleri paylaşılan WebKit depolamasına döner. Profil adlarını hesap güvenliği yalıtımı olarak kullanmayın. Yüklü sürüm ve **Güncelleme akışı** asla başka bir veri profili seçmez. Paketlenmemiş hata ayıklama derlemeleri, açıkça seçilmediği sürece `dev` profilini kullanır.

## Kayıtlı bir profili sil {#delete-profiles}

1. **Veri profili** öğesini yukarıdaki gibi genişletin ve gerekirse listeyi yenileyin.
2. Kaldırılacak profildeki silme düğmesini seçin. Açık profilde bu düğme yoktur.
3. Yalnızca ihtiyacınız olan taslakları/oturum açma bilgilerini koruduktan sonra onaylayın. Yeniden denemeden önce eksik kaldırma raporlarını inceleyin.

Silme işlemi, başka bir yapılandırmadan listelenen bir profil de dahil olmak üzere o profilin kayıtlı sekmelerini, taslaklarını, düzenini ve sahip olunan web depolama/önbellek/oturum açma bilgilerini kaldırır. Açık profili, OpenCode konuşmalarını ve proje dosyalarını korur. Açık veya durumu bilinmeyen bir profil silinemez; ilgili CodeNomad pencerelerini kapatın, listeyi yenileyin ve yeniden deneyin. Tanınmayan içerik, genel olarak silinmek yerine saklanır ve raporlanır.

macOS'ta sistem tarafından yönetilen WebKit depolama kapsayıcıları profil klasörlerinin dışında tutulur. Bu temizlik geri alınamaz: korunan yerel konuşma, silinmiş gönderilmemiş taslağı geri getirmez. Yalnızca güncel pencereyi sıfırlamak istiyorsanız **Kaydedilen başlangıç durumunu temizle** daha dar kapsamlı eylemdir.

## Yakınlaştırma ve panel geometrisi {#zoom-panels}

1. **Görünüm → Yakınlaştır**, **Uzaklaştır** veya **Gerçek boyut** öğesini kullanın (Windows ve Linux'ta `Ctrl++`, `Ctrl+-`, `Ctrl+0`; macOS'ta `Cmd++`, `Cmd+-`, `Cmd+0`).
2. Paneller arasında geçiş yapmak için sabit dış başlık köşelerinde **Sol panel** ve **Sağ panel** öğesini kullanın. Bu düzen izin verdiğinde çekmeceleri sabitleyin/sabitlemeyi kaldırın.
3. Kontroller sığmıyorsa yakınlaştırmayı azaltın veya pencereyi genişletin; dar düzenler kontrolleri menülere taşır ve sığmayan panelleri kapatır.

Ana masaüstü pencereleri minimum bir içerik boyutu (480 × 360 mantıksal piksel) uygular ve uygulama yakınlaştırması %50 ile %200 arasında ölçeklenir. Tercihler ve tarayıcı önizleme pencerelerinin ayrı boyut kuralları vardır.

Paneller minimum bir konuşma genişliği (390 piksel) korur. Sığmayan sabitlenmiş bir panel, önce sağ panel olmak üzere kapanır ve sabitlenmişken onu kapatmadıysanız pencerede yeniden yer olduğunda geri gelir; yer yokken açtığınız bir panel konuşmanın üzerinde yüzer. Konuşma genişliğinin 420 pikselin altında, zaman çizelgesi gizlenir ve başlık eylemleri taşma menüsünü kullanır; kaydedilen zaman çizelgesi tercihi korunur. Bu geometri değişiklikleri istem taslağınızı veya yerel oturumunuzu değiştirmez. Bkz. [Ayarlar ve düzen](settings.md) ve [Tarayıcı önizlemeleri ve SideCars](browser-sidecars.md).
