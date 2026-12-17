# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · **नेपाली**

## विकासकर्ताहरूका लागि नेटिभ Rust OpenCode क्लाइन्ट

**CodeNomad 2.0** OpenCode का लागि **Rust** मा निर्मित डेस्कटप, ब्राउजर र मोबाइल कार्यक्षेत्र हो, जसले [Rune](https://github.com/anomalyco/rune) GPU इन्टरफेस फ्रेमवर्क र स्वतन्त्र `codenomad-rs` सर्भरलाई एकैसाथ जोड्छ। एउटै Rust कोडबेस **Windows, macOS, Linux, WebAssembly ब्राउजर, Android र iOS** मा Electron वा Node.js बिना चल्छ: छिटो सुरुवात, कम मेमोरी खपत र ठूला संवाद तथा बहु-परियोजनामा सहज प्रदर्शन।

> OpenCode ले इन्जिन दिन्छ। CodeNomad ले कार्यक्षेत्र दिन्छ।

![CodeNomad 2.0 झलक: रिकर्सिभ Missions, लाइभ सन्देश फिल्टर, Git स्प्लिट डिफ, बिल्ट-इन वेब प्रिभ्यु र नेटिभ सेटिङहरू](screenshots/codenomad-2.0-tour.gif)

*डेमो डाटासहित CodeNomad 2.0 इन्टरफेस (Classic डार्क थिम)।*

[CodeNomad डाउनलोड गर्नुहोस्](https://codenomad.neuralnomadsai.org/ne/download.html) · [प्रयोगकर्ता सहायता (१० भाषा)](https://codenomad.neuralnomadsai.org/ne/) · [GitHub मा नेपाली गाइड पढ्नुहोस्](help/ne/index.md)

---

## CodeNomad 2.0 का मुख्य विशेषताहरू

- **⚡ Rune सहितको नेटिभ Rust संरचना**: डेस्कटप, WebAssembly, Android र iOS का लागि GPU-त्वरित UI र Rust ब्याकएन्ड (`codenomad-rs`)। छिटो सुरुवात, कम RAM र रनटाइममा Node.js वा npm आवश्यक पर्दैन।
- **🌐 एउटै विन्डोमा बहु-ब्याकएन्ड कार्यक्षेत्र**: स्थानीय परियोजना र जोडा गरिएका रिमोट सर्भरका रिपोजिटरी एउटै विन्डोका ट्याबमा सँगै खोल्नुहोस्। प्रत्यक्ष HTTPS वा इनबाउन्ड पोर्ट नखोली [OpenTunnel](https://github.com/anomalyco/opentunnel) मार्फत **Remote Control** प्रयोग गर्नुहोस्।
- **🧭 रिकर्सिभ Missions (v3)**: प्लेबुक (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), नियमित तालिका, समानान्तर उप-मिसन र प्रमाणसहितको प्रतिवेदनमार्फत लामो काम सुम्पनुहोस्।
- **🧠 उच्च स्केल, पूर्ण इतिहास खोज र Git वर्कट्री**: सयौं परियोजना र हजारौं सत्र ट्याबमा सहजै व्यवस्थापन गर्नुहोस्, वर्कट्रीभरि पूर्ण इतिहास खोज्नुहोस्, लाइभ फिल्टर र Git डिफ समीक्षा गर्नुहोस्।
- **💬 समृद्ध संवाद र कोटा सहनशीलता**: Markdown, कोड हाइलाइट, इनलाइन/स्प्लिट डिफ, Mermaid चार्ट, `/btw` साइड प्रश्न र स्वचालित कोटा पुनःप्रयास।
- **🧩 स्यान्डबक्स JS/TS प्यानल एक्सटेन्सन र SideCars**: दायाँ प्यानल एक्सटेन्सन, फ्लोटिङ विन्डो र स्थानीय वा रिमोट वेब उपकरणहरू SideCar को रूपमा खोल्नुहोस्।
- **🔎 एजेन्ट-नियन्त्रित ब्राउजर प्रिभ्यु**: Windows (WebView2), macOS (WKWebView), Linux (X11/XWayland मा WebKitGTK 4.1) र Android WebView समर्थन।
- **🎙️ आवाज इनपुट र लाइभ बोली**: स्थानीय र रिमोट सर्भरमा प्रम्प्ट डिक्टेसन र प्रत्यक्ष आवाज संवाद।
- **⌨️ अनुकूलनयोग्य**: बहु-विन्डो प्रोफाइल, कमाण्ड प्यालेट, सर्टकट, १७ थिम र RTL सहित १० इन्टरफेस भाषा।

---

## सुरुवात गर्नुहोस्

### 🖥️ डेस्कटप र मोबाइल एपहरू

पछिल्लो स्थिर संस्करण [डाउनलोड पृष्ठ](https://codenomad.neuralnomadsai.org/ne/download.html) वा [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) बाट डाउनलोड गर्नुहोस्।

| प्लेटफर्म | प्याकेज | आर्किटेक्चर | टिप्पणी |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | प्रति-प्रयोगकर्ता इन्स्टलर, Windows 10+, WebView2 प्रिभ्यु |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | `CodeNomad.app` निकाल्छ, WKWebView (macOS 14+ मा प्रति-प्रोफाइल) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64), X11/XWayland मा WebKitGTK 4.1 |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0+; `codenomad-rs` मा जडान हुने रिमोट क्लाइन्ट |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+; साइडलोडिङका लागि अनसाइन प्याकेज |

### 💻 स्वतन्त्र सर्भर (`codenomad-rs`)

कुनै पनि होस्टमा `codenomad-rs` चलाउनुहोस् र डेस्कटप, WebAssembly ब्राउजर वा Android/iOS एपबाट जडान गर्नुहोस्।

**एक-कमाण्ड स्थापना**:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**हेडलेस Remote Control** (पासवर्ड वा इनबाउन्ड पोर्ट बिना):

```bash
codenomad-rs serve --remote-control
```

सबै CLI विकल्प र TLS विवरणका लागि [स्वतन्त्र सर्भर गाइड](help/ne/server.md) हेर्नुहोस्।

---

## आवश्यकताहरू

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: न्यूनतम **2.4.2**, सिफारिस गरिएको **2.5.1**।
- **[Git](https://git-scm.com/downloads)**: रिपोजिटरी र वर्कट्रीका लागि ब्याकएन्डको `PATH` मा आवश्यक (Git बिना फोल्डर-मात्र मोडमा चल्छ)।

---

## स्रोत कोडबाट निर्माण

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

थप जानकारीका लागि [BUILD.md](../BUILD.md) र [CONTRIBUTING.md](../CONTRIBUTING.md) हेर्नुहोस्।

---

## समुदाय

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**[Neural Nomads](https://neuralnomadsai.org) द्वारा ♥ सहित निर्मित** · [MIT इजाजतपत्र](../LICENSE) · [गोपनीयता नीति](../PRIVACY.md) · [कोड साइनिङ नीति](../CODE_SIGNING.md)
