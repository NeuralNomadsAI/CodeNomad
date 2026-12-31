# Applications mobiles et navigateur

Suivez vos conversations, répondez aux agents et envoyez des demandes depuis votre téléphone. Vos projets et les agents restent sur votre ordinateur ou votre serveur, qui doit être allumé avec CodeNomad en marche.

## Application Android {#android-app}

1. Téléchargez l’APK `arm64` signé depuis la page [Télécharger](download.md) et installez-le. Il faut Android 8.0 ou une version plus récente.
2. [Appairez-le](#connect) avec votre ordinateur.

L’application [se met à jour elle-même](updates.md#desktop-update). Certains téléphones, comme les Xiaomi sous HyperOS, vous demandent de confirmer chaque mise à jour dans le programme d’installation d’Android.

## Application iPhone et iPad {#ios-app}

L’application n’est pas sur l’App Store : vous l’installez avec un outil d’installation hors App Store (sideloading). Il faut iOS 16 ou une version plus récente.

1. Depuis une version publiée de CodeNomad, téléchargez `CodeNomad-ios-<version>-unsigned.ipa`.
2. Installez-le avec un outil comme Sideloadly, qui le signe avec votre compte Apple. Avec un compte gratuit, recommencez tous les 7 jours.
3. Activez le [mode développeur](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) sur l’appareil, puis ouvrez l’application et [appairez-la](#connect).

Pour mettre à jour, l’application recherche les versions plus récentes du canal choisi contenant cet IPA et ouvre la page de la version pour installer le nouveau fichier de la même façon.

La dictée, la lecture, la voix en direct et les [appels vocaux](direct.md#voice-call) fonctionnent dans les deux applications.

## Se connecter depuis un téléphone ou une tablette {#connect}

1. Sur votre ordinateur, ouvrez **Paramètres → Accès distant → Contrôle à distance** et choisissez **Démarrer le contrôle à distance**.
2. Dans l’application du téléphone, scannez le QR code avec le bouton à côté de **Adresse ou lien du serveur**, ou collez-y le lien. Dans un navigateur, scannez le code avec l’appareil photo et ouvrez le lien dans le navigateur que vous continuerez d’utiliser.

Pour passer plutôt par votre propre réseau, utilisez l’[HTTPS direct](remote-control.md#direct-https). Si vous perdez l’appairage, [appairez de nouveau](remote-control.md#re-pair).

## Ajouter CodeNomad à l’écran d’accueil {#install-pwa}

Pour utiliser un navigateur comme une application, ouvrez CodeNomad en HTTPS et ajoutez-le à l’écran d’accueil. Dans Safari, utilisez **Partager → Sur l’écran d’accueil**. Si le raccourci demande un appairage, appairez depuis celui-ci.

C’est aussi ainsi que vous recevez les [alertes sur le téléphone](settings.md#notifications) : depuis l’application web installée ou un navigateur compatible, en HTTPS, sur un appareil appairé. Les alertes n’affichent jamais le texte des messages. Les applications Android et iOS ne préviennent que tant qu'elles sont connectées.

### Contexte sécurisé et certificats {#secure-context}

Un navigateur a besoin d’un HTTPS de confiance, correspondant au nom ou à l’adresse IP exacts, pour le micro et d’autres fonctions. Avec un [certificat généré par CodeNomad](remote-access.md#generated-certificates), installez son autorité de certification sur le téléphone. Ne désactivez pas la vérification des certificats.

## Utiliser les écrans tactiles {#touch-layout}

- **Volet gauche** et **Volet droit** ouvrent la navigation et les outils par-dessus la conversation, un à la fois.
- Les actions qui ne tiennent pas à l’écran passent dans des menus.
- Sur téléphone, tablette en portrait et écran étroit, les onglets de projet deviennent une liste déroulante en haut tout en gardant **+** et les actions.
- Envoyer ne rouvre pas le clavier à l’écran. Touchez le champ de message pour écrire de nouveau.
- Pendant qu’un agent travaille, [**Plus d’actions**](conversations.md#follow-ups) permet de mettre votre message en file d’attente ou de l’injecter dans le travail en cours.

## Ce qui est possible et limites de connexion {#limits}

| | Application Android | Application iPhone et iPad | Navigateur mobile |
| --- | --- | --- | --- |
| [Aperçu web](browser-sidecars.md#session-browser) | Oui | Oui | Oui, avec des limites |
| Dictée | Fournisseur ou **Système** | Fournisseur | Fournisseur ou **Système**, en HTTPS |
| Notifications | Dans l’application seulement | Dans l’application | Alertes sur le téléphone possibles |

- Rien ne fonctionne hors ligne : gardez l’ordinateur [éveillé](settings.md#keep-computer-awake) et CodeNomad en marche. Vous pouvez fermer sa fenêtre. [Arrêter le serveur](desktop.md#windows-tabs) coupe l’accès.
- Les fichiers que vous joignez viennent du téléphone. Les fichiers du projet sont lus sur l’ordinateur.
- Si **Restaurer l’état précédent** est activé, recharger le même onglet du navigateur rétablit vos projets, vos brouillons et vos positions de lecture. Un nouvel onglet commence vide.
- Après une perte de connexion, vérifiez si une action a eu lieu avant de la refaire.
