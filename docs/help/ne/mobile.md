# मोबाइल र PWA

मूल Android एप वा मोबाइल ब्राउजर / स्थापित PWA प्रयोग गरेर फोन वा ट्याब्लेटबाटै आफ्नो CodeNomad backend host मा काम जारी राख्नुहोस्। दुवै क्लाइन्ट तपाईंको होस्टमा जोडिन्छन्; परियोजना, प्रमाणपत्र र एजेन्ट कार्यान्वयन होस्टमै रहन्छन्।

## Android एप {#android-app}

1. CodeNomad रिलिजहरूबाट हस्ताक्षरित Android `arm64` APK डाउनलोड गरी स्थापना गर्नुहोस्।
2. **सर्भरको ठेगाना वा लिङ्क** छेउको अन्तरनिर्मित QR स्क्यानर प्रयोग गरेर जोड्नुहोस् (यसले प्रारम्भिक जोडी र पुनः जोडी दुवै सम्हाल्छ), वा जोडी लिङ्क अथवा विश्वसनीय HTTPS सर्भर URL टाँस्नुहोस्।
3. अपडेट गर्न **सेटिङहरू → जानकारी → अपडेटहरू** खोल्नुहोस् (वा एपभित्रको अपडेट सूचना पछ्याउनुहोस्) र नयाँ हस्ताक्षरित रिलिज उपलब्ध हुँदा **स्थापना गरी पुनः सुरु गर्नुहोस्** छान्नुहोस्। पहिलो पटक, Android ले सोध्दा CodeNomad लाई एप स्थापना गर्न अनुमति दिनुहोस्; Android 12 र त्यसपछिमा, पछिका अपडेटहरू प्रायः पुष्टि बिना स्थापना हुन्छन्। HyperOS भएका Xiaomi जस्ता केही फोनमा भने Android को स्थापनाकर्ता खुल्छ, जसले हरेक अपडेट पुष्टि गर्न सोध्छ। अपडेट स्थापना भएपछि एप बन्द हुन्छ; फेरि खोल्नुहोस्।

प्रम्प्टमा फाइल संलग्न गर्न र डाउनलोड वा निदान प्रतिवेदन बचत गर्न Android को मूल प्रणाली फाइल चयनकर्ता (Storage Access Framework) प्रयोग हुन्छ। एम्बेडेड वेब पूर्वावलोकन र SideCar हरू Android WebView भित्र खुल्छन्। Android एपमा आवाजसम्बन्धी सुविधाहरू (श्रुतलेखन, प्लेब्याक र प्रत्यक्ष आवाज कुराकानी) र प्रणाली सूचनाहरू उपलब्ध छैनन्; एपभित्रका सूचना र सूचना इतिहास भने उपलब्ध रहन्छन्।

## iPhone र iPad एप {#ios-app}

1. CodeNomad Rune को रिलिजबाट हस्ताक्षर नगरिएको `CodeNomad-Rune-ios-<version>-unsigned.ipa` डाउनलोड गर्नुहोस्।
2. यसलाई Sideloadly जस्तो साइडलोडिङ उपकरणले स्थापना गर्नुहोस्, जसले तपाईंको Apple खाताले हस्ताक्षर गर्छ। निःशुल्क खातामा, हरेक ७ दिनमा फेरि हस्ताक्षर गरी स्थापना गर्नुहोस्; नयाँ संस्करणहरू पनि यसरी नै स्थापना गर्नुहोस्। iOS 16 वा पछिको संस्करणमा, पहिलो पटक खोल्नुअघि [Developer Mode](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) सक्रिय गर्नुहोस्।
3. **सर्भरको ठेगाना वा लिङ्क** मा जोडा लिंक वा विश्वसनीय HTTPS सर्भर URL प्रविष्ट गरेर जडान गर्नुहोस्।

यन्त्रको फाइल संलग्न गर्दा वा डाउनलोड वा प्रतिवेदन बचत गर्दा प्रणालीको फाइल चयनकर्ता खुल्छ। iPhone एपले सम्मिलित पूर्वावलोकनहरू देखाउँदैन, QR कोड स्क्यान गर्दैन वा आफैं अद्यावधिक हुँदैन; आवाज सुविधाहरू र प्रणाली सूचनाहरू उपलब्ध छैनन्।

## phone वा tablet बाट जडान {#connect}

