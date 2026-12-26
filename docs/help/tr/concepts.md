# CodeNomad nedir

CodeNomad, kodlama ajanlarını çalıştırmak için bir uygulamadır: her projedeki tüm ajanları bilgisayarınızdan veya telefonunuzdan görürsünüz. Ajanları [OpenCode](https://opencode.ai/v2/docs/) çalıştırır; CodeNomad ise onlarla çalışacağınız yeri sunar.

## CodeNomad ve OpenCode {#codenomad-and-opencode}

| | Ne yapar |
| --- | --- |
| **OpenCode** | Ajanları çalıştırır: modelle konuşur, dosyaları okuyup değiştirir, komut çalıştırır, konuşmaları ve sağlayıcı girişlerini saklar. |
| **CodeNomad sunucusu** | Uygulamayı OpenCode'a bağlar. Ayrıca Görevleri yürütür, telefonunuzdan erişimi açar ve sohbet uygulamalarınızı bağlar. Masaüstü uygulaması bunu içerir. |
| **CodeNomad uygulaması** | Masaüstünde, tarayıcıda veya telefonda gördüğünüz şey. |

Konuşmaları OpenCode sakladığı için CodeNomad'da ve terminalinizde aynı konuşmaları bulursunuz. Proje dosyalarınız, CodeNomad sunucusunu çalıştıran bilgisayarda kalır. Seçtiğiniz model sağlayıcısı, tek başına OpenCode'da olduğu gibi, ajanın ona gönderdiklerini alır. Bağladığınız bir sohbet uygulaması veya ses sağlayıcısı, içinden geçenleri alır.

## Bilmeniz gereken dört kavram {#four-words}

{{concept-map}}

### Proje {#project}

CodeNomad sekmesinde açtığınız bir klasör. Başka bilgisayarlardakiler dahil birkaçını açık tutabilirsiniz. Bkz. [Projeler](projects.md).

### Konuşma {#conversation}

Bir ajandan bir şey istediğiniz ve çalışmasını takip ettiğiniz yer. Kendi ajanı, modeli ve taslağı vardır ve tek bir klasörde çalışır. Uygulama buna oturum da der. Ajan işin bir kısmını başka bir ajana verdiğinde, o ajan konuşmanın altında görünen bir alt oturum alır. Bkz. [Konuşmalar](conversations.md).

### Worktree {#worktree}

Bir Git deposundaki dosyaların, kendi klasöründe ve kendi dalında duran ikinci bir kopyası. Her konuşmaya bir tane verin; iki ajan birbirinin yoluna çıkmadan aynı projeyi değiştirebilsin. Sonra her zamanki gibi inceleyip birleştirirsiniz. Bkz. [Her konuşmaya kendi worktree'sini verin](projects.md#select-create-worktree).

### Görev {#mission}

Birden fazla ajan gerektiren bir hedef. Bir koordinatör onu işlere böler, dağıtır ve size rapor verir. Bir Görev hemen, zamanlamayla veya bir şey değiştiğinde başlayabilir. Bkz. [Görevler](missions.md).

## Hangisine ihtiyacım var? {#choose}

| Yapmak istediğiniz | Kullanın |
| --- | --- |
| Bir soru sormak veya tek bir şeyi değiştirmek | Bir konuşma |
| Aynı depoda iki işi aynı anda yapmak | Her biri kendi worktree'sinde iki konuşma |
| Bir hedefi devredip sonuç hazır olunca dönmek | Bir Görev |
| Yalnızca gerektiğinde size sorulması | [Doğrudan](direct.md) veya [telefonunuz](remote-control.md) |

Hazır mısınız? [İlk yanıtınızı alın](index.md#read-this-first).
