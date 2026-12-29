# Geçmiş, arama ve temizlik

Daha önce söylenen her şeyi bulun, oraya atlayın ve ihtiyaç duymadıklarınızı temizleyin. İçeriği gizlemek, sıkıştırmak ve silmek [üç farklı şeydir](#operation-reference).

Geçmişi okumak ve temizlik yapmak için CodeNomad'ın OpenCode ile aynı sistemde çalışması gerekir. OpenCode WSL'de veya başka bir bilgisayarda çalışıyorsa CodeNomad'ı da orada çalıştırın.

## Eski mesajlarda arayın {#full-history-search}

1. Konuşmanın üstündeki **Sohbet geçmişinde ara** düğmesini açın veya Ctrl+F'ye basın (macOS'ta Cmd+F).
2. Bu konuşma için **Tüm oturum**, proje için **Tüm çalışma alanı** seçeneğini seçin.
3. En az üç karakter yazın, sonra bir sonuç seçin.

Araçlarda ve düşüncelerde de aramak için **Araçları ve düşünceleri dahil et** seçeneğini açın. Başka bir konuşmadaki sonuç bir önizleme açar: oraya gitmek için **Oturumda aç** seçeneğini seçin.

### Ayrıntılar ve sınırlar {#search-details}

- **Tüm oturum** tam ifadeyi, en yeniden başlayarak bulur. **Sonraki sonuçlar** daha eskileri gösterir.
- **Tüm çalışma alanı**, en fazla altı sözcük kullanarak projeden ve worktree'lerinden en fazla 40 sonucu sıralar. Her klasörün en yeni 16.384 mesajına bakar; **Daha eskiyi ara** daha eskilere bakar.
- **Yeni arama başlat** görürseniz arama güncelliğini yitirmiştir: onu seçin.

## Uzun bir konuşmada atlayın {#timeline-navigation}

**Mesaj zaman çizelgesi** tüm konuşmayı gösterir. Bir alıntı görmek için işaretin üzerine gelin, oraya gitmek için tıklayın. Oklar ilk ve son mesaja götürür.

Kullanıcı mesajları, asistan metni ve sıkıştırmalar her zaman görünür. **Mesaj içeriği** bölümünde göz ile ok arasındaki zaman çizelgesi simgesiyle tüm konuşmalarda gösterilecek diğer işaretleri seçin. Sohbette gizlenen içeriğin denetimi devre dışı kalır, seçiminiz korunur.

**Minimal** seçildiğinde araçlar sohbette daraltılmış kalır. Varsayılan olarak yalnızca **shell** ve **subagent** araçlarının işaretleri görünür.

Kaydırırken zaman çizelgesi, giriş alanının üzerinde görünen son mesaj bölümünü vurgular. Bu bölüm yalnızca zaman çizelgesinde gizliyse görünür bir bölüme ulaşana kadar mesajın işaretleri geçici olarak gösterilir.

- Daraltılmış gruptaki en az bir araç zaman çizelgesinde görünüyorsa grup için tek işaret gösterilir. Yanıt bekleyen araçlar görünür kalır.
- **Mesaj zaman çizelgesini göster** seçeneğini kapattığınızda **Mesaj içeriği** bölümündeki tüm zaman çizelgesi düğmeleri devre dışı kalır. Seçimleriniz korunur.
- Konuşma çok dar olduğunda zaman çizelgesi gizlenir.
- Okları zaman çizelgesinin altına taşımak için **Ayarlar → Genel** bölümünde **İlk/en son mesaj oklarını zaman çizelgesinin altına yerleştir** seçeneğini kullanın.

## Gizleyin, sıkıştırın veya silin {#operation-reference}

