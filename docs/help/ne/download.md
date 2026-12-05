# CodeNomad डाउनलोड गर्नुहोस्

Windows, macOS, Linux र Android का लागि निःशुल्क र खुला-स्रोत (MIT) नेटिभ एप। डेस्कटप build मा `codenomad-rs` ब्याकएन्ड समावेश हुन्छ र यो तपाईंको OpenCode सेवासँग जोडिन्छ; पहिले [आवश्यकता](install.md#requirements) जाँच्नुहोस्।

## डेस्कटप र Android एप {#desktop}

{{release}}

{{download-button}}

| प्लेटफर्म | डाउनलोड | टिप्पणी |
| --- | --- | --- |
| Windows 10 वा पछिको | [Installer, x64](release:rune-windows-x64) | प्रति-प्रयोगकर्ता installer (`setup.exe`); एम्बेडेड प्रिभ्यूले WebView2 प्रयोग गर्छ। |
| macOS 14 वा पछिको (प्रति-प्रोफाइल प्रिभ्यू) | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | `CodeNomad Rune.app` निकाल्छ; एम्बेडेड प्रिभ्यूले WKWebView प्रयोग गर्छ। |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | एम्बेडेड प्रिभ्यूका लागि Vulkan/OpenGL ड्राइभर र WebKitGTK 4.1 आवश्यक पर्छ। |
| Android 8.0 (API 26) वा पछिको | [Signed APK, arm64](release:rune-android-arm64) | चलिरहेको CodeNomad होस्टका लागि रिमोट क्लाइन्ट; [मोबाइल र PWA](mobile.md#android-app) हेर्नुहोस्। |

डेस्कटप रिलिजले नेटिभ एप, `codenomad-rs` ब्याकएन्ड र WebAssembly ब्राउजर बन्डल सँगै उपलब्ध गराउँछन्—एपभित्रै अपडेटसहित र Node.js वा npm बिना नै। Windows, macOS र Linux मा एजेन्टद्वारा नेटिभ ब्राउजर स्वचालन समर्थित छ; macOS र Linux ले इन्जिनअनुसार घनत्व र इनपुट सीमाहरू भएका WebKit प्रिभ्यू प्रयोग गर्छन्। [प्लेटफर्म विवरण](install.md#desktop-downloads)।

## स्वतन्त्र Rust सर्भर {#standalone-server}

वेब इन्टरफेस र प्लगइनहरूसहित आउने नेटिभ `codenomad-rs` archive प्रयोग गरी Node.js बिना नै CodeNomad चलाउनुहोस्:

| प्लेटफर्म | स्वतन्त्र Rust सर्भर (`codenomad-rs`) |
| --- | --- |
| Windows 10 वा पछिको | [ZIP, x64](release:server-windows-x64) |
| macOS 14 वा पछिको | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

एक कमान्डबाट स्थापना गर्नुहोस् (`latest-rune.json` सँग SHA-256 जाँच गर्छ) र पछि `codenomad-rs --upgrade` बाट यथास्थान अपडेट गर्नुहोस्:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## प्याकेज म्यानेजर र स्वतन्त्र सर्भर {#package-managers}

Windows मा winget ले Windows डेस्कटप एप स्थापना गर्छ:

```sh
winget install NeuralNomadsAI.CodeNomadRune
```

CodeNomad लाई स्वतन्त्र सर्भरका रूपमा चलाएर ब्राउजरमा प्रयोग गर्न, होस्टमा `public/` WebAssembly UI बन्डलसहित `codenomad-rs` सुरु गर्नुहोस्:

```sh
codenomad-rs serve --generate-token
```

[स्वतन्त्र सर्भर](server.md#run) पृष्ठले पहिलो साइन-इन, UI बन्डल राख्ने स्थान, ठेगाना र प्रमाणीकरण समेट्छ; [आवश्यकता](install.md#requirements) मा Git र OpenCode सूचीबद्ध छन् (सर्भर होस्टमा Node.js रनटाइम आवश्यक पर्दैन)।

## स्थापना र पहिलो सुरुवात {#verify-and-install}

यो पृष्ठ वा [आधिकारिक रिलिज](https://github.com/NeuralNomadsAI/CodeNomad/releases) बाट मात्र डाउनलोड गर्नुहोस्, र चेतावनी छल्नकै लागि अविश्वसनीय archive कहिल्यै नचलाउनुहोस्।

- **Linux**: AppImage लाई executable बनाउनुहोस् (वा FUSE उपलब्ध नभए `--appimage-extract-and-run` सहित चलाउनुहोस्); [Linux मा स्थापना](install.md#linux-install) हेर्नुहोस्।
- **macOS**: `CodeNomad Rune.app` निकाल्नुहोस्; macOS ले पहिलो सुरुवात रोकेमा [macOS quarantine](troubleshooting.md#macos-quarantine) हेर्नुहोस्।
- **Android**: साइन गरिएको APK स्थापना गरी आफ्नो होस्टसँग जोडी बनाउनुहोस्; [Android एप](mobile.md#android-app) हेर्नुहोस्।
- **हरेक प्लेटफर्म**: [आवश्यकता](install.md#requirements) मा सूचीबद्ध Git र अनुकूल OpenCode CLI स्थापना गर्नुहोस्, त्यसपछि [पहिलो सुरुवातमा OpenCode चयन गर्नुहोस्](install.md#first-launch)। सुरुवातका अन्य समस्या [समस्या समाधान](troubleshooting.md#desktop-launch) मा समेटिएका छन्।

## विकासलाई आर्थिक सहयोग गर्नुहोस् {#support-development}

प्रायोजन किन महत्त्वपूर्ण छ र यसलाई कसरी सम्हालिन्छ भन्ने कुरा [CodeNomad लाई आर्थिक सहयोग गर्नुहोस्](sponsor.md) पृष्ठले बताउँछ।

{{funding}}
