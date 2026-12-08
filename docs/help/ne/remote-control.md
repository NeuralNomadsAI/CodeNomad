# Remote Control

Remote Control ले paired browser वा desktop client लाई inbound network port नखोली चलिरहेको CodeNomad backend प्रयोग गर्न दिन्छ। server password, non-loopback `--host` वा VPN चाहिँदैन। यो [प्रत्यक्ष जडान](remote-access.md) बाट अलग पहुँच मार्ग हो।

## Headless सर्भर {#headless-server}

```sh
./codenomad-rs serve --remote-control
```

छापिएको लिंक एउटा उपकरणमा खोल्नुहोस्। प्रत्येक थप उपकरणका लागि `./codenomad-rs pair` चलाउनुहोस् र त्यस उपकरणमा नयाँ लिंक खोल्नुहोस्।

नामसहितको निमन्त्रणा बनाउन टर्मिनलमा `./codenomad-rs pair --invite --name Ada` चलाउनुहोस्।

### कसैलाई निमन्त्रणा पठाउनुहोस् {#invite-someone}

एउटा निमन्त्रणाले टनेलमार्फत एउटा उपकरण pair गर्छ र पूर्वनिर्धारित रूपमा सात दिन मान्य हुन्छ (`--days N`: १–३०)। लिंकलाई पासवर्डजस्तै निजी रूपमा साझा गर्नुहोस्। निमन्त्रणा पाउने व्यक्तिले QR कोड स्क्यान गर्न वा CodeNomad मा लिंक टाँस्न सक्छन्। ३२ वटा उपकरण पहिले नै pair भएका छन् भने, निमन्त्रणा प्रयोग गर्नुअघि एउटाको पहुँच हटाउनुहोस्।

कुन निमन्त्रणा कहिले प्रयोग भयो हेर्न `pair --invites` चलाउनुहोस्। निमन्त्रणा रद्द गर्न `pair --revoke-invite Ada` चलाउनुहोस्। त्यसबाट pair भएको उपकरणको पहुँच पनि हटाउन `--with-devices` थप्नुहोस्।

## सुरु र pair गर्नुहोस् {#start-and-pair}

1. host मा **सेटिङहरू → रिमोट पहुँच** खोल्नुहोस्।
2. **रिमोट कन्ट्रोल सुरु गर्नुहोस्** रोज्नुहोस्। **रिमोट जडानका लागि तयार** पर्खनुहोस्; पहिलो प्रयोगमा tunnel identity र certificate तयार गर्न समय लाग्न सक्छ। **जडान हुँदैछ…** देखिँदा सुरु गर्ने प्रक्रिया रद्द गर्न **रिमोट कन्ट्रोल रोक्नुहोस्** रोज्नुहोस्।
3. **अर्को उपकरण जडान गर्नुहोस्** मा QR scan वा **लिंक प्रतिलिपि गर्नुहोस्** रोजेर त्यो one-use link अभिप्रेत device मा खोल्नुहोस्।
4. paired browser को site data राख्नुहोस्। backend चल्दा reconnect गर्न tunnel address फेरि खोल्नुहोस्।

link **पाँच मिनेट** मान्य हुन्छ र **एकपटक** सफल हुन्छ। credential झैं लिनुहोस्: प्रयोग गर्ने जोकोही paired device बन्न सक्छ। code URL fragment मा हुन्छ, query string मा होइन। **नयाँ जोडी लिंक बनाउनुहोस्** ले अघिल्लो unused link तुरुन्त अमान्य गर्छ। backend shutdown ले बाँकी pairing link रद्द गर्छ; Stop र tunnel failure ले tunnel link रद्द गर्छन्।

अर्को डेस्कटपमा CodeNomad खोल्नुहोस् र जोडी बनाउने लिङ्क यो फिल्डमा टाँस्नुहोस्: **सेटिङहरू → सर्भरहरू → सर्भरको ठेगाना वा लिङ्क**।

फेरि जोडी बनाउन सर्भर वा परियोजनाको जडान फाराममा नयाँ लिङ्क टाँस्नुहोस्।

## direct HTTPS मार्फत pair गर्नुहोस् {#direct-https}

सर्भर विश्वसनीय HTTPS बाट पुग्न सकिन्छ भने, टनेल बन्द हुँदा पनि सर्भरले देखाएको लुपब्याकबाहेकको HTTPS ठेगानामा उपकरण सिधै जोडा बनाउन सकिन्छ। [प्रत्यक्ष रिमोट पहुँच](remote-access.md) हेर्नुहोस्।

1. host मा **सेटिङहरू → रिमोट पहुँच → रिमोट कन्ट्रोल** खोल्नुहोस्।
2. **प्रत्यक्ष HTTPS जोडी** मा **HTTPS ठेगाना** छान्नुहोस्। सिफारिस भएको नेटवर्क ठेगाना उपलब्ध भए पहिलो देखिन्छ। **HTTPS जोडी लिंक बनाउनुहोस्** रोज्नुहोस्।
3. **अर्को उपकरण जडान गर्नुहोस्** मा जोडा बनाउने QR स्क्यान गर्नुहोस् वा चाहेको उपकरणमा लिङ्क खोल्नुहोस्।

