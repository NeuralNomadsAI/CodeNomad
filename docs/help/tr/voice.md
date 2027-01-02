# Dikte, sesli okuma ve sesli konuşma

Yazmak yerine konuşun, yanıtları sesli dinleyin veya bir sesli asistanla konuşun. API anahtarı olmadan masaüstü ve mobil uygulamalar cihazın kendi sesiyle okuyabilir; Windows ve Android'de cihazın konuşma tanımasıyla dikte de yapabilir. Bazı tarayıcılarda da dikte yapılabilir. Bir konuda veya telefon görüşmesi gibi bir aramayla ajanla konuşmak için [Doğrudan](direct.md#talk) sayfasına bakın.

## Sesi ayarlayın {#configure}

Ses sağlayıcısı, sözlerinizi yazıya döken, metni sesli okuyan veya konuşan bir hizmettir.

1. **Ayarlar → Sağlayıcılar** bölümünü açın, **Ses** kısmını genişletin, **OpenAI**, **Gemini** veya **Uyumlu hizmet** seçeneğini seçin, sonra **Bağlan** seçeneğine basın.
2. **API anahtarı** girin. Uyumlu hizmet ayrıca ad, temel URL ve modeller ister. **Devam et** seçeneğini seçin.
3. **Ayarlar → Ses** bölümünde **Dikte**, **Oynatma** ve **Sohbet** altında neyin kullanılacağını seçin.

**OpenAI** üçünü de yapabilir. **Gemini** yalnızca sohbet eder. Uyumlu hizmet, OpenAI uyumlu konuşma API'si olan diğer herhangi bir hizmettir.

### Ayrıntılar ve sınırlar {#provider-details}

- Sağlayıcılar ve anahtarlar CodeNomad sunucusuna kaydedilir; ona bağlanan tüm uygulamalar bunları paylaşır. Açık proje gerekmez.
- Kayıtlı bir anahtar bir daha gösterilmez; saklamak için alanı boş bırakın. Anahtar yalnızca birlikte kaydedildiği **Temel URL** ile çalışır: URL'yi değiştirirseniz anahtarı yeniden girin.
- Sunucu `OPENAI_API_KEY` değişkenini de kullanabilir. Bu anahtarı yalnızca `OPENAI_BASE_URL` adresine, değişken ayarlı değilse OpenAI'ye gönderir.
- OpenAI varsayılanları: yazıya dökme için `gpt-transcribe`, sesli okuma için `gpt-realtime-2.1-mini`, ses `alloy`. **Sohbet** için bir **Sohbet modeli** gerekir; bağlandığınızda biri önerilir.
- Uyumlu bir hizmette, o işi yapamayan modeli boş bırakın. `gpt-realtime-*` konuşma modelleri `realtime`, diğer konuşma modelleri `audio/speech` kullanır.
- Uyumlu bir hizmet her modeli, sesi veya biçimi desteklemeyebilir.

## Girişi ve çıkışı deneyin {#test}

- **API girdisini test et**: konuşun, sonra **Kaydı durdur** seçeneğini seçin ve metni kontrol edin. Ajana hiçbir şey gönderilmez.
- **Oynatmayı test et**: bir örnek dinleyin. Değiştirdiğiniz sesi önce kaydedin.

Sağlayıcı bu testler için ücret alabilir.

## İstem dikte edin {#dictate}

