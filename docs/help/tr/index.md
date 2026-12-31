# CodeNomad

CodeNomad, OpenCode ajanlarıyla çalışmak için bir uygulamadır. Birkaç projeyi ve konuşmayı yan yana açık tutun: bilgisayarınızda, tarayıcıda veya telefonunuzdan.

[CodeNomad'ı indirin](download.md)

{{tour-video}}

## İlk yanıtınızı alın {#read-this-first}

1. [CodeNomad'ı kurun](install.md) ve açın. OpenCode yoksa **Ayarlar → OpenCode** bölümünden kurun.
2. Boş sekmede **Gözat** altından projenizin klasörünü seçin.
3. **Ayarlar → Sağlayıcılar** bölümünü açın ve [bir model sağlayıcısı bağlayın](providers.md#connect).
4. Projenize dönün, **Yeni Oturum** seçeneğini seçin, ardından mesaj alanının altından bir model seçin.
5. İsteğinizi yazın ve Enter'a basın.

Ajan, açtığınız klasörde çalışır: oradaki dosyaları okuyup değiştirebilir ve komut çalıştırabilir. Düzenlemeleri ve komutları önce sizin onaylamanız için konuşmayı [Denetimli](permissions.md#conversation-mode) moda alın.

## OpenCode'u zaten kullanıyor musunuz? {#from-opencode}

Aynı klasörü açın: konuşmalarınız, sağlayıcılarınız ve yapılandırmanız zaten oradadır. CodeNomad, terminalinizle aynı OpenCode hizmetini kullanır; birinde başlayan konuşma diğerinde devam eder. OpenCode 2.6.7 veya sonrası gerekir. Hangi kurulumun kullanılacağını seçmek için [OpenCode kurulumu](opencode.md) sayfasına bakın.

## Aradığınızı bulun {#explore-by-task}

- **Bir ajanla konuşun**: [konuşmalar, modeller, geri alma ve komutlar](conversations.md)
- **İsteklerini yanıtlayın**: [izinler ve sorular](permissions.md)
- **İşini kontrol edin**: [dosyalar, değişiklikler ve commitler](files.md), [web önizlemesi](browser-sidecars.md)
- **Birkaç ajanı çakışmadan çalıştırın**: [projeler ve worktree'ler](projects.md)
- **Eski konuşmaları bulun veya temizleyin**: [geçmiş](history.md)
- **Model ve araç bağlayın**: [sağlayıcılar](providers.md), [MCP, eklentiler ve beceriler](integrations.md), [uzantılar](extensions.md)
- **Kendinize göre ayarlayın**: [ayarlar](settings.md), [kısayollar](shortcuts.md), [ses](voice.md)
- **Bir sunucuda çalıştırın**: [bağımsız sunucu](server.md), [ağ ve TLS](remote-access.md), [güvenlik](security.md)
- **Bir sorunu çözün**: [sorun giderme](troubleshooting.md), [hata bildirme](support.md)

## Uzun işleri Görevlere devredin {#missions}

Sonucu bir kez anlatın. Bir koordinatör çalışmayı işlere böler, bunları başka ajanlara verir ve size rapor sunar. Bir Görev bir kez, zamanlamayla veya projenizde bir şey değiştiğinde çalışabilir. Bkz. [Görevler](missions.md) ve [Rehberler](playbooks.md).

## Telefonunuzdan çalışmaya devam edin {#phone-access}

Bir QR kodu tarayarak telefonu, tableti veya başka bir bilgisayarı, kendi bilgisayarınızda çalışan CodeNomad'a bağlayın. Konuşmaları takip edebilir, soruları yanıtlayabilir ve yeni istekler gönderebilirsiniz; çalışma ise bilgisayarınızda kalır. Bkz. [Uzaktan Kontrol](remote-control.md) ve [Mobil erişim](mobile.md).

## Uzun geçmişlerde yolunuzu bulun {#large-histories}

Bir konuşmada veya tüm projede söylenen her şeyde arama yapın ve zaman çizelgesiyle istediğiniz noktaya atlayın. Bkz. [Geçmiş](history.md).

## Kapattığınızda neler çalışmaya devam eder {#state-and-scope}

- **Sekme**: konuşmaları devam eder. Onları bulmak için klasörü yeniden açın.
- **Pencere**: konuşmalar, Görevler ve bağlı telefonlar devam eder.
- **Her şey**: CodeNomad sunucusunu da durdurmak için **Ayarlar → Bilgi → Sorun giderme → Sunucuyu durdur** seçeneğini seçin, sonra çıkın. Görevler ve telefon erişimi bir sonraki açılışı bekler. OpenCode çalışmayı sürdürür.

## Nerede kullanacağınızı seçin {#choose-your-client}

- **Masaüstü uygulaması**: projelerinizin bulunduğu bilgisayarda her şeyi yapar.
- **Tarayıcı**: sizin cihazınıza hiçbir şey kurmadan, CodeNomad çalıştıran bir bilgisayara bağlanır.
- **Telefon**: [Android veya iPhone uygulaması](mobile.md) ya da telefonun tarayıcısı; aynı şekilde bağlanır.
