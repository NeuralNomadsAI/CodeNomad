# Sorular ve izinler

Ajan yanıtınıza ihtiyaç duyduğunda durur: bir soru, doldurulacak bir form veya onaylanacak bir izin. İstek mesaj alanının hemen üstünde görünür.

## İsteği bulun {#request-dock}

1. **Girdi Gerekiyor** veya **İzin Gerekiyor** işaretli bir konuşmayı seçin ya da projenin bekleyen isteklerine tıklayın.
2. Ne istendiğini ve hangi konuşmanın sorduğunu okuyun.
3. Yanıtlayın. Birkaç istek varsa **Önceki istek** ve **Sonraki istek** öğelerini kullanın.

Başka bir konuşmadan gelen istek kapalı olarak başlar: kendi konuşmanızdan ayrılmadan yanıtlamak için genişletin ya da oraya gitmek için **Sohbeti görüntüle** seçeneğini seçin. **İstekleri daralt** yalnızca gizler: hiçbir şey yanıtlanmaz veya reddedilmez.

## Bir soruyu veya formu yanıtlayın {#answer-questions-forms}

1. Alanları doldurun veya bir seçenek seçin. Bazı seçimlerde kendi yanıtınızı yazabilirsiniz.
2. **Gönder** seçeneğini seçin. **İptal**, ajana yanıt vermeyeceğinizi bildirir.

Sorular **Doğrudan** bölümünde ve [bağlandığında](direct.md#chat-apps) Telegram, Discord veya Slack'te de görünür. Bir yerde yanıtlamak soruyu her yerde kapatır. CodeNomad sunucusunun bağlantısı yokken sorulan soru yalnızca CodeNomad'da kalır. Bazı formlarda, işleme tarayıcınızda devam etmenizi sağlayan **Harici formu aç** bulunur.

### Klavye kısayolları ve ayrıntılar {#question-keys}

- Metin alanı dışındayken `1`–`9` bir seçenek seçer. Tek seçimli tek bir soruda bu, yanıtı gönderir.
- `Shift+Enter` göndermeden seçer. `Enter` ilerler ya da her şey yanıtlandığında gönderir.
- Kendi yanıtınızda `Enter` yeni satır ekler, `Ctrl+Enter` (macOS'ta `Cmd+Enter`) gönderir.
- Soru göründükten hemen sonra, yanlışlıkla yanıtlamamanız için gönderme tuşları kısa bir süre bekler.
- Çoklu seçimde kendi değerlerinizi virgülle ayırın.

## Bir izni onaylayın veya reddedin {#permission-decisions}

Bir Doğrudan konusundan veya sohbet uygulamasından izin onaylayamazsınız.

1. Komutu veya işlemi ve dosya değişikliği için **İstenen diff** bölümünü okuyun.
2. **Bir Kez İzin Ver** veya **Reddet** seçeneğini seçin. **Reddet** ile bunun yerine ne yapılacağını yazabilirsiniz.

| Seçim | Ne yapar |
| --- | --- |
| **Bir Kez İzin Ver** | Yalnızca bu isteği onaylar. |
| **Her Zaman İzin Ver** | OpenCode'un kaydettiği biçimde eşleşen sonraki istekleri de onaylar. Yalnızca mümkün olduğunda gösterilir. Neyi kapsadığını okuyun. |
| **Reddet** | Bu isteği reddeder. Daha önce yapılanları geri almaz. |

İstek odaktayken `y` bir kez izin verir, `Shift+A` her zaman izin verir, `n` veya `Esc` reddeder.

Uzun bir diff birkaç sayfadır: onaylayabilmek için son sayfaya kadar okuyun veya tamamını kopyalayın. Yanıt başarısız olursa yeniden yanıtlamadan önce isteğin yenilenmesini bekleyin.

### Zamanlanmış işler ve yayınlamalar {#protected-permission-details}

Bazı istekler yalnızca özet gösterir: gözetimsiz çalışan zamanlanmış bir işe ait olanlar ve bir yapıtı yayınlayanlar. **Ayrıntıları yükle** seçeneğini seçin, sonra şunları kontrol edin:

- zamanlanmış iş için zamanlaması ve araçlarıyla birlikte tam komut veya kod;
- yayınlama için **Görünürlük** (**Yerel**, **Özel** veya **Herkese açık**), başlık, sağlayıcı ve hedef.

Ayrıntılar yüklendikten ve uzun bir komutun son sayfasına ulaştıktan sonra onaylayabilirsiniz. Ayrıntılar kullanılamıyorsa yalnızca **Reddet** seçilebilir.

## Geçmiş kararları inceleyin {#permission-receipts}

İlgili yanıtın yanında **İzin kararları** öğesini, diğerleri için **Oturum izin kararları (…)** öğesini arayın. Gösterildiği sürece **Daha fazla karar yükle** seçeneğini kullanın.

Konuşmaya döndüğünüzde kararlar yüklenirken CodeNomad kaldığınız yeri korur. Bu sırada kaydırırsanız yeni konumunuz korunur.

Bu kayıtlar yalnızca okunur. Arama, kopyalama ve dışa aktarma bunları içermez; konuşmayı silmek onları da kaldırır. CodeNomad çalışmıyorken verilen kararlar eksik olabilir.

## Ne kadar sorulacağını belirleyin {#conversation-mode}

**Durum → İzinler** bölümünü açın ve konuşma için bir mod seçin:

- **Özerk**: OpenCode'un izin kurallarına uyar.
- **Denetimli**: ayrıca ajan dosya düzenlemeden veya kabuk komutu çalıştırmadan önce sorar.

Denetimli mod bir korumalı alan (sandbox) değildir. Dosya okuma, proje dışına erişim ve MCP araçları kendi kurallarını korur, reddetme kuralları hâlâ geçerlidir ve kayıtlı **Her Zaman İzin Ver** onayları sayılmaya devam eder.

Mod, OpenCode'un terminalinde de geçerlidir. OpenCode yapılandırma dosyalarınız değişmez.

- Alt ajanlar ana konuşmalarının modunu paylaşır. Zaten çalışanlar kurallarını korur.
- Fork'un kendi modu vardır.
- Mod doğrulanmadıysa **İzinleri yeniden yükle** seçeneğini seçin.

Yeni konuşmaların modunu ayarlamak için [Ayarlar](settings.md#new-conversation-permissions) sayfasına bakın.

## Her Zaman İzin Ver kurallarınızı görün {#saved-rules}

**Durum → İzinler** bölümünde **Her Zaman İzin Ver kuralları** öğesini açarak proje için neleri onayladığınızı okuyun. Liste oradan düzenlenemez. **Kayıtlı kuralları yeniden yükle** listeyi yeniden okur. Açık konuşma olmadan da çalışır; konuşmanız varsa onun worktree'sini izler.

## Bir istek görünmüyorsa {#request-recovery}

1. CodeNomad'ın aynı sunucuya ve projeye bağlı olduğunu kontrol edin.
2. Bekleyin: CodeNomad bekleyen istekleri OpenCode'dan kendiliğinden yeniden ister.
3. **Bekleyen bazı sorular eksik olabilir** görünürse CodeNomad'ı yeniden başlatın.

İstekler OpenCode'da tutulur: onu yeniden başlatmak veya yeniden yüklemek istekleri iptal edebilir. Bkz. [Sorun giderme](troubleshooting.md).
