# Remote Control

Remote Control ले paired browser वा desktop client लाई inbound network port नखोली चलिरहेको CodeNomad backend प्रयोग गर्न दिन्छ। server password, non-loopback `--host` वा VPN चाहिँदैन। यो [प्रत्यक्ष जडान](remote-access.md) बाट अलग पहुँच मार्ग हो।

## Headless सर्भर {#headless-server}

```sh
codenomad-rs serve --remote-control
```

`PATH` मा भए उदाहरणझैँ `codenomad-rs` प्रयोग गर्नुहोस्। आफैँ आर्काइभ निकालेको भए, त्यही फोल्डरबाट macOS वा Linux मा `./codenomad-rs` र PowerShell मा `.\codenomad-rs.exe` चलाउनुहोस्।

मानक आउटपुट टर्मिनल भए सुरुमै एकपटक प्रयोग हुने जोडी लिङ्क र QR कोड छापिन्छ। नभए टर्मिनलमा चलाउने आदेश देखाउँछ। हरेक उपकरणका लागि नयाँ लिङ्क दिन होस्टको टर्मिनलमा सर्भर प्रयोगकर्ता भएर `codenomad-rs pair` चलाउनुहोस्। `serve` कै कन्फिगरेसन र तोकिएको भए `--config <path>` वा `CLI_CONFIG` प्रयोग गर्नुहोस्।

## सुरु र pair गर्नुहोस् {#start-and-pair}

1. host मा **सेटिङहरू → रिमोट पहुँच** खोल्नुहोस्।
2. **रिमोट कन्ट्रोल सुरु गर्नुहोस्** रोज्नुहोस्। **रिमोट जडानका लागि तयार** पर्खनुहोस्; पहिलो प्रयोगमा tunnel identity र certificate तयार गर्न समय लाग्न सक्छ। **जडान हुँदैछ…** देखिँदा सुरु गर्ने प्रक्रिया रद्द गर्न **रिमोट कन्ट्रोल रोक्नुहोस्** रोज्नुहोस्।
3. **अर्को उपकरण जडान गर्नुहोस्** मा QR scan वा **लिंक प्रतिलिपि गर्नुहोस्** रोजेर त्यो one-use link अभिप्रेत device मा खोल्नुहोस्।
4. paired browser को site data राख्नुहोस्। backend चल्दा reconnect गर्न tunnel address फेरि खोल्नुहोस्।

link **पाँच मिनेट** मान्य हुन्छ र **एकपटक** सफल हुन्छ। credential झैं लिनुहोस्: प्रयोग गर्ने जोकोही paired device बन्न सक्छ। code URL fragment मा हुन्छ, query string मा होइन। **नयाँ जोडी लिंक बनाउनुहोस्** ले अघिल्लो unused link तुरुन्त अमान्य गर्छ। backend shutdown ले बाँकी pairing link रद्द गर्छ; Stop र tunnel failure ले tunnel link रद्द गर्छन्।

अर्को डेस्कटपमा CodeNomad खोल्नुहोस् र जोडी बनाउने लिङ्क यो फिल्डमा टाँस्नुहोस्: **सेटिङहरू → सर्भरहरू → सर्भरको ठेगाना वा लिङ्क**।

फेरि जोडी बनाउन सर्भर वा परियोजनाको जडान फाराममा नयाँ लिङ्क टाँस्नुहोस्।

## direct HTTPS मार्फत pair गर्नुहोस् {#direct-https}