| Amaç | Kullanın | Ne olur |
| --- | --- | --- |
| Daha az okumak | **Mesaj içeriği** | Gizler veya daraltır. Hiçbir şey silinmez. |
| Bağlamda yer açmak | [**Oturumu Sıkıştır**](#compact-session) | Model için özetler. Eski mesajlar okunabilir kalır. |
| Tek bir yanıtın teknik çıktısını kaldırmak | **Diğer eylemler → Bu yanıttan araçları ve akıl yürütmeyi kaldır** | Kalıcı olarak silinir. Son metin kalır. |
| Tüm bir konuşmayı temizlemek | [**Oturum Araçlarını ve Akıl Yürütmeyi Kaldır**](#technical-cleanup) | Kalıcı olarak silinir. |
| Bir konuşmayı kaldırmak | [**Oturumu sil**](#delete-scrub) | Kalıcı olarak silinir. |

**Mesaj içeriği** tüm konuşmalara uygulanır. **Hiçbir şey**, **Minimal**, **Dengeli** veya **Her şey** seçeneğini seçin, sonra her satırı ayarlayın. **Araç grupları** araç çağrılarını bir araya toplar. Çok uzun bir mesaj veya çıktı ekranda kesilir: **Tümünü göster** veya **{count} tane daha göster** onu açar.

## Bağlamın ne kadar dolu olduğunu kontrol edin {#context-usage}

**Bağlam kullanımı** penceresini açmak için konuşmanın üstündeki bağlam göstergesine tıklayın. **Yenile** yeniden okur.

- **Pencere**: son istemin boyutu ve modelin sınırı.
- **Tahmini dağılım**: bağlamı yaklaşık olarak neyin doldurduğu.
- **Önbellek ve sıkıştırma**: önbellekten okunanlar.
- **Son adımlar**: boyutun nasıl değiştiği.

OpenCode'unuz bu rakamları vermiyorsa pencere bunu söyler.

## Bir konuşmayı sıkıştırın {#compact-session}

Komut paletini açıp **Oturumu Sıkıştır** komutunu çalıştırın veya `/compact` yazın. Ajan bir özetten devam eder. Önceki mesajlar aranabilir kalır. **Sıkıştırma başarısız** görünürse yeniden denemeden önce nedenini okuyun.

## Araçları ve akıl yürütmeyi kaldırın {#technical-cleanup}

Bu işlem verileri kalıcı olarak silerek ağır bir konuşmayı küçültür. Geri alınamaz.

1. Komut paletinden **Oturum Araçlarını ve Akıl Yürütmeyi Kaldır** komutunu çalıştırın.
2. **Akıl yürütme** ve **Araçlar** işaretli kalsın veya birinin işaretini kaldırın.
3. **Kaldır** seçeneğini seçin.

**En son 64 MB’tan önceki tüm mesajlar** varsayılan olarak kapalıdır. Açmak, istemleriniz dahil daha eski yazışmaları da siler. Onaylamadan önce mesaj sayısını kontrol edin.

Son yanıtlar kalır. Tamamlanmamış, değiştirilmiş veya çok büyük (16 MB üstü) mesajlar atlanır. OpenCode'un özetini korumak için ihtiyaç duyduğu veriler kalır; bu yüzden 64 MB'tan fazlası kalabilir. Sonraki bir adım başarısız olursa silinmiş olanlar silinmiş kalır.

## Konuşmaları silin ve temizleyin {#delete-scrub}

**Oturumu sil**, onayınızdan sonra bir konuşmayı ve alt oturumlarını kaldırır. Geri alınamaz. Yalnızca listeden çıkarmak için [arşivleyin](conversations.md#archive).

Boş konuşmaları kaldırmak için komut paletinden **Oturumları Temizle** komutunu çalıştırın. Yalnızca boş, etkin olmayan ve alt oturumu bulunmayan konuşmaları kaldırır, favorileri korur. CodeNomad bunu bir konuşma oluşturduğunuzda da yapar; [Ayarlar](settings.md#advanced) bölümünden kapatabilirsiniz.

Gönderilmemiş metni olan bir konuşma temizlenirse metni ve dosyaları yeni bir konuşmanın mesaj alanında bulursunuz.

Konuşmaları silmek commitleri veya dosya değişikliklerini geri almaz. Geri dönmek için [geri alma](conversations.md#fork-errors) bölümüne bakın.
