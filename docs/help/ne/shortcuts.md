# किबोर्ड सर्टकट

## command खोज र मद्दत {#discover-commands}

1. Windows/Linux मा `Ctrl+Shift+P` वा macOS मा `Cmd+Shift+P` बाट **कमाण्ड प्यालेट** खोल्नुहोस्, वा देखिने button/menu item प्रयोग गर्नुहोस्।
2. कार्य नाम लेख्नुहोस्। प्यालेटमा application कार्य र हालको Location का custom command छन्; उपलब्धता सक्रिय दृश्यमा निर्भर हुन्छ।
3. हालको UI भाषामा बाह्य browser सन्दर्भमा यो गाइड खोल्न **मद्दत खोल्नुहोस्** चलाउनुहोस्। नेटिभ **मद्दत → CodeNomad मद्दत** ले उही गाइड खोल्छ। **CodeNomad लाई आर्थिक सहयोग गर्नुहोस्** (नेटिभ **मद्दत → CodeNomad लाई आर्थिक सहयोग गर्नुहोस्**) ले त्यसै गरी [CodeNomad लाई आर्थिक सहयोग गर्नुहोस्](sponsor.md) पृष्ठ खोल्छ।

मद्दतले एप दृश्य र मस्यौदा छुँदैन। command खोजिनुमा shortcut अनुकूलन गर्न मिल्छ भन्ने होइन: shortcut manager ले सबै क्लाइन्टमा चल्ने 68 मूल अनुकूलनयोग्य कार्य र स्थानीय डेस्कटप विन्डोका 7 कार्य (फोल्डर छान्ने, परियोजना फोल्डर, टर्मिनल र सम्पादक), जम्मा 75 कार्य समेट्छ, सबै palette वा मेनु कार्य होइन। यसमा **सत्र संक्षिप्त गर्नुहोस्**, **सत्रका उपकरण र तर्क हटाउनुहोस्**, **अन्तिम सन्देश फिर्ता लिनुहोस् (Undo)**, **अन्तिम सन्देश फेरि गर्नुहोस्**, **मद्दत खोल्नुहोस्**, **CodeNomad लाई आर्थिक सहयोग गर्नुहोस्** र **CodeNomad बारे** जस्ता **कुनै सर्टकट छैन** बाट सुरु हुने palette command पनि छन्।

## record, अक्षम र reset {#customize}

1. **सेटिङहरू → किबोर्ड सर्टकटहरू** खोली कार्य वा कुञ्जी संयोजन भेट्न **सर्टकटहरू छान्नुहोस्** प्रयोग गर्नुहोस्।
2. **सम्पादन** रोजेर **कुञ्जीहरूको संयोजन थिच्नुहोस्** मा चाहेको संयोजन थिच्नुहोस्। recording ले binding बचत गर्छ।
3. त्यो कार्यको renderer binding हटाउन **सर्टकट मेटाउनुहोस्** (×), default फर्काउन **रिसेट**, वा सबै renderer binding का लागि **सबै रिसेट गर्नुहोस्** प्रयोग गर्नुहोस्।
4. conflict भएका हरेक row को चेतावनी समाधान गर्नुहोस्; conflict बताइन्छन्, चुपचाप अक्षम हुँदैनन्।

binding CodeNomad UI configuration मा बचत हुन्छन् र साझा गर्ने क्लाइन्टलाई असर गर्छन्। OpenCode CLI/TUI binding वा native menu accelerator सम्पादन गर्दैनन्। recording ले app renderer shortcut रोक्छ, तर OS वा native menu रोक्न सक्दैन। **रद्द गर्नुहोस्**, focus गुम्दा, खण्ड बन्द गर्दा वा विन्डो छोड्दा recording सकिन्छ। एक्ला modifier र IME composition बेवास्ता हुन्छन्; साधारण Tab/Shift+Tab ले focus सार्छ, र साधारण `F6`/`Shift+F6` UI क्षेत्रहरू र floating प्यानलहरूबीच focus सार्न सुरक्षित छन्।

## Renderer default {#renderer-defaults}

`Mod` को अर्थ Windows/Linux मा `Ctrl` र macOS मा `Cmd` हो। यी default हुन्, OS/native host ले key पठाउँछ भन्ने प्रत्याभूति होइनन्। दायरा महत्त्वपूर्ण छ: एउटै key खाली ट्याबमा, कम्पोजर वा खोजमा फरक कार्य हुन सक्छ।

