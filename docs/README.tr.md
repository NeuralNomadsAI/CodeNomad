# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [한국어](README.ko.md) · [עברית](README.he.md) · **Türkçe** · [नेपाली](README.ne.md)

## Geliştiriciler için yerel Rust OpenCode istemcisi

**CodeNomad 2.0**, [Rune](https://github.com/anomalyco/rune) GPU arayüz çatısı ile bağımsız `codenomad-rs` sunucusunu birleştiren, masaüstü, tarayıcı ve mobil için yerel bir **Rust** OpenCode çalışma alanıdır. Tek bir Rust kod tabanı Electron, Chromium veya Node.js yükü olmadan **Windows, macOS, Linux, WebAssembly tarayıcıları, Android ve iOS** hedeflerine derlenir: hızlı açılış, düşük bellek kullanımı ve büyük konuşmalarda akıcı performans.

> OpenCode motoru verir. CodeNomad çalışma alanını verir.

![CodeNomad 2.0 hızlı turu: özyinelemeli Missions, canlı mesaj filtreleri, bölünmüş Git farkları, yerleşik Web Önizleme ve yerel ayarlar](screenshots/codenomad-2.0-tour.gif)

*CodeNomad 2.0 arayüzü (Classic koyu tema) örnek verilerle.*

[CodeNomad'ı İndir](https://codenomad.neuralnomadsai.org/tr/download.html) · [Kullanıcı yardımı (10 dil)](https://codenomad.neuralnomadsai.org/tr/) · [GitHub'da Türkçe kılavuzu oku](help/tr/index.md)

---

## CodeNomad 2.0'ı Farklı Kılanlar

- **⚡ Rune ile yerel Rust mimarisi**: Masaüstü, WebAssembly, Android ve iOS için GPU hızlandırmalı arayüz ve Rust arka ucu (`codenomad-rs`). Hızlı başlangıç, düşük RAM ve çalışma zamanında Node.js/npm gerektirmez.
- **🌐 Tek pencerede çoklu arka uç çalışma alanı**: Yerel projeleri eşleştirilmiş uzak sunuculardaki depolarla aynı pencere sekmelerinde yan yana açın. Doğrudan HTTPS veya gelen port açmadan [OpenTunnel](https://github.com/anomalyco/opentunnel) üzerinden **Remote Control** ile bağlanın.
- **🧭 Özyinelemeli Missions (v3)**: Uzun süreli veya yinelenen işleri playbook'lar (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), zamanlamalar, paralel alt görevler ve kanıtlı raporlarla devredin.
- **🧠 Yüksek ölçek, tam geçmiş araması ve Git worktree'leri**: Yüzlerce proje ve binlerce oturumu sekmelerde yavaşlamadan yönetin, worktree'ler arasında tam geçmiş arayın, canlı mesaj filtreleri ve Git diff incelemesi kullanın.
- **💬 Zengin sohbetler ve kota dayanıklılığı**: Markdown, sözdizimi vurgulama, satır içi ve bölünmüş diff'ler, Mermaid diyagramları, `/btw` yan soruları ve otomatik kota yeniden denemesi.
- **🧩 Korumalı JS/TS panel uzantıları ve SideCars**: Sağ panel uzantıları kurun, pencereleri ayırın ve yerel veya uzak web araçlarını SideCar olarak açın.
- **🔎 Ajan kontrollü tarayıcı önizlemeleri**: Windows (WebView2), macOS (WKWebView), Linux (X11/XWayland üzerinde WebKitGTK 4.1) ve Android WebView desteği.
- **🎙️ Sesli giriş ve canlı konuşma**: Yerel ve uzak sunucularda sesli dikte, yanıt dinleme ve canlı sesli sohbet.
- **⌨️ Esnek kullanım**: Çoklu pencere profilleri, komut paleti, kısayollar, 17 açık/koyu tema ve RTL dahil 11 arayüz dili.

---

## Başlarken

### 🖥️ Masaüstü ve mobil uygulamalar

En son kararlı sürümü [indirme sayfasından](https://codenomad.neuralnomadsai.org/tr/download.html) veya [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) üzerinden indirin.

| Platform | Paket | Mimariler | Notlar |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | Kullanıcı bazlı kurulum, Windows 10+, WebView2 önizleme |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | `CodeNomad.app` çıkarır, WKWebView (macOS 14+ profil bazlı) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64), X11/XWayland üzerinde WebKitGTK 4.1 |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0+; `codenomad-rs` için uygulama içi güncellemeli uzak istemci |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+; yan yükleme için imzasız paket |

### 💻 Bağımsız Sunucu (`codenomad-rs`)

`codenomad-rs` sunucusunu herhangi bir makinede çalıştırın; masaüstü, WebAssembly tarayıcısı veya Android/iOS uygulamasıyla bağlanın.

**Tek komutla kurulum**:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**Başsız Remote Control** (parola veya gelen port gerekmez):

```bash
codenomad-rs serve --remote-control
```

Tüm CLI seçenekleri ve TLS ayarları için [bağımsız sunucu kılavuzuna](help/tr/server.md) bakın.

---

## Gereksinimler

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: en az **2.6.7**.
- **[Git](https://git-scm.com/downloads)**: Git işlemleri ve worktree'ler için arka ucun `PATH` ortamında bulunmalıdır (Git olmadan yalnızca klasör modunda çalışır).

---

## Kaynaktan derleme

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

Ayrıntılar için [BUILD.md](../BUILD.md) ve [CONTRIBUTING.md](../CONTRIBUTING.md) dosyalarına bakın.

---

## Topluluk

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**[Neural Nomads](https://neuralnomadsai.org) tarafından ♥ ile geliştirildi** · [MIT Lisansı](../LICENSE) · [Gizlilik politikası](../PRIVACY.md) · [Kod imzalama politikası](../CODE_SIGNING.md)
