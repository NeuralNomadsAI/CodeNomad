# CodeNomad'i indirin

Windows, macOS, Linux ve Android için ücretsiz ve açık kaynaklı (MIT) yerel uygulama. Masaüstü sürümleri `codenomad-rs` arka ucunu birlikte içerir ve OpenCode hizmetinize bağlanır; önce [gereksinimleri](install.md#requirements) kontrol edin.

## Masaüstü ve Android uygulamaları {#desktop}

{{release}}

{{download-button}}

| Platform | İndirme | Notlar |
| --- | --- | --- |
| Windows 10 veya sonrası | [Yükleyici, x64](release:rune-windows-x64) | Kullanıcı başına yükleyici (`setup.exe`); gömülü önizlemeler WebView2 kullanır. |
| macOS 14 veya sonrası (profile göre önizlemeler) | [Arşiv, Apple Silicon](release:rune-macos-arm64) · [Arşiv, Intel](release:rune-macos-x64) | `CodeNomad Rune.app` dosyasını çıkarır; gömülü önizlemeler WKWebView kullanır. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Gömülü önizlemeler için Vulkan/OpenGL sürücüleri ve WebKitGTK 4.1 gerekir. |
| Android 8.0 (API 26) veya sonrası | [İmzalı APK, arm64](release:rune-android-arm64) | Çalışan bir CodeNomad ana bilgisayarına bağlanan uzak istemci; bkz. [Mobil ve PWA](mobile.md#android-app). |

Masaüstü sürümleri yerel uygulamayı, `codenomad-rs` arka ucunu ve WebAssembly tarayıcı paketini birlikte içerir; uygulama içi güncellemeleri destekler ve Node.js veya npm gerektirmez. Ajanlar için yerel tarayıcı otomasyonu Windows, macOS ve Linux'ta desteklenir; macOS ve Linux, motora özgü yoğunluk ve girdi sınırları olan WebKit önizlemelerini kullanır. [Platform ayrıntıları](install.md#desktop-downloads).

## Bağımsız Rust sunucusu {#standalone-server}

Web arayüzü ve eklentilerle birlikte gelen yerel `codenomad-rs` arşiviyle CodeNomad'i Node.js olmadan çalıştırın:

| Platform | Bağımsız Rust sunucusu (`codenomad-rs`) |
| --- | --- |
| Windows 10 veya sonrası | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Arşiv, Apple Silicon](release:server-macos-arm64) · [Arşiv, Intel](release:server-macos-x64) |
| Linux | [Arşiv, x64](release:server-linux-x64) · [Arşiv, arm64](release:server-linux-arm64) |

Tek komutla kurun (`latest-rune.json` üzerinden SHA-256 doğrular) ve daha sonra `codenomad-rs --upgrade` ile yerinde güncelleyin:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Paket yöneticileri ve bağımsız sunucu {#package-managers}

Windows'ta winget, Windows masaüstü uygulamasını yükler:

```sh
winget install NeuralNomadsAI.CodeNomadRune
```

CodeNomad'i bağımsız bir sunucu olarak çalıştırıp bir tarayıcıda kullanmak için, ana bilgisayarda `codenomad-rs` aracını `public/` WebAssembly arayüz paketiyle başlatın:

```sh
codenomad-rs serve --generate-token
```

[Bağımsız sunucu](server.md#run) sayfası ilk oturum açmayı, arayüz paketi konumunu, adresleri ve kimlik doğrulamayı kapsar; [gereksinimler](install.md#requirements) Git ve OpenCode'u listeler (sunucu ana bilgisayarında Node.js çalışma zamanı gerekmez).

## Kurulum ve ilk başlatma {#verify-and-install}

Yalnızca bu sayfadan veya [resmî sürümlerden](https://github.com/NeuralNomadsAI/CodeNomad/releases) indirin ve güvenilmeyen bir arşivi asla yalnızca bir uyarıyı atlamak için çalıştırmayın.

- **Linux**: AppImage'ı çalıştırılabilir yapın (veya FUSE yoksa `--appimage-extract-and-run` ile çalıştırın); bkz. [Linux üzerine kurulum](install.md#linux-install).
- **macOS**: `CodeNomad Rune.app` uygulamasını çıkarın; macOS ilk başlatmayı engellerse bkz. [macOS karantinası](troubleshooting.md#macos-quarantine).
- **Android**: İmzalı APK'yı kurun ve ana bilgisayarınızla eşleştirin; bkz. [Android uygulaması](mobile.md#android-app).
- **Tüm platformlar**: [Gereksinimlerde](install.md#requirements) listelendiği gibi Git'i ve uyumlu bir OpenCode CLI'yi yükleyin, ardından [ilk başlatmada OpenCode'u seçin](install.md#first-launch). Diğer başlatma sorunları [sorun giderme](troubleshooting.md#desktop-launch) bölümünde ele alınır.

## Geliştirmeyi destekleyin {#support-development}

[CodeNomad'i destekleyin](sponsor.md) sayfası sponsorluğun neden önemli olduğunu ve nasıl yürütüldüğünü açıklar.

{{funding}}
