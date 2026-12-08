# स्वतन्त्र सर्भर

परियोजना र उपकरण भएको ठाउँमा `codenomad-rs` चलाउनुहोस्, त्यसपछि WebAssembly ब्राउजर कार्यस्थान, Android एप वा डेस्कटप क्लाइन्टबाट जोडिनुहोस्।

ब्राउजर र मोबाइल पहुँचले कार्यान्वयनलाई होस्टबाहिर सार्दैन।

## host तयार गर्नुहोस् {#prerequisites}

1. `codenomad-rs` बाइनरी र यसको `public/` WebAssembly UI बन्डल build वा प्राप्त गर्नुहोस् ([स्रोतबाट build गर्नुहोस्](support.md#build-from-source) हेर्नुहोस्)। `codenomad-rs` चलाउन होस्टमा Node.js रनटाइम आवश्यक पर्दैन।
2. Git लाई **backend प्रक्रियाको PATH** मा राख्नुहोस्। WSL भित्रको Git मात्र Windows backend का लागि पुग्दैन।
3. OpenCode स्थापना वा चयन गर्नुहोस्: आवश्यक न्यूनतम **2.4.2** (**2.4.5** सिफारिस)। [OpenCode सेटअप](opencode.md) हेर्नुहोस्।
4. server सुरु गर्ने फोल्डर रोज्नुहोस्, वा `--workspace-root` स्पष्ट दिनुहोस्।

Git बिना स्पष्ट खोलिएको physical folder मा मात्र कुराकानी उपलब्ध हुन्छन्; Git र worktree कार्य असफल हुन्छन्। Git स्थापना र PATH परिवर्तनपछि backend restart गर्नुहोस्। workspace root ले opening/browsing सीमित गर्छ, agent execution होइन: [सुरक्षा](security.md) हेर्नुहोस्।

## चलाउनुहोस् वा स्थापना {#run}

pair गरिएका उपकरणसँग headless सर्भर चलाउन [Remote Control](remote-control.md#headless-server) हेर्नुहोस्।

शेल इतिहासमा पासवर्ड राख्नुको सट्टा एकपटक मात्र प्रयोग हुने स्थानीय bootstrap टोकनसहित foreground मा `codenomad-rs` सुरु गर्नुहोस्:

```sh
codenomad-rs serve --generate-token
```

पूर्वनिर्धारित रूपमा, `codenomad-rs` ले बाइनरी छेउको `public/` (वा macOS `.app` बन्डलभित्र `Contents/Resources/public`) बाट WebAssembly UI बन्डल serve गर्छ। अर्को UI बन्डल डाइरेक्टरी देखाउन `--ui-dir <path>` पास गर्नुहोस्।

1. होस्टको ब्राउजरमा छापिएको **Local Connection URL** खोल्नुहोस्। छापिएको `CODENOMAD_BOOTSTRAP_TOKEN` प्रयोग गरी [local bootstrap](security.md) पूरा गर्नुहोस्, त्यसपछि स्थायी सर्भर पासवर्ड बचत गर्नुहोस्।
2. पछिका start मा `--generate-token` नदिनुहोस्; वा हरेक start मा `CODENOMAD_SERVER_PASSWORD` दिनुहोस्।
3. स्थापित बाइनरीका विकल्प हेर्न `codenomad-rs --help` प्रयोग गर्नुहोस्।

`codenomad-rs` foreground मा चल्छ। टर्मिनल बन्द वा Ctrl+C गर्दा त्यो ब्याकएन्ड र यसको Remote Control जडान रोकिन्छ। unattended उपलब्धतामा स्पष्ट configuration, working directory, environment र restart policy सहित OS process/service manager अन्तर्गत उही आदेश चलाउनुहोस्। service log वा सार्वजनिक unit file मा secret नराख्नुहोस्।

browser बन्द गर्दा छुट्टै चलिरहेको standalone backend रोकिँदैन। project tab बन्द गर्दा त्यो परियोजनाको CodeNomad जडान हट्छ, तर सत्र OpenCode मा चलिरहन्छन्; परियोजना फेरि खोल्दा ती भेटिन्छन्। पूरै विन्डो बन्द गर्दा, एप बन्द गर्दा वा reload गर्दा परियोजना जडान पुनर्स्थापनाका लागि राखिन्छन्। backend shutdown ले पनि OpenCode सेवा चलिरहन्छ। CodeNomad नफर्केसम्म backend-dependent सुविधा अनुपलब्ध हुन्छन्; छुट्टै native scheduling आयुका लागि [मिसन](missions.md) हेर्नुहोस्।

## ठेगाना र port {#addresses}

startup ले **Local Connection URL** र **Remote Connection URL** छाप्छ। अनुमान होइन छापिएको scheme र port प्रयोग गर्नुहोस्। loopback URL (`127.0.0.1` / `localhost`) त्यही machine बाट मात्र पुगिन्छ; छापिएको LAN ठेगानालाई अझै routing र firewall पहुँच चाहिन्छ।

HTTPS ले **9898** र HTTP ले **9899** प्राथमिकता दिन्छ। port override नहुँदा व्यस्त preferred port OS-assigned port मा फर्कन्छ। स्पष्ट nonzero port fallback हुँदैन; `0` ले OS-assigned माग्छ। port 0 देखि 65535 सम्म integer हुन्छन्।

लिस्नर, प्रमाणपत्र र अर्को उपकरणसँग जोडा बनाउन [प्रत्यक्ष रिमोट पहुँच](remote-access.md) हेर्नुहोस्। आगमन पोर्ट नखोली पहुँचका लागि [रिमोट कन्ट्रोल](remote-control.md) प्रयोग गर्नुहोस्।

## सार्वजनिक CLI सन्दर्भ {#cli-reference}

डेस्कटप एप (`codenomad-rune`) सुरु गर्दै हुनुहुन्छ? `--new-window`, डेस्कटप प्रोफाइल र executable उदाहरणहरूका लागि [डेस्कटप सुरुवाती आर्गुमेन्टहरू](desktop.md#desktop-cli) हेर्नुहोस्। तलको तालिका स्वतन्त्र `codenomad-rs` सर्भर बाइनरीका लागि हो।

flag ले environment counterpart override गर्छन्। मान लिने flag ले `--flag <value>` वा `--flag=<value>` स्वीकार्छन्; switch ले मान लिँदैनन्। HTTPS/HTTP मानले case-insensitive `1`, `true`, `yes`, `y` र `on` लाई enabled मान्छन्; स्पष्टताका लागि `true`/`false` प्रयोग गर्नुहोस्।

**कडा boolean environment variable** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` र `CODENOMAD_SKIP_AUTH`) ले `1`, `true`, `yes` वा `on` हुँदा switch सक्षम गर्छन्; ठूला/साना अक्षर र सुरु तथा अन्त्यका whitespace बेवास्ता गरिन्छन्। `0`, `false`, `no`, `off`, खाली वा whitespace मात्र भएका मान र unset variable ले switch बन्द नै राख्छन्। अन्य कुनै मानले सम्बन्धित CLI flag भए पनि server सुरु हुन दिँदैन। CLI flag ले मान्य बन्द मानलाई उछिनेर switch सक्षम गर्छ; अन्यथा तलका `false` default लागू हुन्छन्।

| Flag वा आदेश | Environment | Default र असर |
| --- | --- | --- |
| `-h, --help` | — | मद्दत छापेर बाहिरिने। |
| `-v, --version` | — | सर्भर संस्करण छापेर बाहिरिने। |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost` IPv4 loopback मा normalize हुन्छ। IP ठेगाना हुनैपर्छ; IPv6 zone identifier अस्वीकार हुन्छन्। HTTP सधैँ `127.0.0.1` मा मात्र bind हुन्छ। |
| `--https <enabled>` | `CLI_HTTPS` | `true`; HTTPS listener। |
| `--http <enabled>` | `CLI_HTTP` | `false`; loopback HTTP listener (`127.0.0.1` मात्र)। कम्तीमा एउटा listener enabled हुनुपर्छ। |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` preferred; `0` automatic। |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899` preferred; `0` automatic। |
| `--tls-key <path>` | `CLI_TLS_KEY` | unset; PEM private key, `--tls-cert` चाहिन्छ। |
| `--tls-cert <path>` | `CLI_TLS_CERT` | unset; PEM certificate, `--tls-key` चाहिन्छ। |
| `--tls-ca <path>` | `CLI_TLS_CA` | unset; supplied certificate को ऐच्छिक PEM CA chain। |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | unset; generated certificate का थप comma-separated DNS नाम/IP। |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | process working directory; workspace खोल्न root का रूपमा प्रयोग हुने स्थानीय पूर्ण डाइरेक्टरी। |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; full-filesystem browsing अनुमति। agent sandbox सेटिङ होइन। |
| `--config <path>` | `CLI_CONFIG` | resolved active default: `~/.config/codenomad/config.yaml`। स्पष्ट स्थानका लागि directory वा YAML file स्वीकार्छ। |
| `--log-level <level>` | `CLI_LOG_LEVEL` | CLI अनुकूलताका लागि स्वीकार गरिन्छ (`trace`, `debug`, `info`, `warn`, `error`)। |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | CLI अनुकूलताका लागि स्वीकार गरिन्छ। |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; runtime auth username। runtime password override नभए stored auth file ले आफ्नै username राख्छ। |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | unset; runtime-only password, managed auth file भन्दा अघि पर्छ। |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; अक्षर, अङ्क, `_` र `-` बाहेक character `_` बन्छन्। |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; one-use, 60-second local bootstrap token छाप्छ। |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; पासवर्डबिना Remote Control सुरु गर्छ। standard output टर्मिनलमा जोडिएको भए एकपटक मात्र प्रयोग गर्न मिल्ने pairing link र QR कोड छाप्छ। |
| `pair [--config <path>]` | `CLI_CONFIG` | Remote Control को नयाँ pairing link र QR कोड छाप्छ। सर्भर चलिरहेको होस्टको टर्मिनलमा `serve` कै प्रयोगकर्ता खाताबाट उही configuration सहित यो आदेश चलाउनुहोस्। |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | टर्मिनलमा एक पटक प्रयोग हुने निमन्त्रणा लिंक र QR कोड छाप्छ। पूर्वनिर्धारित अवधि ७ दिन, दायरा १–३० दिन हो। |
| `pair --invites` | `CLI_CONFIG` | निमन्त्रणाको नाम, सिर्जना र म्याद सकिने मिति, प्रयोगको स्थिति र अन्तिम प्रयोग देखाउँछ। |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | निमन्त्रणा रद्द गर्छ। त्यसबाट pair भएको उपकरणको पहुँच पनि हटाउन `--with-devices` थप्नुहोस्। |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; लुपब्याक साइन इन छोड्छ। प्रत्यक्ष HTTPS र रिमोट कन्ट्रोलका लागि उपकरणको जोडा आवश्यक नै हुन्छ। [सुरक्षा](security.md) हेर्नुहोस्। |
| `--ui-dir <path>` | `CLI_UI_DIR` | बाइनरी छेउको `public/` (वा macOS `.app` बन्डलमा `Contents/Resources/public`); स्पष्ट ओभरराइडले त्यो WebAssembly UI बन्डल serve गर्छ। |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | unset; स्थानीय HTTP listener हुँदै UI proxy। development मा `--https=false --http=true`; HTTPS listener ले dev UI proxy गर्दैन। |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | CLI अनुकूलताका लागि स्वीकार गरिन्छ; `codenomad-rs` ले आफ्नो बन्डल गरिएको वा `--ui-dir` UI सिधै serve गर्छ। |

`--launch` (`CLI_LAUNCH`) लाई `codenomad-rs` ले समर्थन गर्दैन र पास गरेमा त्रुटिसहित बाहिरिन्छ। हस्ताक्षरित `latest-rune.json` बाट स्ट्यान्डअलोन `codenomad-rs` स्थापना यथास्थान अपडेट गर्न `--upgrade [stable|preview|alpha]` (वा `codenomad-rs upgrade [stable|preview|alpha] [--check]`) प्रयोग गर्नुहोस्।

### थप deployment environment {#deployment-environment}

| Variable | Default र दायरा |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; release offer का लागि query गरिने repository। |
| `CODENOMAD_REMOTE_CONTROL_API` | unset: hosted OpenTunnel API। self-hosted relay deployment का लागि `http`/`https` origin सेट गर्नुहोस्। |
| `CODENOMAD_REMOTE_CONTROL` | सेट नगरिएको: प्रयोगकर्ताले रिमोट कन्ट्रोल सुरु गर्न सक्छन्। `disabled`: प्रशासकद्वारा बन्द ([नीति](remote-control.md#administrator-policy)); सेट नगरिएको वा खाली: कुनै नीति छैन, अरू कुनै मान (खाली ठाउँसमेत) ले सुरु हुन दिँदैन। |
| `CODENOMAD_LOCKED_HOST` | सेट नगरिएको वा खाली: `--host` लागू हुन्छ; खाली ठाउँ मात्र भए सुरु हुँदैन। IP ठेगाना: `--host`, `CLI_HOST` वा सुन्ने स्विच जे भए पनि सर्भर त्यहीँ सुन्छ ([नीति](remote-access.md#administrator-policy))। |
| `CODENOMAD_ALLOWED_ORIGINS` | अल्पविरामले छुट्याइएका ठ्याक्कै मिल्ने HTTP(S) ओरिजिनहरू; अमान्य प्रविष्टि भए सर्भर सुरु हुँदैन। जोडीका लागि योग्य HTTPS प्रविष्टिले मात्र नयाँ ठेगाना थप्छन्। [अनुमति प्राप्त ओरिजिनहरू](remote-access.md#upgrading) हेर्नुहोस्। |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | प्रत्यक्ष सत्र म्याद सकिने सेकेन्डमा धनात्मक पूर्ण अङ्क (पूर्वनिर्धारित: `86400` निष्क्रिय, `604800` पूर्ण)। |
| `NODE_EXTRA_CA_CERTS` | SideCar अपस्ट्रिम HTTPS प्रमाणीकरणका लागि लोड गरिने र हराइरहेको OpenCode डेमन सुरु गर्दा पठाइने ऐच्छिक अतिरिक्त PEM CA फाइल। चलिरहेको डेमन बदल्दैन। |

## configuration र storage स्वामित्व {#storage}

तलका default path backend user को home मा छन्। स्पष्ट `--config` directory ले configuration base बदल्छ; YAML filename ले त्यो file र छेउको state/storage चयन गर्छ। deployment का लागि एउटा अभिप्रेत configuration identity प्रयोग गरी पूरा directory OS permission बाट जोगाउनुहोस्।

| स्वामी/data | Default स्थान वा नियम |
| --- | --- |
| स्थिर CodeNomad preference | `~/.config/codenomad/config.yaml` |
| परिवर्तनशील CodeNomad state | `~/.config/codenomad/state.yaml` |
| CodeNomad instance metadata | `~/.config/codenomad/instances/` |
| password hash | सक्रिय YAML configuration छेउ `auth.json`; app-managed। |
| generated TLS certificate र private key | configuration base मुनि `tls/`। |
| Remote Control route, enabled चयन र device hash | configuration base मुनि `remote-control-devices.json`। |
| temporary workspace registry र folder | त्यही base मुनि `temporary-workspaces.json` र `temporary-workspaces/`। |
| स्थापित panel extension र permission receipt | त्यही base मुनि `panel-extensions/` र `permission-receipts/`। |
| OpenCode कुराकानी, message, service registration र provider connection | execution host को OpenCode global storage, CodeNomad instance directory होइन। |
| desktop restore state | `<localData>/CodeNomad/rune/` (Windows मा `%LOCALAPPDATA%\CodeNomad\rune`, macOS मा `~/Library/Application Support/CodeNomad/rune`, Linux मा `~/.local/share/CodeNomad/rune`); profile/window दायराका लागि [डेस्कटप](desktop.md) हेर्नुहोस्। |

startup environment ले नयाँ सुरु daemon मात्र प्रभावित गर्छ। छुट्टै, configured complete session environment प्रत्येक prompt, custom command वा session shell अनुरोधअघि लागू हुन्छ, preference हेर्दा/सम्पादन गर्दा होइन। [OpenCode सेटअप](opencode.md) हेर्नुहोस्।

## event र reconnect {#events}

reconnect जवाफ हराएको send, delete, answer वा अन्य mutation दोहोर्‍याउने अनुमति होइन। पहिले परिणाम अवस्था जाँच्नुहोस्। recovery अपूर्ण हुँदा ज्ञात pending request र draft राखिन्छन्; [अनुमति](permissions.md) र [समस्या समाधान](troubleshooting.md) हेर्नुहोस्।

## मर्मत र अपडेट {#maintenance}

अलग CodeNomad सेटिङ चाहिए जानाजानी छुट्टै `--config` पथ प्रयोग गर्नुहोस्; अर्को बाइनरी चलाउँदा साझा OpenCode भण्डारण अलग हुँदैन। **सेटिङहरू → जानकारी → अपडेटहरू → अपडेट फिड** ले प्रस्तावित रिलिज नियन्त्रण गर्छ, ब्याकएन्डको डेटा पहिचान वा स्थापित बाइनरी होइन।

स्वतन्त्र `codenomad-rs` डिप्लोयमेन्ट अपडेट गर्न, चलिरहेको प्रक्रिया रोक्नुहोस्, `codenomad-rs` बाइनरी र यसको `public/` WebAssembly UI बन्डल प्रतिस्थापन गर्नुहोस् (वा स्रोतबाट फेरि build गर्नुहोस्), र आफ्नो अभिप्रेत कन्फिगरेसन र फ्ल्यागसहित पुनः सुरु गर्नुहोस्। `codenomad-rs` अपडेट गर्दा साझा OpenCode सेवा पुनः सुरु वा अपडेट हुँदैन।

डेस्कटप र Android मर्मतका लागि [अपडेट](updates.md), स्रोत-build आदेशका लागि [स्रोतबाट build गर्नुहोस्](support.md#build-from-source), र प्रदायक योजना प्रयोगका लागि [प्रदायक](providers.md) हेर्नुहोस्।
