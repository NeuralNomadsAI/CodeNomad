# Hata raporları ve kaynaktan derleme

Hata raporları, güncel sürümler ve katkılar için depoyu kullanın. [Sorun giderme kılavuzu](troubleshooting.md), bir sorunu bildirmeden önce güvenli kurtarmayı kapsar.

## Hata bildirin {#report-a-bug}

1. **Ayarlar → Bilgi → Tanılama** öğesini açın.
2. GitHub sorun formunu açmak için **Hata bildir** öğesini seçin.
3. Önceden doldurulan sürüm/istemci bilgilerini inceleyin. En küçük yeniden üretme örneğini, beklenen davranışı ve gerçek sonucu ekleyip GitHub üzerinden gönderin.

İşlem CodeNomad ve OpenCode sürümlerini (kurulu sürümden farklıysa çalışan hizmeti de), istemcinin işletim sistemi ve çalışma ortamını, pencere bağlamını, arayüz kaynağını ve sunucunun işletim sistemiyle mimarisini doldurur. Tarayıcıda kullanıcı aracısı da eklenir. GitHub’da göndermeden önce taslağı inceleyin.

Daha fazla tanılama gerekiyorsa **Panoya kopyala** veya **.txt indir** ayrı rapor üretir. Bu kapsamlı rapor yerel yolları ve ağ adreslerini içerebilir: eklemeden önce inceleyip hassas bilgileri gizleyin. Otomatik rapor kimlik doğrulama sırlarını hariç tutsa da ekran görüntüsü veya günlük alıntısı sır içerebilir.

## Topluluk ve sürümler {#community}

| Kaynak | Kullanım |
| --- | --- |
| [CodeNomad deposu](https://github.com/NeuralNomadsAI/CodeNomad) | Kaynak, proje etkinliği ve belgeler. |
| [Sorunlar](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Tekrarlanabilir bir hatayı veya özellik isteğini açmadan önce mevcut raporları arayın. |
| [Çekme istekleri](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Önerilen değişiklikleri inceleyin veya bir katkıyı koordine edin. |
| [İndirme sayfası](download.md) | Platformunuz için en son kararlı masaüstü sürümleri. |
| [Son sürüm](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Kararlı indirme paketleri. |
| [Tüm sürümler](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Yayınlanan önizlemeler ve sürüm notları. |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | Proje kuruluşu. |
| [MIT lisansı](../../../LICENSE) | Lisans koşulları. |

CodeNomad kontrolleri yerine yerel OpenCode yapılandırmasıyla ilgili sorunlar için, [OpenCode belgelerine](https://opencode.ai/v2/docs/) ve [yukarı akış sürümleri](https://github.com/anomalyco/opencode/releases)'ye bakın.

## Kaynaktan derleyin {#build-from-source}

Windows’ta MSVC C++ araç zinciriyle Visual Studio Build Tools’u kurun. macOS’ta Xcode Command Line Tools’u (`xcode-select --install`) kurun. Rust `1.99.1` (`rustup`), Git, uyumlu OpenCode CLI ve `.opencode-bun` dosyasında sabitlenen OpenCode yerleşik Bun'ını (paketleme ve yardım betikleri için; Node.js gerekmez) kullanın. x86_64 masaüstü makinelerde ve Linux'ta AVIF derlemesi için `nasm` kurun; Linux ayrıca Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 ve `pkg-config` geliştirme başlıklarını gerektirir. Komutları geliştirme çalışma kopyasında çalıştırın:

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
export PATH="$(bash scripts/setup-opencode-bun.sh):$PATH"
bun install --frozen-lockfile --ignore-scripts
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

Paketlemek için BUILD.md'deki [WebAssembly paketi](../../../BUILD.md#web--webassembly-bundle) veya [Android APK](../../../BUILD.md#android-apk-arm64) komutlarını izleyin. Mutlak bir `CARGO_TARGET_DIR` kullanın; web betiği `--wasm`, Android betiği `--lib` ve `--abi` alır.

Yerel paketlemenin uygun hedef araçlara ihtiyacı vardır; hedef işletim sistemi üzerinde derlemeleri tercih edin.

### Derleyin ve doğrulayın {#build-and-validate}

| Komut, depo kökünden | Amaç |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | Masaüstü istemcisini (`codenomad-rune`) derleyin. |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | Bağımsız Rust sunucusunu (`codenomad-rs`) derleyin. |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | Tarayıcı ve mobil erişim için WebAssembly istemcisini derleyin. |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Android arm64 kütüphanesini derleyin (`scripts/rune/bundle-android.mjs` ile paketlenir). |
| `cargo test --locked --workspace` | Rust istemci ve ortak crate testlerini çalıştırın. |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Rust sunucu testlerini çalıştırın. |
| `cargo fmt --all -- --check` | Rust çalışma alanı biçimlendirmesini denetleyin (sunucu için `--manifest-path packages/server-rs/Cargo.toml`). |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Clippy doğruluk ve şüpheli kod denetimlerini çalıştırın. |
| `cargo run --locked -p rune-style-policy` | Tema belirteci ve stil politikası uyumluluğunu doğrulayın. |
| `bun run test:help` | Tüm genel yardım yerel ayarlarını ve bağlantılarını doğrulayın. |
| `bun run build:help` | `dist/help`'de bağımsız kamu yardımını oluşturun. |

Yardım derlemesi çalışan CodeNomad veya OpenCode hizmeti gerektirmez. Paketleme için [BUILD.md](../../../BUILD.md), kapsamlı doğrulama ve PR kuralları için [CONTRIBUTING.md](../../../CONTRIBUTING.md) sayfalarına bakın.

## Paket haritası ve katkı {#contribute}

| Paket / crate | Sorumluluk |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | Masaüstü, WebAssembly, Android ve iOS istemcileri, denetimler ve uyarlayıcılar. |
| `packages/server-rs` (`codenomad-rs`) | Rust sunucusu: çalışma alanı/API/Git kontrolleri, OpenCode bağlantısı, kimlik doğrulama, Uzaktan Kontrol, olaylar ve ses. |
| `crates/rune-theme-codenomad` | Tema belirteçleri, ortak arayüz bileşenleri, Markdown/matematik işleme ve on dilli kataloglar. |
| `crates/codenomad-*` | İstemci protokolü (`codenomad-client`), PsychoScript panel betiği çalışma zamanı (`codenomad-panel-script`), masaüstü web görünümleri, ana bilgisayar süreci, güncelleyici, yükleyiciler ve bildirimler. |
| `crates/rune-style-policy` | Derleme zamanı tema ve stil politikası denetleyicisi. |

1. Örtüşen çalışmayı uygulamaya koymadan önce ilgili konunun kapsamını tartışın.
2. `dev` üzerinden dal oluşturup değişikliği odaklı tutun.
3. Etkilenen alan için kontrolleri çalıştırın, davranışın yanı sıra kullanıcı yardımını da güncelleyin ve PR'nizi `dev`'de hedefleyin.

Herkese açık yardım kaynakları `docs/help/<locale>/` dizinindedir. Çeviride her İngilizce başlığın açık kimliğini, düzeyini ve sırasını koruyun; çevrilmiş başlıklar derin bağlantıları bozmamalıdır. [Yardım bakım sözleşmesi](../../../dev-docs/USER_HELP.md) sıkı eksiksizlik denetimlerini ve statik yayımlama hattını açıklar.
