# CodeNomad डाउनलोड गर्नुहोस्

Windows, macOS र Linux का लागि निःशुल्क र खुला-स्रोत (MIT) डेस्कटप एप तथा Android का लागि रिमोट एप। यो तपाईंको OpenCode सेवासँग जोडिन्छ; पहिले [आवश्यकता](install.md#requirements) जाँच्नुहोस्।

## डेस्कटप र Android एप {#desktop}

{{release}}

{{download-button}}

| प्लेटफर्म | Rune (नयाँ नेटिभ) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 वा पछिको | [Installer, x64](release:rune-windows-x64) | [Installer, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS — Rune र Tauri: 14 वा पछिको; Electron: 13.5 वा पछिको | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (Ubuntu 24.04 मा परीक्षण गरिएको) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [Debian प्याकेज, x64](release:electron-linux-x64) |
| Android 8.0 (API 26) वा पछिको | [Signed APK, arm64](release:rune-android-arm64) | — | — |

तीनवटै डेस्कटप build ले उही कार्यस्थान र Windows, macOS तथा Linux मा एजेन्टद्वारा नेटिभ ब्राउजर स्वचालन दिन्छन्। Rune नयाँ नेटिभ Rust एप हो (जसमा Node.js रनटाइम बिनाको `codenomad-rs` ब्याकएन्ड, Linux arm64 र Android रिमोट APK समावेश छन्); Rune र Tauri ले एपभित्रैबाट अपडेट स्थापना गर्न सक्छन्, जबकि Electron नयाँ रिलिज डाउनलोड गरेर अपडेट हुन्छ। macOS/Linux मा Rune र Tauri ले इन्जिनअनुसार घनत्व र इनपुट सीमाहरू भएका नेटिभ WebKit प्रिभ्यू प्रयोग गर्छन्। [build हरू तुलना गर्नुहोस्](install.md#desktop-downloads)।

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

## प्याकेज म्यानेजर {#package-managers}

Windows मा winget ले Rune build वा Tauri build स्थापना गर्छ:

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

CodeNomad लाई स्वतन्त्र सर्भरका रूपमा चलाएर ब्राउजरमा प्रयोग गर्न, Node.js 24 भएको होस्टमा npm बाट सुरु गर्नुहोस्:

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

[स्वतन्त्र सर्भर](server.md#run) पृष्ठले पहिलो साइन-इन, global स्थापना, ठेगाना र प्रमाणीकरण समेट्छ; [आवश्यकता](install.md#requirements) मा Node.js, Git र OpenCode सूचीबद्ध छन्।

## स्थापना र पहिलो सुरुवात {#verify-and-install}

यो पृष्ठ वा [आधिकारिक रिलिज](https://github.com/NeuralNomadsAI/CodeNomad/releases) बाट मात्र डाउनलोड गर्नुहोस्, र चेतावनी छल्नकै लागि अविश्वसनीय archive कहिल्यै नचलाउनुहोस्।

- **Linux**: AppImage लाई executable बनाउनुहोस् (Rune x64/arm64 वा Tauri x64) वा Electron को Debian प्याकेज स्थापना गर्नुहोस्; [Linux मा स्थापना](install.md#linux-install) हेर्नुहोस्।
- **macOS**: macOS ले पहिलो सुरुवात रोकेमा [macOS quarantine](troubleshooting.md#macos-quarantine) हेर्नुहोस्।
- **Android**: साइन गरिएको Rune APK स्थापना गरी चलिरहेको CodeNomad होस्टसँग जोडी बनाउनुहोस्; [मोबाइल र PWA](mobile.md) हेर्नुहोस्।
- **हरेक प्लेटफर्म**: [आवश्यकता](install.md#requirements) मा सूचीबद्ध Git र अनुकूल OpenCode CLI स्थापना गर्नुहोस्, त्यसपछि [पहिलो सुरुवातमा OpenCode चयन गर्नुहोस्](install.md#first-launch)। सुरुवातका अन्य समस्या [समस्या समाधान](troubleshooting.md#desktop-launch) मा समेटिएका छन्।

## विकासलाई आर्थिक सहयोग गर्नुहोस् {#support-development}

प्रायोजन किन महत्त्वपूर्ण छ र यसलाई कसरी सम्हालिन्छ भन्ने कुरा [CodeNomad लाई आर्थिक सहयोग गर्नुहोस्](sponsor.md) पृष्ठले बताउँछ।

{{funding}}
