# Klavye kısayolları

## Komutları keşfedin ve yardımı açın {#discover-commands}

1. Windows/Linux'ta `Ctrl+Shift+P`'yi veya macOS'ta `Cmd+Shift+P`'yi kullanarak **Komut Paleti** öğesini açın veya görünür düğmesini/menü öğesini kullanın.
2. Bir etiketin bir kısmını, anahtar kelimeyi, birden fazla sözcüğü, bir dosya yolunu veya bir `ses_…` oturum kimliğini yazın (örneğin, `cozum` `çözüm` ile eşleşir). Tam ve ön ek eşleşmeleri önce sıralanır, boş arama yalnızca komutları kategori sırasıyla gösterir, kullanılabilirlik aktif görünüme, açık onaylara ve sunucu yeteneklerine bağlıdır ve etkin bir kısayolu olan komutlar alan elverdiğinde başlık taşma menüsünde de kısayolu eylemin yanında gösterir:
   - **Komutlar ve Ayarlar**: uygulama eylemleri ile **Bildirim Ayarları**, **Ses ayarları**, **Uzak Erişim**, **Provider'lar**, **SideCars**, **OpenCode logları** ve **CodeNomad hakkında** bölümlerine doğrudan geçiş; boş olmayan aramalar **Ayarlar** altındaki **Sohbet**, **Klavye kısayolları**, **Görevler**, **Gelişmiş** ve sunucu desteklediğinde **Sunucular**, **İstatistikler** ve **Yapılandırma Dosyaları** bölümlerini de içerir. Özel komutlar ileti yazma alanının `/` menüsündedir.
   - **Açık oturumlar**: boş olmayan aramalarda bu penceredeki açık yetkili proje sekmelerinde zaten yüklü olan oturumlar (arama başına en fazla 100, kapalı projeleri açmaz ve yüklenmemiş geçmişi çekmez).
   - **Dosyalar**: boş olmayan aramalarda etkin projenin seçili **Çalışma alanı** checkout'undaki eşleşen yollar (listenin sonunda en fazla 100, **Dosyalar** paneli gizliyken veya etkin oturum yokken bile kullanılabilir, klasörler ve `.git` yolları hariçtir, oturum oluşturmadan **Çalışma alanı** okuyucusunda açılır).