1. Konuşmada **Diğer eylemler** menüsünü açın ve **Dikte modu** seçeneğini işaretleyin. Yanında bir mikrofon görünür.
2. Başlatmak için dokunun, durdurmak için yeniden dokunun ya da konuşurken basılı tutun. `Ctrl+Shift+D` (macOS'ta `Cmd+Shift+D`) aynı işi yapar.
3. Metni kontrol edip gönderin. Dikte hâlâ dinlerken gönderme tuşunuza basmadığınız sürece metin kendiliğinden gönderilmez.

İptal etmek için **Esc** tuşuna basın. Konuşma değiştirmek veya pencereden ayrılmak da kaydı iptal eder, ancak **Dikte modu** siz kapatana kadar konuşmalar, sekmeler ve yeniden başlatmalar boyunca seçili kalır. Tarayıcıda mikrofon için [HTTPS](mobile.md#secure-context) gerekir.

### Ayrıntılar ve sınırlar {#dictate-details}

- **Ayarlar → Ses** bölümündeki **Prompt ses girişi** (varsayılan olarak açık), diktenin sunulup sunulmayacağını belirler.
- Sözler yazıya dökülürken taslağı düzenlerseniz **Dikte metnini ekle** veya **Dikte metnini sil** seçeneğini seçin.
- Hex veya telefonun ya da tarayıcının konuşma tanımasıyla, siz konuşurken son sözler mesaj alanının üstünde görünür.
- Kayıt 120 saniye sonra, masaüstü veya mobil uygulamada bir ses sağlayıcısı kullanılıyorsa yaklaşık 49 saniye sonra durur.

### Bu cihazda bir motor seçin {#desktop-dictation}

Masaüstü veya Android uygulamasının ya da konuşma tanıması olan bir tarayıcının **Ayarlar → Ses → Dikte** bölümünde sözlerinizi kimin yazacağını seçin. Siz seçene kadar sunucunun sağlayıcısı, yoksa cihazın veya tarayıcının kendi diktesi kullanılır.

| Motor | Sesiniz nereye gider |
| --- | --- |
| Ses sağlayıcısı | CodeNomad sunucusu üzerinden o hizmete. |
| Bilgisayarlarda **Hex (yerel)** | Bu bilgisayarda kalır. |
| **Windows dikte** | [Microsoft'un çevrimiçi konuşma tanıma hizmetine](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f). |
| Cihazda tanıma bulunan Android 12 veya sonrasında **Sistem** | Telefonda kalır. |
| Konuşma tanıması olan bir tarayıcıda **Sistem** | Tarayıcının veya sistemin konuşma hizmetine. |

Masaüstü ve mobil uygulamalarda OpenAI, siz konuşurken sözlerinizi gösterebilir: **Ayarlar → Sağlayıcılar** bölümünde **Transkripsiyon modeli** olarak `gpt-live-transcribe` yazın. Dakikası `gpt-transcribe` modelinden pahalıdır ve sonradan iptal etseniz bile sesiniz siz konuşurken gönderilir.

**Sistem** için Chrome, Edge veya Safari gibi konuşma tanıması (`SpeechRecognition`) olan bir tarayıcı gerekir. Firefox'ta yoktur: sunucunun sağlayıcısını kullanır.

Hex çevrimdışı çalışır. Gösterilen indirme boyutunu kontrol ettikten sonra **Hex’i etkinleştir** seçeneğini seçin. Etkinleştirmeyi iptal edip sürdürebilirsiniz.

#### Ayrıntılar ve sınırlar {#engine-details}

- Hex; Windows (x64 veya arm64), Apple silicon üzerinde macOS 15 veya sonrası ya da Ubuntu 24.04 gibi glibc 2.36 veya sonrası olan Linux (x64 veya arm64) gerektirir. Uygulamanın dili ne olursa olsun [konuştuğunuz dili](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) algılar ve üç dakika yüklü kalır.
- **Windows dikte**: mikrofona bir kez tıklayın. Windows kendi çubuğunu gösterir ve durdurma ile dili kendisi yönetir.
- **Sistem**, uygulamanın, telefonun veya tarayıcının dilinde dinler. Telefonda dil eksikse Android 13 veya sonrasında dili indirmeniz istenir; kurulduktan sonra yeniden deneyin.
- Kayıtlı motorunuz kullanılamıyorsa başka bir motor seçin.

## Mesajları sesli okutun {#playback}

Bir ajan yanıtında **Mesajı seslendir** seçeneğini, bitirmek için **Oynatmayı durdur** seçeneğini seçin.

Yapabiliyorsa sunucunun sağlayıcısı okur. Aksi halde masaüstü ve mobil uygulamalar cihazın sesini kullanır. Her zaman cihazın sesini kullanmak için **Ayarlar → Ses → Oynatma** altında **Sistem** seçeneğini seçin. Linux'ta bu ses [espeak-ng](https://github.com/espeak-ng/espeak-ng) sesidir: önce onu kurun, örneğin `sudo apt install espeak-ng` ile. Sistem sesi ve sistem diktesinin arayüz dili yerine sistem veya tarayıcı ayarlarını izlemesi için **Ayarlar → Gelişmiş → Sistem bölgesel ayarlarını kullan** seçeneğini açın.

Bir sağlayıcı için ayrıca **Ses**, **Oynatma modu** (varsayılan **Streaming**, ses geldikçe başlar; **Tamponlanmış** tamamını bekler) ve **Çıktı formatı** (varsayılan MP3, WAV, Opus veya AAC) ayarlayabilirsiniz.

## Sesli konuşma {#conversation}

İçinde bulunduğunuz konuşma hakkında konuşun. **Ayarlar → Ses → Sohbet** bölümünden birini seçin:

- **Dikte ve oynatma**: siz dikte edersiniz, her yanıtın kısa sözlü özeti size okunur. Yalnızca bir okuma sesi gerekir.
- **Gemini Live** veya **OpenAI Realtime**: canlı bir asistan dinler ve yanıtlar. O sağlayıcının anahtarı ve bir **Sohbet modeli** gerekir.

Sonra konuşmada:

1. **Diğer eylemler** menüsünü açın ve **Konuşma modu** seçeneğini işaretleyin. Siz kapatana kadar konuşmalar, sekmeler ve yeniden başlatmalar boyunca seçili kalır.
2. Başlatmak için **Diğer eylemler** yanında beliren düğmeyi kullanın.
3. Canlı asistan için **Kabul et ve başlat** seçeneğini seçin ve mikrofona izin verin.

Canlı asistan konuşmanın durumunu, son yanıtını ve son hatalarını bilir, ancak dosyalarınızı okuyamaz. İsteklerinizi, onaylamanızı istemeden ajana gönderir. [İzin modu](permissions.md#conversation-mode) yine geçerlidir.

### Ayrıntılar ve sınırlar {#conversation-details}

- Canlı konuşma, aracının işi bitirdiğini, başarısız olduğunu veya izin ya da soru yanıtı beklediğini bildirir. İki dakika konuşulmazsa (aracı çalışırken en fazla 15 dakikaya kadar duraklatılır), konuşma veya sekme değiştirdiğinizde ya da pencereyi kapattığınızda sona erer. Ağ kesintisi veya geçici sağlayıcı hatasından sonra kendiliğinden yeniden bağlanır.
- Uygulama, önceki aramanın kısa bir özetini aynı konuşma içinde en fazla 45 dakika bellekte tutar (diske kaydedilmez, konuşma değiştiğinde veya uygulama kapandığında silinir).
- Kullanıcı veya eşleştirilmiş cihaz başına aynı anda bir canlı konuşma olur. Birini başlatmak diğerini bitirir.
- **Yanıtı kes** (OpenAI) yanıtı iptal eder. **Oynatmayı durdur** (Gemini) yalnızca burada susturur: Gemini devam edip yine istek gönderebilir.
- Kayıtlı bir uzak sunucuda sunucunun sağlayıcıları kullanılır ve her sunucu onayınızı ister.

### Doğrudan konusunda konuşun {#direct-talk}

[Bir ajanla konuşun](direct.md#talk) bölümüne bakın.

### Doğrudan'dan arayın {#direct-call}

[Konularınızı sesli aramayla gözden geçirin](direct.md#voice-call) bölümüne bakın.

## Veri akışı ve gizlilik {#privacy}

- Dikte: her motor için [sesinizin nereye gittiğine](#desktop-dictation) bakın.
- Sesli okuma: cihaz kendisi okumuyorsa metin CodeNomad sunucusu üzerinden sağlayıcıya gider.
- Canlı konuşma: Google veya OpenAI sesinizi, proje adını, dalı, worktree'yi, konuşma başlığını ve durumunu ve belki son yanıtı ile son hataları alır. Aramalar için [Doğrudan](direct.md#voice-call-details) sayfasına bakın.

API anahtarları sunucuda kalır. Sağlayıcılar hesabınızdan ücret alabilir. Sunucunuza başkalarına erişim vermeden önce [Güvenlik](security.md) sayfasına bakın.
