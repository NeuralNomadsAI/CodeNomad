# प्रमाणीकरण र सुरक्षा

CodeNomad पहुँचले OpenCode मार्फत backend host मा काम चलाउन सक्छ। server password, browser session र paired device लाई शक्तिशाली credential मान्नुहोस्। CodeNomad multi-tenant execution sandbox होइन।

## server प्रमाणीकरण रोज्नुहोस् {#authentication}

| विधि | आयु र दायरा |
| --- | --- |
| `--password` वा `CODENOMAD_SERVER_PASSWORD` | त्यस backend process को runtime override। हरेक start मा फेरि दिनुपर्छ; स्थायी रूपमा बचत हुँदैन। managed password file override गर्छ। |
| Settings बाट password | सक्रिय configuration YAML छेउ `auth.json` मा salted scrypt hash बचत गर्छ। runtime override नभएका पछिल्ला start मा प्रयोग हुन्छ। |
| `--generate-token` | local, one-time bootstrap सक्षम; छापिएको token 60 सेकेन्ड चल्छ। reusable API token वा Remote Control link होइन। |
| उपकरणको जोडा | अन्य उपकरणका लागि अनिवार्य; प्रत्यक्ष HTTPS वा [रिमोट कन्ट्रोल](remote-control.md) मार्फत। |

पूर्वनिर्धारित प्रयोगकर्ता नाम `codenomad` हो। प्रमाणीकरण फाइलमा बचत भएको नाम रहन्छ। अलग सर्भर सुरु गर्न पासवर्ड, सुरुको टोकन, `--remote-control` वा स्थानीय प्रमाणीकरण स्पष्ट रूपमा बन्द गर्नुपर्छ। पासवर्डबिनाको `serve --remote-control` मा टनेल चलाउन जोडी बनाउनुहोस्। स्थानीय लुपब्याकबाट व्यवस्थापन गर्न `--generate-token` थप्नुहोस्।

command argument वा shell history मा password राख्नुभन्दा सुरक्षित environment/service secret प्रयोग गर्नुहोस्। process environment वा configuration directory हेर्न सक्ने व्यक्तिले deployment compromise गर्न सक्छ।

## स्थायी password bootstrap {#bootstrap}

1. runtime password override बिना स्थानीय start गर्नुहोस्। पहिले certificate setup नगरी loopback bootstrap का लागि `codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token` प्रयोग गर्नुहोस्।
2. backend machine मा ब्राउजरबाट `<Local Connection URL>/auth/token#<token>` खोल्नुहोस्। छापिएको **Local Connection URL** प्रयोग गर्नुहोस् र `<token>` को सट्टा `CODENOMAD_BOOTSTRAP_TOKEN:` पछि छापिएको मान राख्नुहोस्। token 60 सेकेन्डसम्म मान्य हुन्छ। त्यो output नबाँड्नुहोस्।
3. **सेटिङहरू → रिमोट पहुँच → प्रत्यक्ष पहुँच (स्थानीय नेटवर्क, उन्नत) → सर्भर पासवर्ड (यो कम्प्युटरमा मात्र)** खोल्नुहोस्।
4. **पासवर्ड सेट गर्नुहोस्** रोजी **नयाँ पासवर्ड** र **पासवर्ड पुष्टि गर्नुहोस्** मा कम्तीमा आठ character भरेर **पासवर्ड बचत गर्नुहोस्**।
5. अर्को पटक `--generate-token` छोड्नुहोस् र लुपब्याक HTTP मा पासवर्ड प्रयोग गर्नुहोस्। रिमोट HTTPS का लागि [TLS र जोडी](remote-access.md) मिलाउनुहोस्।

bootstrap host कै loopback listener बाट मात्र स्वीकार हुन्छ, LAN client वा Remote Control ingress बाट होइन। setup मा default loopback binding राख्नुहोस्। म्याद सकिएको वा प्रयोग भएको token लाई नयाँ bootstrap start चाहिन्छ। persistent password पहिल्यै भए bootstrap session ले **पासवर्ड परिवर्तन गर्नुहोस्** रोज्न दिन्छ।

`auth.json` app-managed हो; hash हातैले नलेख्नुहोस् वा फाइल सार्वजनिक नगर्नुहोस्। password CLI/environment बाट आए Settings ले बदल्न अस्वीकार गर्छ: विद्यमान managed password प्रयोग गर्न override बिना restart, वा सेट गर्न local bootstrap प्रयोग गर्नुहोस्। अपठनीय वा लेख्न नसकिने auth file लाई OS permission/path मर्मत चाहिन्छ, authentication बन्द होइन।

## browser session र revocation {#sessions}

सर्भर पासवर्ड राखिएको भए पनि डेस्कटप एपले आफ्नै स्थानीय सर्भरमा आफ्नो सत्र नसोधी खोल्छ र नवीकरण गर्छ। मस्यौदा खुलै रहन्छन्। फेरि प्रयास गर्नुअघि कार्यको नतिजा जाँच्नुहोस्। त्यो सर्भर अचानक रोकिएमा, विन्डोले त्यसलाई फेरि सुरु गरेर कुराकानी पुनः अगाडि बढाउँछ।

