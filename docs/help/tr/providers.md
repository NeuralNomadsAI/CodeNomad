# Sağlayıcılar ve hesaplar

Modellerinizi çalıştıran hizmetleri bağlayın, sonra ne kadar kullanım hakkınız kaldığını takip edin. Oturum açma bilgilerini OpenCode sunucusu kaydeder; bu yüzden tüm projelerinize ve onu kullanan diğer uygulamalara uygulanır.

## Bir model veya arama sağlayıcısı bağlayın {#connect}

1. Bir klasör açıkken **Ayarlar → Sağlayıcılar** bölümünü açın.
2. **Modeller** altında **Sağlayıcı seç** listesinden bir sağlayıcı seçin, sonra **Bağlan** seçeneğini seçin.
3. İstenirse bir **Kimlik doğrulama yöntemi** seçin: API anahtarı, OAuth veya komut. OAuth için **Yetkilendirme sayfasını aç** seçeneğini kullanın; yalnızca istenirse bir kod yapıştırın.
4. Bir konuşmada **Model** seçicisini açın ve bir model seçin.

Yetkilendirme bağlantısını veya kodunu paylaşmayın. Ortam değişkeninden gelen bağlantı burada salt okunurdur: bunun yerine değişkeni değiştirin.

Arama sağlayıcıları aynı şekilde **Web araması** altında, bir API anahtarıyla bağlanır.

## Hangi modelleri göreceğinizi seçin {#models}

- **Model** seçicisinde adla arayın ve **Favorilere ekle** seçeneğini kullanın. Favoriler ve son kullanılan modeller önce gelir.
- Listeyi kısaltmak için bir sağlayıcının yanındaki **Modelleri yönet** seçeneğini seçin ve kutuların işaretini kaldırın. **Tümünü göster** hepsini geri getirir. Modeller yalnızca CodeNomad'da gizlenir.
- Bazı modeller, modelin yanından seçilen **Düşünme** düzeyleri sunar. Sonraki mesajlarınıza uygulanır.

## Hesapları seçin ve yönetin {#accounts}

Bir sağlayıcı için birkaç oturum açma kaydedebilirsiniz.

- **Hesap ekle** (+) bir tane ekler.
- **Etkin hesap** kullanılanı seçer.
- **Hesabı yeniden adlandır** ve **Hesabı kaldır** etkin hesaba uygulanır.

**Hesabı kaldır** onay sormadan hemen işler. Buradaki bir değişiklik, bu OpenCode sunucusunu kullanan tüm projelere ve uygulamalara uygulanır. Bir oturum açmayı kaldırmak konuşmalarınızı veya sağlayıcıdaki hesabınızı silmez.

### Otomatik seçim sınırları {#automatic-selection}

**Hesabı otomatik seç**, bir sağlayıcının iki kayıtlı hesabı olduğunda ve bunu desteklediğinde görünür. CodeNomad bu durumda kotalar tükendikçe başka bir hesaba geçer.

| Sağlayıcı | Arasında geçiş yapabildiği hesaplar |
| --- | --- |
| OpenAI | Codex aboneliği oturumları (API anahtarları veya kullanım rakamı olmayan ChatGPT oturumu değil) |
| OpenCode Go | Go anahtarları veya yalnızca Go için OpenCode Console oturumları ve anahtarları |
| Anthropic | OpenCode'un Claude Pro/Max oturumu (Claude Code oturumu değil) |
| Google | `gemini-cli` veya `antigravity` oturumları; kota model ailesine göre kontrol edilir |
| GitHub Copilot | Okunabilir premium istekleri olan oturumlar (Enterprise değil) |
| Kodlama planları | Z.AI, Zhipu AI, Kimi for Coding ve MiniMax anahtarları |

- CodeNomad, kotası dolan bir hesaptan bir sonraki mesajınızdan önce veya bir kota reddinden sonra ayrılır.
- Ajan çalışırken, kota penceresinin %95'ine ulaşan bir hesaptan da ayrılır; o sağlayıcıda üç veya daha fazla konuşma varsa bu sınır %90'dır. Bu sınırın üzerindeyken kendiniz seçtiğiniz hesap, dolana kadar kullanılır.
- Kalan kotası bilinmeyen bir hesap OpenCode Go, Console, Anthropic ve Google için denenebilir.

### Kota tükendikten sonra {#quota-restart}

Konuşma **Kota tükendi** gösterir. Sıfırlamanın 26 saat içinde olacağı bildirilmişse CodeNomad konuşmayı o anda yeniden başlatır; bildirimdeki **İptal** bunu durdurur. Yukarıdaki tablodaki sağlayıcılar için **Hesabı otomatik seç** açık olmalıdır; bu iki kayıtlı hesap gerektirir. Diğerleri için hiçbir şey gerekmez.

**Hesabı otomatik seç** açıkken başka bir hesap boştaysa hemen geçer ve yeniden başlatır. Yeniden başlatma gönderilemezse CodeNomad tekrar dener ve bildirimi gösterir.

Alt ajanlar, Görev konuşmaları, durdurduğunuz turlar ve bu arada devam etmiş konuşmalar yeniden başlatılmaz. Bir hatadan sonra bir şeyi yeniden göndermeden önce konuşmayı kontrol edin.

## Kullanım, token sayıları ve süresi dolmuş oturumlar {#usage}

Sağ paneldeki **Kullanım**, açık konuşmanın sağlayıcısının bildirdiği kota pencerelerini, sıfırlama zamanlarını ve bakiyeleri gösterir. Bir değerin olmaması, sıfır kullanım veya kalan kapasite anlamına gelmez; mesajların altında gösterilen token maliyetleri faturanız değildir.

