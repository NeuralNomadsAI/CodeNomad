# Doğrudan

Doğrudan, ajanların size kısa mesajlar ve sorular yazdığı yerdir; böylece konuşmaların tamamını okumanız gerekmez. Yazarak veya sesle, CodeNomad içinden ya da Telegram, Discord veya Slack'ten yanıt verin.

## Konularınızı okuyun {#threads}

**Doğrudan** bölümünü üst çubuktan, dar ekranda ise çubuğun menüsünden açın. Telefonda Doğrudan tüm ekranı kaplar; böylece geliştirme görünümüne dönmeden konular arasında geçiş yapabilirsiniz. Her konu tek bir konuşmaya aittir. Arama alanı aracıya, başlığa, proje klasörüne veya son mesaja göre filtreler ve **Yanıt gerekli** bir soru ya da karar bekleyen konu sayısını gösterir. Bir konunun içinde **Geri** yanındaki rozet diğer konulardaki okunmamış mesaj sayısını gösterir ve üst çubuktaki düğme konunun konuşmasını açar.

## Konu başlatın {#start-thread}

Ajandan konuşmasında isteyin, örneğin: "Sonuçlarını bana Doğrudan'dan gönder." Konu bunun üzerine **Doğrudan** bölümünde görünür. Ajanın size bir formla sorduğu soru da orada görünür.

## Yanıtlayın {#reply}

Konuyu açın, yanıtınızı yazın ve Enter'a basın. Ajan çalışırken bile ona ulaşır: uyumlu çalışan araçlar iptal edilmeden arka plana alınır, böylece ajan devam etmeden önce Doğrudan üzerinden yanıt verir. Sunduğu yanıtlardan birini de seçebilir veya soru formunu doldurabilirsiniz.

Görsel veya dosya göndermek için yapıştırın, sürükleyip bırakın ya da ataç düğmesini kullanın: en fazla 10 dosya ve toplam 20 MiB.

