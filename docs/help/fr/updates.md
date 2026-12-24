# Mises à jour

## Choisir le flux de versions {#feed}

1. Ouvrez **Paramètres → Info → Mises à jour**.
2. Réglez **Flux de mises à jour** sur **Versions stables**, **Préversions et versions stables** ou **Versions alpha (Rune)**.
3. Choisissez **Actualiser** pour rechercher les mises à jour et examinez la version proposée avant d’accepter une installation.

Le flux change seulement les versions proposées. Les profils de données de bureau, brouillons, fenêtres, sessions OpenCode et la configuration du service restent inchangés. Sans sélection explicite, les builds `-alpha` utilisent alpha par défaut, les builds `-dev` utilisent les préversions et les autres builds utilisent les versions stables.

Le canal stable sélectionne la dernière version finale avec `latest-rune.json` et refuse une version sémantique inférieure. Les canaux de préversion et alpha utilisent l’heure de publication si elle est connue ; une publication plus récente peut donc proposer un numéro de version inférieur. Consultez les notes de version et protégez les brouillons importants avant de redémarrer.

## Mettre à jour une installation de bureau ou Android {#desktop-update}

1. Sur ordinateur, utilisez **Aide → Rechercher des mises à jour…**, la notification de mise à jour ou **Paramètres → Info → Mises à jour**. Sur Android, ouvrez **Paramètres → Info → Mises à jour** ou suivez la notification de mise à jour dans l’application.
2. Sur une installation de bureau admissible, examinez la proposition vérifiée et choisissez explicitement **Installer et redémarrer**.
3. Sur Android, choisissez **Installer et redémarrer**. La première fois, autorisez CodeNomad à installer des applications dans la page de réglages qu’Android ouvre. Sur Android 12 et versions ultérieures, les mises à jour s’installent ensuite généralement sans confirmation ; l’application se ferme et vous la rouvrez.
4. Enregistrez le travail important de chaque fenêtre avant installation/redémarrage, puis vérifiez **Paramètres → Info** après relancement.

| Installation | Comportement de mise à jour dans l’application |
| --- | --- |
| Windows x64 (`CodeNomad-windows-x64-<version>-setup.exe`) | Vérifie la signature de l’installateur et le SHA-256 s’il est fourni, puis lance l’installation pour remplacer et relancer l’application. |
| macOS Apple Silicon / Intel (paquet `.app`) | Télécharge et vérifie l’archive `.app.tar.gz` signée, remplace de manière atomique le paquet `.app` accessible en écriture et relance. |
| AppImage Linux x64 / arm64 | Nécessite une clé de mise à jour intégrée et un fichier ordinaire désigné par `$APPIMAGE` dans un répertoire parent accessible en écriture. Le fichier et son répertoire parent doivent être des entrées réelles, sans lien symbolique. L’outil télécharge et vérifie l’`.AppImage` signé, le remplace de façon atomique et relance l’application. |
| APK Android `arm64` | Vérifie `latest-rune.json` et sa signature Ed25519 minisign (`latest-rune.json.sig`), puis propose **Installer et redémarrer** : l’application télécharge l’APK, vérifie sa signature et son SHA-256, puis l’installe par-dessus elle-même. |
| Téléchargement manuel | Sur Android, utilisez **Télécharger l’APK** lorsque ce bouton apparaît. Sur ordinateur et dans le navigateur, **Télécharger la mise à jour** ouvre la page de publication. |

Dans **Paramètres → Info → Mises à jour**, les installations de bureau compatibles et Android affichent **Installer et redémarrer** si une version vérifiée est disponible. **Aide → Rechercher des mises à jour…** lance la vérification sur ordinateur et vous informe lorsqu’une mise à jour est prête.

L’installation intégrée vérifie la signature du fichier et son SHA-256 si fourni. Les versions stables et Android exigent aussi la signature détachée de `latest-rune.json` et un SHA-256 du fichier. Sur ordinateur, une version sans clé de mise à jour peut proposer **Télécharger la mise à jour**, qui ouvre la page de publication sans vérifier le manifeste.

L’installation sur ordinateur enregistre l’état des fenêtres, ferme celles du profil et arrête le serveur local `codenomad-rs` avant de remplacer et relancer l’application. Le service OpenCode partagé reste actif ; les fonctions qui dépendent du serveur CodeNomad reprennent au retour de l’application.

## Passer de CodeNomad 2.0.x à 2.1 {#from-2-0}

CodeNomad 2.1 n’a besoin d’aucun plugin dans OpenCode. Il retire une seule fois celui qu’installaient les versions précédentes et déplace vos Missions vers le serveur CodeNomad.

Arrêtez tous les CodeNomad 2.0.x encore en marche, serveurs compris : tant qu’il en reste un, les Missions ne sont pas déplacées et le plugin reste en place. Si vous revenez à la 2.0.x, elle affiche les Missions dans l’état où elles étaient au moment de la mise à jour, en pause : reprenez celles que vous voulez. Ce qu’elles ont fait en 2.1 n’y est pas reporté. Voir [Missions](missions.md#lifetime).

## Mettre à jour un serveur autonome {#standalone-update}

1. Identifiez comment vous exécutez `codenomad-rs` (binaire publié ou compilation depuis les sources) et enregistrez le travail dépendant de ce backend.
2. Arrêtez le processus `codenomad-rs` en cours via sa commande normale de processus ou de service.
3. Remplacez le binaire `codenomad-rs` et le dossier voisin `public/` avec les fichiers de la même archive du serveur. Pour une compilation locale, voir [Compiler depuis les sources](support.md#build-from-source).
4. Redémarrez `codenomad-rs` avec le même chemin `--config` et les mêmes options d’authentification et TLS ; voir [Serveur autonome](server.md).

Sur une installation autonome compatible, `codenomad-rs --upgrade` remplace le binaire et l’interface web. Il prend le canal indiqué en argument, puis `CODENOMAD_UPDATE_FEED`, puis une valeur par défaut adaptée à la version installée. **Flux de mises à jour** dans les paramètres règle les versions proposées par l’application. Voir [Serveur autonome](server.md).

## Garder la maintenance OpenCode séparée {#opencode-separate}

La mise à jour de CodeNomad, celle de la CLI OpenCode, le redémarrage du service partagé et le rechargement de la configuration native sont des opérations distinctes. Le rechargement affecte les emplacements et les demandes en cours.

Les builds de bureau intègrent `CodeNomad`, le backend natif `codenomad-rs` et le paquet d’interface WebAssembly ; aucun environnement Node.js ou npm n’est embarqué ni requis. Les outils système, la WebView de plateforme (WebView2, WKWebView ou WebKitGTK) et le service OpenCode sont gérés indépendamment.

Utilisez **Paramètres → OpenCode** pour sélectionner l’environnement d’exécution, installer/mettre à jour et commander explicitement le service. Consultez [Configuration d’OpenCode](opencode.md) avant de redémarrer ou recharger, surtout si d’autres fenêtres/utilisateurs ou Missions partagent le démon. Ne répétez jamais un prompt ou une modification incertaine simplement parce qu’une mise à jour/reconnexion s’est terminée.