3. Bu kılavuzu harici bir tarayıcı bağlamında mevcut kullanıcı arayüzü dilinde açmak için **Yardımı aç** komutunu çalıştırın. Yerel **Yardım → CodeNomad Yardımı** aynı kılavuzu açar. **CodeNomad'i destekleyin** (yerel **Yardım → CodeNomad'i destekleyin**) aynı şekilde [CodeNomad'i destekleyin](sponsor.md) sayfasını açar.

Yardım, uygulama görünümünü ve taslağını değiştirmez. Komutun bulunabilir olması özelleştirilebilir kısayolu olduğu anlamına gelmez: kısayol yöneticisi her palet veya menü eylemini değil, tüm istemcilerde yapılandırılabilen 69 temel eylem ile 7 yerel masaüstü eylemini (klasör seçimi, proje klasörü, terminal ve düzenleyiciler), toplamda 76 eylemi kapsar. Bu katalog, **Kısayol yok** ile başlayan **Session'ı Sıkıştır**, **Oturum Araçlarını ve Akıl Yürütmeyi Kaldır**, **Son Mesajı Geri Al**, **Son Mesajı Yinele**, **Yardımı aç**, **CodeNomad'i destekleyin** ve **CodeNomad hakkında** gibi palet komutlarını içerir.

## Kaydedin, devre dışı bırakın ve sıfırlayın {#customize}

1. **Ayarlar → Klavye kısayolları** öğesini açın ve eylemi veya bir tuş birleşimini bulmak için **Kısayolları filtrele** öğesini kullanın.
2. **Düzenle** eylemini seçip **Bir tuş birleşimine basın** alanında istediğiniz birleşime basın. Kaydetme bu atamayı saklar.
3. Bu eylemin arayüz bağlamasını kaldırmak için **Kısayolu temizle** (×) öğesini, varsayılanı geri yüklemek için **Sıfırla** öğesini veya tüm arayüz bağlamaları için **Tümünü sıfırla** öğesini kullanın.
4. Çakışan her satırdaki uyarıları çözün; çatışmalar sessizce devre dışı bırakılmaz, raporlanır.

Atamalar CodeNomad arayüz yapılandırmasına kaydedilir ve bunu paylaşan istemcileri etkiler. OpenCode CLI/TUI atamalarını veya native menü kısayollarını düzenlemez. Windows ve Linux'ta pencere içi uygulama menüleri, yer elverdiğinde eşleşen eylemlerin yanında etkin kısayolları gösterir. Kayıt uygulamanın arayüz kısayollarını bastırır ancak işletim sistemi/native menü kısayollarını bastıramaz. **İptal**, odak kaybı, bölümün kapanması veya pencereden çıkış kaydı bitirir. Tek başına değiştirici tuşlar ve IME birleşimi yok sayılır; yalın Tab/Shift+Tab odağı taşır, yalın `F6`/`Shift+F6` ise arayüz bölgeleri ve yüzer paneller arasında odak gezinmesi için ayrılmıştır.

## Arayüz varsayılanları {#renderer-defaults}

`Mod`, Windows/Linux'ta `Ctrl` ve macOS'ta `Cmd` anlamına gelir. Bunlar varsayılan değerlerdir; işletim sisteminin/yerel ana bilgisayarın anahtarı teslim edeceğini garanti etmez. Kapsam önemlidir: Aynı anahtar boş sekmede, ileti düzenleyicisinde veya aramada farklı bir eyleme hizmet edebilir.

| Eylem | Varsayılan |
| --- | --- |
| Komut paletini aç | `Mod+Shift+P` |
| **Yeni sekme** (proje sekmesi) / **Klasör seç** (hazır boş sekme) | `Mod+N` |
| Uygulama sekmesini kapat | `Mod+W` |
| Önceki / sonraki uygulama sekmesi | `Mod+[` / `Mod+]` |
| Uygulama sekmesi 1-9 | `Mod+1`'den `Mod+9`'ye kadar |
| Sekmeyi yeniden adlandırın (sekme bağlamı) | `F2` |
| Yeni oturum | `Ctrl+Alt+N` (Windows masaüstü uygulaması); `Mod+Shift+N` (tarayıcı ve diğer masaüstü sürümleri) |
| Oturumu kapat | `Mod+Shift+W` |
| Önceki / sonraki oturum | `Mod+Shift+[` / `Mod+Shift+]` |
| Oturum sekmesi 1-9 | `Mod+Shift+1`'den `Mod+Shift+9`'ye kadar |
| OpenCode | `Mod+Shift+L` |
| Oturum geçmişini ara | `Mod+F` |
| **Önceki Kullanıcı Mesajı** / **Sonraki Kullanıcı Mesajı**, istemin **Diğer eylemler** menüsünde de bulunur | `Alt+ArrowUp` / `Alt+ArrowDown` (Windows, Linux) veya `Mod+Alt+ArrowUp` / `Mod+Alt+ArrowDown` (macOS) |
| Sonraki/önceki arama sonucu (arama odaklı) | `Enter` / `Shift+Enter` |
| İsteme odaklan / İstemi temizle | `Mod+P` / `Mod+K` |
| Model / temsilci seçiciyi aç | `Mod+Shift+M` / `Mod+Shift+A` |
| Model çeşidini seçin | `Mod+Shift+T` |
| Dikte et (başlatmak veya durdurmak için dokunun, konuşmak için basılı tutun) | `Mod+Shift+D` |
| Engelleyen araçları arka plana al (ileti düzenleyicisi) | `Mod+B` |
| İstemi gönder | `Enter` |
| Alternatif takip davranışıyla gönder | `Alt+Enter` (Windows, Linux) veya `Mod+Shift+Enter` |
| Yeni satır ekle | `Shift+Enter` veya `Mod+Enter` |
| Önceki / sonraki istem (ileti düzenleyicisi) | `ArrowUp` / `ArrowDown` |
| İstem odağını kaldır / Shell modundan çık | `Escape`, ileti düzenleyicisi bağlamına göre |
| Oturumu durdur | `Escape`'ye iki kez basın; ilk basıldığında onay görüntülenir |
| Yan soruyu gönder (`/btw` penceresi) | `Mod+Enter` |
| Dosyayı kaydet (çalışma alanı düzenleyicisi) | `Mod+S` |

Enter ile göndermenin kapalı olduğu yapılandırmada **İstemi gönder** varsayılanı `Mod+Enter`, **Yeni satır ekle** varsayılanı `Enter` veya `Shift+Enter` olur. Açık kısayol geçersiz kılması bu varsayılanı değiştirir. Etkin atamayı yöneticiyle görün. macOS'ta `Option+Return` satır sonu olarak kalır; bu nedenle alternatif davranışla yalnızca `Cmd+Shift+Return` gönderir. Bir oturum çalışırken ileti düzenleyicisinin **Diğer eylemler** menüsü aynı seçimi (**Mesajı kuyruğa ekle** veya **Şimdi yönlendir**) sunar. **Diğer eylemler** içindeki etkin kısayolu olan eylemler, alan elverdiğinde kısayolu eylemin yanında gösterir. **Girdiyi temizle**, yeni bir konuşmanın ilk taslağı dahil, ileti düzenleyicisinin kendi temizleme eylemini çalıştırır. Önceki/sonraki oturum oturum listesini döner; kısayolu olmayan tarayıcı benzeri **Geri**/**İleri** geçmişi değildir.

## Native tuşlar ve platformun araya girmesi {#native-keys}

Arayüz kısayollarını değiştirseniz veya devre dışı bıraksanız da yerel tuşlar sabit ve etkin kalır. Windows masaüstü uygulamasında **Yeni pencere** `Ctrl+Shift+N` kullanır, bu yüzden **Yeni oturum** varsayılanı `Ctrl+Alt+N` olur. Windows’ta tarayıcı istemcisinde **Yeni oturum** varsayılanı `Ctrl+Shift+N` olur. `Mod+W` **Uygulama sekmesini kapat** için kalır; **Pencereyi kapat** Linux’ta `Ctrl+Alt+W`, macOS’ta `Cmd+Option+W` kullanır. Tek başına `F6` ve `Shift+F6` her zaman bölgeler arasında odağı taşımak için ayrılır.

| Yerel eylem | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Yeni pencere | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Pencereyi kapat | Menü / pencere kapat | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Simge durumuna küçült | Pencere denetimi | Pencere denetimi | `Cmd+M` |
| **Yenile** / **Yenilemeye zorla** (Windows); **Yeniden yükle** / **Zorla yeniden yükle** (Linux, macOS) | `Ctrl+R` / `Ctrl+Shift+R` | `Ctrl+R` / `Ctrl+Shift+R` | `Cmd+R` / `Cmd+Shift+R` |
| Gerçek boyut / Yakınlaştırma | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Cmd+0` / `Cmd++` / `Cmd+-` |
| Tam ekran | `F11` | `F11` | `Ctrl+Cmd+F` |
| Geliştirici araçları | `Ctrl+Alt+I` | `Ctrl+Alt+I` | — |

Normal bir web tarayıcısı sekmesinde, tarayıcının ayırdığı varsayılan kısayollar (`Mod+N`, `Mod+W`, `Mod+Shift+N`, `Mod+Shift+W`, `Mod+1`–`9`, `F5`, `F12` ve `Mod+V`), **Ayarlar → Klavye kısayolları** üzerinden yeniden atanmadıkça veya yüklü bir uygulama penceresinde çalıştırılmadıkça tarayıcıda kalır; web ileti düzenleyicisinde yalın veya yalnızca Alt tuşlu yazdırılabilir tuşlar metin girişinde kalır. Tuş birleşimi CodeNomad'e hiç ulaşmıyorsa güvenliği kapatmak veya işletim sistemi genelindeki tuşları değiştirmek yerine başka birleşim seçin.

## Klavye düzenleri ve metin girişi {#layouts-ime}

Windows’ta kısayol yöneticisi etkin klavye düzenini gösterir. Rakam ve köşeli ayraç kısayollarında basılacak tuş görünür. Örneğin Fransızca AZERTY klavyede ilk proje sekmesi için `Ctrl+&` kullanılır.

Açık bir konuşması olan başka bir proje sekmesine tıklayın. Ok tuşlarıyla konuşmayı kaydırabilir veya taslağa yazmaya başlayabilirsiniz. Odak oturum listesindeyken bir harf, adı o harfle başlayan oturuma götürür. Giriş alanına dönmek için `Mod+P` tuşlarına basın.

Rakam sırası ve köşeli parantez kısayolları AZERTY/QWERTZ dahil kayıt, yürütme ve çakışma kontrolünde fiziksel tuş konumlarını kullanır. Diğer tuşlar mantıksal değerlerini kullanır. Kullanacağınız klavyeyle kaydedip gösterilen sonucu kontrol edin.

IME birleşimi sırasında metin girişi önceliklidir. İstem geçmişi ve Escape eylemleri ayrıca odağa, seçici/Shell durumuna ve devam eden işleme bağlıdır; her ArrowUp veya Escape basışının koşulsuz genel eylem olduğunu varsaymayın. Masaüstünde gönderme odağı konuşmaya taşır; böylece oklar, sayfa tuşları ve Boşluk konuşmayı kaydırır. Bir karakter yazmak o karakterle birlikte ileti düzenleyicisine döner; **Girdiye odaklan** ise istem geçmişini kullanmadan önce odağı oraya döndürür.

[Yeni sekme](projects.md#new-instance-launcher).