स्थानीय साइन इनले ब्याकएन्डको मेमोरीमा अपारदर्शी सत्र बनाउँछ र `HttpOnly`, `SameSite=Lax` र `Path=/` सहित `codenomad_session` कुकी (वा सेट गरिएको कुकी नाम) दिन्छ। छुट्टै जोडी बनाइएको उपकरणको कुकीमा `Secure` पनि हुन्छ। स्थानीय कुकी ब्राउजर फेरि सुरु गर्दा पनि सात दिन टिक्छ; ब्याकएन्ड फेरि सुरु हुँदा मेमोरीका सत्र अमान्य हुन्छन्। मागेमा असफल परिवर्तन फेरि नपठाई त्यहीँ पुनः प्रमाणीकरण गर्नुहोस्।

आफैँ साइन आउट गर्दा हालको स्थानीय सत्र रद्द हुन्छ। होस्टमा पासवर्ड सफलतापूर्वक बदलेपछि हालको सत्रसहित त्यस प्रयोगकर्ताका सबै स्थानीय सत्र रद्द हुन्छन्: ब्राउजरमा फेरि साइन इन गर्नुपर्छ, र डेस्कटप विन्डोले आफ्नो सत्र आफैँ फेरि खोल्छ। प्रमाणीकरण भएका अनुरोधबिना 24 घण्टा पुगेपछि वा सिर्जनाको सात दिनपछि सत्रको म्याद सकिन्छ। यी सीमा फेर्न ब्याकएन्ड सुरु गर्नुअघि `CODENOMAD_SESSION_IDLE_SECONDS` र `CODENOMAD_SESSION_ABSOLUTE_SECONDS` लाई धनात्मक पूर्णाङ्क सेकेन्डमा राख्नुहोस्। जोडी बनाइएका उपकरण छुट्टै रद्द हुन्छन्।

