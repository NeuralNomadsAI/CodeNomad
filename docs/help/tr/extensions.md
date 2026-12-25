# Panel uzantıları

Uzantı, CodeNomad'ın sağ paneline bir sekme ekler; [entegrasyon](integrations.md) ise OpenCode'un ajanlarına yeni araçlar verir.

## Uzantı bulun {#browse}

**Sağ paneli özelleştir** bölümünü açın, **Uzantılar** kısmını genişletin ve **Uzantı ara** alanını kullanın. Liste, kurulu uzantılarınızı ve [çevrimiçi kataloğu](https://github.com/NeuralNomadsAI/CodeNomad-Panels) içerir.

## Uzantı kurun {#install}

1. Bir katalog girdisinde **Yükle…** seçeneğini veya başka yerden aldığınız bir paket için **ZIP dosyasından yükle…** seçeneğini seçin.
2. Yazarı, depoyu ve izinleri kontrol edin.
3. **Bu pakete ve yazarına güveniyorum** kutusunu işaretleyin, sonra **Yükle** seçeneğini seçin.

Yeni bir uzantı tüm projeler için açıktır.

Uzantı başkasının kodunu çalıştırır; ne listede yer alması ne de yazar adı onu kimin yazdığını kanıtlar. Mümkünse SHA-256 değerini güvendiğiniz bir kaynağın yayımladığı değerle karşılaştırın.

## Masaüstü ve web {#rune}

Uzantılar masaüstü uygulamasında ve web istemcisinde çalışır. Masaüstü uygulamasında **Yüzen pencereye ayır** birini sağ panelden çıkarır, **Panele yeniden bağla** geri getirir.

## Açın veya kapatın {#activate-scope}

**Sağ paneli özelleştir** içinde uzantının onay kutusunu kullanın. Yalnızca cihazınıza değil, bağlı olduğunuz sunucudaki tüm projelere uygulanır. **Sıfırla** düzeni geri yükler ve uzantılara dokunmaz.

## Güncelleyin veya kaldırın {#replace-remove}

- **Sürümü değiştir…** veya aynı kimliğe sahip bir ZIP, yeni bir incelemeden sonra uzantıyı değiştirir. Ayarları korunur.
- **Kaldır…**, ardından **Kaldırmayı onayla**, uzantıyı ayarları ve notlarıyla birlikte siler.

Bir OpenCode entegrasyonu veya eklentisiyle gelen panel, yeni sürüm aynı yazar ve depoya sahipse ve yeni izin istemiyorsa kendini günceller. Uzantı beklenmedik davranıyorsa önce kapatın.

## Uzantı neler yapabilir {#permissions-sandbox}

Uzantı; dosyalarınıza, ağınıza, kimlik bilgilerinize veya OpenCode'a doğrudan erişimi olmayan korumalı bir alanda çalışır. Yalnızca inceleme ekranında listelenenleri alır; açık olduğunda hepsini birden. Eklediği ajanlar ve beceriler farklıdır: OpenCode'un genel yapılandırmasına girer ve korumalı alanın dışında, OpenCode'un kendi uygulamalarında da çalışır.

Korumalı alan bir garanti değildir: kötü niyetli bir uzantı yine de uygulamayı aksatabilir, bu yüzden ona asla gizli bilgi vermeyin. Görsel istemlerini okuma izni olan bir uzantı onları başkalarına aktarabilir.

Mesaj kutusuna metin eklemek onu asla göndermez.

### Issue'lar, pull request'ler ve notlar {#work-items}

- Issue'lar ve pull request'ler projenin `upstream` uzak deposundan, yoksa `origin` deposundan gelir ve oturum açmış `gh`, `glab` veya `tea` ile okunur. github.com, gitlab.com, codeberg.org ve gitea.com üzerindeki herkese açık depolar bunlar olmadan okunabilir. CodeNomad token saklamaz.
- Bir uzantı worktree istediğinde CodeNomad önce size sorar, sonra konuşmayı ve alt ajanlarını oraya taşır. `pr-N` dalının upstream'i yoktur: her zamanki Git komutunuzla push yapın.
- Notlar sunucuda, proje bazında saklanır ve Git gerektirir. Aynı deponun klonları ve worktree'leri onları paylaşır.

## Design uzantısıyla görsel oluşturun {#design}

**Design**, bir ajanla görsel yapıp bunları yan yana incelemeye yarayan bir uzantıdır.

1. Görsel modeli sunan [bir sağlayıcı bağlayın](providers.md#images).
2. [**Design** uzantısını kurun](#install), sekmesini açın ve **Design konuşmasını aç** seçeneğini seçin.
3. İhtiyacınızı anlatıp gönderin. Ajan birkaç soru sorar, kaç görsel yapacağını söyler, sonra görselleri üretir ve inceler.

Görseller proje klasörünün `.codenomad/design/` dizinine kaydedilir. CodeNomad bunları Git'in dışında tutar; birini commitlemek için `git add -f` kullanın.

Bir turu geri almak veya bir görselin üzerine yazmak dosya kaybettirebilir: saklamak istediklerinizi başka yere kopyalayın.

### Design konuşması {#design-conversation}

Her proje klasörünün veya worktree'nin kendi konuşması vardır. Açmak hiçbir şey göndermez. **Yeni Design konuşması** boş bir ışık masasıyla baştan başlar. Ajanın yaptığını görebilmesi için görsel kabul eden bir model kullanın.

### Işık masası {#design-light-table}

**Işık masası**, görüntülenen konuşmanın görsellerini en yeniden başlayarak gösterir. Daha büyük ve küçük boyutlarda görmek için birini seçin veya ikisini yan yana görmek için **Karşılaştır** seçeneğini kullanın.

**Şununla başla**, **İyileştir**, **Varyantlar**, **Projeye kaydet…** ve diğer eylemler yalnızca mesaj kutusuna bir istek yazar. Siz gönderene kadar hiçbir şey üretilmez. **Tur başına görsel** 1 ile 4 arasındadır; varsayılan 3'tür.

### CodeNomad olmadan kullanın {#design-without-codenomad}

Design açıkken ajanı ve becerileri OpenCode'un genel yapılandırmasında sıradan dosyalardır; bu yüzden OpenCode'un terminal ve masaüstü uygulamasında, CodeNomad kapalıyken bile bulunur. Onları kaldırmak için Design'ı kapatın. CodeNomad, düzenlediğiniz bir dosyayı korur ve güncellemeyi bırakır; kendi `design` ajanınız veya `design-*` becerileriniz önceliklidir.

CodeNomad olmayan bir bilgisayarda [Design içerik klasörünü](https://github.com/NeuralNomadsAI/CodeNomad-Panels/tree/main/design/opencode), `NOTICE.md` dosyası ve lisansıyla birlikte, bir projenin `.opencode/` klasörüne veya `~/.config/opencode/` dizinine kopyalayın, sonra **design** ajanını seçin.

Ajan ve beceriler [Open Design](https://github.com/nexu-io/open-design) (Apache-2.0) ile [taste-skill](https://github.com/Leonxlnx/taste-skill) (MIT) uyarlamasıdır. Uzantı, MCP Assets uzantısının (MIT) kodunu yeniden kullanır.