İzinler bir konudan onaylanmaz: [konuşmada onaylayın](permissions.md#permission-decisions).

### Ayrıntılar ve sınırlar {#reply-details}

- Bir mesajda **Başarısız** yazıyorsa **Tekrar dene** seçeneğini seçin. Bu düğme yoksa dosyaları yeniden ekleyip mesajı tekrar gönderin.
- CodeNomad en fazla 128 konu ve konu başına 200 mesaj tutar. En eskileri silinir.
- Telefonunuzda uyarı almak için [anlık bildirimler](settings.md#notifications) altındaki **Doğrudan mesajlar** seçeneğini açın.

## Bir ajanla konuşun {#talk}

Bir konu açın, **Ajanla konuş** düğmesine dokunun ve konuşun. Kısa bir sessizlikten sonra sözleriniz söylediğiniz gibi gönderilir. Ajanın yeni mesajları sesli okunur; siz konuşunca okuma duraklar. Durdurmak için yeniden dokunun. Konudan çıkmak da durdurur.

Sizinle ajan arasında bir sesli asistan yoktur. Bu özellik [dikte motorunuzu](voice.md#desktop-dictation) ve [oynatma sesinizi](voice.md#playback) kullanır.

### Ayrıntılar ve sınırlar {#talk-details}

- Bir konuda **Sistem** diktesi için telefonda Android 13 veya sonrası gerekir; tarayıcıda çalışmaz.
- **Windows dikte** ile Windows, sözlerinizi yanıt alanına yazar: göndermek için Enter'a basın. Kulaklık kullanın, yoksa hoparlörden gelen ses de yazıya dökülebilir. Alanda gönderilmemiş metin durdukça yeni hiçbir şey okunmaz.
- **Esc** henüz gönderilmemiş sözleri atar, sonra okumayı durdurur.

## Konularınızı sesli aramayla gözden geçirin {#voice-call}

**Sesli arama başlat** seçeneğini seçin. Sesli asistan bekleyenleri söyler, yeni mesajları duyurur ve sözlü yanıtlarınızı gönderir. Sizinle birlikte bir soru formunu doldurabilir ve seçimlerinizi onayladığınızda gönderir.

Arama diğer konuşmalarınıza da ulaşır: durumlarını, son yanıtlarını veya son hatalarını sorun ya da onlara bir istek iletin. "O" dediğinizde ekranda açık olan konuşma anlaşılır.

Asistan mesajları sizden onay istemeden gönderir. İzinleri onaylayamaz.

Arama için [Ses bölümünde ayarlanmış](voice.md#conversation) **Gemini Live** veya **OpenAI Realtime** gerekir. Sekme değiştirseniz veya **Doğrudan** bölümünü kapatsanız da arama, siz **Aramayı bitir** seçeneğini seçene kadar sürer.

### Ayrıntılar ve sınırlar {#voice-call-details}

- Arama, yeni doğrudan mesajların yanı sıra izlenen bir konuşmanın bittiğini, başarısız olduğunu veya izin beklediğini de bildirir. İki dakika konuşma olmazsa sona erer (izlenen aracı çalışırken en fazla 15 dakikaya kadar duraklatılır). Başka bir sesli konuşma başlatmak da onu bitirir.
- Uygulama, önceki aramanın kısa bir özetini aynı sunucuda en fazla 45 dakika bellekte tutar (diske kaydedilmez, sunucu değiştiğinde veya uygulama kapandığında silinir).
- CodeNomad ekrandayken arama ekranı açık tutar (tarayıcı buna izin vermeyebilir). iPhone ve iPad uygulamasında arama, ekran kilitliyken de sürer. Android uygulamasında telefonu kilitlemek veya uygulama değiştirmek aramayı duraklatır.
- Google veya OpenAI sesinizi, Doğrudan konularınızı ve mesajlarını, konuşmalarınızın başlıklarını, klasörlerini, durumlarını, son yanıtlarını ve son hatalarını alır. Uygulama önce onayınızı ister; hesabınızdan ücret kesilebilir.

## Telegram, Discord veya Slack'ten yanıtlayın {#chat-apps}

Mesajlarını bir sohbet uygulamasında almak ve her yerden yanıtlamak için bir konuyu o uygulamaya bağlayın. Bilgisayarınız açık ve CodeNomad çalışır durumda kalmalıdır; penceresi kapalı olabilir. Herkese açık bir adres veya açık port gerekmez.

O bilgisayarda veya [eşleştirilmiş bir cihazda](remote-control.md#start-and-pair):

1. **Ayarlar → Sohbet** bölümünü açın ve [Telegram](#telegram), [Discord](#discord) veya [Slack](#slack) kısmını genişletin.
2. Botu oluşturun, belirtecini yapıştırın ve **Doğrula ve kaydet** seçeneğini seçin.
3. **Eşleştirme kodu oluştur** seçeneğini seçin ve kodu bota gönderin.
4. **Bağlı Doğrudan konuları** altında bir **Doğrudan konusu** seçin ve **Konuyu bağla** seçeneğini seçin. **Test gönder** ile deneyin.

Yeni konuları varsayılan sohbetinize veya kanalınıza otomatik göndermek için **Gelişmiş** altında **Yeni Doğrudan konularını otomatik yansıt** seçeneğini açın ve o sohbeti orada seçin.

### Telegram {#telegram}

**BotFather’ı aç** seçeneğini seçin ve `/newbot` ile bir bot oluşturun. Botu yalnızca bu CodeNomad için kullanın. Eşleştirmek için QR kodu tarayın, **Telegram’da aç** seçeneğini seçin veya kendi hesabınızdan `/pair <CODE>` gönderin. **Özel Telegram konusu oluştur**, her konuya kendi Telegram konusunu verir.

### Discord {#discord}

**Discord Developer Portal’ı aç** seçeneğini seçin ve bir bot oluşturun. Botla doğrudan mesajda veya özel bir kanalda `!pair <CODE>` gönderin.

### Slack {#slack}

**Slack Apps’i aç** seçeneğini seçin ve Socket Mode etkin bir uygulama oluşturun. Hem **Bot belirteci (xoxb-)** hem de **Uygulama düzeyi belirteci (xapp-)** alanlarını doldurun. Uygulamayla doğrudan mesajda `pair <CODE>` gönderin. **Özel Slack ileti dizisi oluştur**, her CodeNomad konusuna kendi Slack ileti dizisini verir.

### Oradan yanıtlama {#chat-answers}

Ajanın mesajını yanıtlayın veya düğmelerine dokunun. Bot hangi konuyu kastettiğinizi anlayamazsa onun mesajlarından birini yanıtlayın (Slack'te ajanın ileti dizisinin içinde). Botlar yalnızca metin alır.

Soru formu her seferinde bir soru olarak sorulur. Kendi yanıtınızı yazmak için soru mesajına yanıt verin ya da **Başka yanıt…** seçeneğini seçip ardından yanıtınızı gönderin. Koşullu alan içerenler gibi bazı formlar CodeNomad'da yanıtlanmalıdır. İzinler ve sizi bekleyen Görev kararları yalnızca CodeNomad'da yanıtlanır.

### Ayrıntılar ve sınırlar {#chat-limits}

- Eşleştirme kodu on dakika ve on deneme içinde bir kez çalışır. Yalnızca onu kullanan hesap kabul edilir.
- Belirteçler Windows şifrelemesi veya macOS Anahtar Zinciri ile korunur. Linux'ta yalnızca sizin kullanıcınızın okuyabildiği bir dosyada durur.
- Erişimi hemen kesmek için **Gelişmiş** bölümünü açın ve **Eşleştirmeyi kaldır**, **Botu kaldır** veya Slack için **Uygulamayı kaldır** seçeneğini seçin.
