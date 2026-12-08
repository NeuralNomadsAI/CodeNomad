# प्रमाणीकरण र सुरक्षा

CodeNomad पहुँचले OpenCode मार्फत backend host मा काम चलाउन सक्छ। server password, browser session र paired device लाई शक्तिशाली credential मान्नुहोस्। CodeNomad multi-tenant execution sandbox होइन।

## server प्रमाणीकरण रोज्नुहोस् {#authentication}

| विधि | आयु र दायरा |
| --- | --- |
| `--password` वा `CODENOMAD_SERVER_PASSWORD` | त्यस backend process को runtime override। हरेक start मा फेरि दिनुपर्छ; स्थायी रूपमा बचत हुँदैन। managed password file override गर्छ। |
| Settings बाट password | सक्रिय configuration YAML छेउ `auth.json` मा salted scrypt hash बचत गर्छ। runtime override नभएका पछिल्ला start मा प्रयोग हुन्छ। |
| `--generate-token` | local, one-time bootstrap सक्षम; छापिएको token 60 सेकेन्ड चल्छ। reusable API token वा Remote Control link होइन। |
| Remote Control pairing | host बाट व्यवस्थित छुट्टै device-cookie authentication; [Remote Control](remote-control.md) हेर्नुहोस्। |

default username `codenomad` हो। सुरक्षित auth file ले username राख्छ; `--username` मात्र बदल्दा त्यस identity को नाम बदलिँदैन। configured password, bootstrap mode वा स्पष्ट skipped authentication नभए server startup अस्वीकार हुन्छ।

command argument वा shell history मा password राख्नुभन्दा सुरक्षित environment/service secret प्रयोग गर्नुहोस्। process environment वा configuration directory हेर्न सक्ने व्यक्तिले deployment compromise गर्न सक्छ।

## स्थायी password bootstrap {#bootstrap}

1. runtime password override बिना स्थानीय start गर्नुहोस्। पहिले certificate setup नगरी loopback bootstrap का लागि `codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token` प्रयोग गर्नुहोस्।
2. backend machine मा छापिएको **Local Connection URL** को `/auth/token` खोलेर `CODENOMAD_BOOTSTRAP_TOKEN:` पछि छापिएको मान बुझाउनुहोस्। त्यो output नबाँड्नुहोस्।
3. **सेटिङहरू → रिमोट पहुँच → प्रत्यक्ष पहुँच (स्थानीय नेटवर्क, उन्नत) → सर्भर पासवर्ड** खोल्नुहोस्।
4. **पासवर्ड सेट गर्नुहोस्** रोजी **नयाँ पासवर्ड** र **पासवर्ड पुष्टि गर्नुहोस्** मा कम्तीमा आठ character भरेर **पासवर्ड बचत गर्नुहोस्**।
5. अर्को पटक सुरु गर्दा `--generate-token` नराख्नुहोस् र loopback मा बचत गरिएको पासवर्ड प्रयोग गर्नुहोस्। टाढाबाट पहुँच गर्न [विश्वसनीय HTTPS](remote-access.md) कन्फिगर गरी उपकरण जोडी बनाउनुहोस्।

bootstrap host कै loopback listener बाट मात्र स्वीकार हुन्छ, LAN client वा Remote Control ingress बाट होइन। setup मा default loopback binding राख्नुहोस्। म्याद सकिएको वा प्रयोग भएको token लाई नयाँ bootstrap start चाहिन्छ। persistent password पहिल्यै भए bootstrap session ले **पासवर्ड परिवर्तन गर्नुहोस्** रोज्न दिन्छ।

`auth.json` app-managed हो; hash हातैले नलेख्नुहोस् वा फाइल सार्वजनिक नगर्नुहोस्। password CLI/environment बाट आए Settings ले बदल्न अस्वीकार गर्छ: विद्यमान managed password प्रयोग गर्न override बिना restart, वा सेट गर्न local bootstrap प्रयोग गर्नुहोस्। अपठनीय वा लेख्न नसकिने auth file लाई OS permission/path मर्मत चाहिन्छ, authentication बन्द होइन।

## browser session र revocation {#sessions}

डेस्कटप एपले स्थानीय सर्भर पासवर्डबिना सुरु गरेको भए एपले म्याद सकिएको सेसन त्यहीँ नवीकरण गर्छ। मस्यौदा खुलै रहन्छन् र असफल कार्य दोहोरिँदैनन्। साइन आउट गरेपछि वा सेसन रद्द गरेपछि नवीकरण हुँदैन।

पासवर्डबाट sign-in गर्दा ब्याकएन्डको मेमोरीमा अपारदर्शी सत्र र `codenomad_session` cookie (वा कन्फिगर गरिएको नाम) बन्छ। cookie `HttpOnly`, `SameSite=Lax` र `/` दायराका हुन्छन्। ब्राउजर फेरि खोल्दा पनि cookie सात दिनसम्म रहन्छ; ब्याकएन्ड पुनः सुरु हुँदा मेमोरीका सत्रहरू अमान्य हुन्छन्। माग्दा असफल परिवर्तन फेरि पठाउनुको सट्टा त्यहीँ पुनः प्रमाणीकरण गर्नुहोस्।

