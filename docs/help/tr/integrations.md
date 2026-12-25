# Entegrasyonlar

Entegrasyon OpenCode'un ajanlarına yeni araçlar verir; [uzantı](extensions.md) ise CodeNomad'a bir panel ekler.

## Neler ekleyebilirsiniz {#integration-scopes}

| Elde etmek istediğiniz | Ekleme yolu | Kullanım |
| --- | --- | --- |
| Blender gibi bir uygulamanın denetimi | [**Entegrasyon ekle…**](#integration-rows) | **Durum → Eklentiler** |
| Bir OpenCode eklentisi | [**Eklenti ekle…**](#plugin-sources) | **Durum → Eklentiler** |
| Bir MCP sunucusundan araçlar | [OpenCode yapılandırması](#mcp) | **Durum → MCP Sunucuları** |
| Kendi becerileriniz ve komutlarınız | OpenCode yapılandırması | Mesaj alanında [`@`](#skills) ve [`/`](#commands) |

Uzantıların aksine bunlar korumalı alanda çalışmaz: OpenCode'un çalıştığı bilgisayarda, sizin haklarınızla ve OpenCode'un izinlerine tabi olarak çalışır.

## Entegrasyon ekleyin {#integration-rows}

1. **Durum → Eklentiler** bölümünde **+** menüsünü açın ve **Entegrasyon ekle…** seçeneğini seçin.
2. İncelenmiş listeden birini seçin, kapsamı belirleyin ve **Kur** seçeneğini seçin. Bazıları yalnızca **Genel** olarak çalışır.
3. Satırında **Blender içine kur** veya başka bir uygulamanın adı görünüyorsa [uygulama parçasını kurun](#application-installation).
4. Uygulamada bir belge açıkken konuşmayı ona bağlamak için **Bağla…** seçeneğini seçin.

Entegrasyonun **…** menüsü bağlantısını, belgelerini, güncellemelerini ve kaldırmayı gösterir. Konuşmanın bağlantısını kesmek için bağlı belgeyi seçin: uygulama açık kalır ve diğer konuşmalar bağlantısını korur.

## Uygulama parçasını kurun {#application-installation}

Bazı entegrasyonlar uygulamanın içinde de bir parçaya ihtiyaç duyar. **…** menüsünde **Uygulamaya kur…**, **Uygulamayı güncelle…** veya **Uygulamaya yeniden kur…** seçeneğini seçin, sonra onaylayın.

OpenCode'un çalıştığı bilgisayara kurulur; bu sizinki olmayabilir. OpenCode WSL'de çalışıyorsa mümkün değildir.

Sonuç belirsizse yeniden denemeden önce uygulamayı kontrol edin.

## Eklenti ekleyin veya kaldırın {#plugin-sources}

1. **Durum → Eklentiler** bölümünde **+** menüsünü açın ve **Eklenti ekle…** seçeneğini seçin.
2. `name` veya `name@1.2.3` gibi bir npm paketi ya da `github:owner/repo` gibi bir Git deposu girin.
3. **Genel** kalsın veya yalnızca bu klasör için **Proje** seçeneğini seçin, sonra **Ekle** seçeneğini seçin.

Eklentinin kodu OpenCode içinde sizin haklarınızla çalışır: yalnızca güvendiğiniz kodu ekleyin. Bir **Proje** eklentisi, o klasör OpenCode'da açıldığında her zaman çalışır.

Yerel bir eklenti eklemek için onu OpenCode yapılandırma dosyasında bildirin.

Birini kaldırmak için adının yanındaki menüyü açın ve **Genel kapsamından kaldır** veya **Proje kapsamından kaldır** seçeneğini seçin. Kaldırma, onu kullanan konuşmaları kesebilir; **Genel** kaldırma diğer projeleri de etkiler.

## Eklentiyi açın veya kapatın {#plugins}

**Durum → Eklentiler** bölümünde **Genel** veya **Proje** anahtarını kullanın. Proje ayarı genel ayarın önüne geçer.

Paketlenmiş bir eklentinin yanındaki menü önce **… güncellemelerini denetle**, sonra **… güncelle** seçeneğini sunar. Güncelleme, paketi kullanan tüm projelere uygulanır.

Durum yanlış görünüyorsa **Plugin denetimlerini yenile** seçeneğini kullanın. Adın üzerine gelmek eklentinin nereden geldiğini ve neden başarısız olduğunu gösterir.

## MCP sunucuları {#mcp}

1. Sunucuyu [OpenCode MCP belgelerinde](https://opencode.ai/v2/docs/mcp-servers/) anlatıldığı gibi OpenCode yapılandırmasına ekleyin.
2. **Durum → MCP Sunucuları** bölümünü açın ve bağlamak veya bağlantısını kesmek için anahtarını kullanın.

Bağlantıyı kesmek sunucuyu kaldırmaz veya silmez. Aynı klasörde çalışan diğer istemciler değişikliği görür.

**Giriş gerekli** işaretli bir sunucu için **Giriş yap** seçeneğini seçin ve işlemi tarayıcınızda tamamlayın. **İstemci kaydı gerekli** durumunda sunucunun yapılandırmasını düzeltin.

## Beceri ekleyin {#skills}

`@` yazın ve bir sonraki mesajınıza eklemek için bir beceri seçin; vazgeçerseniz göndermeden önce kaldırın. Liste, OpenCode'un konuşmanın klasörü için bulduğu becerileri içerir. Bir tane yazmak için [OpenCode becerileri](https://opencode.ai/v2/docs/skills/) sayfasına bakın.

## Özel komutlar {#commands}

`/` yazın, komutunuzu seçin ve argümanlarını ekleyin. Bir tane yazmak için [OpenCode komutları](https://opencode.ai/v2/docs/commands/) sayfasına bakın. Yeni bir beceri veya komut görünmüyorsa [yapılandırmayı yeniden yükleyin](opencode.md#maintenance): bu, süren işi kesebilir.
