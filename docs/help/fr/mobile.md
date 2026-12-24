# Applications mobiles et accès par navigateur

Continuez depuis l’application Android ou iPhone/iPad ou un navigateur mobile. Les projets et les agents restent sur l’hôte connecté.

## Application Android {#android-app}

1. Téléchargez et installez l’APK Android `arm64` signé depuis les versions publiées de CodeNomad.
2. Pour appairer l’appareil, collez le lien de l’hôte dans **Adresse ou lien du serveur** ou scannez son code QR avec le bouton à côté du champ. Ce bouton sert aussi pour le réappairage.
3. Pour mettre à jour, ouvrez **Paramètres → Info → Mises à jour** (ou suivez la notification de mise à jour dans l’application) et choisissez **Installer et redémarrer** lorsqu’une version signée plus récente est disponible. La première fois, autorisez CodeNomad à installer des applications quand Android le demande ; sur Android 12 et versions ultérieures, les mises à jour suivantes s'installent généralement sans confirmation. Certains téléphones, comme les Xiaomi sous HyperOS, ouvrent plutôt l'installateur d'Android, qui demande de confirmer chaque mise à jour. L'application se ferme une fois la mise à jour installée ; rouvrez-la.

Les pièces jointes aux prompts ainsi que l’enregistrement des téléchargements et des rapports de diagnostic utilisent le sélecteur de fichiers système d’Android (Storage Access Framework). Les aperçus web s’ouvrent dans une Android WebView intégrée. La dictée, la lecture à voix haute, les conversations vocales en direct et les [appels vocaux](voice.md) fonctionnent dans l’application Android. Les notifications système sont indisponibles ; les notifications intégrées et l’historique restent disponibles.

## Application iPhone et iPad {#ios-app}

1. Depuis une version de CodeNomad, téléchargez le fichier non signé `CodeNomad-ios-<version>-unsigned.ipa`.
2. Installez-le avec un outil d'installation externe comme Sideloadly, qui le signe avec votre compte Apple. Avec un compte gratuit, signez-le et installez-le à nouveau tous les 7 jours ; installez les versions plus récentes de la même façon. Sous iOS 16 et ultérieur, activez le [mode développeur](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) avant de l'ouvrir la première fois.
3. Pour appairer l’appareil, collez le lien de jumelage de l’hôte dans **Adresse ou lien du serveur** et touchez **Se connecter**, ou scannez son code QR avec le bouton à côté du champ. Ce bouton sert aussi pour le réappairage.

Le sélecteur système s’ouvre pour joindre un fichier ou enregistrer un téléchargement ou un rapport. Installez un IPA plus récent pour mettre à jour l’application et consultez les notifications dans l’application. La dictée, la lecture à voix haute, les conversations vocales en direct et les [appels vocaux](voice.md) fonctionnent dans l’application. Utilisez un navigateur compatible pour les aperçus web.

## Se connecter depuis un téléphone ou une tablette {#connect}

