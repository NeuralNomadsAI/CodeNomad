# CodeNomad'ı kurun

Uygulamayı kurun, OpenCode'un hazır olduğunu kontrol edin ve ilk klasörünüzü açın. Sisteminize uygun dosyayı [İndir](download.md) sayfasından alın.

**Yalnızca sunucuyu ve web arayüzünü mü istiyorsunuz?** Doğrudan [Bağımsız sunucu](server.md) sayfasına gidin.

## Uygulamayı kurun {#desktop-downloads}

| Sisteminiz | Yapmanız gereken |
| --- | --- |
| Windows | Yükleyiciyi çalıştırın. |
| macOS | Arşivi çıkarın ve `CodeNomad.app` uygulamasını açın. macOS engellerse [masaüstü açılış sorunlarına](troubleshooting.md#desktop-launch) bakın. |
| Linux | [AppImage'ı çalıştırılabilir yapın](#linux-install), sonra çalıştırın. |
| Android | [APK'yı kurun](mobile.md#android-app), sonra CodeNomad çalıştıran bir bilgisayarla eşleştirin. |
| iPhone, iPad | iOS 16 veya sonrası gerekir. [Uygulamayı yan yükleyin](mobile.md#ios-app), sonra aynı şekilde eşleştirin. |

Windows, macOS ve Linux'ta uygulama kendi CodeNomad sunucusunu içerir; Node.js veya npm gerekmez. OpenCode ve Git ayrıca kurulur. [Web önizlemeleri ve ajanın tarayıcı işlemleri](browser-sidecars.md#signins-automation) sistemden sisteme farklılık gösterir.

## Linux'ta kurulum {#linux-install}

İndirdiğiniz dosyanın klasöründe, gerçek işlemci mimarisini (`x64` veya `arm64`) ve sürümü yazarak şunu çalıştırın:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

FUSE yoksa şöyle çalıştırın:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Görüntü veya FUSE hataları için [Linux grafikleri ve FUSE](troubleshooting.md#linux-graphics) bölümüne bakın.

## İlk açılış {#first-launch}

1. **OpenCode'u kontrol edin.** **Ayarlar → OpenCode** bölümünü açın. OpenCode yoksa **OpenCode'u kur ve başlat** seçeneğini seçin. Sizinki 2.6.7'den eskiyse orada önerilen güncellemeyi veya değiştirmeyi kullanın.
2. Git yoksa **Git'i kurun** (bkz. [gerekenler](#requirements)).
3. **Ayarlar → Sağlayıcılar** bölümünde **bir model sağlayıcısı bağlayın**: bkz. [sağlayıcı bağlama](providers.md#connect).
4. **Bir klasör açın.** Boş sekmede **Gözat** altından **Bu bilgisayar** seçeneğini seçin, projenizin klasörünü belirleyin ve **Aç** seçeneğini seçin.

Ardından bir [konuşma](conversations.md) başlatmak için **Yeni Oturum** seçeneğini seçin.

OpenCode çok eski olduğu için bir klasör açılmıyorsa **OpenCode Ayarlarını Aç** seçeneğini seçin, güncelleyin, sonra **Yeniden dene** seçeneğine basın. Belirli bir kurulumu seçmek veya OpenCode hizmetini yeniden başlatmak için [OpenCode kurulumu](opencode.md) sayfasına bakın.

## Gerekenler {#requirements}

- Klasörlerinizin bulunduğu bilgisayarda **OpenCode 2.6.7 veya sonrası**. Daha yeni [sürümler](opencode.md#versions) de çalışır.
- Worktree'ler, değişiklikler ve commitler için aynı bilgisayarda ve `PATH` içinde **Git**. CodeNomad Git'i içermez. Git olmadan da [ajanlarla konuşabilirsiniz](projects.md#initialize-git).

Windows'ta Git'i kurmak için [Git for Windows](https://gitforwindows.org/) kullanın ve komut satırından ve diğer yazılımlardan kullanılmasına izin verin. Yalnızca WSL içine kurulu bir kopya sayılmaz. macOS ve Linux'ta [Git'in talimatlarını](https://git-scm.com/downloads) izleyin.

Windows'ta Git'i kurduktan veya `PATH` değiştirdikten sonra **Ayarlar → Bilgi → Sorun giderme → Sunucuyu yeniden başlat** seçeneğini seçin. macOS ve Linux'ta, zaten `PATH` içinde olan bir klasöre kurulan Git yeniden başlatma gerektirmez; `PATH` değiştirdikten sonra aynı yerde **Sunucuyu durdur** seçeneğini seçin, bilgisayarda oturumu kapatıp yeniden açın ve CodeNomad'ı başlatın.

CodeNomad'ı kendiniz derlemek için [Kaynaktan derleme](support.md#build-from-source) bölümüne bakın.

## Bunun yerine tarayıcı kullanın {#browser-install}

Masaüstü uygulaması olmayan bir sunucuda, OpenCode ve Git aynı makinede olacak şekilde [bağımsız sunucuyu](server.md) çalıştırın. CodeNomad çalıştıran bir bilgisayara başka bir cihazdan ulaşmak için [Uzaktan Kontrol](remote-control.md) veya [doğrudan erişim](remote-access.md) kullanın.

## CodeNomad 1.x'ten yükseltme {#upgrade-v1}

CodeNomad 2, verilerinizi silmeden masaüstü sekmelerinizi ve ayarlarınızı devralır. Windows'ta yükleyici çalışan 1.x'i kapatır, ardından onu ve kısayollarını değiştirir: önce çalışmanızı kaydedin. Taşınabilir 1.x klasörünü, CodeNomad 2 çalıştıktan sonra kendiniz silin.

2.0.x'ten geliyorsanız [CodeNomad 2.0.x'ten güncelleme](updates.md#from-2-0) bölümünü okuyun.