| कार्य | Default |
| --- | --- |
| command palette खोल्ने | `Mod+Shift+P` |
| **नयाँ इन्स्ट्यान्स** (परियोजना ट्याब) / **फोल्डर खोज्नुहोस्** (तयार खाली ट्याब) | `Mod+N` |
| app ट्याब बन्द | `Mod+W` |
| अघिल्लो / अर्को app ट्याब | `Mod+[` / `Mod+]` |
| app ट्याब 1–9 | `Mod+1` देखि `Mod+9` |
| instance नाम बदल्ने (tab context) | `F2` |
| नयाँ सत्र | `Ctrl+Alt+N` (Windows डेस्कटप एप); `Mod+Shift+N` (ब्राउजर र अन्य डेस्कटप बिल्ड) |
| सत्र बन्द | `Mod+Shift+W` |
| अघिल्लो / अर्को सत्र | `Mod+Shift+[` / `Mod+Shift+]` |
| सत्र ट्याब 1–9 | `Mod+Shift+1` देखि `Mod+Shift+9` |
| OpenCode | `Mod+Shift+L` |
| सत्र इतिहास खोज | `Mod+F` |
| **अघिल्लो प्रयोगकर्ता सन्देश** / **अर्को प्रयोगकर्ता सन्देश**, प्रम्प्टको **थप कार्यहरू** मेनुमा पनि उपलब्ध | `Alt+ArrowUp` / `Alt+ArrowDown` (Windows, Linux) वा `Mod+Alt+ArrowUp` / `Mod+Alt+ArrowDown` (macOS) |
| अर्को / अघिल्लो खोज नतिजा (खोज focus मा) | `Enter` / `Shift+Enter` |
| prompt focus / prompt खाली | `Mod+P` / `Mod+K` |
| model / agent selector खोल्ने | `Mod+Shift+M` / `Mod+Shift+A` |
| model variant चयन | `Mod+Shift+T` |
| blocking tool background मा सार्ने (कम्पोजर) | `Mod+B` |
| prompt पठाउने | `Enter` |
| वैकल्पिक follow-up व्यवहारमा पठाउने | `Alt+Enter` (Windows, Linux) वा `Mod+Shift+Enter` |
| नयाँ line राख्ने | `Shift+Enter` वा `Mod+Enter` |
| अघिल्लो / अर्को prompt (कम्पोजर) | `ArrowUp` / `ArrowDown` |
| prompt focus हटाउने / shell mode छोड्ने | कम्पोजर सन्दर्भअनुसार `Escape` |
| सत्र रोक्ने | `Escape` दुईपटक; पहिलो थिचाइले पुष्टि देखाउँछ |
| छेउको प्रश्न पठाउने (`/btw` विन्डो) | `Mod+Enter` |
| फाइल बचत (workspace editor) | `Mod+S` |

