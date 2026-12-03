# CodeNomad'i indirin

Windows, macOS ve Linux için ücretsiz ve açık kaynaklı (MIT) masaüstü uygulaması ve uzak Android uygulaması. OpenCode hizmetinize bağlanır; önce [gereksinimleri](install.md#requirements) kontrol edin.

## Masaüstü ve Android uygulamaları {#desktop}

{{release}}

{{download-button}}

| Platform | Rune (yeni yerel) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 veya sonrası | [Yükleyici, x64](release:rune-windows-x64) | [Yükleyici, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS — Rune ve Tauri 14+; Electron 13.5+ | [Arşiv, Apple Silicon](release:rune-macos-arm64) · [Arşiv, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (Ubuntu 24.04'te test edildi) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [Debian paketi, x64](release:electron-linux-x64) |
| Android 8.0 (API 26) veya sonrası | [İmzalı APK, arm64](release:rune-android-arm64) | — | — |

Her üç masaüstü sürümü de aynı çalışma alanını ve Windows, macOS ve Linux'ta ajanlar için yerel tarayıcı otomasyonunu sunar. Rune, yeni yerel Rust uygulamasıdır (Node.js çalışma zamanı olmadan `codenomad-rs` arka ucunu, ayrıca Linux arm64 ve uzak Android APK'sını içerir); Rune ve Tauri güncellemeleri uygulamanın içinden yükleyebilir, Electron ise yeni bir sürüm indirilerek güncellenir. macOS/Linux'ta Rune ve Tauri, motora özgü yoğunluk ve girdi sınırları olan yerel WebKit önizlemelerini kullanır. [Sürümleri karşılaştırın](install.md#desktop-downloads).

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

## Paket yöneticileri {#package-managers}

Windows'ta winget, Rune sürümünü veya Tauri sürümünü yükler:

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

CodeNomad'i bağımsız bir sunucu olarak çalıştırıp bir tarayıcıda kullanmak için, Node.js 24 bulunan bir ana bilgisayarda npm ile başlatın:

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

[Bağımsız sunucu](server.md#run) sayfası ilk oturum açmayı, genel kurulumu, adresleri ve kimlik doğrulamayı kapsar; [gereksinimler](install.md#requirements) Node.js, Git ve OpenCode'u listeler.

## Kurulum ve ilk başlatma {#verify-and-install}

Yalnızca bu sayfadan veya [resmî sürümlerden](https://github.com/NeuralNomadsAI/CodeNomad/releases) indirin ve güvenilmeyen bir arşivi asla yalnızca bir uyarıyı atlamak için çalıştırmayın.

- **Linux**: AppImage'ı çalıştırılabilir yapın (Rune x64/arm64 veya Tauri x64) ya da Electron Debian paketini kurun; bkz. [Linux üzerine kurulum](install.md#linux-install).
- **macOS**: macOS ilk başlatmayı engellerse bkz. [macOS karantinası](troubleshooting.md#macos-quarantine).
- **Android**: İmzalı Rune APK'sını kurun ve çalışan bir CodeNomad ana bilgisayarıyla eşleştirin; bkz. [Mobil ve PWA](mobile.md).
- **Tüm platformlar**: [Gereksinimlerde](install.md#requirements) listelendiği gibi Git'i ve uyumlu bir OpenCode CLI'yi yükleyin, ardından [ilk başlatmada OpenCode'u seçin](install.md#first-launch). Diğer başlatma sorunları [sorun giderme](troubleshooting.md#desktop-launch) bölümünde ele alınır.

## Geliştirmeyi destekleyin {#support-development}

[CodeNomad'i destekleyin](sponsor.md) sayfası sponsorluğun neden önemli olduğunu ve nasıl yürütüldüğünü açıklar.

{{funding}}
