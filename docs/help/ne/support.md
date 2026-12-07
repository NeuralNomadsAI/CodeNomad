# bug report र source build

bug report, current release र contribution का लागि repository प्रयोग गर्नुहोस्। issue report अघिको सुरक्षित recovery [समस्या समाधान गाइड](troubleshooting.md) मा छ।

## bug report गर्नुहोस् {#report-a-bug}

1. **सेटिङहरू → जानकारी → निदान (Diagnostics)** खोल्नुहोस्।
2. GitHub issue form खोल्न **बग रिपोर्ट गर्नुहोस्** चयन गर्नुहोस्।
3. prefilled version/client जानकारी समीक्षा गर्नुहोस्। न्यूनतम reproduction, अपेक्षित व्यवहार र वास्तविक नतिजा थपेर GitHub बाट बुझाउनुहोस्।

कार्यले CodeNomad र OpenCode version (स्थापित भन्दा फरक हुँदा चलिरहेको OpenCode सेवासमेत), तपाईंको operating system, client प्रकार (web browser मा browser को user agent सहित) र server को operating system पूर्वभर्छ। listener address, workspace path, credential वा conversation text भर्दैन। form खोल्नु issue बुझाउनु होइन।

थप निदान चाहिए **क्लिपबोर्डमा प्रतिलिपि गर्नुहोस्** वा **.txt डाउनलोड गर्नुहोस्** ले छुट्टै report बनाउँछ। त्यस विस्तृत report मा local path र network address हुन सक्छन्: attach अघि review/redact गर्नुहोस्। automatic diagnostic report ले authentication secret हटाए पनि screenshot वा log अंशमा secret हुन सक्छन्।

## समुदाय र release {#community}

| स्रोत | प्रयोग |
| --- | --- |
| [CodeNomad repository](https://github.com/NeuralNomadsAI/CodeNomad) | source, project गतिविधि र documentation। |
| [Issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) | reproducible bug वा feature request खोल्नुअघि विद्यमान report खोज्नुहोस्। |
| [Pull requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | प्रस्तावित परिवर्तन समीक्षा वा contribution समन्वय। |
| [डाउनलोड पृष्ठ](download.md) | तपाईंको प्लेटफर्मका लागि नवीनतम stable desktop build। |
| [नवीनतम release](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | stable download artifact। |
| [सबै release](https://github.com/NeuralNomadsAI/CodeNomad/releases) | published preview र release note। |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | project संगठन। |
| [MIT license](../../../LICENSE) | license सर्त। |

CodeNomad नियन्त्रणभन्दा native OpenCode configuration का समस्यामा [OpenCode दस्तावेज](https://opencode.ai/v2/docs/) र [upstream release](https://github.com/anomalyco/opencode/releases) हेर्नुहोस्।

## source बाट build {#build-from-source}

Rust `1.99.1` (`rustup`), Git, compatible OpenCode CLI र `.node-version` मा pinned Node.js संस्करण (bundling र help script का लागि) प्रयोग गर्नुहोस्। x86_64 डेस्कटप होस्ट र Linux मा AVIF assembly का लागि `nasm` स्थापना गर्नुहोस्; Linux मा Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 र `pkg-config` विकास हेडर पनि चाहिन्छ। development checkout बाट आदेश चलाउनुहोस्:

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
npm ci --ignore-scripts
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

ब्राउजर WebAssembly बन्डलका लागि `wasm32-unknown-unknown` लक्ष्य थप्नुहोस् (`rustup target add --toolchain 1.99.1 wasm32-unknown-unknown`), `Cargo.lock` मा pinned `wasm-bindgen-cli` संस्करण स्थापना गर्नुहोस्, `--profile wasm-dist` सहित build गर्नुहोस् र `node scripts/rune/bundle-web.mjs` बाट प्याकेज गर्नुहोस्। Android का लागि `aarch64-linux-android` थप्नुहोस्, Android SDK/NDK कन्फिगर गर्नुहोस्, `--features android` सहित `android` लाइब्रेरी उदाहरण build गर्नुहोस् र `node scripts/rune/bundle-android.mjs` बाट APK तयार पार्नुहोस्।

native packaging लाई उचित target tool चाहिन्छ; target OS मै build प्राथमिकता दिनुहोस्।

### build र validation {#build-and-validate}

| repository root बाट command | उद्देश्य |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | डेस्कटप क्लाइन्ट (`codenomad-rune`) build। |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | standalone Rust सर्भर (`codenomad-rs`) build। |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | ब्राउजर र मोबाइल पहुँचका लागि WebAssembly क्लाइन्ट build। |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Android arm64 लाइब्रेरी build (`scripts/rune/bundle-android.mjs` बाट प्याकेज)। |
| `cargo test --locked --workspace` | Rust क्लाइन्ट र साझा crate परीक्षण चलाउनुहोस्। |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Rust सर्भर परीक्षण चलाउनुहोस्। |
| `cargo fmt --all -- --check` | Rust workspace ढाँचा जाँच (सर्भरका लागि `--manifest-path packages/server-rs/Cargo.toml`)। |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Clippy शुद्धता र शङ्कास्पद कोड जाँच। |
| `cargo run --locked -p rune-style-policy` | थिम टोकन र शैली नीति पालना प्रमाणीकरण। |
| `npm run test:help` | सबै public-help locale र link validation। |
| `npm run build:help` | standalone public help `dist/help` मा build। |

help build लाई running CodeNomad वा OpenCode service चाहिँदैन। packaging विवरणका लागि [BUILD.md](../../../BUILD.md), scoped validation र PR convention का लागि [CONTRIBUTING.md](../../../CONTRIBUTING.md) हेर्नुहोस्।

## package नक्सा र योगदान {#contribute}

| Package / crate | जिम्मेवारी |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | डेस्कटप, WebAssembly, Android र iOS क्लाइन्ट, नियन्त्रण र एडाप्टर। |
| `packages/server-rs` (`codenomad-rs`) | Rust सर्भर: workspace/API/Git नियन्त्रण, OpenCode जडान, auth, Remote Control, event र speech। |
| `crates/rune-theme-codenomad` | थिम टोकन, साझा UI कम्पोनेन्ट, Markdown/गणित रेन्डरिङ र दस-भाषा सूची। |
| `crates/codenomad-*` | क्लाइन्ट प्रोटोकल (`codenomad-client`), PsychoScript प्यानल-स्क्रिप्ट रनटाइम (`codenomad-panel-script`), डेस्कटप webview, host process, updater, installer र सूचना। |
| `crates/rune-style-policy` | build-समय थिम र शैली-नीति जाँचकर्ता। |

1. overlap हुने काम लागू गर्नुअघि सम्बन्धित issue मा scope छलफल गर्नुहोस्।
2. `dev` बाट branch बनाई परिवर्तन केन्द्रित राख्नुहोस्।
3. प्रभावित क्षेत्रका check चलाउनुहोस्, व्यवहारसँग user help update गर्नुहोस् र PR `dev` मा लक्षित गर्नुहोस्।

public help स्रोत `docs/help/<locale>/` मा छन्। अनुवादमा हरेक English heading को explicit ID, level र order जोगाउनुहोस्; translated heading ले deep link बिगार्नु हुँदैन। [help maintenance contract](../../../dev-docs/USER_HELP.md) ले कडा completeness check र static publishing pipeline बताउँछ।
