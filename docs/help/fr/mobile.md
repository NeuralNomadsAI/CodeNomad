# Mobile et PWA

Poursuivez votre travail sur votre hôte backend CodeNomad depuis un téléphone ou une tablette avec l’application native Android ou un navigateur mobile / une PWA installée. Les deux clients se connectent à votre hôte ; les projets, identifiants et l’exécution des agents restent sur l’hôte.

## Application Android {#android-app}

1. Téléchargez et installez l’APK Android `arm64` signé depuis les versions publiées de CodeNomad.
2. Connectez-vous avec le scanner QR intégré à côté d’**Adresse ou lien du serveur** (qui gère l’appairage initial et le ré-appairage), ou collez un lien d’appairage ou une URL HTTPS de confiance.
3. Pour mettre à jour, ouvrez **Paramètres → Info → Mises à jour** (ou suivez la notification de mise à jour dans l’application) et choisissez **Installer et redémarrer** lorsqu’une version signée plus récente est disponible. La première fois, autorisez CodeNomad à installer des applications quand Android le demande ; sur Android 12 et versions ultérieures, les mises à jour suivantes s'installent généralement sans confirmation. Certains téléphones, comme les Xiaomi sous HyperOS, ouvrent plutôt l'installateur d'Android, qui demande de confirmer chaque mise à jour. L'application se ferme une fois la mise à jour installée ; rouvrez-la.

Les pièces jointes aux prompts ainsi que l’enregistrement des téléchargements et des rapports de diagnostic utilisent le sélecteur de fichiers système d’Android (Storage Access Framework). Les aperçus web et les SideCars s’ouvrent dans une Android WebView intégrée. Les fonctions vocales (dictée, lecture et conversation vocale en direct) et les notifications système sont indisponibles dans l’application Android ; les notifications intégrées et l’historique restent disponibles.

## Application iPhone et iPad {#ios-app}

1. Depuis une version de CodeNomad Rune, téléchargez le fichier non signé `CodeNomad-Rune-ios-<version>-unsigned.ipa`.
2. Installez-le avec un outil d'installation externe comme Sideloadly, qui le signe avec votre compte Apple. Avec un compte gratuit, signez-le et installez-le à nouveau tous les 7 jours ; installez les versions plus récentes de la même façon. Sous iOS 16 et ultérieur, activez le [mode développeur](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) avant de l'ouvrir la première fois.
3. Connectez-vous en saisissant un lien d'appairage ou une URL HTTPS de confiance dans **Adresse ou lien du serveur**.

Joindre un fichier de l'appareil ou enregistrer un téléchargement ou un rapport ouvre le sélecteur de fichiers du système. L'application iPhone n'affiche pas d'aperçus intégrés, ne scanne pas de QR codes et ne se met pas à jour elle-même ; les fonctions vocales et les notifications système ne sont pas disponibles.

## Se connecter depuis un téléphone ou une tablette {#connect}