logout ले हालको direct session रद्द गर्छ। host मा password सफलतापूर्वक बदल्दा त्यस प्रयोगकर्ताका सबै direct session, हालको समेत, रद्द हुन्छन्; फेरि sign-in गर्नुहोस्। authenticated request नभएको 24 घण्टा वा सिर्जनादेखि सात दिनमा session म्याद सकिन्छ। सीमा बदल्न backend सुरु गर्नुअघि `CODENOMAD_SESSION_IDLE_SECONDS` र `CODENOMAD_SESSION_ABSOLUTE_SECONDS` धनात्मक पूर्णाङ्क सेकेन्डमा सेट गर्नुहोस्। Remote Control device छुट्टै रद्द गरिन्छन्।

HTTPS listener का लागि जोडी बनाइएको उपकरण चाहिन्छ। ब्राउजरबाट परिवर्तन गर्ने अनुरोधमा मागिएको HTTPS होस्ट र पोर्टसँग मिल्ने `Origin` चाहिन्छ; `Referer` पठाइएको छ भने त्यो पनि मिल्नुपर्छ। [अनुमति प्राप्त ओरिजिनहरू](remote-access.md#upgrading) बाट रिभर्स प्रोक्सी र DNS उपनामका HTTPS होस्टनाम थपिन्छन्। सबैमा उही उपकरण प्रमाणीकरण र होस्टमा सीमित नियमहरू लागू हुन्छन्। फर्वार्डिङ हेडरले अधिकार दिँदैनन्।

compromise शङ्का भए:

1. network exposure सीमित गरी host मा नयाँ password सेट, वा runtime secret बदलेर restart गर्नुहोस्।
2. विद्यमान direct session अमान्य गर्न backend restart गर्नुहोस्।
3. **रिमोट कन्ट्रोल → जोडिएका उपकरणहरू** मा अज्ञात device छुट्टै **हटाउनुहोस्**। सम्पूर्ण मार्ग तुरुन्त काट्न Remote Control रोक्नुहोस्।
4. प्रभावित file, provider account र native OpenCode गतिविधि समीक्षा गर्नुहोस्। पहुँच रोक्नु admitted काम rollback होइन।

छुट्टै 30-दिन inactivity expiry र पाँच-मिनेट pairing link का लागि [Remote Control](remote-control.md) हेर्नुहोस्। password change device revocation होइन, tunnel stop device deletion होइन।

## transport र listener exposure सुरक्षित {#transport}

प्रत्यक्ष रिमोट पहुँचमा विश्वसनीय HTTPS प्रयोग गर्नुहोस्। Rust सर्भरले HTTP का लागि `127.0.0.1` मा सुन्छ। TLS रिभर्स प्रोक्सीमा टर्मिनेट भए [ब्याकएन्ड जडानमा पनि HTTPS प्रयोग गर्नुहोस्](remote-access.md#upgrading)।

`--dangerously-skip-auth` / `CODENOMAD_SKIP_AUTH` ले स्थानीय listener मा पासवर्ड प्रमाणीकरण असक्षम गर्छ। HTTPS listener र रिमोट कन्ट्रोलमा अझै जोडी बनाइएको उपकरण चाहिन्छ। स्थानीय listener मा जोडिएको प्रोक्सीले आफ्ना क्लाइन्टलाई पनि त्यो पहुँच दिन्छ।

[TLS प्रक्रिया](remote-access.md#tls) हेर्नुहोस्। प्रमाणित हुन सकेन भने प्रमाणपत्रको नाम, म्याद र CA माथिको विश्वास जाँच्नुहोस्।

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
| `auth.json`, TLS private key, tunnel identity, configuration secret | OS permission र encrypted backup बाट जोगाउनुहोस्; सहयोगका लागि पूरा directory upload नगर्नुहोस्। |
| कुराकानी पाठ, attachment, workspace path र remote address | साझा गर्नुअघि review/redact; व्यक्ति, project वा infrastructure चिनाउन सक्छन्। |
| provider key र speech credential | अभिप्रेत settings/credential owner मा मात्र भर्नुहोस्; कुन provider ले data पाउँछ जाँच्नुहोस्। [आवाज](voice.md) हेर्नुहोस्। |
| debug/trace log र network capture | आवश्यक मात्र सङ्कलन, स्थानीय निरीक्षण र report अघि redact गर्नुहोस्। downstream tool output secret-free छ नमान्नुहोस्। |

**सेटिङहरू → जानकारी → बग रिपोर्ट गर्नुहोस्** ले listener, address, path, credential वा conversation content पूर्वभरण नगरी सीमित निदान तयार गर्छ। आफूले थपेको सामग्री बुझाउनुअघि समीक्षा गर्नुहोस्। [bug report र source build](support.md#report-a-bug) हेर्नुहोस्।
