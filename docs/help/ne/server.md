# स्वतन्त्र सर्भर

परियोजना र उपकरण भएको ठाउँमा `codenomad-rs` चलाउनुहोस्, त्यसपछि WebAssembly ब्राउजर कार्यस्थान, Android वा iOS एप, वा डेस्कटप क्लाइन्टबाट जोडिनुहोस्।

ब्राउजर र मोबाइल पहुँचले कार्यान्वयनलाई होस्टबाहिर सार्दैन।

## host तयार गर्नुहोस् {#prerequisites}

1. पूरा सर्भर आर्काइभ खोल्नुहोस्, वा [स्रोतबाट सर्भर बनाउनुहोस्](support.md#build-from-source) र `public/` (WebAssembly इन्टरफेस) तथा `plugins/` (सँगै आउने OpenCode प्लगइनहरू) लाई `codenomad-rs` सँगै राख्नुहोस्। `codenomad-rs` चलाउन होस्टमा Node.js रनटाइम आवश्यक पर्दैन।
2. Git लाई **backend प्रक्रियाको PATH** मा राख्नुहोस्। WSL भित्रको Git मात्र Windows backend का लागि पुग्दैन।
3. OpenCode स्थापना वा चयन गर्नुहोस्: आवश्यक न्यूनतम **2.4.2** (**2.6.7** सिफारिस)। [OpenCode सेटअप](opencode.md) हेर्नुहोस्।
4. server सुरु गर्ने फोल्डर रोज्नुहोस्, वा `--workspace-root` स्पष्ट दिनुहोस्।

Git बिना स्पष्ट खोलिएको physical folder मा मात्र कुराकानी उपलब्ध हुन्छन्; Git र worktree कार्य असफल हुन्छन्। Git स्थापना र PATH परिवर्तनपछि backend restart गर्नुहोस्। workspace root ले opening/browsing सीमित गर्छ, agent execution होइन: [सुरक्षा](security.md) हेर्नुहोस्।

## चलाउनुहोस् वा स्थापना {#run}

pair गरिएका उपकरणसँग headless सर्भर चलाउन [Remote Control](remote-control.md#headless-server) वा [स्थानीय नेटवर्कमा headless सर्भर](remote-access.md#headless-local-network) हेर्नुहोस्।

आफ्नो कार्यस्थान डाइरेक्टरीबाट आर्काइभ खोल्दा प्राप्त बाइनरीलाई पूरा पथ र एकपटक मात्र प्रयोग हुने स्थानीय bootstrap टोकनसहित सुरु गर्नुहोस्। तलको उदाहरण पथ बदल्नुहोस्; Windows PowerShell मा `& "C:\path\to\codenomad-rs.exe"` प्रयोग गर्नुहोस्:

```sh
"/path/to/codenomad-rs" serve --generate-token
```

पूर्वनिर्धारित रूपमा, `codenomad-rs` ले बाइनरी छेउको `public/` (वा macOS `.app` बन्डलभित्र `Contents/Resources/public`) बाट WebAssembly UI बन्डल serve गर्छ। अर्को UI बन्डल डाइरेक्टरी देखाउन `--ui-dir <path>` पास गर्नुहोस्।

1. होस्टको ब्राउजरमा `<Local Connection URL>/auth/token#<token>` खोल्नुहोस्। छापिएको **Local Connection URL** प्रयोग गर्नुहोस् र `<token>` को सट्टा `CODENOMAD_BOOTSTRAP_TOKEN:` पछि छापिएको मान राख्नुहोस्। त्यसपछि [स्थायी सर्भर पासवर्ड बचत गर्नुहोस्](security.md)।
2. पछिका start मा `--generate-token` नदिनुहोस्; वा हरेक start मा `CODENOMAD_SERVER_PASSWORD` दिनुहोस्।
3. बाइनरीका विकल्प हेर्न त्यही पथसँग `--help` प्रयोग गर्नुहोस्।

`codenomad-rs` foreground मा चल्छ। टर्मिनल बन्द वा Ctrl+C गर्दा त्यो ब्याकएन्ड र यसको Remote Control जडान रोकिन्छ। unattended उपलब्धतामा स्पष्ट configuration, working directory, environment र restart policy सहित OS process/service manager अन्तर्गत उही आदेश चलाउनुहोस्। service log वा सार्वजनिक unit file मा secret नराख्नुहोस्।

ब्राउजर बन्द गर्दा छुट्टै चलिरहेको ब्याकएन्ड चलिरहन्छ। परियोजना ट्याब बन्द गर्दा त्यो तुरुन्तै अलग हुन्छ र CodeNomad ले सर्भरमा रहेको त्यसको कार्यस्थान रेकर्ड पृष्ठभूमिमा मेटाउन प्रयास गर्छ। **अघिल्लो अवस्था पुनर्स्थापना गर्नुहोस्** ले क्लाइन्टमा बचत गरिएको अवस्थाबाट ट्याबहरू फेरि खोल्छ। ब्राउजरको पृष्ठ छोड्दा CodeNomad ले त्यो अवस्था बचत गर्न र पुराना कार्यस्थान रेकर्ड मेटाउन पृष्ठभूमिमा अनुरोध पठाउन सक्छ। CodeNomad ब्याकएन्ड बन्द भए पनि OpenCode सत्र चलिरहन्छन्। CodeNomad नफर्केसम्म ब्याकएन्डमा निर्भर सुविधा उपलब्ध हुँदैनन्; नेटिभ तालिकाको छुट्टै जीवनचक्रका लागि [मिसन](missions.md) हेर्नुहोस्।

## ठेगाना र port {#addresses}

सुरु हुँदा **Local Connection URL** र **Remote Connection URL** छापिन्छन्। HTTP मात्र चलाउँदा **Remote Connection URL** loopback listener को `localhost` उपनाम हो। छापिएको scheme र port प्रयोग गर्नुहोस्। Loopback ठेगाना होस्टबाट मात्र खुल्छ; LAN ठेगानाका लागि routing र firewall पहुँच चाहिन्छ।

HTTPS ले port **9898** लाई प्राथमिकता दिन्छ। निजी HTTP listener ले पूर्वनिर्धारित रूपमा अपरेटिङ सिस्टमले तोकेको port प्रयोग गर्छ; HTTP स्पष्ट रूपमा सक्रिय गर्दा मात्र **9899** लाई प्राथमिकता दिन्छ। अर्को port नतोकिएको र प्राथमिक port व्यस्त भएको अवस्थामा अपरेटिङ सिस्टमले अर्को port तोक्छ। स्पष्ट रूपमा तोकिएको शून्यबाहेकको port बदलिँदैन; `0` ले अपरेटिङ सिस्टमलाई port तोक्न दिन्छ। Port का मान 0 देखि 65535 सम्मका पूर्णाङ्क हुन्।

लिस्नर, प्रमाणपत्र र अर्को उपकरणसँग जोडा बनाउन [प्रत्यक्ष रिमोट पहुँच](remote-access.md) हेर्नुहोस्। आगमन पोर्ट नखोली पहुँचका लागि [रिमोट कन्ट्रोल](remote-control.md) प्रयोग गर्नुहोस्।

## सार्वजनिक CLI सन्दर्भ {#cli-reference}

डेस्कटप एप (`CodeNomad`) सुरु गर्दै हुनुहुन्छ? `--new-window`, डेस्कटप प्रोफाइल र executable उदाहरणहरूका लागि [डेस्कटप सुरुवाती आर्गुमेन्टहरू](desktop.md#desktop-cli) हेर्नुहोस्। तलको तालिका स्वतन्त्र `codenomad-rs` सर्भर बाइनरीका लागि हो।

flag ले environment counterpart override गर्छन्। मान लिने flag ले `--flag <value>` वा `--flag=<value>` स्वीकार्छन्; switch ले मान लिँदैनन्। HTTPS/HTTP मानले case-insensitive `1`, `true`, `yes`, `y` र `on` लाई enabled मान्छन्; स्पष्टताका लागि `true`/`false` प्रयोग गर्नुहोस्।

**कडा boolean environment variable** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` र `CODENOMAD_SKIP_AUTH`) ले `1`, `true`, `yes` वा `on` हुँदा switch सक्षम गर्छन्; ठूला/साना अक्षर र सुरु तथा अन्त्यका whitespace बेवास्ता गरिन्छन्। `0`, `false`, `no`, `off`, खाली वा whitespace मात्र भएका मान र unset variable ले switch बन्द नै राख्छन्। अन्य कुनै मानले सम्बन्धित CLI flag भए पनि server सुरु हुन दिँदैन। CLI flag ले मान्य बन्द मानलाई उछिनेर switch सक्षम गर्छ; अन्यथा तलका `false` default लागू हुन्छन्।

| Flag वा आदेश | Environment | Default र असर |
| --- | --- | --- |
| `-h, --help` | — | मद्दत छापेर बाहिरिने। |
| `-v, --version` | — | सर्भर संस्करण छापेर बाहिरिने। |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost` IPv4 loopback मा normalize हुन्छ। IP ठेगाना हुनैपर्छ; IPv6 zone identifier अस्वीकार हुन्छन्। HTTP सधैँ `127.0.0.1` मा मात्र bind हुन्छ। |
| `--https <enabled>` | `CLI_HTTPS` | `true`; HTTPS listener। HTTPS वा HTTP मध्ये कम्तीमा एउटा सक्रिय हुनुपर्छ। |
| `--http <enabled>` | `CLI_HTTP` | `false`, वा `--http-port` सँग `true`; loopback HTTP port छान्न `true` प्रयोग गर्नुहोस्। अन्यथा अपरेटिङ सिस्टमले निजी listener का लागि port तोक्छ। |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` preferred; `0` automatic। |
| `--http-port <number>` | `CLI_HTTP_PORT` | loopback HTTP पोर्ट तोक्छ र `--http=false` नभएसम्म HTTP सक्रिय गर्छ; `9899` प्राथमिक हो र `0` ले स्वतः तोक्छ। अमान्य मान भए `--http=false` हुँदा पनि सर्भर सुरु हुँदैन। |
| `--tls-key <path>` | `CLI_TLS_KEY` | unset; PEM private key, `--tls-cert` चाहिन्छ। |
| `--tls-cert <path>` | `CLI_TLS_CERT` | unset; PEM certificate, `--tls-key` चाहिन्छ। |
| `--tls-ca <path>` | `CLI_TLS_CA` | unset; supplied certificate को ऐच्छिक PEM CA chain। |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | unset; generated certificate का थप comma-separated DNS नाम/IP। |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | process working directory; workspace खोल्न root का रूपमा प्रयोग हुने स्थानीय पूर्ण डाइरेक्टरी। |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; full-filesystem browsing अनुमति। agent sandbox सेटिङ होइन। |
| `--config <path>` | `CLI_CONFIG` | resolved active default: `~/.config/codenomad/config.yaml`। स्पष्ट स्थानका लागि directory वा YAML file स्वीकार्छ। |
| `--log-level <level>` | `CLI_LOG_LEVEL` | सर्भर लगको न्यूनतम स्तर: `trace`, `debug`, `info` (पूर्वनिर्धारित), `warn`, `error`। |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | सर्भर लग फाइल; पूर्वनिर्धारित रूपमा कन्फिगरेसन डाइरेक्टरीमुनि `logs/server.log`। `stdout` ले फाइलमा लग लेख्न बन्द गर्छ। |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; runtime auth username। runtime password override नभए stored auth file ले आफ्नै username राख्छ। |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | unset; runtime-only password, managed auth file भन्दा अघि पर्छ। |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; अक्षर, अङ्क, `_` र `-` बाहेक character `_` बन्छन्। |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; one-use, 60-second local bootstrap token छाप्छ। |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; पासवर्डबिना Remote Control सुरु गर्छ। standard output टर्मिनलमा जोडिएको भए एकपटक मात्र प्रयोग गर्न मिल्ने pairing link र QR कोड छाप्छ। |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | सर्भर चलिरहेको होस्टको टर्मिनलमा सर्भर प्रयोगकर्ताकै रूपमा नयाँ एकपटक प्रयोग हुने pairing link र QR कोड छाप्छ। पूर्वनिर्धारित रूपमा चलिरहेको Remote Control टनेल प्रयोग गर्छ, वा टनेल नभए सिफारिस गरिएको प्रत्यक्ष HTTPS ठेगाना प्रयोग गर्छ; `--address` ले प्रत्यक्ष HTTPS ठेगाना छान्छ र टनेल चलिरहँदा पनि प्रत्यक्ष लिङ्क दिन्छ। `serve` कै configuration प्रयोग गर्नुहोस्। |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | टर्मिनलमा एक पटक प्रयोग हुने टनेल निमन्त्रणा लिंक र QR कोड छाप्छ। पूर्वनिर्धारित अवधि ७ दिन, दायरा १–३० दिन हो। |
| `pair --invites` | `CLI_CONFIG` | निमन्त्रणाको नाम, सिर्जना र म्याद सकिने मिति, प्रयोगको स्थिति र अन्तिम प्रयोग देखाउँछ। |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | निमन्त्रणा रद्द गर्छ। त्यसबाट pair भएको उपकरणको पहुँच पनि हटाउन `--with-devices` थप्नुहोस्। |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; loopback HTTP मा मात्र पासवर्ड प्रमाणीकरण छोड्छ। सिधा HTTPS र OpenTunnel मा अझै जोडी बनाइएको उपकरण चाहिन्छ। [सुरक्षा](security.md) हेर्नुहोस्। |
| `--ui-dir <path>` | `CLI_UI_DIR` | बाइनरी छेउको `public/` (वा macOS `.app` बन्डलमा `Contents/Resources/public`); स्पष्ट ओभरराइडले त्यो WebAssembly UI बन्डल serve गर्छ। |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | unset; स्थानीय HTTP listener हुँदै UI proxy। development मा `--https=false --http=true`; HTTPS listener ले dev UI proxy गर्दैन। |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | CLI अनुकूलताका लागि स्वीकार गरिन्छ; `codenomad-rs` ले आफ्नो बन्डल गरिएको वा `--ui-dir` UI सिधै serve गर्छ। |

`--launch` (`CLI_LAUNCH`) लाई `codenomad-rs` ले समर्थन गर्दैन र पास गरेमा त्रुटिसहित बाहिरिन्छ। पोर्टेबल सर्भर आर्काइभका लागि `--upgrade [stable|preview|alpha]` (वा `codenomad-rs upgrade [stable|preview|alpha] [--check]`) प्रयोग गर्नुहोस्। अपडेटले बाइनरी र त्यही डाइरेक्टरीका `public/` तथा `plugins/` बदल्छ। सर्भर चलिरहेको बेला `--check` चलाउन सकिन्छ। अपडेट लागू गर्नुअघि सर्भर रोक्नुहोस् र त्यसपछि फेरि सुरु गर्नुहोस्। दुवै मोडलाई बिल्ड गर्दा समावेश गरिएको अपडेटको सार्वजनिक कुञ्जी (`TAURI_UPDATER_PUBKEY`) चाहिन्छ; कुञ्जी नभएको स्रोत बिल्ड वा हस्ताक्षर नगरिएको Preview बिल्ड जाँच गर्नुअघि नै बन्द हुन्छ। स्थिर संस्करणका लागि म्यानिफेस्टको छुट्टै हस्ताक्षर `latest-rune.json.sig` अनिवार्य छ; पूर्वरिलिजमा हस्ताक्षर उपलब्ध भए जाँचिन्छ। सबै च्यानलमा स्थापना गर्नुअघि आर्काइभको हस्ताक्षर जाँचिन्छ।

### थप deployment environment {#deployment-environment}

| Variable | Default र दायरा |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; release offer का लागि query गरिने repository। |
| `CODENOMAD_REMOTE_CONTROL_API` | unset: hosted OpenTunnel API। self-hosted relay deployment का लागि `http`/`https` origin सेट गर्नुहोस्। |
| `CODENOMAD_REMOTE_CONTROL` | सेट नगरिएको वा खाली: प्रशासकको नीति छैन। `disabled` ले रिमोट कन्ट्रोल बन्द गर्छ ([नीति](remote-control.md#administrator-policy)); ठूला वा साना अक्षरको भेद र सुरु वा अन्त्यको खाली ठाउँलाई बेवास्ता गरिन्छ। खाली ठाउँ मात्र भएको मानसहित अरू मानले सर्भर सुरु हुन दिँदैनन्। |
| `CODENOMAD_LOCKED_HOST` | सेट नगरिएको वा खाली भए ठेगाना तोकिँदैन; खाली ठाउँ मात्र भए सर्भर सुरु हुँदैन। तोकिएको ठेगानाले `--host`, `CLI_HOST` र सुन्ने स्विचलाई उछिन्छ ([नीति](remote-access.md#administrator-policy))। HTTP `127.0.0.1` मै रहन्छ; `0.0.0.0` जस्तो loopback बाहिरको ठेगाना तोक्दा स्वतन्त्र सर्भर HTTP मात्रको मोडमा सुरु हुँदैन। |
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
| स्थापित HTML panel extension र permission receipt | त्यही base मुनि `panel-extensions.json` र `permission-receipts/`। |
| OpenCode कुराकानी, message, service registration र provider connection | execution host को OpenCode global storage, CodeNomad instance directory होइन। |
| desktop restore state | `<localData>/CodeNomad/rune/` (Windows मा `%LOCALAPPDATA%\CodeNomad\rune`, macOS मा `~/Library/Application Support/CodeNomad/rune`, Linux मा `~/.local/share/CodeNomad/rune`); profile/window दायराका लागि [डेस्कटप](desktop.md) हेर्नुहोस्। |

startup environment ले नयाँ सुरु daemon मात्र प्रभावित गर्छ। छुट्टै, configured complete session environment प्रत्येक prompt, custom command वा session shell अनुरोधअघि लागू हुन्छ, preference हेर्दा/सम्पादन गर्दा होइन। [OpenCode सेटअप](opencode.md) हेर्नुहोस्।

## event र reconnect {#events}

reconnect जवाफ हराएको send, delete, answer वा अन्य mutation दोहोर्‍याउने अनुमति होइन। पहिले परिणाम अवस्था जाँच्नुहोस्। recovery अपूर्ण हुँदा ज्ञात pending request र draft राखिन्छन्; [अनुमति](permissions.md) र [समस्या समाधान](troubleshooting.md) हेर्नुहोस्।

## मर्मत र अपडेट {#maintenance}

CodeNomad डेटा अलग राख्न `--config` का लागि छुट्टै डाइरेक्टरी प्रयोग गर्नुहोस्। एउटै डाइरेक्टरीमा फरक नामका YAML फाइलले `state.yaml`, `instances/`, `auth.json` र `remote-control-devices.json` साझा गर्छन्। OpenCode भण्डारण साझा नै रहन्छ। **सेटिङहरू → जानकारी → अपडेटहरू → अपडेट फिड** ले एपमा देखाइने अपडेटहरू निर्धारण गर्छ। स्ट्यान्डअलोन `upgrade` आदेशले पहिले फिड आर्गुमेन्ट, त्यसपछि मान्य `CODENOMAD_UPDATE_FEED` र अन्त्यमा स्थापित संस्करणको लेबल प्रयोग गर्छ।

पोर्टेबल सर्भर म्यानुअल रूपमा अपडेट गर्न चलिरहेको प्रक्रिया रोक्नुहोस्। `codenomad-rs` बाइनरी र यसका `public/` तथा `plugins/` डाइरेक्टरी एउटै रिलिजका फाइलले सँगै बदल्नुहोस्, वा एउटै स्रोत संशोधनबाट तीनवटै फेरि बनाउनुहोस्। चाहेको कन्फिगरेसन र फ्ल्यागसहित सर्भर फेरि सुरु गर्नुहोस्। साझा OpenCode सेवा हालकै संस्करणमा चलिरहन्छ। [हस्ताक्षरित प्रयोगकर्ता-सेवा स्थापना](../../../packages/server-rs/install/README.md) का लागि सेवा अपडेट प्रक्रिया प्रयोग गर्नुहोस्; त्यसले रिलिजहरू छुट्टाछुट्टै राख्छ। सक्रिय रिलिज र रोलब्याक लक्ष्य जस्ताको तस्तै राख्नुहोस्: ती डाइरेक्टरीमा यथास्थान अपडेट वा म्यानुअल प्रतिस्थापन नगर्नुहोस्।

डेस्कटप र Android मर्मतका लागि [अपडेट](updates.md), स्रोत-build आदेशका लागि [स्रोतबाट build गर्नुहोस्](support.md#build-from-source), र प्रदायक योजना प्रयोगका लागि [प्रदायक](providers.md) हेर्नुहोस्।
