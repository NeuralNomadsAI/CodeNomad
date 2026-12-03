# Mises à jour

## Choisir le flux de versions {#feed}

1. Ouvrez **Paramètres → Info → Mises à jour**.
2. Réglez **Flux de mises à jour** sur **Versions stables**, **Préversions et versions stables** ou **Versions alpha (Rune)**.
3. Choisissez **Actualiser** pour rechercher les mises à jour et examinez la version proposée avant d’accepter une installation.

Le flux change seulement les versions proposées. Les profils de données de bureau, brouillons, fenêtres, sessions OpenCode et la configuration du service restent inchangés. Sans sélection explicite, les builds `-alpha` utilisent alpha par défaut, les builds `-dev` utilisent les préversions et les autres builds utilisent les versions stables.

Stable sélectionne la dernière version finale portant `latest-rune.json`. Les flux préversion et alpha suivent l’ordre de publication car les préversions peuvent partager un numéro de version de base ; les rétrogradations sont refusées. Les paquets de préversion sont destinés aux tests ; lisez les notes de version et protégez les brouillons importants avant de redémarrer.

## Mettre à jour une installation de bureau ou Android {#desktop-update}

1. Sur ordinateur, utilisez **Aide → Rechercher des mises à jour…**, la notification de mise à jour ou **Paramètres → Info → Mises à jour**. Sur Android, ouvrez **Paramètres → Info → Mises à jour** ou suivez la notification de mise à jour dans l’application.
2. Sur une installation de bureau admissible, examinez la proposition vérifiée et choisissez explicitement **Installer et redémarrer**.
3. Sur Android, choisissez **Installer et redémarrer**. La première fois, autorisez CodeNomad à installer des applications dans la page de réglages qu’Android ouvre. Sur Android 12 et versions ultérieures, les mises à jour s’installent ensuite généralement sans confirmation ; l’application se ferme et vous la rouvrez.
4. Enregistrez le travail important de chaque fenêtre avant installation/redémarrage, puis vérifiez **Paramètres → Info** après relancement.

| Installation | Comportement de mise à jour dans l’application |
| --- | --- |
| Windows x64 (`codenomad-rune-setup.exe`) | Télécharge l’installateur de la version, vérifie SHA-256 et sa signature Ed25519 minisign, puis exécute l’installateur préparé en mode silencieux (`--silent --launch`) pour remplacer et relancer l’application. |
| macOS Apple Silicon / Intel (paquet `.app`) | Télécharge et vérifie l’archive `.app.tar.gz` signée, remplace de manière atomique le paquet `.app` accessible en écriture et relance. |
| AppImage Linux x64 / arm64 | Nécessite un fichier `$APPIMAGE` accessible en écriture et une clé de mise à jour intégrée ; télécharge et vérifie l’`.AppImage` signée, la remplace de manière atomique et relance. |
| APK Android `arm64` | Vérifie `latest-rune.json` et sa signature Ed25519 minisign (`latest-rune.json.sig`), puis propose **Installer et redémarrer** : l’application télécharge l’APK, vérifie sa signature et son SHA-256, puis l’installe par-dessus elle-même. |
| Binaire non installé, emplacement en lecture seule, build non signé/sans clé ou navigateur | Affiche **Télécharger la mise à jour** (ouvre la page de version) au lieu d’installer dans l’application. |

Dans **Paramètres → Info → Mises à jour**, les installations de bureau admissibles et Android affichent **Installer et redémarrer** lorsqu’une version vérifiée est disponible, et le navigateur ou les builds non admissibles affichent **Télécharger la mise à jour**. **Aide → Rechercher des mises à jour…** exécute la vérification native des mises à jour et vous avertit lorsqu’une mise à jour est prête.

Chaque mise à jour de bureau et Android vérifie `latest-rune.json` et les signatures Ed25519 minisign (ainsi que le SHA-256 de la charge utile lorsqu’il est indiqué) avant d’installer ou de télécharger. Les signatures de mise à jour sont distinctes des garanties de signature de code ou de notarisation du système.

L’installation sur ordinateur enregistre l’état des fenêtres, ferme toutes les fenêtres du profil et arrête le backend local détenu `codenomad-rs` avant de remplacer et redémarrer l’application. Le démon OpenCode détenu indépendamment n’est pas arrêté. Fermer CodeNomad interrompt malgré tout les fonctions dépendantes du backend jusqu’à son retour ; une session OpenCode qui continue ne garantit pas des services d’interface ininterrompus.

## Mettre à jour un serveur autonome {#standalone-update}

1. Identifiez comment vous exécutez `codenomad-rs` (binaire publié ou compilation depuis les sources) et enregistrez le travail dépendant de ce backend.
2. Arrêtez le processus `codenomad-rs` en cours via sa commande normale de processus ou de service.
3. Remplacez le binaire `codenomad-rs` et son paquet frère `public/` d’interface WebAssembly (ou recompilez-les depuis les sources ; voir [Compiler depuis les sources](support.md#build-from-source)).
4. Redémarrez `codenomad-rs` avec le même chemin `--config` et les mêmes options d’authentification et TLS ; voir [Serveur autonome](server.md).

Sélectionner un **Flux de mises à jour** dans les paramètres change uniquement les versions proposées ; cela ne remplace pas un binaire de serveur autonome et ne redémarre pas un processus actif.

## Garder la maintenance OpenCode séparée {#opencode-separate}

Mettre à jour CodeNomad n’est pas mettre à jour la CLI OpenCode sélectionnée. Mettre à jour cette CLI n’est pas redémarrer le démon partagé actif. Recharger la configuration native est une autre opération explicite, avec ses propres effets sur les Locations chargées et les demandes.

Les builds de bureau intègrent `codenomad-rune`, le backend natif `codenomad-rs` et le paquet d’interface WebAssembly ; aucun environnement Node.js ou npm n’est embarqué ni requis. Les outils système, la WebView de plateforme (WebView2, WKWebView ou WebKitGTK) et le service OpenCode sont gérés indépendamment.

Utilisez **Paramètres → OpenCode** pour sélectionner l’environnement d’exécution, installer/mettre à jour et commander explicitement le service. Consultez [Configuration d’OpenCode](opencode.md) avant de redémarrer ou recharger, surtout si d’autres fenêtres/utilisateurs ou Missions partagent le démon. Ne répétez jamais un prompt ou une modification incertaine simplement parce qu’une mise à jour/reconnexion s’est terminée.
