# स्वतन्त्र सर्भर

घरको सर्भरजस्ता डेस्कटप एप नभएको मेसिनमा CodeNomad चलाउनुहोस् र ब्राउजर, फोन वा डेस्कटप एपबाट प्रयोग गर्नुहोस्। तपाईंका परियोजना र एजेन्ट त्यही मेसिनमा रहन्छन्।

## चलाउने वा स्थापना गर्ने {#run}

1. [सर्भर स्थापना गर्नुहोस्](download.md#standalone-server) र [त्यसलाई के चाहिन्छ](#prerequisites) जाँच्नुहोस्।
2. आफ्ना परियोजना भएको फोल्डरमा गएर सुरु गर्नुहोस्:

```sh
codenomad-rs serve --remote-control
```

3. यसले देखाएको जोडी लिंक आफ्नो फोन वा कम्प्युटरमा खोल्नुहोस्।

यसले [रिमोट कन्ट्रोल](remote-control.md#headless-server) प्रयोग गर्छ: पासवर्ड चाहिँदैन, पोर्ट खोल्नु पर्दैन। सबै विकल्प हेर्न `codenomad-rs --help` चलाउनुहोस्। `codenomad-rs` तपाईंको `PATH` मा छैन भने पूरा पथबाट सुरु गर्नुहोस्।

### उही मेसिनमा ब्राउजर प्रयोग गर्ने {#local-browser}

```sh
codenomad-rs serve --generate-token
```

त्यसपछि देखाइएको टोकनबाट [पासवर्ड सेट गर्नुहोस्](security.md#bootstrap)। अर्को पटकदेखि `--generate-token` नराख्नुहोस्, वा हरेक पटक `CODENOMAD_SERVER_PASSWORD` सेट गर्नुहोस्।

### आफ्नै नेटवर्क प्रयोग गर्ने {#local-network}

`--remote-control` बिना सर्भरलाई पासवर्ड चाहिन्छ: [एउटा सुरक्षित गर्नुहोस्](security.md#bootstrap) वा `CODENOMAD_SERVER_PASSWORD` सेट गर्नुहोस्। त्यसपछि आफ्नो सर्भरको IP ठेगानासहित:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

अनि [उपकरणको जोडी बनाउनुहोस्](remote-access.md#headless-local-network)।

### चलाइराख्ने {#keep-running}

ब्राउजर बन्द गर्दा सर्भर चलिरहन्छ। त्यसको टर्मिनल बन्द गर्दा वा Ctrl+C थिच्दा सर्भर र रिमोट कन्ट्रोल दुवै रोकिन्छन्। कोही नबसी चलाइराख्न प्रणालीको सेवा व्यवस्थापक प्रयोग गर्नुहोस्, र पासवर्ड लग तथा सार्वजनिक सेवा फाइलमा नराख्नुहोस्।

CodeNomad रोकिँदा पनि कुराकानी OpenCode मा जारी रहन्छन्, तर CodeNomad का आफ्नै सुविधा त्यो फर्कन पर्खन्छन्। तालिकाबद्ध कामका लागि [मिसन](missions.md) हेर्नुहोस्।

## होस्ट तयार पार्ने {#prerequisites}

- OpenCode 2.6.7 वा पछिको। [OpenCode सेटअप](opencode.md) हेर्नुहोस्।
- सर्भरको `PATH` मा Git। Windows मा WSL भित्रको Git पर्याप्त हुँदैन।
- कार्यक्रमको छेउमा `public/` फोल्डर। डाउनलोड गरिएको अभिलेखमा यो हुन्छ; [स्रोतबाट निर्माण](support.md#build-from-source) गर्नुभए यसलाई त्यहीँ राख्नुहोस्।

Node.js चाहिँदैन। Git बिना, तपाईंले खोलेको फोल्डरमा मात्र कुराकानी प्रयोग गर्न सकिन्छ, र Git तथा वर्कट्रीका कार्य असफल हुन्छन्। `PATH` बदलेपछि सर्भर पुनः सुरु गर्नुहोस्।

`--workspace-root` ले तपाईं कुन फोल्डर खोल्न सक्नुहुन्छ त्यो सीमित गर्छ, [एजेन्टले के गर्न सक्छ](security.md#host-boundary) त्यो होइन।

## ठेगाना र पोर्ट {#addresses}

सुरु हुँदा सर्भरले Local Connection URL र, भए, Remote Connection URL देखाउँछ। तिनलाई देखाइएजस्तै प्रयोग गर्नुहोस्: `127.0.0.1` वा `localhost` भएको ठेगाना सर्भरमा मात्र चल्छ।

HTTPS ले पोर्ट 9898 र HTTP ले, सक्षम गरिएमा, पोर्ट 9899 प्रयोग गर्छ। त्यो पोर्ट व्यस्त भए खाली पोर्ट प्रयोग हुन्छ। तपाईंले आफैँ सेट गरेको पोर्ट खाली हुनुपर्छ; `0` ले खाली पोर्ट रोज्छ।

सर्भर अरू उपकरणका लागि खोल्न [प्रत्यक्ष रिमोट पहुँच](remote-access.md) हेर्नुहोस्।

## मर्मत र अद्यावधिक {#maintenance}

अभिलेखबाट स्थापना गरिएको सर्भरमा:

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` ले हेर्ने मात्र गर्छ, र सर्भर चलिरहँदा पनि चल्छ। अद्यावधिक गर्नुअघि सर्भर रोकेर पछि फेरि सुरु गर्नुहोस्। अद्यावधिकले डाउनलोडको हस्ताक्षर जाँच्छ र कार्यक्रम तथा त्यसको `public/` फोल्डर बदल्छ।

फाइल आफैँ बदल्न [अद्यावधिक](updates.md) हेर्नुहोस्। OpenCode आफ्नै हालको संस्करणमा चलिरहन्छ।

### विवरण र सीमा {#upgrade-details}

- च्यानल रोज्न `stable`, `preview` वा `alpha` थप्नुहोस्। नथपे पहिले `CODENOMAD_UPDATE_FEED`, अनि तपाईंको स्थापित संस्करणको च्यानल लागू हुन्छ। `--upgrade` ले पनि `upgrade` कै काम गर्छ।
- स्रोतबाट निर्माण गरिएको सर्भर वा हस्ताक्षर नभएको पूर्वावलोकनले आफूलाई अद्यावधिक गर्न सक्दैन। डेस्कटप एपको सर्भर एपसँगै अद्यावधिक हुन्छ।
- [हस्ताक्षर गरिएको सेवा स्थापना](../../../packages/server-rs/install/README.md) ले रिलिजहरू सँगसँगै राख्छ: त्यसको प्रक्रिया पछ्याउनुहोस्, र सक्रिय वा रोलब्याक रिलिज त्यहीँ कहिल्यै अद्यावधिक वा प्रतिस्थापन नगर्नुहोस्।
- दुई सर्भर अलग राख्न हरेकको `--config` लाई आफ्नै फोल्डर दिनुहोस्। उही फोल्डरका फाइलले अवस्था, पासवर्ड र जोडिएका उपकरण साझा गर्छन्। OpenCode को डेटा जुनसुकै अवस्थामा साझा हुन्छ।

## सार्वजनिक CLI सन्दर्भ {#cli-reference}

डेस्कटप एपका लागि [डेस्कटप एप चलाउँदाका आर्गुमेन्ट](desktop.md#desktop-cli) हेर्नुहोस्।

फ्ल्याग र त्यसको वातावरण चर दुवै भए फ्ल्याग लागू हुन्छ। मान `--flag <value>` वा `--flag=<value>` रूपमा लेख्नुहोस्; स्विचले मान लिँदैनन्।

| फ्ल्याग वा आदेश | वातावरण चर | पूर्वनिर्धारित र असर |
| --- | --- | --- |
| `-h, --help` | | मद्दत देखाउँछ। |
| `-v, --version` | | संस्करण देखाउँछ। |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`। IP ठेगाना वा `localhost`। HTTP `127.0.0.1` मै रहन्छ। |
| `--https <enabled>` | `CLI_HTTPS` | `true`। HTTPS वा HTTP सक्षम हुनुपर्छ। |
| `--http <enabled>` | `CLI_HTTP` | `false`, वा `--http-port` सँग `true`। |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`; `0` ले खाली पोर्ट रोज्छ। |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`; `--http=false` नभए HTTP सक्षम गर्छ; `0` ले खाली पोर्ट रोज्छ। |
| `--tls-key <path>` | `CLI_TLS_KEY` | तपाईंको PEM निजी कुञ्जी; `--tls-cert` चाहिन्छ। |
| `--tls-cert <path>` | `CLI_TLS_CERT` | तपाईंको PEM प्रमाणपत्र; `--tls-key` चाहिन्छ। |
| `--tls-ca <path>` | `CLI_TLS_CA` | ऐच्छिक PEM चेन। |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | बनाइएको प्रमाणपत्रका लागि थप नाम वा IP, अल्पविरामले छुट्याइएका। |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | हालको फोल्डर। परियोजना खोल्ने मूल फोल्डर। |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`। पूरै डिस्क हेर्न दिन्छ। |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`। फोल्डर वा YAML फाइल। |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (पूर्वनिर्धारित), `warn` वा `error`। |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | कन्फिगरेसन फोल्डरको `logs/server.log`; `stdout` ले फाइल लेख्दैन। |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`। सुरक्षित पासवर्डले आफ्नै प्रयोगकर्ता नाम राख्छ। |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | यही सञ्चालनका लागि मात्र पासवर्ड; सुरक्षित पासवर्डको सट्टा यही लागू हुन्छ। |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`। अक्षर, अङ्क, `_` र `-` बाहेकका क्यारेक्टर `_` बन्छन्। |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`। साइन-इन टोकन देखाउँछ, 60 सेकेन्डसम्म एक पटक मान्य। |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`। पासवर्ड नमागी रिमोट कन्ट्रोल सुरु गर्छ। |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`। पासवर्ड हटाउँछ: पहिले [जोखिम](security.md#transport) पढ्नुहोस्। |
| `--ui-dir <path>` | `CLI_UI_DIR` | कार्यक्रमको छेउको `public/` (macOS को `.app` मा `Contents/Resources/public`)। |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | विकासका लागि: इन्टरफेसलाई स्थानीय HTTP मार्फत प्रोक्सी गर्छ (`--https=false --http=true`)। |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | स्वीकार गरिन्छन्, कुनै असर छैन। |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | [अद्यावधिक](#maintenance) हेर्नुहोस्। |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | चलिरहेको सर्भरका लागि एक पटक मात्र चल्ने जोडी लिंक देखाउँछ: रिमोट कन्ट्रोलबाट, वा `--address` दिँदा अथवा टनेल बन्द हुँदा प्रत्यक्ष। |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | टनेल निमन्त्रणा देखाउँछ, 7 दिन मान्य (1 देखि 30)। |
| `pair --invites` | `CLI_CONFIG` | निमन्त्रणाको सूची देखाउँछ। |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | निमन्त्रणा रद्द गर्छ, र `--with-devices` सँग त्यसको उपकरण पनि। |

`--launch` (`CLI_LAUNCH`) समर्थित छैन र त्रुटिसहित रोकिन्छ।

`CLI_HTTPS` र `CLI_HTTP` `1`, `true`, `yes`, `y` वा `on` हुँदा सक्रिय हुन्छन्। `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` र `CODENOMAD_SKIP_AUTH` `1`, `true`, `yes` वा `on` हुँदा सक्रिय, र `0`, `false`, `no`, `off`, खाली वा सेट नगरिएको हुँदा निष्क्रिय हुन्छन्। अक्षरको आकार र वरिपरिका खाली ठाउँ बेवास्ता गरिन्छ। अरू कुनै मानले `CLI_HTTPS` वा `CLI_HTTP` लाई निष्क्रिय पार्छ; बाँकी छवटामा त्यसले सर्भर सुरु हुन दिँदैन।

### तैनातीका थप वातावरण चर {#deployment-environment}

| चर | असर |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | रिलिज जाँचिने भण्डार। पूर्वनिर्धारित: `NeuralNomadsAI/CodeNomad`। |
| `CODENOMAD_REMOTE_CONTROL_API` | आफैँ होस्ट गरिएको रिलेको `http` वा `https` ठेगाना (origin)। |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` ले [रिमोट कन्ट्रोल बन्द गर्छ](remote-control.md#administrator-policy)। सेट नगरिएको वा खाली: कुनै असर छैन। अन्य मानले सुरु हुन रोक्छ। |
| `CODENOMAD_LOCKED_HOST` | [सुन्ने ठेगाना स्थिर राख्छ](remote-access.md#administrator-policy)। खाली ठाउँ मात्र भए सुरु हुन रोक्छ। `127.0.0.1` बाहेकको ठेगानाले HTTP मात्रको सुरुवात रोक्छ। |
| `CODENOMAD_ALLOWED_ORIGINS` | [थप स्वीकार गरिने ठेगाना](remote-access.md#upgrading)। अमान्य प्रविष्टिले सुरु हुन रोक्छ। |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | साइन-इनको म्याद, सेकेन्डमा। पूर्वनिर्धारित: प्रयोग नहुँदा `86400`, जम्मा `604800`। |
| `NODE_EXTRA_CA_CERTS` | SideCar को HTTPS का लागि थप PEM प्रमाणपत्र प्राधिकरण, जुन CodeNomad ले सुरु गर्ने OpenCode सेवालाई पनि दिइन्छ। |

## कन्फिगरेसन र भण्डारण {#storage}

पूरै कन्फिगरेसन फोल्डरलाई प्रणालीका अनुमतिले जोगाउनुहोस्। यी पथ सर्भर चलाउने प्रयोगकर्ताको होम फोल्डरमा हुन्छन्; `--config` ले तिनलाई सार्छ।

| डेटा | कहाँ |
| --- | --- |
| रुचिहरू | `~/.config/codenomad/config.yaml` |
| अवस्था | `~/.config/codenomad/state.yaml` |
| चलिरहेका इन्स्ट्यान्स | `~/.config/codenomad/instances/` |
| पासवर्ड (ह्यासका रूपमा) | कन्फिगरेसन फाइलको छेउको `auth.json` |
| प्रमाणपत्र र निजी कुञ्जी | `tls/` |
| रिमोट कन्ट्रोल र जोडिएका उपकरण | `remote-control-devices.json` |
| अस्थायी परियोजना | `temporary-workspaces.json` र `temporary-workspaces/` |
| प्यानल विस्तार र अनुमति अभिलेख | `panel-extensions.json` र `permission-receipts/` |
| कुराकानी र प्रदायक जडान | CodeNomad को फोल्डर होइन, OpenCode को आफ्नै भण्डारण |
| डेस्कटप एपको पुनर्स्थापना डेटा | Windows मा `%LOCALAPPDATA%\CodeNomad\rune`, macOS मा `~/Library/Application Support/CodeNomad/rune`, Linux मा `~/.local/share/CodeNomad/rune`। [डेस्कटप](desktop.md) हेर्नुहोस्। |

एजेन्टका आदेशका वातावरण चर [OpenCode सेटअप](opencode.md#session-environment) मा सेट गरिन्छन्।

## घटना र पुनः जडान {#events}

जडान टुटेपछि पठाउने, मेटाउने वा जवाफ दिने कार्य फेरि गर्नुअघि त्यो भइसक्यो कि जाँच्नुहोस्। मस्यौदा र बाँकी अनुरोध रहन्छन्। [अनुमति](permissions.md) र [समस्या समाधान](troubleshooting.md) हेर्नुहोस्।