प्रत्यक्ष HTTPS का लागि [जोडी बनाइएको ब्राउजर](remote-control.md#direct-https) चाहिन्छ, र ब्राउजरबाट लेख्न मिल्दो HTTPS `Origin` चाहिन्छ। पासवर्ड परिवर्तन, रिमोट कन्ट्रोल व्यवस्थापन र डेस्कटप सञ्झ्याल प्रोक्सीका लागि होस्टको लुपब्याक चलाउनुहोस्। SideCar पृष्ठ र WebSocket ले पनि पूर्वनिर्धारित रूपमा लुपब्याक चलाउँछन्। होस्टको **सेटिङहरू → SideCars** मा **HTTPS मार्फत SideCars खोल्नुहोस्** खोल्दा प्रत्यक्ष HTTPS बाट जोडी बनाइएका ब्राउजरले दुवै चलाउन पाउँछन्। ती प्रयोगकर्तालाई SideCar सेवा चलाउन दिन मिल्छ भने मात्र खोल्नुहोस्। टनेलले SideCar पृष्ठ र WebSocket रोक्छ। जोडी र ओरिजिनको जाँच कायम राख्न [रिभर्स प्रोक्सीलाई HTTPS लिसनरमा जोड्नुहोस्](remote-access.md#upgrading)। लुपब्याक HTTP लिसनरसम्म पुग्ने प्रोक्सीसँग होस्टका अधिकार हुन्छन् र त्यसलाई आफ्नै पहुँच नियन्त्रण चाहिन्छ। सर्भर व्यवस्थापन र सुरक्षित लगइन विवरणका लागि [रिमोट सर्भर बचत गर्नुहोस्](remote-access.md#saved-servers) हेर्नुहोस्।

compromise शङ्का भए:

1. network exposure सीमित गरी host मा नयाँ password सेट, वा runtime secret बदलेर restart गर्नुहोस्।
2. विद्यमान स्थानीय सेसन अमान्य गर्न backend restart गर्नुहोस्। डेस्कटपमा **फाइल → पूर्ण रूपमा बन्द गर्नुहोस्** बाट पुनः सुरु गर्नुहोस्: विन्डो बन्द गर्दा सर्भर चलिरहन्छ।
3. **रिमोट कन्ट्रोल → जोडिएका उपकरणहरू** मा अज्ञात device छुट्टै **हटाउनुहोस्**। सम्पूर्ण मार्ग तुरुन्त काट्न Remote Control रोक्नुहोस्।
4. प्रभावित फाइल, प्रदायक खाता र OpenCode गतिविधि जाँच्नुहोस्। पहुँच काट्नुअघि स्वीकृत कामबाट भएका परिवर्तन हेर्नुहोस्।

३० दिन निष्क्रिय रहेपछि म्याद सकिने र पाँच मिनेटका जोडी लिङ्कबारे [रिमोट कन्ट्रोल](remote-control.md) हेर्नुहोस्। पासवर्ड बदलेपछि वा टनेल बन्द गरेपछि पनि जोडी भएका उपकरणको सूची रहन्छ।

## transport र listener exposure सुरक्षित {#transport}

प्रत्यक्ष रिमोट पहुँचका लागि विश्वसनीय HTTPS प्रयोग गर्नुहोस्। साधारण HTTP लुपब्याकमै सीमित छ; LAN वा VPN का क्लाइन्टले HTTPS मार्फत जोडा बनाउँछन्।

`--dangerously-skip-auth` / `CODENOMAD_SKIP_AUTH` ले loopback HTTP मा मात्र पासवर्ड प्रमाणीकरण छोड्छ। रिभर्स प्रोक्सीमार्फत समेत त्यो listener सम्म पुग्ने जोकोहीले पासवर्डबिना प्रयोग गर्न सक्छ। सबै पहुँच मार्ग सुरक्षित नभएसम्म पासवर्ड प्रमाणीकरण सक्रिय राख्नुहोस्। सिधा HTTPS र OpenTunnel मा अझै जोडी बनाइएको उपकरण चाहिन्छ।

[विश्वसनीय TLS कन्फिगरेसन](remote-access.md#tls) हेर्नुहोस्। प्रमाणपत्रको त्रुटि समाधान गर्न प्रमाणीकरण कहिल्यै बन्द नगर्नुहोस्।

**`--dangerously-skip-auth` नदिएसम्म `CODENOMAD_SKIP_AUTH=false` ले authentication सक्षम नै राख्छ।** `1`, `true`, `yes` वा `on` ले authentication bypass सक्षम गर्छन्; ठूला/साना अक्षर र सुरु तथा अन्त्यका whitespace बेवास्ता गरिन्छन्। `0`, `false`, `no`, `off`, खाली वा whitespace मात्र भएको मान र unset variable ले bypass बन्द नै राख्छन्। अन्य कुनै मानले CLI flag भए पनि server सुरु हुन दिँदैन। flag ले मान्य बन्द मानलाई उछिन्छ; [CLI सन्दर्भ](server.md#cli-reference) हेर्नुहोस्।

## host सीमा बुझ्नुहोस् {#host-boundary}

`--workspace-root` ले खोल्न मिल्ने workspace सीमित गर्छ, र `--unrestricted-root` ले browsing खुकुलो बनाउँछ। कुनै पनि OS jail, container, filesystem sandbox वा authorized native tool ले गर्न सक्ने कामको सीमा होइन। agent, shell command, plugin र MCP tool execution host permission र आफ्नै configured credential मा काम गर्छन्।

[SideCars](browser-sidecars.md) विश्वसनीय थप हुन्। CodeNomad ले आफ्ना sign-in र paired-device cookie SideCar सेवाबाट रोक्छ, तर SideCar पृष्ठ CodeNomad कै origin मा लोड हुन्छ र यसका script ले तपाईंको sign-in भएको session सहित काम गर्न सक्छन्। CodeNomad लाई जत्तिकै विश्वास गर्ने सेवा मात्र दर्ता गर्नुहोस्।

वास्तविक अलगाव चाहिए OS account, container/VM र upstream permission configuration प्रयोग गर्नुहोस्। एउटा ट्याब मात्र देख्ला भन्ने अपेक्षाले device लाई access नदिनुहोस्। server configuration र shared OpenCode service ले अन्य कुराकानी/project प्रभावित गर्न सक्छन्; छुट्टै सीमाका लागि [OpenCode सेटअप](opencode.md), [अनुमति](permissions.md) र [विस्तार](extensions.md) हेर्नुहोस्।

## credential र निदान निजी राख्नुहोस् {#privacy}

provider connection र global conversation storage OpenCode का हुन्। समर्थित usage integration का लागि CodeNomad ले connection metadata र selected credential server-side पढ्छ; browser API ले provider secret मान फर्काउँदैनन्। [प्रदायक](providers.md) हेर्नुहोस्।

| सामग्री | व्यवस्थापन |
| --- | --- |
| password, bootstrap token, pairing link, cookie | issue, screenshot, shell transcript वा साझा log मा कहिल्यै paste नगर्नुहोस्। |
| `auth.json`, `runtime.json`, TLS private key, tunnel identity, configuration secret | OS permission र encrypted backup बाट जोगाउनुहोस्; सहयोगका लागि पूरा directory upload नगर्नुहोस्। |
| कुराकानी पाठ, attachment, workspace path र remote address | साझा गर्नुअघि review/redact; व्यक्ति, project वा infrastructure चिनाउन सक्छन्। |
| provider key र speech credential | अभिप्रेत settings/credential owner मा मात्र भर्नुहोस्; कुन provider ले data पाउँछ जाँच्नुहोस्। [आवाज](voice.md) हेर्नुहोस्। |
| debug/trace log र network capture | आवश्यक मात्र सङ्कलन, स्थानीय निरीक्षण र report अघि redact गर्नुहोस्। downstream tool output secret-free छ नमान्नुहोस्। |

**सेटिङहरू → जानकारी → बग रिपोर्ट गर्नुहोस्** ले listener, address, path, credential वा conversation content पूर्वभरण नगरी सीमित निदान तयार गर्छ। आफूले थपेको सामग्री बुझाउनुअघि समीक्षा गर्नुहोस्। [bug report र source build](support.md#report-a-bug) हेर्नुहोस्।