सुरक्षित सर्भरहरू खाली ट्याबको **ब्राउज गर्नुहोस्** र **सेटिङहरू → सर्भरहरू** मा उपलब्ध हुन्छन्। [रिमोट ट्याबहरू पुनर्स्थापना गर्नुहोस्](projects.md#restore-remote-tabs).

1. host मा **सेटिङहरू → रिमोट पहुँच → रिमोट कन्ट्रोल** खोली **रिमोट कन्ट्रोल सुरु गर्नुहोस्** रोज्नुहोस्।
2. Android एपमा **सर्भरको ठेगाना वा लिङ्क** छेउको QR स्क्यानर बटन ट्याप गरी जोडी QR कोड स्क्यान गर्नुहोस्। मोबाइल ब्राउजरमा उपकरणबाट QR स्क्यान गरी प्रयोग गरिरहने ब्राउजरमा लिङ्क खोल्नुहोस्।
3. वा [प्रत्यक्ष पहुँच](remote-access.md) कन्फिगर गरी host को पहुँचयोग्य trusted HTTPS URL प्रविष्ट गर्नुहोस् वा खोल्नुहोस् र server password बाट sign in गर्नुहोस्।

Remote Control लाई device pairing चाहिन्छ; direct connection लाई routing, reachable listener र authentication चाहिन्छ। workstation पुग्न phone मा `localhost` प्रयोग नगर्नुहोस्। site data गुम्दा वा browser profile बदल्दा sign-in/pairing फेरि चाहिन सक्छ; [Remote Control](remote-control.md) हेर्नुहोस्। tunnel block भए, बरु विश्वसनीय HTTPS ठेगानामा pair गर्नुहोस्; [direct HTTPS मार्फत pair गर्नुहोस्](remote-control.md#direct-https) हेर्नुहोस्।

अर्को उपकरण थप्न [जोडिएको उपकरणबाट पहुँच अनुरोध गर्नुहोस्](remote-control.md#add-device-from-paired-one)।

## PWA स्थापना {#install-pwa}

1. installation समर्थन गर्ने browser मा trusted HTTPS बाट काम गर्ने CodeNomad URL खोल्नुहोस्।
2. Chrome/Edge र समान browser मा address-bar install वा उपलब्ध हुँदा browser को **Install CodeNomad** प्रयोग गर्नुहोस्। iPhone/iPad Safari मा **Share → Add to Home Screen**; शब्द OS/browser अनुसार फरक हुन्छ।
3. नयाँ launcher खोली यसको browser storage अलग भए त्यहाँ sign-in वा pairing पूरा गर्नुहोस्।

स्थापना प्रति device/browser र origin हुन्छ। phone मा Node, Git वा OpenCode स्थापना, backend सुरुवात वा native desktop integration अनुमति दिँदैन। launcher हटाउँदा host कुराकानी मेटिँदैनन्; पहुँच हटाउँदा paired device छुट्टै revoke गर्नुहोस्।

### सुरक्षित सन्दर्भ र certificate {#secure-context}

remote PWA स्थापना र microphone पहुँचलाई browser ले चिन्ने secure context चाहिन्छ। ठ्याक्कै hostname/IP मिल्ने trusted HTTPS certificate प्रयोग गर्नुहोस्। generated local certificate लाई client device/browser ले स्पष्ट trust गर्नुपर्छ; warning page वा bypass भरपर्दो installation setup होइन। browser localhost अपवाद त्यही device मा लागू हुन्छ, अर्को host को HTTP LAN address मा होइन।

install ठीक गर्न authentication वा TLS verification बन्द नगर्नुहोस्।

## touch layout मा काम {#touch-layout}

navigation र tool खोल्न **बायाँ प्यानल** र **दायाँ प्यानल** प्रयोग गर्नुहोस्। साँघुरो layout मा desktop-चौडाइ canvas थोपर्नुको सट्टा प्यानल कुराकानीमाथि overlay हुन्छन्; एउटा floating panel खोल्दा अर्को बन्द हुन्छ। floating सत्र प्यानलमा सत्र रोज्दा, पहिले नै देखिएको सत्र भए पनि, तपाईंको छनोट देखाउन प्यानल बन्द हुन्छ; **पछाडि** र **अगाडि** ले यसलाई खुला राख्छन्। ठाउँ सीमित हुँदा conversation-header कार्य overflow menu मा जान्छन्।

कम्पोजरको footer मै Agent, Model र Thinking रहन्छन्। कम्पोजरको उचाइ स्क्रिनको किबोर्ड नखुलेको बेलाको कुराकानीको उचाइअनुसार तय हुन्छ। किबोर्ड खुल्दा नियन्त्रण र सन्देशका लागि ठाउँ छोड्न लेख्ने क्षेत्र केही समयका लागि सानो हुन सक्छ। यसले सुरक्षित गरिएको उचाइको अनुपात बदल्दैन। लामो मस्यौदा अझै स्क्रोल गर्न सकिन्छ। touch-मात्र device मा पठाउँदा on-screen keyboard फेरि खुल्दैन, त्यसैले तपाईं जवाफ पढ्न सक्नुहुन्छ; जारी राख्न कम्पोजरमा tap गर्नुहोस्। सत्र चलिरहँदा कम्पोजरको **थप कार्यहरू** मेनुले hardware-keyboard shortcut बिनै **सन्देश लाममा राख्नुहोस्** वा **अहिले पठाउनुहोस्** दिन्छ, जुन तपाईंको सामान्य पठाइले गर्दैन। interruption खोल्दा सुरक्षित उचाइ वा मस्यौदा नबदली कम्पोजर अस्थायी सानो हुन्छ। माथिको dock मा permission/question उत्तर दिँदा action footer पुग्न मिल्ने राख्नुहोस्। [कुराकानी](conversations.md) र [अनुमति](permissions.md) हेर्नुहोस्।

## क्षमता र जडान सीमा {#limits}

| क्षमता | Android एप | मोबाइल browser / PWA |
| --- | --- | --- |
| project, कुराकानी, file र permission | जोडिएको backend host मा चल्छन्। फाइल संलग्न गर्न र डाउनलोड वा निदान बचत गर्न Android को मूल प्रणाली फाइल चयनकर्ता (Storage Access Framework) प्रयोग हुन्छ; project reference host मा resolve हुन्छन्। | access control अन्तर्गत जोडिएको backend host मा चल्छन्। device attachment phone बाट upload हुन्छन्; project reference host मा resolve हुन्छन्। |
| जोडी र अपडेट | **सर्भरको ठेगाना वा लिङ्क** छेउको अन्तरनिर्मित QR स्क्यानर; **सेटिङहरू → जानकारी → अपडेटहरू → स्थापना गरी पुनः सुरु गर्नुहोस्** मार्फत हस्ताक्षरित APK अपडेट। | प्रणाली क्यामेरा/लिङ्कबाट जोडी; UI अपडेट जोडिएको होस्टबाटै आउँछ। |
| browser preview | एम्बेडेड Android WebView पूर्वावलोकन (डेस्कटप ब्राउजर अटोमेसन वा viewport प्रिसेट छैन)। | ब्राउजर iframe फलब्याक (आयाम मात्र; मूल गेस्ट-ब्राउजर क्षमता छैन)। |
| SideCar content र WebSocket | connection path मा निर्भर; Remote Control ले SideCar content proxy रोक्छ र host ले अनुमति दिँदा वेब पूर्वावलोकन तिनका WebSocket सहित दिन्छ। [ठ्याक्कै प्रतिबन्ध](remote-control.md) हेर्नुहोस्। | connection path मा निर्भर; Remote Control ले SideCar content proxy रोक्छ र host ले अनुमति दिँदा वेब पूर्वावलोकन तिनका WebSocket सहित दिन्छ। [ठ्याक्कै प्रतिबन्ध](remote-control.md) हेर्नुहोस्। |
| आवाज र प्रणाली सूचना | आवाजसम्बन्धी सुविधा र प्रणाली सूचना उपलब्ध छैनन्; एपभित्रका सूचना र इतिहास चलिरहन्छन्। | microphone, clipboard, notification र install prompt browser/OS support, secure context र user permission मा निर्भर। |
| डेस्कटप विन्डो र offline काम | स्थानीय backend, डेस्कटप विन्डो वा offline workspace छैन; परियोजना, प्रमाणपत्र र एजेन्ट कार्यान्वयन होस्टमै रहन्छन्। | PWA स्थापनाले दिँदैन। static UI asset cache हुन सक्छन्, तर document र API response offline workspace होइनन्। |

backend पहुँचयोग्य राख्नुहोस्। retry अघि कार्य सकियो कि जाँच्नुहोस्। PWA बन्द गर्दा standalone backend रोकिँदैन; host desktop app र backend quit हुँदा अर्को launch सम्म Remote Control अनुपलब्ध हुन्छ।

स्थापना गरिएको PWA सहित प्रत्येक ब्राउजर ट्याबले त्यही ट्याबका लागि खुला परियोजनाहरू, चयन गरिएका कुराकानीहरू, नपठाइएका ड्राफ्टहरू र स्क्रोल स्थिति राख्छ: पृष्ठ पुनः लोड हुँदा, वा एप बदलेपछि वा स्क्रिन लक भएपछि मोबाइल OS ले पुनः लोड गर्दा ती फर्किन्छन्। नयाँ ट्याब, वा OS ले पूर्ण रूपमा बन्द गरेको PWA, खाली ट्याबमा खुल्छ। यो ट्याबका लागि बन्द गर्न **सेटिङ → सामान्य → अघिल्लो अवस्था पुनर्स्थापना गर्नुहोस्** प्रयोग गर्नुहोस्।
