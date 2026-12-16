# CodeNomad'i indirin

Ücretsiz ve açık kaynaklıdır (MIT). Masaüstü uygulaması `codenomad-rs` ile gelir ve OpenCode hizmetinize bağlanır. Önce [gereksinimleri](install.md#requirements) kontrol edin.

## Masaüstü ve mobil uygulamalar {#desktop}

Masaüstünde otomatik düğme ve aşağıdaki tablo en son kararlı CodeNomad sürümünü indirir. Telefon ve tabletlerde otomatik düğme [mobil erişim kılavuzunu](mobile.md) açar. Önizleme ve alfa sürümleri [sürümler sayfasında](https://github.com/NeuralNomadsAI/CodeNomad/releases) yer alır.

{{release}}

{{download-button}}

| Platform | İndirme | Notlar |
| --- | --- | --- |
| Windows 10 veya sonrası | [Yükleyici, x64](release:rune-windows-x64) | Kullanıcı başına yükleyici (`setup.exe`); gömülü önizlemeler WebView2 kullanır. |
| macOS 14 veya sonrası (profile göre önizlemeler) | [Arşiv, Apple Silicon](release:rune-macos-arm64) · [Arşiv, Intel](release:rune-macos-x64) | `CodeNomad.app` dosyasını çıkarır; gömülü önizlemeler WKWebView kullanır. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Gömülü önizlemeler için Vulkan/OpenGL sürücüleri ve WebKitGTK 4.1 gerekir. |
| Android 8.0 (API 26) veya sonrası | [İmzalı APK, arm64](release:rune-android-arm64) | Çalışan bir CodeNomad ana bilgisayarına bağlanan uzak istemci; bkz. [Mobil erişim](mobile.md#android-app). |
| iPhone ve iPad | [En son sürüm](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | İmzasız `CodeNomad-ios-<version>-unsigned.ipa`; bkz. [iPhone ve iPad’e kurulum](mobile.md#ios-app). |

Masaüstü sürümleri yerel uygulamayı, `codenomad-rs` arka ucunu ve WebAssembly tarayıcı paketini birlikte içerir; uygulama içi güncellemeleri destekler ve Node.js veya npm gerektirmez. Ajanlar için yerel tarayıcı otomasyonu Windows, macOS ve Linux'ta desteklenir; macOS ve Linux, motora özgü yoğunluk ve girdi sınırları olan WebKit önizlemelerini kullanır. Linux’ta gömülü önizlemeler X11 penceresi gerektirir; yerel Wayland pencereleri desteklenmez. [Platform ayrıntıları](install.md#desktop-downloads).

## Bağımsız Rust sunucusu {#standalone-server}

Grafik arayüzü olmadan CodeNomad kurmak için platformunuza uygun arşivi indirin. Her arşiv `codenomad-rs`, web arayüzü ve eklentileri içerir.

| Platform | İndirme |
| --- | --- |
| Windows 10 veya sonrası | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Arşiv, Apple Silicon](release:server-macos-arm64) · [Arşiv, Intel](release:server-macos-x64) |
| Linux | [Arşiv, x64](release:server-linux-x64) · [Arşiv, arm64](release:server-linux-arm64) |

En son kararlı sunucuyu tek komutla kurmak için aşağıdaki betiği çalıştırın (önizleme sürümleri için `CODENOMAD_UPDATE_FEED=preview` değişkenini ayarlayın veya macOS ve Linux’ta çıktıyı `sh -s -- --channel preview` komutuna yönlendirin). macOS ve Linux’ta `python3`, `curl` ve `tar` araçlarını `PATH` üzerinde bulundurun. `latest-rune.json` SHA-256 özeti içeriyorsa yükleyici arşivi buna göre doğrular:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Paket yöneticileri ve bağımsız sunucu {#package-managers}

Windows’ta imzalı kararlı sürümleri WinGet ile `winget install NeuralNomadsAI.CodeNomad` komutunu çalıştırarak veya yukarıdaki [yükleyici](#desktop) ile kurabilirsiniz.

CodeNomad'i bağımsız bir sunucu olarak çalıştırıp bir tarayıcıda kullanmak için, ana bilgisayarda `codenomad-rs` aracını `public/` WebAssembly arayüz paketiyle başlatın:

```sh
codenomad-rs serve --generate-token
```

Windows’ta tek komutla kurulumdan sonra kullanıcı `PATH` değerini almak için terminali yeniden açın. Gerekirse PowerShell’de `codenomad-rs` yerine `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` kullanın. macOS ve Linux’ta varsayılan sembolik bağlantı `~/.local/bin/codenomad-rs` olur; `~/.local/bin` `PATH` dışında kalıyorsa bu yolu kullanın. macOS ve Linux’ta yükleyici `PATH` değerini olduğu gibi bırakır.

[Bağımsız sunucu](server.md#run) sayfası ilk oturum açmayı, arayüz paketi konumunu, adresleri ve kimlik doğrulamayı kapsar; [gereksinimler](install.md#requirements) Git ve OpenCode'u listeler (sunucu ana bilgisayarında Node.js çalışma zamanı gerekmez).

## Kurulum ve ilk başlatma {#verify-and-install}

Yalnızca bu sayfadan veya [resmî sürümlerden](https://github.com/NeuralNomadsAI/CodeNomad/releases) indirin ve güvenilmeyen bir arşivi asla yalnızca bir uyarıyı atlamak için çalıştırmayın.

- **Linux**: AppImage'ı çalıştırılabilir yapın (veya FUSE yoksa `--appimage-extract-and-run` ile çalıştırın); bkz. [Linux üzerine kurulum](install.md#linux-install).
- **macOS**: `CodeNomad.app` uygulamasını çıkarın; macOS ilk başlatmayı engellerse bkz. [macOS karantinası](troubleshooting.md#macos-quarantine).
- **Android**: APK'yı kurun ve ana bilgisayarınızla eşleştirin. Dosya adı `-debug.apk` ile biten önizleme sürümlerinde güncellemeleri elle kurun. Bkz. [Android uygulaması](mobile.md#android-app).
- **Sunucu ana makinesi**: [Gereksinimlere](install.md#requirements) göre Git ve uyumlu OpenCode CLI kurun. Masaüstünde [ilk başlatmada OpenCode’u seçin](install.md#first-launch).
