# Ayarlar ve düzen

Bir ayarı, ne yaptığını ve nerede anlatıldığını bulun.

## Bir ayarı açın ve bulun {#open-settings}

1. Sekme çubuğundaki **Ayarları aç** dişli düğmesini seçin. Kapatmak için yeniden tıklayın.
2. Bir bölüm seçin. **Genel** dışındaki herhangi bir bölüme her yerden atlamak için Komut Paleti'ni (`Ctrl+Shift+P`, macOS'ta `Cmd+Shift+P`) açıp bölümün adını yazın.

Değişikliklerin çoğu hemen uygulanır. Özel renkler, yazı tipleri, ses sağlayıcıları ve **Yapılandırma Dosyaları** kendi **Kaydet** düğmelerine sahiptir. Bir ayarın yanındaki **i** onu açıklar.

| Bölüm | Orada ayarladıklarınız | Daha fazlası |
| --- | --- | --- |
| **Genel** | Dil, görünüm, açılış, konuşma seçenekleri, bellek | [Dil](#language-appearance), [bellek](#agent-memory) |
| **Sohbet** | Telegram, Discord ve Slack | [Sohbet uygulamaları](direct.md#chat-apps) |
| **Klavye kısayolları** | Kendi tuş atamalarınız | [Kısayollar](shortcuts.md#customize) |
| **Bildirimler** | Sizi neyin, nerede bilgilendireceği | [Bildirimler](#notifications) |
| **Ses** | Dikte, sesli okuma ve sesli konuşma | [Ses](voice.md#configure) |
| **Uzak Erişim** | Diğer cihazlarınızdan erişim | [Uzaktan Kontrol](remote-control.md#start-and-pair), [doğrudan erişim](remote-access.md#enable-direct-access) |
| **Sunucular** | Kaydettiğiniz diğer CodeNomad sunucuları | [Kayıtlı sunucular](remote-access.md#saved-servers) |
| **OpenCode** | Hangi OpenCode'un çalıştığı, güncellemeleri ve logları, başlangıçta başlatma | [OpenCode](opencode.md) |
| **Sağlayıcılar** | Hesaplar, modeller, web araması ve görseller | [Sağlayıcılar](providers.md#connect) |
| **Görevler** | Yeni Görevlerin varsayılanları, alt ajan derinliği | [Görevler](missions.md#agents-models) |
| **İstatistikler** | OpenCode'un kaydettiği tokenlar ve maliyet | [Kapsam](#settings-scope) |
| **SideCars** | Sekmede açılan kendi web araçlarınız | [SideCars](browser-sidecars.md#register-sidecar) |
| **Yapılandırma Dosyaları** | OpenCode'un genel yapılandırma dosyaları | [Yapılandırma dosyaları](opencode.md#configuration-files) |
| **Gelişmiş** | Daha az kullanılan seçenekler ve ortam değişkenleri | [Gelişmiş](#advanced) |
| **Bilgi** | Sürüm, güncellemeler, tanılama, sunucuyu yeniden başlatma ve destek | [Güncellemeler](updates.md), [hata bildirme](support.md#report-a-bug) |

### Ayrıntılar ve sınırlar {#settings-scope}

- Bazı bölüm ve seçenekler yalnızca sunucunuz ve cihazınız destekliyorsa görünür.
- Kayıtlı bir sunucudaki projeden açıldığında Ayarlar o sunucuyu gösterir. **Sunucu** seçicisinin olduğu yerde başka birini seçebilirsiniz. Dil, görünüm, kısayollar ve bildirimler gibi cihazınıza ait tercihler sunucuya göre değişmez.
- **İstatistikler**, bağlı OpenCode'daki son 7 günün tamamıyla başlar. Sağlayıcınızın faturası veya planınızın kotası değildir.

## Dil ve görünüm {#language-appearance}

**Genel** bölümünde:

- **Dil**: İngilizce, İspanyolca, Fransızca, Rusça, Japonca, Basitleştirilmiş Çince, İbranice, Almanca, Nepalce, Türkçe veya Brezilya Portekizcesi. Yalnızca arayüzün dili değişir. Mesajların ve ajan yanıtlarının dili aynı kalır. Brezilya Portekizcesini seçtiğinizde yardım İngilizce açılır.
- **Renk şeması**: **Otomatik** durumunda **Mod** sisteminizi izler. **Kontrast** da varsayılan olarak izler; renkleri okumak zorsa **Açık** seçeneğini seçin. Açık ve koyu tema kendi paletini korur.
- Özel renkler ve **Yazı tipleri** (virgülle ayrılmış adlar) için **Kaydet** gerekir. **Sıfırla** bunları eski hâline getirir.

Web uygulaması, siz bir dil seçene kadar tarayıcının dilini izler. Adresine `?locale=fr` eklemek bunu geçersiz kılar.

## Bilgisayarı uyanık tutun {#keep-computer-awake}

**Genel → CodeNomad çalışırken bilgisayarı uyanık tut** masaüstü uygulamasında bulunur ve varsayılan olarak kapalıdır.

- Açık: tüm pencereler kapalı olsa bile, CodeNomad sunucusu çalışırken bilgisayar uykuya geçmez.
- Kapalı: yalnızca bir konuşma, Görev veya arka plan kabuğu çalışırken uyanık kalır.

Ekran yine de kapanabilir.

## Yeni konuşmaların izinleri {#new-conversation-permissions}

**Genel → Yeni konuşmalar için özerk izinler** varsayılan olarak açıktır. Yeni konuşmalar bu durumda OpenCode'un izin kurallarına uyar; bu kurallar ajanın sormadan dosya düzenlemesine ve komut çalıştırmasına izin verebilir. Konuşmaları **Denetimli** başlatmak için kapatın. Mevcut konuşmalar modunu korur: [oradan değiştirin](permissions.md#conversation-mode).

## Kalıcı ajan belleği {#agent-memory}

Bellek, ajanların yararlı bilgileri ve tercihleri bir konuşmadan diğerine taşımasını sağlar. Varsayılan olarak kapalıdır.

1. **Genel** bölümünde **Bellek** seçeneğini açın.
2. **Hakkınızda** (her proje) veya **Proje** (seçili proje ve worktree'leri) seçeneğini seçin, ardından kayıtları listelemek için kayıt sayısını açın.
3. Bir kayıt seçin; **Başlık**, **Tür** veya **Metin** alanını değiştirip **Kaydet** seçeneğini seçin. Kaydı bırakmak için menüsünde **Unut** seçeneğini seçin.

**Derle topla** onay ister, ardından kayıtları kontrol edip yinelenenleri birleştiren yeni bir konuşma açar.

- **Unut**, ajanların bir kaydı kullanmasını engeller, ancak yerel Git geçmişi metnini saklar.
- Eşleşen başlıklı veya çok benzer metinli yeni bir kayıt eskisinin yerini alır. Git önceki metni saklar.
- Belleği kapatmak kayıtları korur. Bir konuşmaya verilmiş bellek talimatları, kaldırılamazsa orada kalabilir.
- **İnceleme gerekli**, güvenlik önlemlerini aşabilecek veya kimlik bilgilerini açığa çıkarabilecek bir kaydı işaretler. Siz düzeltene veya unutana kadar ajanlar onu görmez.

### Ayrıntılar ve sınırlar {#agent-memory-details}

- Hakkınızda en fazla 60, proje başına en fazla 200 kayıt; başlıklar en fazla 60, metin en fazla 2.000 karakter. Dolunca kayıtları birleştirin veya unutun.
- **Yeni** ve **Değiştirildi**, son ziyaretinizden beri değişenleri gösterir.
- Bellek CodeNomad sunucusunda kalır ve eşitlenmez. Orada Git yoksa salt okunurdur.
- Kayıtlı bir sunucu üzerinden açılan projede bu, o sunucunun belleğidir.

## Paneller ve Durum bölümleri {#panels-status}

Yan panelleri başlığın köşelerindeki **Sol panel** ve **Sağ panel** ile gösterip gizleyin, boyutlandırmak için panelin iç kenarını sürükleyin. Dar bir pencerede panel konuşmanın üzerinde açılır.

**Sağ paneli özelleştir**, sekmeleri ve **Durum** bölümlerini seçer. Sıralamak için sekmeleri sürükleyin (dokunmatik ekranda hepsi sığmıyorsa önce sekmeyi basılı tutun), bir bölümü tutamacından sürükleyip taşıyın ve yerleşik düzeni geri yüklemek için **Sıfırla** seçeneğini kullanın. Yeni proje sekmeleri ilk görünür sekmede açılır (varsayılan olarak **Durum**).

- Bir bölümü gizlemek hizmetini kapatmaz veya izinlerini geri almaz.
- **Görevler** onay kutusu [Görevleri de kapatır](missions.md#activation); bir uzantının onay kutusu ise [kodunu tüm projelerde çalıştırır](extensions.md#activate-scope).

## Transkript ayrıntısı ve mesaj alanının boyutu {#transcript-composer}

Konuşmadaki **Mesaj içeriği**, [ne kadar ayrıntı göreceğinizi](history.md#operation-reference) seçer. Gizlemek hiçbir şeyi silmez ve bağlamda yer açmaz. Mesaj alanını yükseltmek için boyutlandırma tutamacını sürükleyin.

**Genel** bölümünde:

| Seçenek | Varsayılan | Açıkken etkisi |
| --- | --- | --- |
| **Mesaj zaman çizelgesini göster** | Açık | [Zaman çizelgesini](history.md#timeline-navigation) gösterir. |
| **İlk/en son mesaj oklarını zaman çizelgesinin altına yerleştir** | Kapalı | İki oku taşır. |
| **Araç çağrısı diff'lerini böl** | Açık | Değişiklikleri tek sütun yerine yan yana gösterir. |
| **Alt oturumları otomatik genişlet** | Açık | Alt oturumları çalışmaya başladığında veya size ihtiyaç duyduğunda listenin o dalını açar. |
| **Gönderilen istemleri kuyruğa al** | Kapalı | Ajan çalışırken gönderilen mesaj, onu yönlendirmek yerine [sırasını bekler](conversations.md#follow-ups). |

## Bildirimler ve rozetler {#notifications}

**Bildirimler** bölümünde her olay türünün nerede görüneceğini seçin: **Ekranda** (geçici bir balon), **Geçmiş** (sekme çubuğundaki zil) ve **Sistem** (işletim sisteminiz). Hatalar her zaman ekranda ve Geçmiş'te görünür.

| Varsayılan olarak | Göründüğü yer |
| --- | --- |
| **Bir oturum yanıtınızı bekliyor**, **Bir oturum tamamlandı**, **Doğrudan mesajlar** | Sistem |
| **Güncellemeler** | Ekranda, Geçmiş ve Sistem |
| **Git ve dosyalar**, **Projeler ve sekmeler**, **OpenCode ve eklenti mesajları** | Ekranda ve Geçmiş |
| Diğerleri | Ekranda |

- İlk iki olay alt ajanları değil, ana konuşmaları ilgilendirir. Kendiniz durdurduğunuz bir konuşma bildirilmez.
- Sistem bildirimleri izninizi gerektirir; **İzin iste** yeniden sorar. CodeNomad odakta değilken, **Uygulama odaktayken bildir** açıksa her zaman görünür.
- Android ve iOS uygulamaları bağlıyken sistem bildirimi gösterir; bir doğrudan mesaj uyarısına dokunmak o konuyu kendi sunucusunda açar. Uygulama askıdayken yalnızca tarayıcıdaki veya ana ekrandaki web uygulamasındaki [**Anlık bildirimler**](#notification-details) ulaşır.

### Telefon uyarıları ve uygulama simgesi {#notification-details}

- **Anlık bildirimler**, **Doğrudan mesajlar**, **Girdi Gerekiyor** ve **Oturum tamamlandı** uyarılarını HTTPS üzerinden uyumlu bir tarayıcıya veya kurulu web uygulamasına gönderir; iOS'ta önce CodeNomad'ı Ana Ekran'a ekleyin. Uyarılar mesaj metni taşımaz. Cihazın eşleştirmesini kaldırmak veya iptal etmek onları durdurur.
- Uygulama simgesi okunmamış Geçmiş kayıtlarını sayar. **Konuşma durumunu göster** açıkken, sizi bekleyen veya bitmiş ve henüz görülmemiş konuşmaları sayar; Windows'ta görev çubuğu ayrıca biri beklerken sarımsı turuncu bir çubuk, biri çalışırken hareketli bir çubuk gösterir.

## Gelişmiş seçenekler {#advanced}

| Seçenek | Varsayılan | Etkisi |
| --- | --- | --- |
| **Boş oturumları otomatik temizle** | Açık | Bir konuşma oluşturmak projedeki [boş olanları siler](history.md#delete-scrub). |
| **Alt ajan boşta işaretlerini koru** | Açık | Görülmemiş işaretini beş saniye yerine siz bakana kadar tutar. |
| **İkinci başlatmada mevcut pencereye odaklan** | Kapalı | Yalnızca masaüstü uygulaması. |
| **Sağlayıcı kredi bakiyesi** | Kapalı | **Kullanım** bölümüne kredi bakiyelerini ekler. |
| **Yalnızca boşluk değişikliklerini gizle** | Açık | Yalnızca [boşluk değişikliği](files.md#whitespace-line-endings) olan unstaged dosyalar **Değişiklikler** listesinden çıkar; toplu işlemleri de onları atlar. |
| **.gitignore dosyalarını dikkate al** | Kapalı | Yok sayılan dosyaları Dosyalar panelinden ve `@` dosya aramasından gizler. |
| **Uzun asistan yanıtlarında takibi durdur** | Açık | Görünümden uzun hâle gelen yanıtı takip etmeyi bırakır. |
| **Sistem bölgesel ayarlarını kullan** | Kapalı | Arayüzü seçilen dilde tutar; tarih, saat, sayılar ve sistem sesi sistem veya tarayıcı ayarlarını izler. |
| **Ortam Değişkenleri** | Boş | Gönderdiğiniz her istem veya komuttan önce [uygulanır](opencode.md#session-environment). |

Önceki durumu geri yükleme ve masaüstü veri profilleri [Masaüstü pencereleri ve verileri](desktop.md#preferences-startup) sayfasındadır.