Enter-to-submit अक्षम कन्फिगरेसनमा **इनपुट पठाउनुहोस्** को default `Mod+Enter` र **नयाँ पङ्क्ति थप्नुहोस्** को `Enter` वा `Shift+Enter` हुन्छ। स्पष्ट shortcut override ले default बदल्छ। प्रभावकारी binding manager मा हेर्नुहोस्। macOS मा `Option+Return` line break नै रहन्छ, त्यसैले वैकल्पिक व्यवहारमा `Cmd+Shift+Return` ले मात्र पठाउँछ; सत्र काम गर्दै गर्दा कम्पोजरको **थप कार्यहरू** मेनुले उही विकल्प (**सन्देश लाममा राख्नुहोस्** वा **अहिले पठाउनुहोस्**) दिन्छ। **इनपुट खाली गर्नुहोस्** ले नयाँ कुराकानीको पहिलो मस्यौदामा समेत कम्पोजरकै Clear कार्य चलाउँछ। अघिल्लो/अर्को सत्रले session सूची घुमाउँछ; यो sidebar को browser-जस्तो **पछाडि**/**अगाडि** इतिहास होइन, जसको shortcut छैन।

## नेटिभ key र प्लेटफर्म interception {#native-keys}

नेटिभ कुञ्जी स्थिर हुन्छन् र इन्टरफेसका सर्टकट बदले वा निष्क्रिय पारे पनि चल्छन्। Windows डेस्कटप एपमा **नयाँ विन्डो** ले `Ctrl+Shift+N` चलाउँछ, त्यसैले **नयाँ सत्र** को पूर्वनिर्धारित सर्टकट `Ctrl+Alt+N` हो। Windows को ब्राउजरमा **नयाँ सत्र** को पूर्वनिर्धारित सर्टकट `Ctrl+Shift+N` हो। `Mod+W` **एप ट्याब बन्द गर्नुहोस्** मै रहन्छ; **विन्डो बन्द गर्नुहोस्** का लागि Linux मा `Ctrl+Alt+W` र macOS मा `Cmd+Option+W` प्रयोग हुन्छ। `F6` र `Shift+F6` मात्र थिच्दा सधैँ क्षेत्रबीच फोकस सर्छ।

| नेटिभ कार्य | Windows | Linux | macOS |
| --- | --- | --- | --- |
| नयाँ विन्डो | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| विन्डो बन्द गर्नुहोस् | मेनु / विन्डो बन्द | `Ctrl+Alt+W` | `Cmd+Option+W` |
| सानो बनाउनुहोस् | विन्डो नियन्त्रण | विन्डो नियन्त्रण | `Cmd+M` |
| **ताजा गर्नुहोस्** / **जबरजस्ती ताजा गर्नुहोस्** (Windows); **पुनः लोड गर्नुहोस्** / **जबरजस्ती पुनः लोड गर्नुहोस्** (Linux, macOS) | `Ctrl+R` / `Ctrl+Shift+R` | `Ctrl+R` / `Ctrl+Shift+R` | `Cmd+R` / `Cmd+Shift+R` |
| वास्तविक आकार / जुम | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Cmd+0` / `Cmd++` / `Cmd+-` |
| पूर्ण स्क्रिन | `F11` | `F11` | `Ctrl+Cmd+F` |
| विकासकर्ता उपकरणहरू | `Ctrl+Alt+I` | — | `Ctrl+Alt+I` |

सामान्य वेब ब्राउजर ट्याबमा ब्राउजरले सुरक्षित गरेका default सर्टकटहरू (`Mod+N`, `Mod+W`, `Mod+Shift+N`, `Mod+Shift+W`, `Mod+1`–`9`, `F5`, `F12` र `Mod+V`) **सेटिङहरू → किबोर्ड सर्टकटहरू** मा नबदल्दा वा स्थापित एप विन्डोमा नचलाउँदासम्म ब्राउजरमै रहन्छन्; वेब कम्पोजरभित्र साधारण वा Alt मात्र भएका टाइपयोग्य कुञ्जी पाठ प्रवेशमै रहन्छन्। binding CodeNomad सम्म नपुगे सुरक्षा अक्षम वा OS-भरका key बदल्नुको सट्टा अर्को संयोजन रोज्नुहोस्।

## किबोर्ड layout र पाठ प्रवेश {#layouts-ime}

अङ्क पङ्क्ति र square-bracket shortcut ले AZERTY/QWERTZ समेत recording, execution र conflict जाँचमा भौतिक key स्थान प्रयोग गर्छन्। अन्य key ले logical मान प्रयोग गर्छन्। प्रयोग गर्ने किबोर्डमै record गरेर देखिएको नतिजा जाँच्नुहोस्।

IME composition मा पाठ प्रवेश प्राथमिक हुन्छ। prompt history र Escape कार्य पनि focus, picker/shell अवस्था र हालको कार्यमा निर्भर छन्; हरेक ArrowUp वा Escape सर्तरहित global कार्य हो नमान्नुहोस्। डेस्कटपमा पठाउँदा focus कुराकानीमा सर्छ, त्यसैले arrow, paging key र Space ले यसलाई scroll गर्छन्; कुनै अक्षर टाइप गर्दा त्यही अक्षरसहित कम्पोजरमा फर्किन्छ, र **इनपुटमा फोकस गर्नुहोस्** ले prompt history प्रयोग गर्नुअघि त्यहाँ फर्काउँछ।

[नयाँ उदाहरण](projects.md#new-instance-launcher).
