# Projeler ve worktree'ler

- Proje, CodeNomad sekmesinde açtığınız bir klasördür. Konuşmaları o klasördeki dosyaları okur ve değiştirir.
- Worktree, bir Git deposundaki dosyaların kendi klasöründe ve kendi dalında duran ikinci bir kopyasıdır. Farklı worktree'lerdeki konuşmalar birbirinin dosyalarına dokunmadan aynı anda çalışabilir.

## Proje açın {#open-project}

Boş bir sekmede şunlardan birini yapın:

- **Gözat** altında bilgisayarı seçin, bir klasör belirleyin ve **Aç** seçeneğini seçin.
- **Son sekmeler** altından bir proje seçin.
- Bir Git adresinden kopyalamak için **Git Deposunu Klonla** seçeneğini seçin.
- [Klasör olmadan bir şey denemek](#temporary-workspaces) için **Geçici sekme** seçeneğini seçin.

Boş sekme açmak için **+** düğmesini seçin veya Ctrl+N'ye basın (macOS'ta Cmd+N).

**Gözat** altında bir sunucu seçtiğinizde cihazınızın değil, o sunucunun klasörlerini görürsünüz. Bkz. [Uzak bir projeyi sekmede açma](remote-access.md#remote-project-tabs). **Git Deposunu Klonla** ve **Geçici sekme** de bu durumda o sunucuda çalışır.

### Taşınan konuşmayı bulun {#moved-conversation}

Bir ajan konuşmayı açık bir projeye veya o projenin worktree’lerinden birine taşırsa projenin sekmesinde devam etmek için **Konuşmayı aç** seçeneğini kullanın. **Klasör seç** düğmesini görüyorsanız doğrudan hedef klasörü açıp konuşmayı seçin. Taslağınız ve ekleri ilk sekmede kalır.

### Depo klonlayın {#clone-repository}

**Depo URL'si** alanını doldurun, CodeNomad'ın önerdiği **Hedef klasör** yolunu kontrol edin ve **Klonla** seçeneğini seçin.

**Hedef klasör zaten varsa önce onu kaldırın.** seçeneği o klasördeki her şeyi siler. Emin değilseniz kapalı bırakın.

### Son sekmeler hakkında ayrıntılar {#recent-details}

- **Son sekmelerde ara** ada veya yola göre filtreler. Liste son 200 kaydı tutar.
- **Son sekmeler**, bir projeyi açtığınızda, bir konuşmaya geçtiğinizde, yeni bir konuşma oluşturduğunuzda veya mesaj gönderdiğinizde projenin zamanını günceller.
- Zaten açık bir projede ikinci sekme açmak için satırına tıklayın, ilk sekmeye gitmek için **Aç** seçeneğini seçin.
- **Başka bir pencerede açık**, projenin bu pencerenin dışında da açık olduğu anlamına gelir.
- **Proje işlemleri**, **Workspace'i yeniden adlandır** ve **Son kullanılanlardan kaldır** seçeneklerini sunar. Kaldırmak hiçbir dosyayı veya konuşmayı silmez.

## Yeni sekme başlatıcısını kullanın {#new-instance-launcher}

Sekmenizden ayrılmadan son bir projeyi veya bir SideCar'ı açmak için **+** düğmesine sağ tıklayın, uzun basın veya köşesindeki küçük oka tıklayın. Klavyeden **+** düğmesine odaklanıp Alt+Aşağı ok tuşlarına basın. Filtrelemek için yazın, ok tuşlarını ve ardından Enter'ı kullanın. Esc başlatıcıyı kapatır. Kayıtlı bir sunucunun sekmesinde, o sunucunun projelerini ve SideCar'larını listeler ve orada açar.

## Her konuşmaya kendi worktree'sini verin {#select-create-worktree}

İki ajanın aynı depoyu değiştirmesine izin vermeden önce bunu yapın.

1. **Yeni Oturum** seçeneğini seçin.
2. Mesaj alanının yanındaki worktree seçicisini açın. **Çalışma alanı** asıl klasörünüzdür.
3. **+ Worktree oluştur** seçeneğini seçin, bir **Ad** girin, ardından **Worktree oluştur ve kullan** seçeneğini seçin.
4. İsteğinizi gönderin. Paralel yürüyen her iş için yineleyin.

Var olan bir worktree'yi kullanmak için aynı listeden seçin.

### Ayrıntılar ve sınırlar {#worktree-details}

- Ad aynı zamanda dalın adıdır. Yeni dal, konuşmanın mevcut worktree'sindeki son commitinden başlar; bu yüzden depoda en az bir commit olmalıdır. Var olan bir dal, başka yerde checkout edilmemişse olduğu gibi kullanılır.
- Commit edilmemiş değişiklikler yerinde kalır; yeni worktree bunları almaz.
- Yeni worktree'ler depo içinde `.codenomad/worktrees` klasörüne konur.
- Bir konuşma, alt oturumlarıyla birlikte ve yalnızca hiçbiri çalışmıyorken taşınır.
- Projeniz bir deponun içindeki bir klasörse, worktree oluşturmadan önce Git'in o klasörü izliyor olması gerekir.
- [Dosyalar](files.md#browse-workspace) bölümündeki **İncelenecek worktree**, yalnızca ne okuduğunuzu değiştirir; konuşmanın nerede çalıştığını değiştirmez.

## Bir worktree'yi kaldırın {#remove-worktree}

1. Worktree seçicisinde ilgili satırda **Worktree sil** seçeneğini seçin.
2. Yerel değişiklikleri kaybetmeyi kabul etmiyorsanız **Zorla sil (yerel değişiklikleri at)** seçeneğini kapalı bırakın.
3. Onaylayın.

Klasör, `.env` gibi Git'in yok saydığı dosyalar dahil silinir ve geri alınamaz. Konuşmaları **Çalışma alanı**'na geri döner.

Worktree'de commit edilmemiş değişiklikler varsa (zorlanmadıkça), çalışan bir konuşma veya terminal varsa ya da başka bir sekmede açıksa silme reddedilir. Bir program hâlâ klasörü kullanıyorsa düzenleyicileri, terminalleri ve dosya izleyicileri kapatıp yeniden deneyin. **Temizlenmiş sürümü kopyala**, hatayı paylaşmanız için kopyalar; önce okuyun.

## Proje sekmesini kapatın {#close-stop}

Sekmenin kapatma düğmesini seçin veya Ctrl+W'ye basın (macOS'ta Cmd+W). Konuşmalarınız çalışmayı sürdürür ve dosyalarınız kalır. Onları bulmak için klasörü yeniden açın. Bir ajanı durdurmak için konuşmasında **Oturumu durdur** seçeneğini kullanın.

Klasörü aynı pencerede yeniden açtığınızda gönderilmemiş metin ve ekler geri gelir. Bu, son kapatılan 16 proje için geçerlidir.

## Uzak sekmeleri geri yükleyin {#restore-remote-tabs}

**Önceki durumu geri yükle** açıkken diğer sunuculardaki sekmeler taslaklarınızla birlikte geri gelir.

- Sunucu yanıt vermezse sekmesi bekler. Sunucu döndüğünde **Yeniden dene** seçeneğini seçin.
- Eşleştirmenin süresi dolduysa **Yeni eşleştirme bağlantısı** alanına yeni bağlantıyı yapıştırıp **Bağlan** seçeneğini seçin.
- **Sunucu bulunamadı**, kayıtlı sunucunun artık olmadığı anlamına gelir.

Bir şeyi yeniden göndermeden önce konuşmayı kontrol edin: ilk seferde ulaşmış olabilir.

## Geçici sekmeler {#temporary-workspaces}

CodeNomad'ın oluşturduğu, Git içermeyen boş bir klasörde çalışmak için **Geçici sekme** seçeneğini seçin. Kapatırken şunlardan birini seçin:

| Seçim | Ne olur |
| --- | --- |
| **Sakla** | Klasör ve konuşmalar kalır, proje **Son sekmeler** listesine katılır. |
| **At** | Konuşmaları, dosyaları ve taslakları silinir. Geri alınamaz. |
| **İptal** | Sekme açık kalır. |

Hiç kullanmadığınız geçici sekme sorulmadan atılır. Sekme menüsündeki **Proje olarak sakla** onu istediğiniz zaman saklar. Bir konuşma çalışıyorken veya klasör başka yerde açıkken **At** reddedilir.

## Git'i başlatın veya Git olmadan çalışın {#initialize-git}

Git olmadan veya depo olmayan bir klasörde de ajanlarla konuşabilir, dosya okuyup düzenleyebilirsiniz. Worktree'ler, değişiklikler ve commitler için ikisi de gerekir: bkz. [Git'i başlatma](files.md#initialize-git).