सर्भरले देखाएको लुपब्याक बाहिरको HTTPS IP मा ब्राउजर जोडी बनाउनुहोस्। पहिले त्यही ब्राउजरमा [प्रमाणपत्र विश्वास](remote-access.md#tls) मिलाउनुहोस्। टनेल बन्द रहन सक्छ।

1. host मा **सेटिङहरू → रिमोट पहुँच → रिमोट कन्ट्रोल** खोल्नुहोस्।
2. **प्रत्यक्ष HTTPS जोडी** अन्तर्गत चलाउन चाहेको ठेगानाको पङ्क्तिमा **HTTPS जोडी लिंक बनाउनुहोस्** छान्नुहोस्।
3. tunnel link जस्तै device मा link खोल्नुहोस्। अर्को पृष्ठबाट पनि लिंक खोल्न सक्नुहुन्छ।

लिङ्क पाँच मिनेटका लागि एक पटक चल्छ र प्रयोग नभएको लिङ्कलाई प्रतिस्थापन गर्छ। बारम्बार गलत प्रयास सीमित हुन्छन्।

उपकरणले टनेलबाट अलग, **जोडिएका उपकरणहरू** मा नाममुनि देखिएको HTTPS ठेगाना प्रयोग गर्छ। पहुँचको म्याद सकिए, रद्द भए वा ठेगाना फेरिए फेरि जोडी बनाउनुहोस्। [उपलब्ध र अनुपलब्ध सतह](#remote-surface) हेर्नुहोस्।

## paired device व्यवस्थापन {#paired-devices}

1. host मा **सेटिङहरू → रिमोट पहुँच → रिमोट कन्ट्रोल** फर्कनुहोस्।
2. **जोडिएका उपकरणहरू** र तिनको **अन्तिम पटक:** समय समीक्षा गर्नुहोस्। हरेक device लाई त्यसलाई pair गर्ने platform र browser अनुसार नाम दिइन्छ, जस्तै `iPhone · Safari`।
3. अब जोडिन नहुने उपकरणका लागि **हटाउनुहोस्** रोज्नुहोस्। **पहुँच हटाउन बाँकी** देखिएमा, होस्ट पुनः सुरु गर्नुअघि फेरि **हटाउनुहोस्** रोज्नुहोस्।

revocation ले हालका HTTP/SSE जडान र भावी पहुँच दुवै अन्त्य गर्छ। पहुँच फर्काउन नयाँ link बाट pair गर्नुहोस्। device **30 दिन प्रयोग नभएपछि** expire हुन्छ। **32-device सीमा** मा नयाँ pairing ले सबैभन्दा पुरानो last-seen device बदल्छ र त्यसका जडान बन्द गर्छ।

site data खाली, browser profile switch वा private browsing गर्दा पुनःpair चाहिन सक्छ।

direct-access password बदल्दा device revoke **हुँदैनन्**। **रिमोट कन्ट्रोल रोक्नुहोस्** ले tunnel disconnect गर्छ तर paired-device सूची राख्छ; authorization हटाउन **हटाउनुहोस्** प्रयोग गर्नुहोस्।

### आफ्नो ठाउँ नगुमाई पुनःpair {#re-pair}

1. ब्राउजरले **यो उपकरण फेरि जोड्नुहोस्** देखाए पृष्ठ खुला राख्नुहोस्। एपमा बचत गरिएको सर्भर वा परियोजनाको पङ्क्तिबाट जडान फाराम खोल्नुहोस्।
2. होस्टमा टनेलका लागि **नयाँ जोडी लिंक बनाउनुहोस्** छान्नुहोस्। प्रत्यक्ष HTTPS का लागि **प्रत्यक्ष HTTPS जोडी** खोलेर पहिलेको ठेगानाकै पङ्क्तिमा **HTTPS जोडी लिंक बनाउनुहोस्** छान्नुहोस्।
3. उही ब्राउजर प्रोफाइलमा लिङ्क खोलेर पर्खिरहेको पृष्ठमा फर्कनुहोस् र **जडान जाँच्नुहोस्** छान्नुहोस्। बचत गरिएको सर्भरको फाराममा **नयाँ जोडी बनाउने लिङ्क** मा लिङ्क टाँसेर **जडान गर्नुहोस्** छान्नुहोस्।

recovery ले खुला पृष्ठ र मस्यौदा जोगाउँछ; असफल कार्य replay गर्दैन। retry अघि send, answer वा delete लागू भयो कि जाँच्नुहोस्। direct-access password ले Remote Control pairing पुनःप्राप्त गर्न सक्दैन।

## उपलब्धता र आयु {#lifetime}

| कार्य/अवस्था | असर |
| --- | --- |
| Remote Control सुरु | यस backend लाई जोड्छ र भावी launch का लागि चयन सम्झिन्छ। |
| remote browser बन्द | host backend रोक्दैन वा device revoke गर्दैन। |
| Remote Control रोक्ने | tunnel पहुँच disconnect र automatic launch-resume हटाउँछ; device record राख्छ। |
| backend shutdown / अन्तिम desktop window बन्द भई app quit | Remote Control offline हुन्छ। shared OpenCode सेवा चलिरहन सक्छ, तर रोकिएको backend बाट यो UI दिन सक्दैन। |
| रिमोट कन्ट्रोल सक्रिय छाडेर सुरु गर्दा | पृष्ठभूमिमा फेरि जोडिन्छ। हेडलेस सर्भरमा [टर्मिनलका जोडी आदेश](#headless-server) प्रयोग गर्नुहोस्। |

स्वतः पुनः सुरु गर्न हरेक कन्फिगरेसन डाइरेक्टरीमा एउटा सर्भर चलाउनुहोस्। डेस्कटप एप बन्द हुँदा पनि रिमोट कन्ट्रोल उपलब्ध राख्न [स्वतन्त्र सर्भर](server.md) सुरु गरेर चलिरहन दिनुहोस्।

## उपलब्ध र अनुपलब्ध सतह {#remote-surface}

paired device ले समान ownership जाँचअन्तर्गत सामान्य project/conversation API प्रयोग, prompt पठाइ, फाइल निरीक्षण र permission/Form उत्तर दिन सक्छन्। pairing शक्तिशाली पहुँच हो, read-only sharing link होइन। tunnel ले host भित्र traffic forward गरे पनि loopback अधिकार कहिल्यै दिँदैन।

| सतह | Remote Control मार्फत |
| --- | --- |
| सामान्य authenticated UI, workspace, कुराकानी र SSE | paired device लाई उपलब्ध। |
| उपकरण पहुँच | जडान गर्न जोडी बनाउनुहोस्। पहुँच हटाउन होस्टमा **हटाउनुहोस्** प्रयोग गर्नुहोस्। स्थानीय जोडी प्रमाण हटाउन यस ब्राउजरको साइट डाटा मेट्नुहोस्। पासवर्ड व्यवस्थापन र सुरुको टोकनका लागि लुपब्याक HTTP प्रयोग हुन्छ। |
| Remote Control status | paired device ले पढ्न सक्छ; management अनुपलब्ध। Start/Stop, pairing सिर्जना, device सूची र revocation host access path मै रहन्छन्। |
| बचत गरिएका सर्भर र रिले | होस्टले अनुमति दिएमा जोडी बनाइएको ब्राउजरमा [बचत गरिएका सर्भर](remote-access.md#saved-servers) प्रयोग र व्यवस्थापन गर्न सकिन्छ। |
| SideCar सामग्री र WebSocket | लुपब्याक HTTP प्रयोग गर्नुहोस्। सुविधा उपलब्ध भएमा बचत गरिएको सर्भरको SideCar [वेब पूर्वावलोकन](browser-sidecars.md#register-sidecar) का रूपमा खुल्न सक्छ। |
| SideCar दर्ता (`/api/sidecars`) | जोडी बनाइएका उपकरणलाई उपलब्ध। |
| वेब पूर्वावलोकन सामग्री | [सत्र ब्राउजर खोल्नुहोस्](browser-sidecars.md#session-browser) |
| स्वचालन पुल | `/api/opencode-plugin/` का लागि होस्टको लुपब्याक लिसनर प्रयोग गर्नुहोस्। |
| WebSocket upgrade | वेब पूर्वावलोकनका लागि र जोडिएका उपकरणमा [प्रत्यक्ष आवाज कुराकानी](voice.md#conversation) का लागि उपलब्ध। |

प्रत्यक्ष HTTPS मा पनि पासवर्ड, SideCar सामग्री र रिमोट कन्ट्रोल व्यवस्थापनका लागि उही होस्ट सीमा लागू हुन्छ।

## Relay र गोपनीयता {#relay-privacy}

CodeNomad ले [OpenTunnel](https://github.com/anomalyco/opentunnel) प्रयोग गरी machine को shared default tunnel identity मा एउटा random route लिन्छ।

TLS CodeNomad backend मा terminate हुन्छ। relay ले ciphertext forward गर्छ र app सामग्री पढ्न सक्दैन, तर hostname, connection timing र traffic size देख्न सक्छ। tunnel certificate/private key host मै रहन्छन्। host tunnel storage र CodeNomad configuration लाई credential झैं सुरक्षित गर्नुहोस्; अनुमान गर्न नसकिने ठेगाना authorization होइन।

`CODENOMAD_REMOTE_CONTROL_API` ले self-hosted OpenTunnel API रोज्छ; unset हुँदा hosted service प्रयोग हुन्छ। यसले tunnel deployment बदल्छ, pairing आवश्यकता वा blocked सतह होइन। credential र निदान व्यवस्थापनका लागि [सुरक्षा](security.md) हेर्नुहोस्।

## प्रशासक नीति {#administrator-policy}

मेसिनभरि `CODENOMAD_REMOTE_CONTROL=disabled` सेट गरेर CodeNomad फेरि सुरु गर्नुहोस्। यसले टनेल बन्द गर्छ र टनेल तथा प्रत्यक्ष HTTPS दुवैमा जोडी बनाउने र जोडी बनिसकेका उपकरणको पहुँच निष्क्रिय गर्छ। सेटिङमा **प्रशासकद्वारा निष्क्रिय** देखिन्छ। पहिले जोडी बनाइएका उपकरणलाई जोडी हटाउन मिल्ने गरी सूचीमा राखिन्छ। मान नराखिएको वा खाली हुँदा नीति लागू हुँदैन। खाली नभएको मानको अघि र पछिको सेतो ठाउँ हटाएर ब्याकएन्डले अक्षर ठूलो वा सानो भएको भेद नगरी `disabled` सँग तुलना गर्छ। सेतो ठाउँ मात्र भएको मानसहित नमिल्ने जुनसुकै मानले ब्याकएन्ड सुरु हुन दिँदैन।
