# समस्या समाधान

## desktop launch समस्या {#desktop-launch}

### macOS quarantine {#macos-quarantine}

Apple को नोटराइजेसन नभएको जस्ता अवस्थामा macOS ले क्वारेन्टिनमा रहेको बिल्ड पहिलो पटक खोल्न रोक्न सक्छ। चलाउन दिनुअघि आधिकारिक रिलिजसँग आर्काइभ रुजु गर्नुहोस्।

1. download स्रोत र installed app path जाँच्नुहोस्।
2. यदि एप `/Applications/CodeNomad.app` मा स्थापित छ भने, यसको quarantine attribute हटाउनुहोस्:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

3. फेरि launch गर्नुहोस्। **Not Opened** सन्देशका लागि, रोकिएको launch पछि **System Settings → Privacy & Security** मा CodeNomad का लागि **Open Anyway** रोजेर administrator password ले पुष्टि गर्न पनि सकिन्छ।

यसले त्यही app को macOS quarantine attribute बदल्छ। corrupted download मर्मत वा अज्ञात binary विश्वसनीय बनाउँदैन।

### Linux graphics र FUSE {#linux-graphics}

FUSE उपलब्ध नभएकाले AppImage mount हुन नसके extraction-and-run मोड प्रयोग गर्नुहोस् (ARM64 होस्टमा `arm64` राख्नुहोस्); [Linux स्थापना](install.md#linux-install) हेर्नुहोस्:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Linux विन्डो नखुले वा खाली देखिए ग्राफिक्स ड्राइभर जाँच्नुहोस्। Debian वा Ubuntu मा उपयुक्त Vulkan लोडर र Mesa ड्राइभर (`libvulkan1`, `mesa-vulkan-drivers`) राख्नुहोस्। GPU सुरुवात जाँच्न CPU-प्राथमिक सेटिङबाट चलाउनुहोस्:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

मिल्ने अपारदर्शी विन्डो GPU मात्र चाहिने फ्रेम नआएसम्म CPU मा रहन्छन्। पारदर्शी विन्डोले अझै GPU चलाउन सक्छन्। स्थानीय `codenomad-rs` सुरु नभए त्रुटि पढ्न र आर्किटेक्चर तथा glibc संस्करण मिलेको जाँच्न टर्मिनलबाट AppImage चलाउनुहोस्।

## Git र workspace उपलब्धता {#git-and-workspaces}

1. agent shell मा मात्र होइन backend खाताको `PATH` मा Git जाँच्नुहोस्।
2. नभए त्यस host/account मा Git स्थापना गरी updated environment लिन CodeNomad backend restart गर्नुहोस्।
3. workspace reopen/refresh गरी repository status जाँच्नुहोस्।

Git बिना directory-only कुराकानी उपलब्ध रहन्छन्; worktree र Git नियन्त्रण हुँदैनन्। Windows मा WSL भित्र मात्र Git पर्याप्त होइन। repository नभएको ज्ञात folder ले **Git सुरु गर्नुहोस्** दिन सक्छ; Git executable नै नहुनु फरक अवस्था हो र पहिले ठीक गर्नुपर्छ। [आवश्यकता](install.md#requirements) र [फाइल](files.md) हेर्नुहोस्।

owned worktree वा conversation placement verify गर्न नसके मनपरी path वा native storage सम्पादन गर्नुको सट्टा physical folder स्पष्ट खोल्नुहोस्। force-removing ले uncommitted file नष्ट गर्न सक्छ; connection मर्मतका लागि प्रयोग नगर्नुहोस्।

## OpenCode runtime र WSL {#opencode-runtime}

वातावरण चर बदल्न **उन्नत → वातावरण चरहरू (Environment Variables)** प्रयोग गर्नुहोस्।

1. **सेटिङहरू → OpenCode** खोल्नुहोस्। **OpenCode संस्करण** मा स्थापित संस्करण र सेवाको अवस्था जाँच्नुहोस्, त्यसपछि **OpenCode बाइनरी** मा छानिएको कार्यान्वयन फाइल जाँच्नुहोस्।
2. आवश्यक runtime नभए समर्थित installation/update प्रयोग गर्नुहोस्। हालको minimum: **2.6.7**।
3. installed CLI running service भन्दा फरक भए shared service restart गर्ने कि स्पष्ट निर्णय गर्नुहोस्।

OpenCode स्थापना नभएको बेला project खोल्दा त्यो जनाइन्छ र **OpenCode सेटिङहरू खोल्नुहोस्** उपलब्ध हुन्छ। त्यहाँ **OpenCode स्थापना गरी सुरु गर्नुहोस्** छान्नुहोस्, त्यसपछि project आफैँ खुल्छ।

OpenCode minimum भन्दा पुरानो हुँदा project खोल्दा दुवै संस्करण देखाइन्छ र **OpenCode सेटिङहरू खोल्नुहोस्** उपलब्ध हुन्छ। अद्यावधिकपछि उही सन्देशमा **साझा सेवा पुनः सुरु गर्नुहोस्** उपलब्ध हुन्छ, त्यसपछि project आफैँ खुल्छ।

**समस्या समाधान** अन्तर्गत **OpenCode सेवा पुनः सुरु गर्नुहोस्** तुरुन्तै चल्छ। यसले जडान भएका सबै क्लाइन्टको सक्रिय काम रोक्छ र सत्रको इतिहास राख्छ। **OpenCode कन्फिगरेसन पुनः लोड गर्नुहोस्** पनि तुरुन्तै चल्छ; यसले प्रक्रिया चलिरहने राख्छ, लोड भएका स्थान फेरि बनाउँछ र बाँकी प्रश्न र अनुमति रद्द गर्छ। यी काम गर्नुअघि काम रोकिने समय मिलाउनुहोस्।

WSL executable मा अभिप्रेत वितरण र Windows localhost forwarding जाँच्नुहोस्। service lifecycle Linux भित्र चल्छ; CodeNomad ले Windows बाट loopback endpoint पुग्नुपर्छ। service registration/database सम्पादन वा अनुमानित Linux process ID लाई Windows बाट signal नगर्नुहोस्।

## login, TLS र direct connectivity {#login-and-tls}

| लक्षण | सुरक्षित जाँच र पुनःप्राप्ति |
| --- | --- |
| **CodeNomad मा फेरि साइन इन गर्नुहोस्** | लुपब्याक HTTP मा प्रमाण राख्नुहोस् र **साइन इन गर्नुहोस्** छान्नुहोस्। जोडीको जडानमा [फेरि जोडी बनाउनुहोस्](remote-control.md#re-pair)। ड्राफ्ट राख्न पृष्ठ खुलै राख्नुहोस्। |
| server पुगिँदैन | backend चलिरहेको र छापिएको address/actual port प्रयोग भएको जाँच्नुहोस्। |
| certificate name/trust त्रुटि | ब्राउजरमा IP वा होस्टनाम प्रमाणपत्रका SAN सँग मिल्छ कि जाँच्नुहोस् र जारी गर्ने CA विश्वास गर्नुहोस्। CodeNomad मा पिन गरिएको बनाइएको प्रमाणपत्र बदलिए नयाँ लिङ्कबाट फेरि जोडी बनाउनुहोस्। [बनाइएको स्थानीय CA](remote-access.md#generated-certificates) हेर्नुहोस्। |
| direct connection refused | प्रभावकारी HTTP/HTTPS binding, firewall र routing जाँच्नुहोस्। |

runtime password हरेक backend start मा दिनुपर्छ; settings बाट सुरक्षित password रहिरहन्छ। [सुरक्षा](security.md), [TLS/binding नियम](remote-access.md) र [server सन्दर्भ](server.md) हेर्नुहोस्।

## Remote Control pairing {#pairing}

1. होस्टमा पहिलेकै जडानका लागि नयाँ लिङ्क बनाउनुहोस् ([रिमोट कन्ट्रोल](remote-control.md#start-and-pair) वा [प्रत्यक्ष HTTPS](remote-control.md#direct-https))। म्याद सकिनुअघि चाहेको उपकरणमा QR स्क्यान गर्नुहोस् वा लिङ्क खोल्नुहोस्।
2. client मा **यो उपकरण फेरि जोड्नुहोस्** देखिए host बाट pair गरी client मा **जडान जाँच्नुहोस्** चयन गर्नुहोस्।

revoked वा inactivity-expired device credential लाई re-pair चाहिन्छ। डेस्कटप विन्डो बन्द गर्दा सर्भर र Remote Control चलिरहन्छन्; **फाइल → पूर्ण रूपमा बन्द गर्नुहोस्** ले दुवै रोक्छ, र enabled service अर्को app launch मा फर्किन्छ। host-only अनुपलब्ध सतह र revocation का लागि [Remote Control](remote-control.md) हेर्नुहोस्।

## provider, plugin र extension अवस्था {#providers-and-addons}

- थपेको plugin असफल भयो वा **पुष्टि भएको छैन** देखाउँछ — OpenCode host बाट package नाम, संस्करण र रजिस्ट्री पहुँच जाँच्नुहोस्। plugin tooltip को त्रुटि सन्दर्भ OpenCode लगमा खोज्नुहोस्। निष्क्रिय plugin का लागि पनि **पुष्टि भएको छैन** देखिन्छ।
- स्थापित extension हराएको — panel customization मा यसलाई सक्रिय गर्नुहोस्।
- **पूरा टाइमलाइन उपलब्ध छैन** — **पुन: प्रयास गर्नुहोस्** छान्नुहोस्।

[प्रदायक](providers.md), [एकीकरण](integrations.md) र [विस्तार](extensions.md) हेर्नुहोस्।

## इतिहास, pending request र सफाइ {#history-and-requests}

full-history search हाल loaded transcript row मा सीमित छैन। display filter ले नमेटी सामग्री लुकाउँछ; search, compaction, technical cleanup र deletion छुट्याउन [इतिहास](history.md) प्रयोग गर्नुहोस्।

cancelled वा partial cleanup मा अर्को deletion अघि progress/receipt पढ्नुहोस्। cancel ले dispatched batch undo गर्दैन। native database सम्पादन गरी history मर्मत नगर्नुहोस्।

- **इतिहास पढ्न सकिँदैन: CodeNomad OpenCode चलेकै प्रणालीमा चल्नुपर्छ।** OpenCode WSL वा अर्को कम्प्युटरमा चलिरहेको छ: CodeNomad त्यही प्रणालीमा चलाउनुहोस्।
- **इतिहास पढ्न सकिँदैन: यो OpenCode संस्करणका लागि CodeNomad अद्यावधिक गर्नुहोस्।** यो OpenCode ले तपाईंको CodeNomad ले पढ्न नसक्ने तरिकाले कुराकानी भण्डारण गर्छ: CodeNomad अद्यावधिक गर्नुहोस्।

दुवै अवस्थामा पछिल्ला सन्देशहरू मात्र देखिन्छन्।

## log र सुरक्षित निदान {#diagnostics}

1. **सेटिङहरू → OpenCode → OpenCode लगहरू हेर्नुहोस्** खोल्नुहोस्। छानिएको कार्यान्वयन होस्टको ग्लोबल लगको अन्तिम बढीमा 128 KiB देखिन्छ। फेरि पढ्न **रिफ्रेस** छान्नुहोस्।
2. थप विवरणका लागि **सेटिङहरू → OpenCode** मा **OpenCode लग स्तर** खोल्नुहोस्। CodeNomad सर्भर लगका लागि [CLI सन्दर्भ](server.md#cli-reference) हेर्नुहोस्।
3. **सेटिङहरू → जानकारी → निदान (Diagnostics)** खोली **बग रिपोर्ट गर्नुहोस्**, **क्लिपबोर्डमा प्रतिलिपि गर्नुहोस्** वा **.txt डाउनलोड गर्नुहोस्** प्रयोग गर्नुहोस्।

logging विवरणले path, output र application data देखाउन सक्छ। log/capture साझा अघि credential, pairing link, network address, private path र conversation content redact गर्नुहोस्। पूर्ण diagnostic report मा path/address हुन्छन्; prefilled bug form ले जानाजानी समावेश गर्दैन। [bug report गर्नुहोस्](support.md#report-a-bug) हेर्नुहोस्।
