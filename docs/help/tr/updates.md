# Güncellemeler

CodeNomad'ı uygulamadan güncelleyin ve eski bir sürümden gelirken nelerin değiştiğini öğrenin.

## Masaüstü veya Android kurulumunu güncelleyin {#desktop-update}

1. Her penceredeki çalışmanızı kaydedin.
2. **Ayarlar → Bilgi → Güncellemeler** seçeneğini veya masaüstünde **Yardım → Güncellemeleri denetle…** seçeneğini seçin.
3. Sunulan sürümü inceleyin, sonra **Yükle ve yeniden başlat** seçeneğini seçin.

Android'de ilk seferde, Android'in açtığı sayfada CodeNomad'ın uygulama yüklemesine izin verin. Uygulama kapandığında yeniden açın.

Masaüstü güncellemesi tüm pencereleri kapatır ve CodeNomad sunucusunu yeniden başlatır. OpenCode çalışmaya devam eder.

### Başka bir bilgisayarı güncelleyin {#remote-update}

O bilgisayarda CodeNomad’ı açık bırakın. Eşleştirilen cihazda **Ayarlar → Bilgi** bölümünü açın. **Sunucu** görünüyorsa bilgisayarı seçin. Adını ve önerilen sürümü kontrol edip **CodeNomad’ı güncelle** seçeneğine dokunun. Bilgisayardaki uygulama yeniden başlarken bağlantı kısa süreliğine kesilir.

Bağlantı yavaşsa bilgisayarın indirmeyi tamamlamasını bekleyin. Bağlantı kesilirse yeniden denemeden önce yüklü sürümü kontrol edin.

### Ayrıntılar ve sınırlar {#update-details}

- CodeNomad yüklediğinin imzasını kontrol eder.
- Güncellemeyi kendisi yükleyemiyorsa **Güncellemeyi indir** sürüm sayfasını açar; Android'de bu **APK’yı indir** olur.
- iPhone ve iPad'de uygulama, seçili kanaldaki imzasız IPA içeren sürümleri denetler ve elle kurulum için sürüm sayfasını açar.
- Linux'ta AppImage ve klasörü yazılabilir olmalı, sembolik bağlantı olmamalıdır.

### Güncelleme denetimi ne gönderir {#update-privacy}

CodeNomad başlarken, sonra da günde en fazla bir kez, yeni sürümü `updates.neuralnomadsai.org` üzerinden arar. Bu, Cloudflare'de barındırılan bir NeuralNomadsAI hizmetidir. CodeNomad sürümünü, güncelleme akışını, işletim sistemini ve isteğin uygulamadan mı sunucudan mı geldiğini gönderir. Bunlar yalnızca kullanılan sürümleri saymak içindir: kimlik, çerez, proje veya konuşma gönderilmez ve hizmet IP adresinizi kaydetmez; Cloudflare bunu her web sitesinde olduğu gibi görür. Diğer denetimler ve hizmet yanıt vermezse bu denetim doğrudan GitHub'a gider.

## Güncelleme kanalını seçin {#feed}

**Ayarlar → Bilgi → Güncellemeler** bölümünde **Güncelleme akışı** alanını **Kararlı sürümler**, **Önizleme ve kararlı sürümler** veya **Alfa sürümler (Rune)** olarak ayarlayın, sonra **Yenile** seçeneğini seçin. Verileriniz değişmez.

Seçim yapmazsanız kurduğunuz sürümün kanalını izlersiniz. Önizleme ve alfa sürümleri test içindir ve sizinkinden daha düşük bir sürüm numarasıyla sunulabilir: önce sürüm notlarını okuyun ve önemli taslakları kaydedin.

## CodeNomad 2.0.x'ten güncelleme {#from-2-0}

CodeNomad 2.1, OpenCode'da eklenti gerektirmez. Eski sürümlerin kurduğu eklentiyi kaldırır ve [Görevlerinizi](missions.md#lifetime) bir kez ve kalıcı olarak CodeNomad sunucusuna taşır.

Sunucular dahil, hâlâ çalışan her CodeNomad 2.0.x'i durdurun: o zamana kadar Görevler taşınmaz ve eklenti kalır.

2.0.x'e geri dönerseniz:

- O sürüm, Görevleri güncelleme anındaki hâliyle, duraklatılmış olarak gösterir: istediklerinizi sürdürün. 2.1'de yaptıkları geri taşınmaz.
- 2.1'de bir ses sağlayıcısını düzenlediğinizde veya başkasını seçtiğinizde, aynı yapılandırmayı kullanan eski bir CodeNomad artık ses anahtarlarınızı ve modellerinizi bulamaz.

## Bağımsız sunucuyu güncelleyin {#standalone-update}

Sunucuyu durdurun, `codenomad-rs upgrade` komutunu çalıştırın, sonra aynı seçeneklerle yeniden başlatın. Kanallar ve sınırlar için [Bağımsız sunucuyu güncelleme](server.md#maintenance) bölümüne bakın. Sunucu kendini uygulamadan güncelleyebildiğinde **Ayarlar → Bilgi** altında **Sunucuyu güncelle** görünür.

## OpenCode bakımını ayrı tutun {#opencode-separate}

CodeNomad'ı güncellemek OpenCode'u güncellemez, yeniden başlatmaz veya yeniden yüklemez. Bkz. [Güncelleyin, yeniden başlatın veya yeniden yükleyin](opencode.md#maintenance). Yeniden başlattıktan sonra bir şeyi tekrar göndermeden önce konuşmayı kontrol edin.
