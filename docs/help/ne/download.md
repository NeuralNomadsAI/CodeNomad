# CodeNomad डाउनलोड गर्नुहोस्

निःशुल्क र खुला स्रोत (MIT)। डेस्कटप एपमा `codenomad-rs` सँगै आउँछ र तपाईंको OpenCode सेवासँग जोडिन्छ। पहिले [आवश्यकता](install.md#requirements) हेर्नुहोस्।

## डेस्कटप र मोबाइल एप {#desktop}

यो मार्गदर्शक CodeNomad 2.0 का लागि हो। [रिलिज पृष्ठ](https://github.com/NeuralNomadsAI/CodeNomad/releases) मा सबैभन्दा नयाँ 2.0 पूर्वावलोकन खोजेर पूर्वावलोकन स्तम्भमा देखाइएको फाइल छान्नुहोस्। तलका फाइलनाममा `<version>` भनेको छानिएको रिलिज ट्यागको सुरुको `v` हटाएपछिको भाग हो। डेस्कटपमा स्वचालित बटन र स्थिर स्तम्भले सबैभन्दा नयाँ स्थिर रिलिज खोल्छन्। फोन र ट्याब्लेटमा स्वचालित बटनले [मोबाइल पहुँच मार्गदर्शक](mobile.md) खोल्छ।

{{release}}

{{download-button}}

| प्लेटफर्म | 2.0 पूर्वावलोकन फाइल | स्थिर | टिप्पणी |
| --- | --- | --- | --- |
| Windows 10 वा पछिको | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [Installer, x64](release:rune-windows-x64) | प्रति-प्रयोगकर्ता installer (`setup.exe`); एम्बेडेड प्रिभ्यूले WebView2 प्रयोग गर्छ। |
| macOS 14 वा पछिको (प्रति-प्रोफाइल प्रिभ्यू) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | `CodeNomad Rune.app` निकाल्छ; एम्बेडेड प्रिभ्यूले WKWebView प्रयोग गर्छ। |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | एम्बेडेड प्रिभ्यूका लागि Vulkan/OpenGL ड्राइभर र WebKitGTK 4.1 आवश्यक पर्छ। |
| Android 8.0 (API 26) वा पछिको | `CodeNomad-Rune-android-arm64-<version>.apk` | [Signed APK, arm64](release:rune-android-arm64) | चलिरहेको CodeNomad होस्टका लागि रिमोट क्लाइन्ट; [मोबाइल पहुँच](mobile.md#android-app) हेर्नुहोस्। |
| iPhone र iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [स्थिर](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | [iPhone र iPad मा स्थापना](mobile.md#ios-app) हेर्नुहोस्। |

डेस्कटप रिलिजले नेटिभ एप, `codenomad-rs` ब्याकएन्ड र WebAssembly ब्राउजर बन्डल सँगै उपलब्ध गराउँछन्—एपभित्रै अपडेटसहित र Node.js वा npm बिना नै। Windows, macOS र Linux मा एजेन्टद्वारा नेटिभ ब्राउजर स्वचालन समर्थित छ; macOS र Linux ले इन्जिनअनुसार घनत्व र इनपुट सीमाहरू भएका WebKit प्रिभ्यू प्रयोग गर्छन्। Linux मा एम्बेडेड पूर्वावलोकनका लागि X11 सञ्झ्याल चाहिन्छ; नेटिभ Wayland सञ्झ्याल समर्थित छैनन्। [प्लेटफर्म विवरण](install.md#desktop-downloads)।

## स्वतन्त्र Rust सर्भर {#standalone-server}

CodeNomad 2.0 हेडलेस स्थापना गर्न [रिलिज पृष्ठ](https://github.com/NeuralNomadsAI/CodeNomad/releases) मा सबैभन्दा नयाँ 2.0 पूर्वावलोकन खोजेर मिल्ने अभिलेख छान्नुहोस्। हरेक अभिलेखमा `codenomad-rs`, त्यसको वेब इन्टरफेस र प्लगइन छन्।

| प्लेटफर्म | 2.0 पूर्वावलोकन फाइल | स्थिर |
| --- | --- | --- |
| Windows 10 वा पछिको | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14 वा पछिको | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

एउटै आदेशबाट स्थापना गर्न पूर्वावलोकन च्यानल स्पष्ट रूपमा छान्नुहोस्। यसले सबैभन्दा नयाँ योग्य रिलिज पछ्याउँछ; कुनै निश्चित संस्करणका लागि त्यसको अभिलेख चलाउनुहोस्। macOS र Linux मा `python3`, `curl` र `tar` आफ्नो `PATH` मा राख्नुहोस्। `latest-rune.json` मा SHA-256 भए स्थापनाकर्ताले अभिलेखको त्यससँग जाँच गर्छ:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## प्याकेज म्यानेजर र स्वतन्त्र सर्भर {#package-managers}

WinGet मा CodeNomad 1.x `NeuralNomadsAI.CodeNomad` नाममा उपलब्ध छ। Windows का लागि CodeNomad 2.0 राख्न माथिको [पूर्वावलोकन स्थापनाकर्ता](#desktop) चलाउनुहोस्।

CodeNomad लाई स्वतन्त्र सर्भरका रूपमा चलाएर ब्राउजरमा प्रयोग गर्न, होस्टमा `public/` WebAssembly UI बन्डलसहित `codenomad-rs` सुरु गर्नुहोस्:

```sh
codenomad-rs serve --generate-token
```

Windows मा एउटै आदेशबाट स्थापना गरेपछि प्रयोगकर्ताको `PATH` लोड गर्न टर्मिनल फेरि खोल्नुहोस्। आवश्यक परे PowerShell मा `codenomad-rs` को साटो `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` प्रयोग गर्नुहोस्। macOS र Linux मा पूर्वनिर्धारित सिमलिङ्क `~/.local/bin/codenomad-rs` हो; `~/.local/bin` `PATH` बाहिर भए सोही पथ प्रयोग गर्नुहोस्। macOS र Linux मा स्थापनाकर्ताले `PATH` जस्ताको तस्तै राख्छ।

[स्वतन्त्र सर्भर](server.md#run) पृष्ठले पहिलो साइन-इन, UI बन्डल राख्ने स्थान, ठेगाना र प्रमाणीकरण समेट्छ; [आवश्यकता](install.md#requirements) मा Git र OpenCode सूचीबद्ध छन् (सर्भर होस्टमा Node.js रनटाइम आवश्यक पर्दैन)।

## स्थापना र पहिलो सुरुवात {#verify-and-install}

यो पृष्ठ वा [आधिकारिक रिलिज](https://github.com/NeuralNomadsAI/CodeNomad/releases) बाट मात्र डाउनलोड गर्नुहोस्, र चेतावनी छल्नकै लागि अविश्वसनीय archive कहिल्यै नचलाउनुहोस्।

- **Linux**: AppImage लाई executable बनाउनुहोस् (वा FUSE उपलब्ध नभए `--appimage-extract-and-run` सहित चलाउनुहोस्); [Linux मा स्थापना](install.md#linux-install) हेर्नुहोस्।
- **macOS**: `CodeNomad Rune.app` निकाल्नुहोस्; macOS ले पहिलो सुरुवात रोकेमा [macOS quarantine](troubleshooting.md#macos-quarantine) हेर्नुहोस्।
- **Android**: साइन गरिएको APK स्थापना गरी आफ्नो होस्टसँग जोडी बनाउनुहोस्; [Android एप](mobile.md#android-app) हेर्नुहोस्।
- **सर्भर होस्ट**: [आवश्यकता](install.md#requirements) अनुसार Git र मिल्दो OpenCode CLI स्थापना गर्नुहोस्। डेस्कटपमा [पहिलो पटक OpenCode छान्नुहोस्](install.md#first-launch)।

## विकासलाई आर्थिक सहयोग गर्नुहोस् {#support-development}

प्रायोजन किन महत्त्वपूर्ण छ र यसलाई कसरी सम्हालिन्छ भन्ने कुरा [CodeNomad लाई आर्थिक सहयोग गर्नुहोस्](sponsor.md) पृष्ठले बताउँछ।

{{funding}}