Les serveurs enregistrés sont accessibles dans **Parcourir** depuis un onglet vide et dans **Paramètres → Serveurs**. [Restaurer les onglets distants](projects.md#restore-remote-tabs).

1. Sur l’hôte, ouvrez **Paramètres → Accès distant → Contrôle à distance**, puis choisissez **Démarrer le contrôle à distance**.
2. Dans l’application Android, touchez le bouton du scanner QR à côté d’**Adresse ou lien du serveur** pour scanner le QR code d’appairage. Dans un navigateur mobile, scannez le QR code avec votre appareil et ouvrez le lien dans le navigateur que vous comptez garder.
3. Sinon, configurez l’[accès direct](remote-access.md), saisissez ou ouvrez l’URL HTTPS accessible et de confiance de l’hôte, puis connectez-vous avec son mot de passe serveur.

Le Contrôle à distance exige un appairage ; les connexions directes nécessitent routage, écoute accessible et authentification. N’utilisez pas `localhost` sur le téléphone pour atteindre votre poste. Perdre les données de site ou changer de profil navigateur peut nécessiter une nouvelle connexion ou un appairage ; voir [Contrôle à distance](remote-control.md). Si le tunnel est bloqué, appairez plutôt l’appareil sur une adresse HTTPS de confiance ; voir [Appairer en HTTPS direct](remote-control.md#direct-https).

Pour ajouter un autre appareil, vous pouvez [demander l’accès depuis un appareil appairé](remote-control.md#add-device-from-paired-one).

## Installer la PWA {#install-pwa}

1. Ouvrez l’URL CodeNomad fonctionnelle en HTTPS de confiance dans un navigateur acceptant l’installation.
2. Dans Chrome/Edge et les navigateurs similaires, utilisez l’action d’installation de la barre d’adresse ou l’action **Install CodeNomad** du navigateur si proposée. Sur Safari iPhone/iPad, utilisez **Share → Add to Home Screen** ; le libellé exact dépend du système/navigateur.
3. Ouvrez le nouveau lanceur et effectuez la connexion ou l’appairage si son stockage navigateur est séparé.

L’installation est propre à chaque appareil/navigateur et origine. Elle n’installe pas Node, Git ou OpenCode sur le téléphone, ne démarre pas de backend et n’accorde pas d’intégrations natives de bureau. Supprimer le lanceur ne supprime pas les conversations de l’hôte ; révoquez séparément un appareil appairé pour retirer l’accès.

### Contexte sécurisé et certificats {#secure-context}

L’installation PWA distante et l’accès microphone nécessitent un contexte sécurisé reconnu par le navigateur. Utilisez un certificat HTTPS de confiance correspondant exactement au nom d’hôte/à l’IP. Un certificat local généré doit être explicitement approuvé par l’appareil/navigateur client ; une page d’avertissement ou son contournement n’est pas une configuration d’installation fiable. Les exceptions localhost des navigateurs s’appliquent à cet appareil, pas à une adresse HTTP LAN d’un autre hôte.

Ne désactivez pas l’authentification ou la vérification TLS pour réparer l’installation.

## Travailler avec les dispositions tactiles {#touch-layout}

Utilisez les commandes **Volet gauche** et **Volet droit** pour ouvrir navigation et outils. Sur les dispositions étroites, les panneaux recouvrent la conversation au lieu d’imposer une largeur de bureau ; ouvrir un panneau flottant ferme l’autre. Choisir une session dans le panneau flottant des sessions le ferme pour afficher votre choix, même la session déjà affichée ; **Retour** et **Avancer** le laissent ouvert. Les actions d’en-tête passent dans leur menu de débordement si l’espace manque.

La zone de saisie garde Agent, Modèle et Réflexion dans son pied. La taille du champ se calcule d’après la hauteur de la conversation sans le clavier à l’écran. Lorsque le clavier s’ouvre, le champ peut rétrécir temporairement pour laisser de la place aux commandes et aux messages, sans modifier la proportion enregistrée. Les longs brouillons restent défilables. Sur les appareils uniquement tactiles, l’envoi ne rouvre pas le clavier à l’écran, pour que vous puissiez lire la réponse ; touchez la zone de saisie pour continuer. Pendant qu’une session travaille, le menu **Plus d'actions** de la zone de saisie propose **Mettre le message en file d'attente** ou **Injecter maintenant**, selon ce que votre envoi normal ne fait pas, sans nécessiter de raccourci de clavier physique. Ouvrir une interruption compacte temporairement la zone de saisie sans changer sa hauteur enregistrée ni son brouillon. Répondez aux autorisations/questions dans le dock au-dessus, en gardant son pied d’actions accessible. Voir [Conversations](conversations.md) et [Autorisations](permissions.md).

## Limites de capacité et connectivité {#limits}

| Fonctionnalité | Application Android | Navigateur mobile / PWA |
| --- | --- | --- |
| Projets, conversations, fichiers et autorisations | Opèrent sur l’hôte backend connecté. Les pièces jointes et l’enregistrement des téléchargements ou diagnostics utilisent le sélecteur de fichiers système d’Android (Storage Access Framework) ; les références de projet sont résolues sur l’hôte. | Opèrent sur l’hôte backend connecté, sous ses contrôles d’accès. Les pièces jointes d’appareil sont transférées depuis le téléphone ; les références de projet sont résolues sur l’hôte. |
| Appairage et mises à jour | Scanner QR intégré à côté d’**Adresse ou lien du serveur** ; mises à jour APK signées via **Paramètres → Info → Mises à jour → Installer et redémarrer**. | Appairage via appareil photo/lien ; les mises à jour de l’interface sont servies par l’hôte connecté. |
| Aperçu navigateur | Aperçu intégré Android WebView (sans outils d’automatisation navigateur de bureau ni préréglages de viewport). | Iframe de repli du navigateur (dimensions seules ; sans capacités natives de navigateur invité). |
| Contenu SideCar et WebSockets | Dépendent du chemin de connexion ; le Contrôle à distance bloque le proxy de contenu SideCar et sert les aperçus web, avec leurs WebSockets, tant que l’hôte les autorise. Voir ses [restrictions exactes](remote-control.md). | Dépendent du chemin de connexion ; le Contrôle à distance bloque le proxy de contenu SideCar et sert les aperçus web, avec leurs WebSockets, tant que l’hôte les autorise. Voir ses [restrictions exactes](remote-control.md). |
| Voix et notifications système | Les fonctions vocales et les notifications système sont indisponibles ; les notifications intégrées et l’historique restent disponibles. | Microphone, presse-papiers, notifications et proposition d’installation dépendent du navigateur/système, du contexte sécurisé et des permissions utilisateur. |
| Fenêtres de bureau et travail hors ligne | Aucun backend local, fenêtre de bureau ni espace de travail hors ligne ; les projets, identifiants et l’exécution des agents restent sur l’hôte. | Non fournis par l’installation de la PWA. Les ressources statiques peuvent être en cache, mais les documents et réponses API ne constituent pas un espace de travail hors ligne. |

Gardez le backend accessible. Vérifiez si une action s’est terminée avant de réessayer. Fermer la PWA n’arrête pas un backend autonome ; quitter l’application de bureau hôte et son backend rend le Contrôle à distance indisponible jusqu’au prochain lancement.

Chaque onglet du navigateur, y compris la PWA installée, garde pour cet onglet ses projets ouverts, ses conversations sélectionnées, ses brouillons non envoyés et ses positions de défilement : ils reviennent quand la page se recharge, ou quand le système mobile la recharge après un changement d'application ou un verrouillage de l'écran. Un nouvel onglet, ou une PWA entièrement fermée par le système, s’ouvre sur un onglet vide. Désactivez ce comportement pour l'onglet avec **Paramètres → Général → Restaurer l’état précédent**.
