# Dikte, oynatma ve sesli sohbet

Ses özelliklerini masaüstünde, desteklenen tarayıcıda veya mobil uygulamalarda kullanın.

## Ses ayarlarını yapılandırın {#configure}

**Ayarlar → Provider'lar → Ses** altında bir ses sağlayıcısı kaydedin, ardından **Ayarlar → Ses** içinde onu seçin. Masaüstünde bu, kayıtlı uzak projeler için de yerel Ayarlar penceresidir. Tarayıcıda Ayarlar ana görünümün içindedir ve mikrofon kaydı güvenli bağlam gerektirir.

1. **Provider'lar** altında **Ses** bölümünü genişletin. Listeden **OpenAI** (yazıya döker, sesli okur, sohbet eder), **Gemini** (sohbet eder) veya **Uyumlu hizmet** (OpenAI uyumlu konuşma API'si olan başka bir hizmet) seçip **Bağlan** düğmesine basın. OpenAI ve Gemini **API anahtarı** ister; uyumlu hizmet ad, temel URL, anahtar ve model ister. **Devam et** düğmesine basın. Bu bölüm açık proje gerektirmez.
2. **Ses** içinde **Dikte** listesinden yazıya döken bir sağlayıcı ya da sunulduğu yerde [Hex, Windows dikte veya Sistem](#desktop-dictation) seçin.
3. **Oynatma** listesinden bir sağlayıcı ya da Windows ve Android'de cihazın kendi sesleri için **Sistem** seçin; bu seçim bu cihazda kalır. İsterseniz bir **Varsayılan ses** yazıp **Kaydet** düğmesine basın (boşsa sağlayıcının kendi sesi kullanılır). Altında, **Sistem** okurken hariç, **Oynatma modu** ve **Çıktı formatı** bulunur.

Seçim listeleri seçer seçmez kaydedilir. Her listede çalışan seçenekler ve mevcut seçim bulunur. Yanındaki **+** (**Ses sağlayıcısı ekle**) bu bölümü açar. Bir sorun kendi satırının altında yazılır.

Sağlayıcılar, anahtarlar ve seçimler bağlı CodeNomad sunucusunun yapılandırmasına aittir; seçili projeye veya OpenCode sağlayıcı bağlantısına değil. Aynı sunucuyu kullanan diğer istemciler de bunları kullanır. Bağlı bir hizmet ne yaptığını (**Dikte · Oynatma · Sohbet**) veya **Model gerekli** yazısını gösterir; kalem modellerini ve anahtarı değiştirir. Anahtar hiçbir zaman geri gönderilmez: boş alan kayıtlı değeri korur. Bir anahtar yalnızca kaydedildiği **Temel URL** ile kullanılır; anahtarı yeniden girmeden URL'yi değiştirmek anahtarı siler. Çöp kutusu (**Kaldır**) kayıtlı anahtarı veya uyumlu bir hizmeti siler; **Ortam değişkenlerinden yapılandırıldı** olan bir anahtarda bunun yerine kilit görünür.

Arka uç `OPENAI_API_KEY` değerini de kullanabilir; yalnızca `OPENAI_BASE_URL` ile (tanımlı değilse OpenAI adresiyle). Kayıtlı anahtarı temizlemek bu ortam bilgisini kaldırmaz; kaldırmak için arka uç ortamını değiştirip yeniden başlatın. Önceki bir sürümün kaydettiği anahtar ve modeller orada sağlayıcı olarak görünür. İlk değişiklik onları bu biçimde kaydeder; aynı yapılandırmayı kullanan daha eski bir CodeNomad artık onları bulamaz.

| Ayar | Anlamı / varsayılan |
| --- | --- |
| Temel URL | Uyumlu bir hizmetin API kökü, örneğin `https://api.openai.com/v1`. Giriş `audio/transcriptions` kullanır; çıkış `gpt-realtime-*` modellerinde `realtime` (WebSocket, WAV), diğer TTS modellerinde `audio/speech` kullanır. |
| Transkripsiyon modeli | OpenAI için varsayılan `gpt-transcribe`. Yazıya dökmeyen uyumlu bir hizmette boş bırakın. |
| Konuşma modeli | OpenAI için varsayılan `gpt-realtime-2.1-mini`. Sesli okumayan uyumlu bir hizmette boş bırakın. |
| Sohbet modeli | Gemini Live (**Gemini**) ve OpenAI Realtime (**OpenAI**) için zorunlu. Sağlayıcının kayıtlı anahtarı yokken önceden doldurulur. |
| Varsayılan ses | Sağlayıcının ses kimliği; varsayılan `alloy`. Her sağlayıcı kendi sesini tutar. |
| Akış | Varsayılan. Sağlayıcı ve tarayıcı seçilen formatı desteklediğinde, ses geldiğinde oynatmayı başlatır. |
| Tamponlanmış | Oynatmadan önce sesli yanıtın tamamını bekler. |
| Çıkış formatı | `mp3`, `wav`, `opus` veya `aac`; varsayılan `mp3`. Uyumluluk tarayıcıya/sağlayıcıya göre değişir. |

Bunlar yapılandırılmış hizmete yönelik isteklerdir; her uyumlu uç noktanın her modeli, sesi veya formatı uygulayacağının garantisi değildir.

## Giriş ve çıkışı test edin {#test}

1. **API girdisini test et** öğesini seçin, mikrofon izni verin, konuşun ve ardından **Kaydı durdur** öğesini seçin. Döndürülen transkripsiyonu kontrol edin.
2. Örneği dinlemek için **Oynatmayı test et** öğesini seçin; **Örneği durdur** bunu bitirir. Değiştirdiğiniz sesi önce kaydedin.

**API girdisini test et**, diktenizi bir ses sağlayıcısı üstlenirken görünür ve sesi ona gönderir. Sohbete istem göndermez. Sağlayıcı bu testleri ücretlendirebilir.

## Bir istemi dikte edin {#dictate}

1. **Ses** bölümünde **Prompt ses girişi** öğesini etkin tutun (varsayılan olarak açıktır).
2. **Diğer eylemler** menüsünde **Dikte modu** seçeneğini işaretleyin (ses modlarından birini işaretlemek doğrudan ona geçer ve düğmesini **Diğer eylemler** yanında gösterir).
3. Yerel ve kayıtlı uzak projeler için ileti düzenleyicisinde **Diğer eylemler** yanındaki aynı mikrofonu kullanın. Eller serbest dikte için mikrofona dokunun, durdurmak için yeniden dokunun; ya da basılı tutun, konuşun ve bırakın. Düğme odaktayken Boşluk ve Enter da aynısını yapar. `Mod+Shift+D` ([Dikte et](shortcuts.md#renderer-defaults)) konuşmanın her yerinden aynı şekilde çalışır ve **Dikte modu** seçeneğini açar. İstenirse mikrofon erişimine izin verin. `Escape` iptal eder; konuşmayı değiştirmek, pencereden ayrılmak veya ileti düzenleyicisini kapatmak da iptal eder. **Windows dikte** seçiliyken düğmeyi basılı tutmak yerine tıklayın veya kısayola bir kez basın. **Hex (yerel)** veya telefonun konuşma tanımasıyla, siz konuşurken yazma alanının üstündeki bir satır son sözcükleri gösterir; metin durdurduğunuzda taslağa girer. Bir ses sağlayıcısıyla durdurmadan önce hiçbir şey görünmez. Yavaş bir bilgisayarda Hex satırı güncellenmeyi bırakır; kaydın tamamı yine de yazıya dökülür.
4. Metni inceleyin. Yalnızca taslak ve seçim değişmediyse özgün seçimin yerini alır. Aksi hâlde yeniden dikte etmeden önce normal modda **Dikte metnini ekle** seçeneğini veya **Dikte metnini sil** seçeneğini kullanın. Hemen göndermek için CodeNomad dinlerken gönderme tuşunuza basın veya **Gönder** seçeneğini kullanın: metin taslağa eklenir ve ileti gönderilir. Metin eklenemezse hiçbir şey gönderilmez. Bunun dışında dikte taslağı göndermez.

Yerel Hex kayıtları 120 saniyede durur. API kayıtları istek boyutu sınırında (masaüstü WAV kaydında yaklaşık 49 saniye veya tarayıcı boyut sınırı içinde en fazla 120 saniye) otomatik olarak durur ve yazıya dökülür.

### Bu cihazda motor seçin {#desktop-dictation}

Masaüstü veya Android uygulamasında **Ayarlar → Ses → Dikte** altında listeyi açın. Listede yazıya döken kayıtlı sağlayıcılar, etkinleştirilmiş **Hex (yerel)**, cihazın kendi diktesi (Windows’ta **Windows dikte**, Android’de **Sistem**) ve mevcut seçim bulunur. **Hex (yerel)** ve cihazın kendi diktesi bu cihazdaki tüm projelere uygulanır; seçilen sağlayıcı, sunucunun diğer istemcileri için sunucuya da kaydedilir. Siz seçim yapana kadar dikte sunucunun transkripsiyon hizmetini, böyle bir hizmet yoksa cihazın kendi diktesini kullanır.

Windows’ta **Windows dikte** ve cihaz üzerinde konuşma tanıma bulunan Android 12 veya üzeri telefonlarda **Sistem**, cihazın kendi sesle girişidir.

- **Windows:** yazma alanının mikrofonuna tıklayın. CodeNomad imleci yazma alanına koyar ve Windows sesle yazmayı (Windows + H) açar; bu araç kendi çubuğunu gösterir, metni oraya yazar, durdurmayı ve dili kendisi yönetir. [Çevrimiçi konuşma tanıma](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f) kullanır: sesiniz Microsoft’a gönderilir.
- **Android:** metni almak için mikrofona dokunarak başlayın ve yeniden dokunarak durdurun ya da basılı tutup bırakın. API anahtarı gerekmez ve ses telefonda kalır. Uygulamanın dilinde, seçilmemişse sistemin dilinde dinler. Telefonda bu dil yoksa dikte başarısız olur ve Android 13 veya üzerinde telefondan dili indirmesi istenir; kurulduktan sonra yeniden deneyin.

- Kayıtlı motor kullanılamıyorsa burada varsa **Hex (yerel)** veya bir ses sağlayıcısı seçin. Intel Mac’lerde ve macOS 15 öncesi sürümlerde bir ses sağlayıcısı kullanın. Önceki bir masaüstü uygulamasının kaydettiği **Sistem** seçimi kullanılamıyor sayılır.
- Ses bölümünde Hex için eksik bileşenler, her bileşenin indirme boyutu ve toplam boyut gösterilir. **Hex’i etkinleştir** düğmesine bir kez basmak uyumlu dosyaları doğrulayıp yeniden kullanır, eksikleri indirir ve hazır olduğunda Hex’i seçer. İlerlemeyi burada izleyin. **Hex etkinleştirmesini iptal et** ile durdurabilir, seçenek sunulduğunda **Hex etkinleştirmesini sürdür** ile devam edebilirsiniz. Başarısızlık veya iptal durumunda önceki motor seçili kalır. Ayarları açmak, hazır **Hex (yerel)** seçeneğini seçmek veya onunla dikte etmek yeniden indirme başlatmaz.
- Hex, uygun Windows x64/arm64, macOS 15 veya üzeri Apple Silicon ve gerekli kütüphanelerle birlikte glibc 2.36 veya üzeri Linux x64/arm64 cihazlarında sunulur. Intel Mac’ler ile eski glibc veya musl kullanan Linux sistemleri uyumlu değildir. Motor ve modeller CodeNomad yükleyicisinden ayrıdır; terminal veya API anahtarı gerekmez.

Ubuntu 24.04 glibc gereksinimini karşılar, Ubuntu 22.04 karşılamaz. Hex, konuşulan dili İngilizce ve Fransızca da dahil olmak üzere [Parakeet’in desteklediği diller](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) arasından otomatik algılar. Bu liste uygulama dilinden bağımsızdır.

Hex, kayıt başladığında modelini arka planda yükler ve son diktenin ardından üç dakika hazır tutar.

Masaüstü proje sekmesinde, yerel veya uzak projeler için yazma alanının mikrofonunu kullanın. **Hex (yerel)** WSL projeleri dahil bu cihazda çevrimdışı yazıya döker. Ses sağlayıcısı kaydı seçili projenin sunucusu üzerinden alır. Yazma alanındaki metni gözden geçirin.

## Mesajları yüksek sesle oku {#playback}

1. TTS kullanılabiliyorsa bir mesajda **Mesajı seslendir** eylemini veya bir araç çağrısında aynı eylemi kullanın. Sunucuda konuşma sentezi yoksa Windows ve Android cihazın sesiyle okur.
2. Bitirmek için aynı kontrolde **Oynatmayı durdur** öğesini kullanın; başka bir okumayı başlatmak geçerli okumayı durdurur.
3. Ses, mod veya formatı **Ses** içinde, modeli **Provider'lar → Ses** altında değiştirin.

Oynatma, anlatımlı bir ekran görüntüsünü değil, CodeNomad'in metin projeksiyonunu kullanır: ikili/görüntü baytları ve izin makbuzları konuşma içeriği değildir. Bir istem çalıştırmaz veya seçilen OpenCode modelini değiştirmez.

## Sesli sohbet {#conversation}

Kayıtlı bir sunucunun oturumunda Gemini Live ve OpenAI Realtime, o sunucuda onun sağlayıcı ayarları ve anahtarlarıyla, bu cihazda seçilen motoru kullanarak çalışır; her kayıtlı sunucu kendi onayını ister.

**Sohbet** listesinden bir motor seçin. **Gemini Live** ve **OpenAI Realtime**, sağlayıcılarının bir anahtarı ve **Sohbet modeli** olduğunda listelenir:

- **Dikte ve oynatma** yalnızca bir ses gerektirir: sunucunun desteklenen bir formattaki [oynatması](#playback), o yoksa Windows ve Android’de cihazın sesi. **Diğer eylemler** menüsünde **Konuşma modu** seçeneğini işaretleyin ve başlatmak veya durdurmak için **Diğer eylemler** yanındaki hoparlör düğmesini kullanın. CodeNomad etkin ana oturumda yanıtın tamamlanan `spoken` özetini seslendirir. Mod, kapatılana veya sayfa yeniden yüklenene kadar proje sekmesinde geçerlidir.
- **Gemini Live** **Gemini** sağlayıcısını, **OpenAI Realtime** **OpenAI** sağlayıcısını kullanır; her biri kendi anahtarı ve **Sohbet modeli** ile. İsterseniz **Ses** ayarlayıp **Kaydet** düğmesine basın. Hedef oturumu açın, **Diğer eylemler** menüsünde **Konuşma modu** seçeneğini işaretleyin, **Diğer eylemler** yanındaki hoparlör düğmesini etkinleştirin ve sağlayıcının onay penceresi açıldığında **Kabul et ve başlat** seçeneğini kullanın. Mikrofona izin verin.

Onay penceresi açıkken sağlayıcı kullanılamaz hâle gelirse **Ses ayarları** ile sohbet kartını açın.

Ses modeli başta sabitlenen oturumun durumunu, görünür son yanıtı ve yakın tarihli hataları okuyabilir. Dosyalara erişemez. Ajana bir istek göndermesini istediğinizde, ekranda onay almadan doğrudan sizin mesajınız olarak gönderir. [Konuşmanın izin modu](permissions.md#conversation-mode) ve ajanın soruları geçerliliğini korur.

Sunucu, oturum açmış kullanıcı başına veya Uzaktan Kontrol’de eşleştirilmiş cihaz başına aynı anda bir canlı sohbete izin verir. **Durdur**, sesi kapatır ve sohbet dökümünü açık bırakır. Döküm, pencere kapanana kadar bellekte kalır; ajana gönderilen istekler oturum mesajı olarak kalır. Yeni bir sohbet başlatmak öncekini bitirir. İki dakika konuşulmadığında, hedef değiştiğinde veya pencere kapandığında da sohbet sona erer. Wi-Fi’den 4G’ye geçiş gibi bir ağ kesintisinden sonra kendiliğinden yeniden bağlanır ve sürer. Otomatik sağlayıcı değişimi yapılmaz.

OpenAI Realtime’da **Yanıtı kes** oynatmayı durdurur ve mevcut yanıtın iptal edilmesini ister. Gemini Live’da **Oynatmayı durdur** yalnızca bu cihazdaki sesi keser; Gemini yanıt üretmeye ve ajana istek göndermeye devam edebilir.

### Doğrudan ileti dizisinde konuşun {#direct-talk}

**Doğrudan** içinde bir ileti dizisi açın, yanıt alanındaki mikrofona dokunun ve konuşun. Kısa bir sessizlikten sonra sözleriniz söylediğiniz gibi ajana gönderilir ve dizinin her yeni mesajı yüksek sesle okunur; konuştuğunuzda okuma duraklar. Yalnızca bir gürültüyse okuma sürer; sözleriniz okunan mesajın kalanını atlar ve sonraki mesajlar sözleriniz gönderilene kadar bekler. Bitirmek için mikrofona yeniden dokunun. Diziden çıkmak veya arama dahil başka bir ses özelliğini başlatmak da bunu bitirir; henüz gönderilmemiş sözler dizinin yanıt alanında kalır. `Escape` önce henüz gönderilmemiş sözleri atar, sonra okumayı durdurur. Windows sesle yazma için aşağıya bakın.

Konuşma motoru kullanılmaz. Sözlerinizi, ileti kutusunda olduğu gibi [dikte motorunuz](#desktop-dictation) alır; **Sistem** diktesinde telefonda Android 13 veya üzeri gerekir. Mesajlar sunucunun [oynatma](#playback) sesiyle, sunucuda yoksa Windows ve Android’de cihazın sesiyle okunur. Sözlerinizi alabilecek bir şey yoksa Ses ayarları açılır.

**Windows dikte** ile mikrofon imleci yanıt alanına koyar ve Windows sesle yazmayı açar; sözlerinizi oraya yazar: göndermek için Enter’a basın, sesle yazmayı da kendi çubuğundan kapatın. Yeni mesajlar yine yüksek sesle okunur. Hoparlörün sesi alana yazılabilir, bu yüzden kulaklık tercih edin; alanda gönderilmemiş metin varken yeni bir şey okunmaz.

### Doğrudan içinden arama {#direct-call}

**Doğrudan** içinde **Sesli arama başlat** seçeneğiyle ileti dizilerinizi sesle yönetin: asistan bekleyenleri söyler, yeni mesajları sözünüzü kesmeden duyurur ve söylediğiniz yanıtları ekranda onay istemeden gönderir. Arama, seçili konuşma motorunu veya **Dikte ve oynatma** seçiliyse API anahtarı olan sağlayıcıyı kullanır. Sekme değiştirseniz ya da **Doğrudan** bölümünü kapatsanız bile, **Aramayı bitir** seçilene veya yukarıdaki sınırlardan birine ulaşılana kadar sürer. Bir ajanın soru formunu da doldurabilir: soruları tek tek sorar, seçimlerinizi siz onayladıktan sonra gönderir. Android uygulamasında arama sırasında ekran açık kalır; telefonu kilitlemek veya başka bir uygulamaya geçmek aramayı duraklatır.

Diğer konuşmalarınıza da ulaşır: durumu, son yanıtı veya son hataları sorun ya da ekranda onay istenmeden gönderilecek bir istek söyleyin. “O”, ekranda açık olan konuşmayı ifade eder ve başka birini açtığınızda arama onu izler; hiçbiri açık değilse konuşmanın adını söyleyin. Her konuşma kendi izin kipini korur ve arama izin onaylayamaz. Google veya OpenAI, oturum bilgileri yerine doğrudan ileti dizilerinizin başlıklarını ve mesajlarını, ayrıca konuşmalarınızın başlıklarını, klasörlerini, durumlarını, son yanıtlarını ve son hatalarını alır; uygulama önce onayınızı ister. Sunucu bunu sunmuyorsa arama yalnızca doğrudan ileti dizilerini kapsar.

## Veri akışı ve gizlilik {#privacy}

**Hex (yerel)** sesi cihazda tutar ve API’ye geçmez. **Windows dikte** ile Windows sesle yazma sesinizi Microsoft’un çevrimiçi hizmetine gönderir ve CodeNomad hiçbir şey kaydetmez; Android’de **Sistem** ile ses telefonda kalır. Bir ses sağlayıcısı kullanılırsa ses CodeNomad sunucusu üzerinden yapılandırılmış transkripsiyon uç noktasına gider. Sentez metni sunucu üzerinden TTS uç noktasına gider; dönen ses istemcide oynar. API anahtarları sunucuda kalır.

**Gemini Live** veya **OpenAI Realtime** kullanıldığında Google ya da OpenAI; mikrofon sesini, proje adını, dalı, çalışma ağacını, oturum başlığını ve durumunu alır. Görünür son ajan yanıtının metni ve yakın tarihli hatalar da sağlayıcıya gönderilebilir. Kullanım bedeli seçilen sağlayıcıdaki hesabınıza yansıyabilir.

Dikte ettiğiniz, seslendirdiğiniz veya paylaştığınız içerik için güvendiğiniz bir sağlayıcı kullanın. OpenCode kimlik bilgileri ses hizmetlerine otomatik erişim sağlamaz. Sunucuyu başkalarına açmadan önce [Güvenlik](security.md) konusuna bakın.