Les serveurs enregistrés sont accessibles dans **Parcourir** depuis un onglet vide et dans **Paramètres → Serveurs**. [Restaurer les onglets distants](projects.md#restore-remote-tabs).

1. Sur l’hôte, ouvrez **Paramètres** → **Accès distant** → **Contrôle à distance**. Choisissez **Démarrer le contrôle à distance** ou [activez l’accès direct](remote-access.md#enable-direct-access), sélectionnez une **Adresse HTTPS** accessible sous **Appairage HTTPS direct** et choisissez **Créer un lien d’appairage HTTPS**.
2. Dans l’appli Android ou iOS, utilisez le lecteur à côté de **Adresse ou lien du serveur**, ou collez-y le lien. Pour utiliser le navigateur, scannez le QR avec l’appareil photo ou ouvrez le lien dans le navigateur que vous souhaitez conserver.

L’accès direct nécessite un routage vers l’adresse choisie et HTTPS sur cette adresse. Pour un certificat généré sur une adresse LAN ou Tailscale, CodeNomad le vérifie à partir du lien d’appairage ou du code QR. Dans un navigateur, établissez d’abord la confiance dans le certificat. Si vous effacez les données du site ou changez de profil de navigateur, [appairez de nouveau](remote-control.md#re-pair).

Pour ajouter un autre appareil, vous pouvez [demander l’accès depuis un appareil appairé](remote-control.md#add-device-from-paired-one).

## Ajouter CodeNomad à l’écran d’accueil {#install-pwa}

1. Ouvrez l’URL CodeNomad en HTTPS de confiance dans le navigateur mobile.
2. Ajoutez un raccourci à l’écran d’accueil si votre navigateur propose cette option. Dans Safari sur iPhone ou iPad, choisissez **Partager → Sur l’écran d’accueil**.
3. Ouvrez le raccourci et appairez l’appareil si le raccourci utilise un stockage séparé.

Le raccourci ouvre le site dans le navigateur et continue d’utiliser le serveur connecté. Pour retirer l’accès de l’appareil, [révoquez-le sur l’hôte](remote-control.md#paired-devices).

### Contexte sécurisé et certificats {#secure-context}

Pour l’accès à distance, utilisez un HTTPS de confiance couvrant l’adresse exacte. Le microphone exige un contexte sécurisé. Avec une [autorité locale générée](remote-access.md#generated-certificates), importez son certificat dans le magasin de confiance du client.

Laissez l’authentification et la vérification TLS activées.

## Travailler avec les dispositions tactiles {#touch-layout}

Utilisez les commandes **Volet gauche** et **Volet droit** pour ouvrir navigation et outils. Sur les dispositions étroites, les panneaux recouvrent la conversation au lieu d’imposer une largeur de bureau ; ouvrir un panneau flottant ferme l’autre. Choisir une session dans le panneau flottant des sessions le ferme pour afficher votre choix, même la session déjà affichée ; **Retour** et **Avancer** le laissent ouvert. Les actions de la barre d’onglets projet et d’en-tête passent dans leur menu de débordement si l’espace manque.

La zone de saisie garde Agent, Modèle et Réflexion dans son pied. La taille du champ se calcule d’après la hauteur de la conversation sans le clavier à l’écran. Lorsque le clavier s’ouvre, le champ peut rétrécir temporairement pour laisser de la place aux commandes et aux messages, sans modifier la proportion enregistrée. Les longs brouillons restent défilables. Sur les appareils uniquement tactiles, l’envoi ne rouvre pas le clavier à l’écran, pour que vous puissiez lire la réponse ; touchez la zone de saisie pour continuer. Pendant qu’une session travaille, le menu **Plus d'actions** de la zone de saisie propose **Mettre le message en file d'attente** ou **Injecter maintenant**, selon ce que votre envoi normal ne fait pas, sans nécessiter de raccourci de clavier physique. Ouvrir une interruption compacte temporairement la zone de saisie sans changer sa hauteur enregistrée ni son brouillon. Répondez aux autorisations/questions dans le dock au-dessus, en gardant son pied d’actions accessible. Voir [Conversations](conversations.md) et [Autorisations](permissions.md).

## Limites de capacité et connectivité {#limits}

| Fonctionnalité | Application Android | Navigateur mobile |
| --- | --- | --- |
| Projets, conversations, fichiers et autorisations | Opèrent sur l’hôte backend connecté. Les pièces jointes et l’enregistrement des téléchargements ou diagnostics utilisent le sélecteur de fichiers système d’Android (Storage Access Framework) ; les références de projet sont résolues sur l’hôte. | Opèrent sur l’hôte backend connecté, sous ses contrôles d’accès. Les pièces jointes d’appareil sont transférées depuis le téléphone ; les références de projet sont résolues sur l’hôte. |
| Appairage et mises à jour | Scanner QR intégré à côté d’**Adresse ou lien du serveur** ; mises à jour APK signées via **Paramètres → Info → Mises à jour → Installer et redémarrer**. | Appairage via appareil photo/lien ; les mises à jour de l’interface sont servies par l’hôte connecté. |
| Aperçu navigateur | Aperçu intégré Android WebView (sans outils d’automatisation navigateur de bureau ni préréglages de viewport). | Iframe de repli du navigateur (dimensions seules ; sans capacités natives de navigateur invité). |
| Contenu SideCar et WebSockets | Boucle locale de l’hôte uniquement. | En boucle locale sur l’hôte, ou en HTTPS direct si [l’hôte l’autorise](browser-sidecars.md#register-sidecar). |
| Voix et notifications système | Les fonctions vocales marchent ; la dictée passe par un fournisseur vocal ou, à partir d’Android 12 avec la reconnaissance vocale sur l’appareil, par **Système**. Les notifications système sont indisponibles ; les notifications intégrées et l’historique restent disponibles. | Microphone, presse-papiers et notifications dépendent de la prise en charge par le navigateur et le système, du contexte sécurisé et des autorisations de l’utilisateur. |
| Fenêtres de bureau et travail hors ligne | Aucun backend local, fenêtre de bureau ni espace de travail hors ligne ; les projets, identifiants et l’exécution des agents restent sur l’hôte. | Un raccourci sur l’écran d’accueil ouvre le même site dans le navigateur. Les espaces de travail et l’exécution des agents nécessitent une connexion à l’hôte. |

Gardez le serveur accessible et vérifiez le résultat d'une action avant de la relancer. Fermer la fenêtre de bureau ou le navigateur laisse le serveur CodeNomad actif en arrière-plan ; **Fichier → Quitter complètement** ou **Paramètres → Info → Arrêter le serveur** arrête le serveur de bureau et coupe le contrôle à distance jusqu'au prochain lancement.

Chaque onglet restaure ses projets, conversations, brouillons et positions de défilement au rechargement. Un nouvel onglet du navigateur ouvre un onglet de projet vide. Pour désactiver la restauration, utilisez **Paramètres → Général → Restaurer l’état précédent**.
