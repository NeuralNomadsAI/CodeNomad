# Bağımsız sunucu

CodeNomad'ı masaüstü uygulaması olmayan bir makinede, örneğin bir ev sunucusunda çalıştırın ve tarayıcıdan, telefondan veya masaüstü uygulamasından kullanın. Projeleriniz ve ajanlar o makinede kalır.

## Çalıştırın veya kurun {#run}

1. [Sunucuyu kurun](download.md#standalone-server) ve [nelere ihtiyaç duyduğunu](#prerequisites) kontrol edin.
2. Projelerinizin bulunduğu klasöre gidip başlatın:

```sh
codenomad-rs serve --remote-control
```

3. Yazdırdığı eşleştirme bağlantısını telefonunuzda veya bilgisayarınızda açın.

Bu, [Uzaktan Kontrol](remote-control.md#headless-server) kullanır: parola ve açık port yoktur. Tüm seçenekleri görmek için `codenomad-rs --help` çalıştırın. `codenomad-rs` `PATH` içinde değilse tam yoluyla başlatın.

### Aynı makinede tarayıcı kullanın {#local-browser}

```sh
codenomad-rs serve --generate-token
```

Sonra yazdırılan token ile [bir parola belirleyin](security.md#bootstrap). Sonraki başlatmalarda `--generate-token` seçeneğini kullanmayın veya her seferinde `CODENOMAD_SERVER_PASSWORD` ayarlayın.

### Kendi ağınızı kullanın {#local-network}

`--remote-control` olmadan sunucunun bir parolaya ihtiyacı vardır: [bir tane kaydedin](security.md#bootstrap) veya `CODENOMAD_SERVER_PASSWORD` ayarlayın. Sonra, sunucunuzun IP adresiyle:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

Ardından [bir cihaz eşleştirin](remote-access.md#headless-local-network).

### Çalışır tutun {#keep-running}

Tarayıcıyı kapatmak sunucuyu çalışır bırakır. Terminalini kapatmak veya Ctrl+C'ye basmak onu ve Uzaktan Kontrol'ü durdurur. Gözetimsiz çalışır tutmak için sisteminizin hizmet yöneticisini kullanın ve parolaları loglardan ve herkese açık hizmet dosyalarından uzak tutun.

CodeNomad durduğunda konuşmalar OpenCode'da devam eder, ancak kendi özellikleri onun dönmesini bekler. Zamanlanmış işler için [Görevler](missions.md) sayfasına bakın.

## Ana bilgisayarı hazırlayın {#prerequisites}

- OpenCode 2.6.7 veya sonrası. Bkz. [OpenCode kurulumu](opencode.md).
- Sunucunun `PATH` değişkeninde Git. Windows'ta WSL içindeki Git yeterli değildir.
- Programın yanındaki `public/` klasörü. İndirilen arşiv bunu içerir; [kaynaktan derliyorsanız](support.md#build-from-source) oraya koyun.

Node.js gerekmez. Git olmadan yalnızca açtığınız klasörde konuşma kullanabilirsiniz; Git ve worktree işlemleri başarısız olur. `PATH` değiştirdikten sonra sunucuyu yeniden başlatın.

`--workspace-root`, hangi klasörleri açabileceğinizi sınırlar; [ajanların yapabileceklerini](security.md#host-boundary) sınırlamaz.

## Adresler ve portlar {#addresses}

Açılışta sunucu yerel bağlantı adresini (Local Connection URL) ve varsa uzak bağlantı adresini (Remote Connection URL) yazdırır. Bunları yazdırıldığı gibi kullanın: `127.0.0.1` veya `localhost` içeren bir adres yalnızca sunucunun kendisinde çalışır.

HTTPS 9898 portunu, etkinleştirdiğinizde HTTP 9899 portunu kullanır. Bu port meşgulse boş bir port kullanılır. Kendi belirlediğiniz port boş olmalıdır; `0` boş bir port seçer.

Sunucuyu diğer cihazlara açmak için [Doğrudan uzaktan erişim](remote-access.md) sayfasına bakın.

## Bakım ve güncellemeler {#maintenance}

Arşivden kurulmuş bir sunucuda:

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` yalnızca bakar ve sunucu çalışırken de çalışır. Yükseltmeden önce sunucuyu durdurun, sonra yeniden başlatın. Yükseltme, indirmenin imzasını kontrol eder ve programı ile `public/` klasörünü değiştirir.

Dosyaları kendiniz değiştirmek için [Güncellemeler](updates.md) sayfasına bakın. OpenCode mevcut sürümünde çalışmaya devam eder.

### Ayrıntılar ve sınırlar {#upgrade-details}

- Kanalı seçmek için `stable`, `preview` veya `alpha` ekleyin. Eklemezseniz `CODENOMAD_UPDATE_FEED`, sonra kurulu sürümünüzün kanalı uygulanır. `--upgrade`, `upgrade` ile aynıdır.
- Kaynaktan derlenen bir sunucu veya imzasız bir önizleme kendini yükseltemez. Masaüstü uygulamasına ait bir sunucu uygulamayla güncellenir.
- [İmzalı hizmet kurulumu](../../../packages/server-rs/install/README.md) sürümleri yan yana tutar: onun yordamını izleyin ve etkin veya geri dönüş sürümünü asla yerinde yükseltmeyin ya da değiştirmeyin.
- İki sunucuyu ayrı tutmak için her birine `--config` ile ayrı klasör verin. Aynı klasördeki dosyalar durumu, parolayı ve eşleştirilmiş cihazları paylaşır. OpenCode verileri her durumda ortaktır.

## Genel CLI başvurusu {#cli-reference}

Masaüstü uygulaması için [Masaüstü başlatma argümanları](desktop.md#desktop-cli) bölümüne bakın.

Bayrak, ortam değişkenini geçersiz kılar. Değerleri `--flag <value>` veya `--flag=<value>` biçiminde yazın; anahtarlar değer almaz.

| Bayrak veya komut | Ortam değişkeni | Varsayılan ve etki |
| --- | --- | --- |
| `-h, --help` | | Yardımı yazdırır. |
| `-v, --version` | | Sürümü yazdırır. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`. Bir IP adresi veya `localhost`. HTTP `127.0.0.1` üzerinde kalır. |
| `--https <enabled>` | `CLI_HTTPS` | `true`. HTTPS veya HTTP etkin olmalıdır. |
| `--http <enabled>` | `CLI_HTTP` | `false`; `--http-port` ile `true`. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`; `0` boş bir port seçer. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`; `--http=false` değilse HTTP'yi etkinleştirir; `0` boş bir port seçer. |
| `--tls-key <path>` | `CLI_TLS_KEY` | PEM özel anahtarınız; `--tls-cert` gerektirir. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | PEM sertifikanız; `--tls-key` gerektirir. |
| `--tls-ca <path>` | `CLI_TLS_CA` | İsteğe bağlı PEM zinciri. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Üretilen sertifika için virgülle ayrılmış ek adlar veya IP'ler. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Geçerli klasör. Proje açmak için kök. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`. Tüm diske göz atar. |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`. Bir klasör veya YAML dosyası. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (varsayılan), `warn` veya `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Yapılandırma klasöründe `logs/server.log`; `stdout` dosya yazmaz. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`. Kayıtlı parola kendi kullanıcı adını korur. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Yalnızca bu çalıştırma için parola; kayıtlı olanın yerine geçer. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`. Harf, rakam, `_` ve `-` dışındaki karakterler `_` olur. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`. 60 saniye içinde bir kez geçerli bir oturum token'ı yazdırır. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`. Parola gerektirmeden Uzaktan Kontrol'ü başlatır. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`. Parolayı kaldırır: önce [riski](security.md#transport) okuyun. |
| `--ui-dir <path>` | `CLI_UI_DIR` | Programın yanındaki `public/` (macOS `.app` içinde `Contents/Resources/public`). |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Geliştirme için: arayüzü yerel HTTP üzerinden proxy'ler (`--https=false --http=true`). |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Kabul edilir, etkisi yoktur. |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | Bkz. [güncellemeler](#maintenance). |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Çalışan sunucu için tek kullanımlık eşleştirme bağlantısı yazdırır: Uzaktan Kontrol üzerinden, `--address` ile veya tünel kapalıyken doğrudan. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | 7 gün (1–30) geçerli bir tünel daveti yazdırır. |
| `pair --invites` | `CLI_CONFIG` | Davetleri listeler. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Bir daveti, `--with-devices` ile cihazını da iptal eder. |

`--launch` (`CLI_LAUNCH`) desteklenmez ve hata verip durur.

`CLI_HTTPS` ve `CLI_HTTP`, `1`, `true`, `yes`, `y` veya `on` ile açılır. `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` ve `CODENOMAD_SKIP_AUTH`; `1`, `true`, `yes` veya `on` ile açılır, `0`, `false`, `no`, `off`, boş veya ayarlanmamış ile kapanır. Büyük/küçük harf ve baştaki-sondaki boşluklar yok sayılır. Başka bir değer `CLI_HTTPS` veya `CLI_HTTP` seçeneğini kapatır; diğer altısında sunucunun başlamasını engeller.

### Ek dağıtım ortam değişkenleri {#deployment-environment}

| Değişken | Etkisi |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | Sürümler için kontrol edilen depo. Varsayılan: `NeuralNomadsAI/CodeNomad`. |
| `CODENOMAD_REMOTE_CONTROL_API` | Kendi barındırdığınız bir aktarıcının `http` veya `https` adresi. |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [Uzaktan Kontrol'ü kapatır](remote-control.md#administrator-policy). Ayarlanmamış veya boş: etkisi yok. Diğer değerler açılışı durdurur. |
| `CODENOMAD_LOCKED_HOST` | [Dinleme adresini sabitler](remote-access.md#administrator-policy). Yalnızca boşluklardan oluşan bir değer açılışı durdurur. `127.0.0.1` dışındaki bir adres yalnızca HTTP ile açılışı engeller. |
| `CODENOMAD_ALLOWED_ORIGINS` | [Kabul edilen ek adresler](remote-access.md#upgrading). Geçersiz girdiler açılışı durdurur. |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Saniye cinsinden oturum süre sonu. Varsayılanlar: kullanılmadan `86400`, toplamda `604800`. |
| `NODE_EXTRA_CA_CERTS` | SideCar HTTPS'i için ek PEM sertifika yetkilisi; CodeNomad'ın başlattığı bir OpenCode hizmetine de verilir. |

## Yapılandırma ve depolama sahipliği {#storage}

Tüm yapılandırma klasörünü sisteminizin izinleriyle koruyun. Bu yollar, sunucuyu çalıştıran kullanıcının ev klasöründedir; `--config` bunları taşır.

| Veri | Konum |
| --- | --- |
| Tercihler | `~/.config/codenomad/config.yaml` |
| Durum | `~/.config/codenomad/state.yaml` |
| Çalışan örnekler | `~/.config/codenomad/instances/` |
| Parola (özet olarak saklanır) | Yapılandırma dosyasının yanındaki `auth.json` |
| Sertifikalar ve özel anahtarlar | `tls/` |
| Uzaktan Kontrol ve eşleştirilmiş cihazlar | `remote-control-devices.json` |
| Geçici projeler | `temporary-workspaces.json` ve `temporary-workspaces/` |
| Panel uzantıları ve izin kayıtları | `panel-extensions.json` ve `permission-receipts/` |
| Konuşmalar ve sağlayıcı bağlantıları | CodeNomad klasörü değil, OpenCode'un kendi depolaması |
| Masaüstü uygulaması geri yükleme verileri | Windows'ta `%LOCALAPPDATA%\CodeNomad\rune`, macOS'ta `~/Library/Application Support/CodeNomad/rune`, Linux'ta `~/.local/share/CodeNomad/rune`. Bkz. [Masaüstü](desktop.md). |

Ajan komutlarının ortam değişkenleri [OpenCode kurulumu](opencode.md#session-environment) sayfasında ayarlanır.

## Olaylar ve yeniden bağlanmalar {#events}

Bağlantı koptuktan sonra, bir gönderme, silme veya yanıtlamayı yinelemeden önce gerçekleşip gerçekleşmediğini kontrol edin. Taslaklar ve bekleyen istekler kalır. Bkz. [İzinler](permissions.md) ve [Sorun giderme](troubleshooting.md).