**Ayarlar → Gelişmiş → Sağlayıcı kredi bakiyesi** (varsayılan olarak kapalı) kredi bakiyelerini ekler.

Google'ın [Antigravity SSS](https://antigravity.google/docs/faq/) sayfası, Antigravity oturumuyla üçüncü taraf yazılım kullanmanın koşullarını ihlal ettiğini ve hesabın askıya alınmasına veya sonlandırılmasına yol açabileceğini belirtir.

### Bazı sağlayıcıların gösterdikleri {#usage-details}

| Sağlayıcı | Bilmeniz gereken |
| --- | --- |
| OpenCode Console | 24 saatlik, 7 günlük ve 30 günlük istekler, ardından modele göre dağılım. |
| Ücretsiz OpenCode modelleri | 800'lük bir referansa karşı son 24 saatteki ücretsiz istekleriniz; gerçek sınır farklı olabilir. |
| OpenAI | ChatGPT ile oturum açma yöntemlerinden birinde kullanım rakamı yoktur: **ChatGPT kullanımını görüntüle** seçeneğini seçin. |
| Claude | `anthropic`, OpenCode'un oturumunu okur. `claude-agent` ve `claude-code`, CodeNomad'ı çalıştıran bilgisayardaki Claude Code oturumunu okur; bu başka bir hesap olabilir. |
| OpenRouter | **Anahtar sınırı** yalnızca harcama sınırı olan bir anahtarda görünür. Özel temel URL herkese açık bir HTTPS adresi olmalıdır. |
| GitHub Copilot | Kullanılan ve toplam hak veya **Sınırsız**. |
| Kimi | Beş saatlik, haftalık ve aylık sınırlar. |

- OpenCode Console'dan 401 veya 403 alırsanız oturum açmayı, organizasyon kimliğini ve **Usage > Read** iznini kontrol edin.
- Süresi dolmuş bir OpenCode Go anahtarı için [OpenCode Console](https://opencode.ai/console/login) içinde **Account → Personal API keys** altında yeni bir tane oluşturup yeniden bağlayın.
- **Kullanım bilgisi geçici olarak kullanılamıyor.** veya **OpenCode Console'a ulaşılamıyor.** için ağı kontrol edip yenileyin.

### İsteğe bağlı kullanım ortam değişkenleri {#usage-environment}

Bazı kullanım değerleri için CodeNomad sunucusu başlamadan önce ayarlanmış bir değişken gerekir. Değişiklikten sonra sunucuyu yeniden başlatın.

| Kullanım | Değişken |
| --- | --- |
| Cursor | `CURSOR_ACCESS_TOKEN` veya `CURSOR_TOKEN` |
| Ollama Cloud | `OLLAMA_CLOUD_COOKIE` |
| OpenCode Go (ek kullanım) | Birlikte `OPENCODE_GO_WORKSPACE_ID` ve `OPENCODE_GO_AUTH_COOKIE` |
| ZenMux | `ZENMUX_PLATFORM_API_KEY` (modeller için kullanılan anahtar değil) |
| exe.dev | `EXE_DEV_USAGE_TOKEN` |
| Command Code | Kayıtlı oturum yoksa `COMMAND_CODE_API_KEY` |

Cursor ekip kullanımı için hesabınızın ekip panosunu okuma izni olmalıdır. Token ve çerezleri kabuk geçmişinden, ekran görüntülerinden ve raporlardan uzak tutun.

## Web araması varsayılanı ve proje geçersiz kılması {#web-search}

1. **Ayarlar → Sağlayıcılar** bölümünde **Web araması** kısmını açın ve anahtar gerekiyorsa bir arama sağlayıcısı bağlayın.
2. Tüm projeler için **Varsayılan arama** seçeneğini belirleyin.
3. Tek bir proje için geçersiz kılmak üzere **Geçerli proje için** seçeneğini kullanın.

Değişiklikler kendiliğinden kaydedilir. **Devre dışı** aramayı kapatır, **Otomatik sağlayıcı** seçimi OpenCode'a bırakır, **Varsayılan / devralınan** başka yerde yapılandırılanı korur. Bir anahtarı kaydetmek onu seçmez; anahtarlar tüm projelerde ortaktır. **Bağlantıyı kes** kayıtlı bir anahtarı kaldırır.

## Ses sağlayıcıları {#voice}

**Ayarlar → Sağlayıcılar** içindeki **Ses** altında OpenAI, Gemini veya OpenAI konuşma API'siyle uyumlu bir hizmet ekleyin. Bunlar CodeNomad sunucu ayarlarıdır ve açık proje gerektirmez. Hangisinin kullanılacağını [Ses](voice.md#configure) bölümü belirler.

## Görsel oluşturma ve depolama {#images}

**Ayarlar → Sağlayıcılar** içinde **Görseller** bölümünü açın. İki ayar da tüm projelere uygulanır.

- **Görsel oluşturma**, **Açık, otomatik model** durumundadır. Bir model veya **Kapalı** seçin. Ajanlar görsel aracını yalnızca bağlı bir sağlayıcı görsel modeli sunarken alır.
- **Görselleri bir kez sakla**, her yeni eklenen veya üretilen görselin, her mesajda bir kopya yerine tek kopyasını tutar.

İkisi de deneysel OpenCode özelliğidir ve yalnızca OpenCode sürümünüz destekliyorsa gösterilir. Başka bir yapılandırma dosyası öncelik alıyorsa veya kaydetmek diğer ayarları gizleyecekse **Görseller** hangi dosyayı değiştireceğinizi söyler.

Bir konuşmada görsel oluşturup iyileştirmek için [Design uzantısı](extensions.md#design) bölümüne bakın.