लिङ्क पाँच मिनेटसम्म र एक पटक मात्र चल्छ। यसले प्रयोग नभएको पुरानो लिङ्क बदल्छ। बारम्बार हुने गलत प्रयास सीमित छन्।

उपकरण **जोडिएका उपकरणहरू** मा आफ्नो नाममुनि देखिएको HTTPS ठेगानाबाट जोडिन्छ। टनेल रोक्दा प्रत्यक्ष HTTPS लिङ्क र उपकरण सक्रिय रहन्छन्। जोडाको म्याद सकिए वा रद्द भए नयाँ लिङ्क बनाएर फेरि जोडा बनाउनुहोस्।

[उपलब्ध सुविधा](#remote-surface) हेर्नुहोस्।

## paired device व्यवस्थापन {#paired-devices}

1. host मा **सेटिङहरू → रिमोट पहुँच → रिमोट कन्ट्रोल** फर्कनुहोस्।
2. **जोडिएका उपकरणहरू** र तिनको **अन्तिम पटक:** समय समीक्षा गर्नुहोस्। हरेक device लाई त्यसलाई pair गर्ने platform र browser अनुसार नाम दिइन्छ, जस्तै `iPhone · Safari`।
3. अब जोडिन नहुने उपकरणका लागि **हटाउनुहोस्** रोज्नुहोस्। **पहुँच हटाउन बाँकी** देखिएमा, होस्ट पुनः सुरु गर्नुअघि फेरि **हटाउनुहोस्** रोज्नुहोस्।

revocation ले हालका HTTP/SSE जडान र भावी पहुँच दुवै अन्त्य गर्छ। पहुँच फर्काउन नयाँ link बाट pair गर्नुहोस्। device **30 दिन प्रयोग नभएपछि** expire हुन्छ। **32-device सीमा** मा सामान्य pairing लिंकले सबैभन्दा लामो समयदेखि नदेखिएको उपकरण बदल्छ र त्यसका जडान बन्द गर्छ। एउटा उपकरणको पहुँच नहटाएसम्म सर्भरले निमन्त्रणा स्वीकार गर्दैन।

site data खाली, browser profile switch वा private browsing गर्दा पुनःpair चाहिन सक्छ।

स्थानीय सर्भर पासवर्ड परिवर्तन गर्दा बनिसकेका उपकरणका जोडा कायमै रहन्छन्। **रिमोट कन्ट्रोल रोक्नुहोस्** ले टनेल विच्छेद गर्छ तर उपकरण सूची राख्छ। पहुँच हटाउन **हटाउनुहोस्** प्रयोग गर्नुहोस्।

### आफ्नो ठाउँ नगुमाई पुनःpair {#re-pair}

1. client ले **यो उपकरण फेरि जोड्नुहोस्** देखाए त्यो पृष्ठ खुलै राख्नुहोस्।
2. होस्टमा पहिलेकै जडानका लागि नयाँ लिङ्क बनाउनुहोस्: टनेलका लागि **नयाँ जोडी लिंक बनाउनुहोस्** रोज्नुहोस्, वा **प्रत्यक्ष HTTPS जोडी** मा पहिलेकै **HTTPS ठेगाना** छानेर **HTTPS जोडी लिंक बनाउनुहोस्** रोज्नुहोस्। लिङ्क उही क्लाइन्ट ब्राउजर वा प्रोफाइलमा खोल्नुहोस्। छुट्टै रिमोट सञ्झ्यालले आफ्नो भण्डारण पुनः प्रयोग गर्छ।
3. पर्खिरहेको पृष्ठमा फर्केर **जडान जाँच्नुहोस्** रोज्नुहोस्; पृष्ठमा फेरि focus आउँदा पनि यसले फेरि जाँच्छ।

पुनः जडान गर्दा पृष्ठ र मस्यौदा जोगिन्छन्। फेरि प्रयास गर्नुअघि पठाउने, जवाफ दिने वा मेटाउने काम लागू भयो कि जाँच्नुहोस्।

## उपलब्धता र आयु {#lifetime}

| कार्य/अवस्था | असर |
| --- | --- |
| Remote Control सुरु | यस backend लाई जोड्छ र भावी launch का लागि चयन सम्झिन्छ। |
| remote browser बन्द | host backend रोक्दैन वा device revoke गर्दैन। |
| Remote Control रोक्ने | tunnel पहुँच disconnect र automatic launch-resume हटाउँछ; device record राख्छ। |
| backend shutdown / अन्तिम desktop window बन्द भई app quit | Remote Control offline हुन्छ। shared OpenCode सेवा चलिरहन सक्छ, तर रोकिएको backend बाट यो UI दिन सक्दैन। |
| Remote Control started छोडेपछि launch | पृष्ठभूमिमा फेरि जडान हुन्छ; टर्मिनलमा `serve --remote-control` चलाउँदा नयाँ pairing link पनि छापिन्छ। Remote Control कहिल्यै सुरु नगरिएका स्थापनामा यो आफैं सक्षम हुँदैन। |

automatic launch-resume प्रति configuration directory एउटा backend मा सीमित छ। थप tunnel क्षमताका लागि उही configuration मा प्रतिस्पर्धी host नचलाउनुहोस्। desktop exit पछि पनि पुग्नुपर्ने host का लागि छुट्टै व्यवस्थापित [standalone server](server.md) राख्नुहोस्; Remote Control स्वतन्त्र daemon होइन।

## उपलब्ध र अनुपलब्ध सतह {#remote-surface}

paired device ले समान ownership जाँचअन्तर्गत सामान्य project/conversation API प्रयोग, prompt पठाइ, फाइल निरीक्षण र permission/Form उत्तर दिन सक्छन्। pairing शक्तिशाली पहुँच हो, read-only sharing link होइन। tunnel ले host भित्र traffic forward गरे पनि loopback अधिकार कहिल्यै दिँदैन।

| सतह | Remote Control मार्फत |
| --- | --- |
| सामान्य authenticated UI, workspace, कुराकानी र SSE | paired device लाई उपलब्ध। |
| password login/logout, password परिवर्तन, local token bootstrap | होस्टको लुपब्याकमा मात्र। उपकरणले जोडा बनाएर प्रमाणीकरण गर्छन्। |
| Remote Control status | paired device ले पढ्न सक्छ; management अनुपलब्ध। Start/Stop, pairing सिर्जना, device सूची र revocation host access path मै रहन्छन्। |
| बचत गरिएका सर्भर र ब्याकएन्ड रिले | जोडा बनेका क्लाइन्टले सुरक्षित गरिएका सर्भर प्रयोग र व्यवस्थापन गर्न सक्छन्। नेटवर्कबाट अर्को CodeNomad सर्भरमा जोडिन त्यसको HTTPS जोडा लिङ्क प्रयोग गर्नुहोस्। |
| desktop remote window र window proxy | होस्टमा मात्र (`/api/remote-proxy/`)। |
| SideCar सामग्री र WebSocket (`/sidecars/`) | टनेलबाट उपलब्ध छैन। Loopback प्रयोग गर्नुहोस् वा होस्टमा [SideCar को प्रत्यक्ष HTTPS पहुँच](browser-sidecars.md#register-sidecar) खोल्नुहोस्। |
| SideCar दर्ता (`/api/sidecars`) | जोडा बनेका उपकरण र स्थानीय क्लाइन्टका लागि उपलब्ध। |
| वेब पूर्वावलोकन सामग्री | [सत्र ब्राउजर खोल्नुहोस्](browser-sidecars.md#session-browser) |
| automation bridge | अनुपलब्ध (`/api/opencode-plugin/`)। native desktop क्षमता browser क्षमता बन्दैनन्। |
| WebSocket upgrade | वेब पूर्वावलोकनका लागि र जोडिएका उपकरणमा [प्रत्यक्ष आवाज कुराकानी](voice.md#conversation) का लागि उपलब्ध। |

## Relay र गोपनीयता {#relay-privacy}

CodeNomad ले [OpenTunnel](https://github.com/anomalyco/opentunnel) प्रयोग गरी machine को shared default tunnel identity मा एउटा random route लिन्छ।

TLS CodeNomad backend मा terminate हुन्छ। relay ले ciphertext forward गर्छ र app सामग्री पढ्न सक्दैन, तर hostname, connection timing र traffic size देख्न सक्छ। tunnel certificate/private key host मै रहन्छन्। host tunnel storage र CodeNomad configuration लाई credential झैं सुरक्षित गर्नुहोस्; अनुमान गर्न नसकिने ठेगाना authorization होइन।

`CODENOMAD_REMOTE_CONTROL_API` ले self-hosted OpenTunnel API रोज्छ; unset हुँदा hosted service प्रयोग हुन्छ। यसले tunnel deployment बदल्छ, pairing आवश्यकता वा blocked सतह होइन। credential र निदान व्यवस्थापनका लागि [सुरक्षा](security.md) हेर्नुहोस्।

## प्रशासक नीति {#administrator-policy}

प्रशासकले कम्प्युटरका सबै प्रयोगकर्ताका लागि रिमोट कन्ट्रोल बन्द गर्न सक्छ: वातावरण चर `CODENOMAD_REMOTE_CONTROL=disabled` सम्पूर्ण प्रणालीमा सेट गर्नुहोस्, त्यसपछि CodeNomad पुनः सुरु गर्नुहोस्। ब्याकइन्डले कहिल्यै टनेल जोड्दैन, **रिमोट कन्ट्रोल सुरु गर्नुहोस्** र जोड्ने लिङ्क अस्वीकार गर्छ र सुरु हुँदा पुनः जडान गर्दैन; सेटिङहरूमा **प्रशासकद्वारा निष्क्रिय** देखिन्छ। पहिले जोडिएका उपकरणहरू जडान हुन सक्दैनन् र रद्द गर्न सकियोस् भनेर सूचीमै रहन्छन्। सेट नगरिएको वा खाली भए कुनै नीति लागू हुँदैन; अरू कुनै मान, खाली ठाउँ मात्र भए पनि, ले ब्याकइन्ड सुरु हुन दिँदैन।
