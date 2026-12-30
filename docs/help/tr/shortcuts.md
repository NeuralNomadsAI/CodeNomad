# Klavye kısayolları

`Mod`, Windows ve Linux'ta `Ctrl`, macOS'ta `Cmd` demektir. Bunlar varsayılanlardır: [değiştirebilirsiniz](#customize).

## Günlük kısayollar {#renderer-defaults}

| İşlem | Tuş |
| --- | --- |
| Herhangi bir eylemi bulma (Komut Paleti) | `Mod+Shift+P` |
| Konuşma başlatma | Windows uygulamasında `Ctrl+Alt+N`, diğerlerinde `Mod+Shift+N` |
| [Yeni sekme](projects.md#new-instance-launcher) açma | `Mod+N` |
| Önceki veya sonraki konuşma | `Mod+Shift+[` veya `Mod+Shift+]` |
| Önceki veya sonraki proje sekmesi | `Mod+[` veya `Mod+]` |
| Mesajı gönderme | `Enter` |
| Yeni satır | `Shift+Enter` veya `Mod+Enter` |
| Ajanı durdurma | Bir saniye içinde iki kez `Escape` |
| Konuşma geçmişinde arama | `Mod+F` |
| Mesaj alanına gitme | `Mod+P` |
| Model seçme | `Mod+Shift+M` |
| Dikte | `Mod+Shift+D`: başlatıp durdurmak için dokunun veya konuşmak için basılı tutun |
| Konuşma görünümünü kapatma (hiçbir şey silinmez) | `Mod+Shift+W` |
| [Proje sekmesini kapatma](projects.md#close-stop) | `Mod+W` |

### Diğer varsayılanlar {#more-shortcuts}

| İşlem | Tuş |
| --- | --- |
| 1–9. proje sekmesi | `Mod+1` – `Mod+9` |
| Listedeki 1–9. konuşma | `Mod+Shift+1` – `Mod+Shift+9` |
| Odaktaki proje sekmesini yeniden adlandırma | `F2` |
| Önceki veya sonraki kendi mesajınız | `Alt+ArrowUp` veya `Alt+ArrowDown`; macOS'ta `Mod+Alt+ArrowUp` veya `Mod+Alt+ArrowDown` |
| Önceki veya sonraki arama sonucu | `Shift+Enter` veya `Enter` |
| Ajan veya model varyantı seçme | `Mod+Shift+A` veya `Mod+Shift+T` |
| OpenCode ayarlarını açma | `Mod+Shift+L` |
| Mesaj alanında önceki veya sonraki istem | `ArrowUp` veya `ArrowDown` |
| Yazılan mesajı silme | `Mod+K` |
| Mesaj alanından veya kabuk modundan çıkma | `Escape` |
| [Diğer şekilde](conversations.md#follow-ups) gönderme (kuyruğa alma veya yönlendirme) | `Alt+Enter` veya `Mod+Shift+Enter`; macOS'ta yalnızca `Cmd+Shift+Enter` |
| Bekleten araçları arka plana alma | `Mod+B` |
| Ara soru gönderme (`/btw`) | `Mod+Enter` |
| Açık dosyayı kaydetme | `Mod+S` |

Yapılandırmanızda `promptSubmitOnEnter` değeri `false` ise `Mod+Enter` gönderir, `Enter` yeni satır açar.

## Herhangi bir eylemi bulun {#discover-commands}

Komut Paleti'ni açın ve adın bir kısmını yazın. Eylemleri, ayar bölümlerini, açık projelerinizde zaten yüklenmiş konuşmaları ve geçerli projenin dosyalarını bulur. Kendi tanımladığınız komutlar mesaj alanının `/` menüsündedir.

**Yardımı aç** (ayrıca **Yardım → CodeNomad Yardımı** altında), bu kılavuzu tarayıcınızda açar.

## Kaydedin, devre dışı bırakın ve sıfırlayın {#customize}

1. **Ayarlar → Klavye kısayolları** bölümünü açın ve eylemi **Kısayolları filtrele** ile bulun.
2. **Düzenle** seçeneğini seçin, sonra tuşlara basın. Hemen kaydedilir.
3. **Kısayolu temizle** kısayolu kaldırır, **Sıfırla** varsayılanı geri getirir, **Tümünü sıfırla** tüm değişikliklerinizi kaldırır.

İki eylem aynı tuşları paylaştığında bir uyarı görünür: birini değiştirin. **Oturumu Sıkıştır** gibi eylemlerin, siz bir tane verene kadar kısayolu yoktur.

Kısayollarınız, aynı CodeNomad yapılandırmasının kullanıldığı her yerde geçerlidir. OpenCode'un kendi kısayollarını veya aşağıdaki menü kısayollarını değiştirmez. `F6` ve `Shift+F6`, pencerenin bölümleri arasında geçiş için ayrılmıştır.

## Menü kısayolları {#native-keys}

Masaüstü menülerinin değiştiremeyeceğiniz sabit kısayolları vardır.

| Menü eylemi | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Yeni pencere | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Pencereyi kapat | Menü / pencere kapatma | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Simge durumuna küçült | Pencere denetimi | Pencere denetimi | `Cmd+M` |
| **Yeniden yükle** ve **Zorla yeniden yükle** | `Ctrl+R`, `Ctrl+Shift+R` | `Ctrl+R`, `Ctrl+Shift+R` | `Cmd+R`, `Cmd+Shift+R` |
| **Gerçek boyut**, **Yakınlaştır**, **Uzaklaştır** | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Cmd+0`, `Cmd++`, `Cmd+-` |
| **Tam ekran** | `F11` | `F11` | `Ctrl+Cmd+F` |
| **Geliştirici araçları** | `Ctrl+Alt+I` | `Ctrl+Alt+I` | Yok |

Tarayıcı sekmesinde tarayıcı `Mod+N`, `Mod+W` veya `Mod+Shift+N` gibi bazı tuşları kendine ayırır: başkalarını kaydedin veya web uygulamasını kurun. Bir kısayol CodeNomad'a hiç ulaşmıyorsa sistem genelindeki tuşları veya güvenlik ayarlarını değiştirmek yerine başka birini seçin.

## Klavye düzenleri ve metin girişi {#layouts-ime}

Rakam ve köşeli ayraç kısayolları tuşun konumuna bağlıdır; bu yüzden AZERTY ve QWERTZ klavyelerde de çalışır. Windows, macOS ve Linux uygulamaları, Chrome ve Edge her tuştaki karakteri gösterir; örneğin Fransız AZERTY'sinde ilk sekme için `Ctrl+&`. Diğerlerinde ABD düzenindeki karakter görünür.

Konuşma odaktayken veya hiçbir şey odakta değilken yazdıklarınız mesaj alanına gider. Bir giriş yöntemiyle karakter oluştururken tuşlar metin yazar.
