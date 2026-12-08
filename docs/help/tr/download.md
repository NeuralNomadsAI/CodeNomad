# CodeNomad'i indirin

Ücretsiz ve açık kaynaklıdır (MIT). Masaüstü uygulaması `codenomad-rs` ile gelir ve OpenCode hizmetinize bağlanır. Önce [gereksinimleri](install.md#requirements) kontrol edin.

## Masaüstü ve mobil uygulamalar {#desktop}

Bu kılavuz CodeNomad 2.0’ı kapsar. [Sürümler sayfasında](https://github.com/NeuralNomadsAI/CodeNomad/releases) en yeni 2.0 önizlemesini bulun ve önizleme sütununda belirtilen dosyayı seçin. Aşağıdaki dosya adlarında `<version>`, seçilen sürüm etiketinin başındaki `v` olmadan yazılmış hâlidir. Masaüstünde otomatik düğme ve kararlı sütunu en son kararlı sürüme gider. Telefon ve tabletlerde otomatik düğme [mobil erişim kılavuzunu](mobile.md) açar.

{{release}}

{{download-button}}

| Platform | 2.0 önizleme dosyası | Kararlı | Notlar |
| --- | --- | --- | --- |
| Windows 10 veya sonrası | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [Yükleyici, x64](release:rune-windows-x64) | Kullanıcı başına yükleyici (`setup.exe`); gömülü önizlemeler WebView2 kullanır. |
| macOS 14 veya sonrası (profile göre önizlemeler) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [Arşiv, Apple Silicon](release:rune-macos-arm64) · [Arşiv, Intel](release:rune-macos-x64) | `CodeNomad Rune.app` dosyasını çıkarır; gömülü önizlemeler WKWebView kullanır. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Gömülü önizlemeler için Vulkan/OpenGL sürücüleri ve WebKitGTK 4.1 gerekir. |
| Android 8.0 (API 26) veya sonrası | `CodeNomad-Rune-android-arm64-<version>.apk` | [İmzalı APK, arm64](release:rune-android-arm64) | Çalışan bir CodeNomad ana bilgisayarına bağlanan uzak istemci; bkz. [Mobil erişim](mobile.md#android-app). |
| iPhone ve iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [Kararlı](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Bkz. [iPhone ve iPad’e kurulum](mobile.md#ios-app). |

Masaüstü sürümleri yerel uygulamayı, `codenomad-rs` arka ucunu ve WebAssembly tarayıcı paketini birlikte içerir; uygulama içi güncellemeleri destekler ve Node.js veya npm gerektirmez. Ajanlar için yerel tarayıcı otomasyonu Windows, macOS ve Linux'ta desteklenir; macOS ve Linux, motora özgü yoğunluk ve girdi sınırları olan WebKit önizlemelerini kullanır. Linux’ta gömülü önizlemeler X11 penceresi gerektirir; yerel Wayland pencereleri desteklenmez. [Platform ayrıntıları](install.md#desktop-downloads).

## Bağımsız Rust sunucusu {#standalone-server}

Grafik arayüzü olmadan CodeNomad 2.0 kurmak için [sürümler sayfasında](https://github.com/NeuralNomadsAI/CodeNomad/releases) en yeni 2.0 önizlemesini bulun ve uygun arşivi seçin. Her arşiv `codenomad-rs`, web arayüzü ve eklentileri içerir.

| Platform | 2.0 önizleme dosyası | Kararlı |
| --- | --- | --- |
| Windows 10 veya sonrası | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [Arşiv, Apple Silicon](release:server-macos-arm64) · [Arşiv, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [Arşiv, x64](release:server-linux-x64) · [Arşiv, arm64](release:server-linux-arm64) |

Tek komutla kurulum için önizleme kanalını açıkça seçin. Bu kanal en yeni uygun sürümü izler; belirli bir sürüm için onun arşivini kullanın. macOS ve Linux’ta `python3`, `curl` ve `tar` araçlarını `PATH` üzerinde bulundurun. `latest-rune.json` SHA-256 özeti içeriyorsa yükleyici arşivi buna göre doğrular:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## Paket yöneticileri ve bağımsız sunucu {#package-managers}

WinGet, CodeNomad 1.x’i `NeuralNomadsAI.CodeNomad` olarak sunar. Windows’ta CodeNomad 2.0 için yukarıdaki [önizleme yükleyicisini](#desktop) kullanın.

CodeNomad'i bağımsız bir sunucu olarak çalıştırıp bir tarayıcıda kullanmak için, ana bilgisayarda `codenomad-rs` aracını `public/` WebAssembly arayüz paketiyle başlatın:

```sh
codenomad-rs serve --generate-token
```

Windows’ta tek komutla kurulumdan sonra kullanıcı `PATH` değerini almak için terminali yeniden açın. Gerekirse PowerShell’de `codenomad-rs` yerine `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` kullanın. macOS ve Linux’ta varsayılan sembolik bağlantı `~/.local/bin/codenomad-rs` olur; `~/.local/bin` `PATH` dışında kalıyorsa bu yolu kullanın. macOS ve Linux’ta yükleyici `PATH` değerini olduğu gibi bırakır.

[Bağımsız sunucu](server.md#run) sayfası ilk oturum açmayı, arayüz paketi konumunu, adresleri ve kimlik doğrulamayı kapsar; [gereksinimler](install.md#requirements) Git ve OpenCode'u listeler (sunucu ana bilgisayarında Node.js çalışma zamanı gerekmez).

## Kurulum ve ilk başlatma {#verify-and-install}

Yalnızca bu sayfadan veya [resmî sürümlerden](https://github.com/NeuralNomadsAI/CodeNomad/releases) indirin ve güvenilmeyen bir arşivi asla yalnızca bir uyarıyı atlamak için çalıştırmayın.

- **Linux**: AppImage'ı çalıştırılabilir yapın (veya FUSE yoksa `--appimage-extract-and-run` ile çalıştırın); bkz. [Linux üzerine kurulum](install.md#linux-install).
- **macOS**: `CodeNomad Rune.app` uygulamasını çıkarın; macOS ilk başlatmayı engellerse bkz. [macOS karantinası](troubleshooting.md#macos-quarantine).
- **Android**: İmzalı APK'yı kurun ve ana bilgisayarınızla eşleştirin; bkz. [Android uygulaması](mobile.md#android-app).
- **Sunucu ana makinesi**: [Gereksinimlere](install.md#requirements) göre Git ve uyumlu OpenCode CLI kurun. Masaüstünde [ilk başlatmada OpenCode’u seçin](install.md#first-launch).

## Geliştirmeyi destekleyin {#support-development}

[CodeNomad'i destekleyin](sponsor.md) sayfası sponsorluğun neden önemli olduğunu ve nasıl yürütüldüğünü açıklar.

{{funding}}
